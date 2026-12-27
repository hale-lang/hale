//! Factor a recursive comparison through a shared nested producer.
//! A step is applicable to any suffix whose consumption has the stated
//! result for all consumer parameters. Check that stronger statement,
//! then instantiate it with the actual intermediate suffix in replay.
use super::*;

// Allow bounded induction budgets across all arms and sequential stages.
const WORK: usize = 4 * 131_072;

// Look for a proper subexpression on the path to the recursive call.
// Prefer the innermost common helper. Distinct occurrences are replaced
// only when their entire resolved applications agree.
fn candidates<'a>(
    ir: &Program,
    v: &'a Value,
    call: &Value,
    ty: Sort,
    out: &mut Vec<&'a Value>,
) -> bool {
    if v == call {
        return true;
    }
    let returns = match v {
        Apply(f, args) => {
            if !args.iter().any(|x| candidates(ir, x, call, ty, out)) {
                return false;
            }
            ir.functions[*f].result == ty
        }
        Construct(f, _, fields) => {
            if !fields.iter().any(|x| candidates(ir, x, call, ty, out)) {
                return false;
            }
            Sort::Data(*f) == ty
        }
        Branch(_, _, a, b) => {
            return candidates(ir, a, call, ty, out) || candidates(ir, b, call, ty, out)
        }
        _ => return false,
    };
    if returns && out.len() < 8 {
        out.push(v);
    }
    true
}

pub(super) fn replace(v: &mut Value, old: &Value, hole: usize) {
    if v == old {
        *v = Slot(hole);
        return;
    }
    match v {
        Apply(_, xs) | Construct(_, _, xs) => {
            for x in xs {
                replace(x, old, hole);
            }
        }
        Branch(_, _, a, b) => {
            replace(a, old, hole);
            replace(b, old, hole);
        }
        _ => {}
    }
}

fn suffix(
    ir: &Program,
    v: &Value,
    base: &Value,
    ty: Sort,
    hole: usize,
    fuel: &mut usize,
) -> Option<Value> {
    let mut choices = vec![];
    candidates(ir, v, base, ty, &mut choices);
    for x in choices {
        if x == v {
            continue;
        }
        spend(fuel, size(v)).ok()?;
        let mut outer = v.clone();
        replace(&mut outer, x, hole);
        if !candidates(ir, &outer, base, ty, &mut vec![]) {
            return Some(x.clone());
        }
    }
    None
}

struct Pipeline<'a> {
    ir: &'a Program,
    context: Value,
    params: Vec<(Sort, Value)>,
    checked: Vec<(Vec<Sort>, Lemma)>,
    intermediate: Sort,
    result: Sort,
    fuel: usize,
}

impl Pipeline<'_> {
    fn consume(&mut self, input: Value) -> Option<Value> {
        let mut args = vec![input];
        args.extend((1..=self.params.len()).map(Slot));
        bind_with(Reduction::Conversion, &self.context, &args, &mut self.fuel).ok()
    }

    fn step(
        &mut self,
        fields: &[Sort],
        [mut src, mut dst]: [Value; 2],
        actual: Option<[Value; 2]>,
    ) -> Option<Stage> {
        let mut slots = fields.to_vec();
        let input = 1 + self.params.len() + slots.len();
        let output = input + 1;
        if let Some([s, t]) = &actual {
            replace(&mut src, s, input);
            replace(&mut dst, t, output);
            slots.extend([self.intermediate, self.result]);
        }
        let lhs = self.consume(src)?;
        // The same quantified step may occur in several constructor
        // arms. Share it only with identical field types and terms.
        if let Some(lemma) = self
            .checked
            .iter()
            .position(|(tys, l)| tys == fields && l.left == lhs && l.right == dst)
        {
            return Some(Stage {
                actual,
                lemma,
                arguments: None,
            });
        }
        let hypothesis = actual.as_ref().map(|_| Hypothesis {
            left: &self.context,
            arity: 1 + self.params.len(),
            children: vec![input],
            conclusion: Conclusion::Suffix(output),
        });
        let mut eval = |v: &Value| {
            spend(&mut self.fuel, size(v)).ok()?;
            reduce(self.ir, v.clone(), hypothesis.as_ref(), 96, &mut self.fuel).ok()
        };
        let (left, right) = (eval(&lhs)?, eval(&dst)?);
        let mut bits = vec![];
        let mut guarded = vec![];
        if !equal(&left, &right, &mut bits) {
            bits.clear();
            guarded.push(guarded::guarded(
                left,
                right,
                &self.params,
                &slots,
                &mut self.fuel,
                false,
            )?);
        }
        let lemma = self.checked.len();
        self.checked.push((
            fields.to_vec(),
            Lemma {
                left: lhs,
                right: dst,
                params: vec![],
                bits,
                guarded,
            },
        ));
        Some(Stage {
            actual,
            lemma,
            arguments: None,
        })
    }

    fn arm(
        &mut self,
        family: usize,
        tag: usize,
        producer: usize,
        reference: usize,
    ) -> Option<StagedArm> {
        let fields = &self.ir.families[family].variants[tag].1;
        let n = 1 + self.params.len();
        let mut children = fields
            .iter()
            .enumerate()
            .filter_map(|(j, t)| (*t == Sort::Data(family)).then_some(n + j));
        let child = children.next();
        if children.next().is_some() {
            return None;
        }
        let vars = (n..n + fields.len()).map(Slot).collect::<Vec<_>>();
        let mut args = vec![Construct(family, tag, vars.clone())];
        args.extend(vars);
        let mut body = |i: usize| {
            let Equations::Cases(rows) = self.ir.functions[i].equations.as_ref().ok()? else {
                return None;
            };
            bind_with(Reduction::Conversion, &rows[tag], &args, &mut self.fuel).ok()
        };
        let full = [body(producer)?, body(reference)?];
        let Some(child) = child else {
            return Some(StagedArm {
                continuation: None,
                steps: vec![self.step(fields, full, None)?],
            });
        };
        let input = n + fields.len();
        let continuation = Some((child, self.consume(Slot(input))?));
        let mut base = [
            Apply(producer, vec![Slot(child)]),
            Apply(reference, vec![Slot(child)]),
        ];
        let mut steps = Vec::new();
        while steps.len() < 7 {
            let s = suffix(
                self.ir,
                &full[0],
                &base[0],
                self.intermediate,
                input,
                &mut self.fuel,
            );
            let t = suffix(
                self.ir,
                &full[1],
                &base[1],
                self.result,
                input + 1,
                &mut self.fuel,
            );
            let (Some(s), Some(t)) = (s, t) else {
                break;
            };
            let cut = [s, t];
            let Some(stage) = self.step(fields, cut.clone(), Some(base.clone())) else {
                break;
            };
            steps.push(stage);
            base = cut;
        }
        steps.push(self.step(fields, full, Some(base))?);
        Some(StagedArm {
            continuation,
            steps,
        })
    }
}

fn plain_parameter(v: &Value) -> bool {
    match v {
        Lit(_) => true,
        Slot(i) => *i != 0,
        Binary(_, a, b) => plain_parameter(a) && plain_parameter(b),
        _ => false,
    }
}

// The first argument is the structural input. Its producer and reference
// traversals are unary. Every other entry argument stays universally
// quantified, including arguments changed by each consumer step.
pub(super) fn discover(ir: &Program, target: usize, spec: usize) -> Option<Staged> {
    let signature = &ir.functions[target].inputs;
    let Sort::Data(family) = *signature.first()? else {
        return None;
    };
    let result = ir.functions[target].result;
    if !matches!(result, Sort::Data(_))
        || !matches!(ir.functions[target].equations, Ok(Equations::Return(_)))
    {
        return None;
    }
    let mut fuel = WORK;
    let mut residual = |i| {
        let v = Apply(i, (0..signature.len()).map(Slot).collect());
        reduce_with(Reduction::Conversion, ir, v, None, 96, &mut fuel).ok()
    };
    let left = residual(target)?;
    let right = residual(spec)?;
    let Apply(reference, args) = &right else {
        return None;
    };
    if args != &[Slot(0)] {
        return None;
    }
    let mut inner = &left;
    let producer = loop {
        let Apply(i, args) = inner else {
            return None;
        };
        if args == &[Slot(0)] {
            break *i;
        }
        if args.iter().skip(1).any(|x| !plain_parameter(x)) {
            return None;
        }
        inner = args.first()?;
    };
    if inner == &left {
        return None;
    }
    let mut context = left.clone();
    replace(&mut context, inner, 0);
    // All quantified parameters must be recoverable at the actual
    // use site. A free slot cannot be silently dropped from the proof.
    let mut bindings = vec![None; signature.len()];
    if !matches(&context, &context, &mut bindings) || bindings.iter().any(Option::is_none) {
        return None;
    }
    let intermediate = ir.functions[producer].result;
    if !matches!(intermediate, Sort::Data(_)) {
        return None;
    }
    let mut pipe = Pipeline {
        ir,
        intermediate,
        result,
        fuel,
        context,
        params: (1..signature.len())
            .map(|i| (signature[i], Slot(i)))
            .collect(),
        checked: vec![],
    };
    let arms = (0..ir.families[family].variants.len())
        .map(|tag| pipe.arm(family, tag, producer, *reference))
        .collect::<Option<Vec<_>>>()?;
    arms.iter().any(|a| a.steps.len() > 1).then_some(Staged {
        left,
        right,
        intermediate,
        arms,
        lemmas: pipe.checked.into_iter().map(|(_, lemma)| lemma).collect(),
    })
}

// A quantified continuation can have the same proof under different
// constructor binders. Compare the *whole* equation and its hypothesis
// under one substitution. Non-field slots are rigid. Every old field,
// even an unused one, must have an actual of its original type.
fn arguments(
    n: usize,
    old: (&[Sort], &Value, &Lemma),
    new: (&[Sort], &Value, &Lemma),
    fuel: &mut usize,
) -> Option<Vec<usize>> {
    let (fields, resume, lhs) = old;
    let (actual, next, rhs) = new;
    spend(
        fuel,
        size(resume) + size(&lhs.left) + size(&lhs.right) + fields.len() + n,
    )
    .ok()?;
    let mut slots = vec![None; n + fields.len() + 2];
    if !matches(resume, next, &mut slots)
        || !matches(&lhs.left, &rhs.left, &mut slots)
        || !matches(&lhs.right, &rhs.right, &mut slots)
    {
        return None;
    }
    let end = n + fields.len();
    let mut args = Vec::with_capacity(fields.len());
    for (i, slot) in slots.into_iter().enumerate() {
        if (n..end).contains(&i) {
            let ty = fields[i - n];
            let k = match slot {
                Some(Slot(k)) => k.checked_sub(n)?,
                None => actual.iter().position(|&t| t == ty)?,
                _ => return None,
            };
            if actual.get(k) != Some(&ty) {
                return None;
            }
            args.push(n + k);
        } else if let Some(v) = slot {
            let expected = if i < n { i } else { n + actual.len() + i - end };
            if i == 0 || *v != Slot(expected) {
                return None;
            }
        }
    }
    Some(args)
}

// Try this only after ordinary replay and wrapper elimination overflow.
// A shared stage is emitted once and applied with the actual fields at
// every occurrence, including occurrences within the same constructor.
pub(super) fn share(ir: &Program, f: usize, plan: &mut Staged, fuel: &mut usize) -> Option<()> {
    let inputs = &ir.functions[f].inputs;
    let Sort::Data(family) = inputs[0] else {
        return None;
    };
    let variants = &ir.families[family].variants;
    let mut retained: Vec<(usize, usize)> = Vec::new();
    let mut indices = std::collections::BTreeMap::new();
    for (tag, arm) in plan.arms.iter().enumerate() {
        for step in &arm.steps {
            let id = step.lemma;
            if indices.contains_key(&id) {
                continue;
            }
            let mut reuse = None;
            if let Some((_, next)) = &arm.continuation {
                let new = (variants[tag].1.as_slice(), next, &plan.lemmas[id]);
                for (index, &(prev, k)) in retained.iter().enumerate() {
                    let Some((_, read)) = &plan.arms[prev].continuation else {
                        continue;
                    };
                    let old = (variants[prev].1.as_slice(), read, &plan.lemmas[k]);
                    if let Some(args) = arguments(inputs.len(), old, new, fuel) {
                        reuse = Some((index, Some(args)));
                        break;
                    }
                }
            }
            indices.insert(
                id,
                reuse.unwrap_or_else(|| {
                    retained.push((tag, id));
                    (retained.len() - 1, None)
                }),
            );
        }
    }
    if retained.len() != plan.lemmas.len() {
        let mut lemmas: Vec<_> = std::mem::take(&mut plan.lemmas)
            .into_iter()
            .map(Some)
            .collect();
        for (_, id) in retained {
            plan.lemmas.push(lemmas[id].take()?);
        }
        for arm in &mut plan.arms {
            for step in &mut arm.steps {
                (step.lemma, step.arguments) = indices.get(&step.lemma)?.clone();
            }
        }
    }
    Some(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn continuation_arguments_respect_sorts_parameters_and_repeated_fields() {
        let sample = |input, field, second| Lemma {
            params: vec![],
            left: Apply(1, vec![Slot(field), Slot(input)]),
            right: Apply(2, vec![Slot(second), Slot(input + 1)]),
            bits: vec![],
            guarded: vec![],
        };
        let original = sample(4, 2, 2);
        let read = Apply(3, vec![Slot(4), Slot(1)]);
        let old = (&[Sort::Word, Sort::Data(7)][..], &read, &original);
        let next = Apply(3, vec![Slot(5), Slot(1)]);
        let fields = [Sort::Data(7), Sort::Word, Sort::Word];
        let shifted = sample(5, 4, 4);
        let check = |tys: &[Sort], reader: &Value, lemma: &Lemma| {
            let mut fuel = NORMALIZATION;
            arguments(2, old, (tys, reader, lemma), &mut fuel)
        };
        assert_eq!(check(&fields, &next, &shifted), Some(vec![4, 2]));
        assert_eq!(check(&fields, &next, &sample(5, 4, 3)), None);
        assert_eq!(check(&fields, &next, &sample(5, 1, 1)), None);
        assert_eq!(check(&fields, &next, &sample(5, 5, 5)), None);
        let changed = Apply(3, vec![Slot(5), Slot(3)]);
        assert_eq!(check(&fields, &changed, &shifted), None);
        let other = [Sort::Data(8), Sort::Word, Sort::Word];
        assert_eq!(check(&other, &next, &shifted), None);
        assert_eq!(check(&fields, &next, &sample(5, 2, 2)), None);
    }
}
