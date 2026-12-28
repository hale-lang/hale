//! Compare a reader controlled by a separate finite sequence with an
//! ordinary structural specification. Generalize the allowance, keeping
//! the cursor fixed. Every recursive result must refer to the exact
//! residual cursor and have enough allowance for that cursor.
use super::*;

#[derive(Debug)]
pub struct CursorProof {
    pub family: usize,
    pub spine: usize,
    pub empty: usize,
    pub link: usize,
    pub tail: usize,
    pub reader: usize,
    pub cursor: Value,
    pub observers: Vec<(usize, Lemma)>,
    pub cases: Vec<Case>,
}

#[derive(Debug)]
pub struct Case {
    pub prefix: usize,
    pub steps: usize,
    pub child: Option<usize>,
    pub bits: Vec<BitLaw>,
}

// A unary observer can be constant on a producer's image even if it
// varies on arbitrary inputs. Infer a candidate on an empty constructor,
// then require an ordinary induction on the unrestricted producer input.
fn invariant(
    ir: &Program,
    observer: usize,
    producer: usize,
    fuel: &mut usize,
) -> Option<(usize, Lemma)> {
    let [Sort::Data(k)] = ir.functions[producer].inputs[..] else {
        return None;
    };
    let first = ir.families[k]
        .variants
        .iter()
        .position(|(_, fs)| fs.is_empty())?;
    let apply = |x| Apply(observer, vec![Apply(producer, vec![x])]);
    let value = reduce(ir, apply(Construct(k, first, vec![])), None, DEPTH, fuel).ok()?;
    if !matches!(value, Lit(_)) {
        return None;
    }
    let mut law = Lemma {
        left: apply(Slot(0)),
        right: value,
        params: vec![],
        bits: vec![],
        guarded: vec![],
    };
    induct(ir, k, &mut law, fuel)
        .ok()?
        .is_none()
        .then_some((k, law))
}

pub(super) type Known<'a> = (usize, &'a Value, i64);

// Evaluate a unary fold from the suffix outwards. Slot zero is fresh in
// a constructor arm. At each link it represents the entire unexamined
// suffix. Only the observation of that suffix has an established value.
fn summarize<'a>(
    ir: &Program,
    id: usize,
    seed: i64,
    prefix: &[&'a Value],
    tail: usize,
    fuel: &mut usize,
    known: &mut Vec<Known<'a>>,
) -> Option<()> {
    let mut x = seed;
    for &v in prefix.iter().rev() {
        let Construct(k, tag, fields) = v else {
            return None;
        };
        // Copy just the payload. Copying the entire suffix at every
        // position would make the summary quadratic in prefix length.
        let mut args = Vec::with_capacity(fields.len());
        for (j, field) in fields.iter().enumerate() {
            if j == tail {
                args.push(Slot(0));
            } else {
                spend(fuel, size(field)).ok()?;
                args.push(field.clone());
            }
        }
        let pattern = Apply(id, vec![Slot(0)]);
        let value = Lit(x);
        let hyp = Hypothesis {
            left: &pattern,
            arity: 1,
            children: vec![0],
            conclusion: Conclusion::Equation(&value),
        };
        let call = Apply(id, vec![Construct(*k, *tag, args)]);
        let Lit(result) = reduce(ir, call, Some(&hyp), DEPTH, fuel).ok()? else {
            return None;
        };
        x = result;
        known.push((id, v, x));
    }
    Some(())
}

impl CursorProof {
    fn step(&self, ir: &Program, tag: usize, spec: usize, fuel: &mut usize) -> Option<Case> {
        let k = self.family;
        let fields = &ir.families[k].variants[tag].1;
        let mut child = None;
        for (j, &ty) in fields.iter().enumerate() {
            if ty == Sort::Data(k) && child.replace(j + 1).is_some() {
                return None;
            }
        }
        let arg = Construct(k, tag, (1..=fields.len()).map(Slot).collect());
        let input = bind(&self.cursor, std::slice::from_ref(&arg), fuel).ok()?;
        let input = reduce_with(Reduction::Phase(None, &[]), ir, input, None, DEPTH, fuel).ok()?;
        let mut prefix = vec![];
        let mut end = &input;
        while let Construct(_, c, xs) = end {
            if *c != self.link {
                break;
            }
            spend(fuel, 1).ok()?;
            prefix.push(end);
            end = xs.get(self.tail)?;
        }
        if prefix.is_empty() {
            return None;
        }
        let suffix = match child {
            Some(t) => bind(&self.cursor, &[Slot(t)], fuel).ok()?,
            None => Construct(self.spine, self.empty, vec![]),
        };
        if end != &suffix {
            return None;
        }
        let mut known = vec![];
        for (_, law) in &self.observers {
            let Apply(id, _) = &law.left else { return None };
            let seed = if child.is_some() {
                law.right.clone()
            } else {
                reduce(ir, Apply(*id, vec![suffix.clone()]), None, DEPTH, fuel).ok()?
            };
            let Lit(z) = seed else { return None };
            summarize(ir, *id, z, &prefix, self.tail, fuel, &mut known)?;
        }
        let arity = ir.families[self.spine].variants[self.link].1.len();
        let start = fields.len() + 1;
        let right = reduce(ir, Apply(spec, vec![arg]), None, DEPTH, fuel).ok()?;
        // Evaluate only the next reader step. Replaying an earlier
        // boundary at each new allowance length duplicates work, and
        // an IH at that earlier tail must not leak into a later step.
        spend(fuel, size(&input)).ok()?;
        let mut tail = start;
        let mut left = Apply(self.reader, vec![Slot(tail), input.clone()]);
        for steps in 1..=prefix.len() {
            let first = start + (steps - 1) * arity;
            let hole = first + arity;
            spend(fuel, hole).ok()?;
            let mut frame: Vec<_> = (0..=first).map(Slot).collect();
            let fields = (first..hole).map(Slot).collect();
            frame[tail] = Construct(self.spine, self.link, fields);
            let call = bind(&left, &frame, fuel).ok()?;
            left = reduce_with(Reduction::Phase(None, &known), ir, call, None, DEPTH, fuel).ok()?;
            tail = first + self.tail;
            let mut waiting = false;
            visit_calls(&left, &mut |id, args| {
                waiting |= id == self.reader
                    && args.first() == Some(&Slot(tail))
                    && (child.is_none() || args.get(1) != Some(&suffix));
            });
            if waiting {
                continue;
            }
            // The IH applies only at the actual remaining allowance
            // and the exact cursor on the immediate child.
            if let Some(t) = child {
                spend(fuel, size(&suffix)).ok()?;
                let recur = Apply(self.reader, vec![Slot(tail), suffix.clone()]);
                staged::replace(&mut left, &recur, hole);
                let mut slots: Vec<_> = (0..hole).map(Slot).collect();
                slots.push(Apply(spec, vec![Slot(t)]));
                left = bind(&left, &slots, fuel).ok()?;
            }
            let mut bits = vec![];
            return equal(&left, &right, &mut bits).then_some(Case {
                prefix: prefix.len(),
                steps,
                child,
                bits,
            });
        }
        None
    }
}

pub(super) fn discover(ir: &Program, target: usize, spec: usize) -> Option<Derivation> {
    let [Sort::Data(family)] = ir.functions[target].inputs[..] else {
        return None;
    };
    // The implementation must call a reader. The specification's
    // constructor equations provide an independent induction step.
    if !matches!(
        ir.functions[target].equations,
        Ok(Equations::Return(Apply(..)))
    ) || !matches!(ir.functions[spec].equations, Ok(Equations::Cases(_)))
        || !matches!(ir.functions[target].result, Sort::Data(_))
    {
        return None;
    }
    let mut fuel = NORMALIZATION;
    let normal = normal_with(Reduction::Conversion, ir, target, spec, &mut fuel).ok()?;
    let Apply(reader, xs) = normal.left else {
        return None;
    };
    let [cursor @ Apply(producer, _), same] = xs.as_slice() else {
        return None;
    };
    let [Sort::Data(spine), Sort::Data(other)] = ir.functions[reader].inputs[..] else {
        return None;
    };
    if cursor != same
        || spine != other
        || !matches!(ir.functions[reader].equations, Ok(Equations::Cases(_)))
    {
        return None;
    }
    let variants = &ir.families[spine].variants;
    if variants.len() != 2 {
        return None;
    }
    let empty = variants.iter().position(|(_, fs)| fs.is_empty())?;
    let link = 1 - empty;
    let fields = &variants[link].1;
    let tail = fields.iter().position(|&t| t == Sort::Data(spine))?;
    if fields
        .iter()
        .enumerate()
        .any(|(i, &t)| i != tail && t != Sort::Word)
    {
        return None;
    }
    let mut plan = CursorProof {
        family,
        spine,
        empty,
        link,
        tail,
        reader,
        cursor: cursor.clone(),
        observers: vec![],
        cases: vec![],
    };
    // Only the reader can justify an auxiliary observation. Earlier
    // declarations in a composed proof must not change its candidates.
    let mut deps = vec![];
    visit(ir, reader, &mut deps, &mut BTreeSet::new()).ok()?;
    for id in deps {
        let f = &ir.functions[id];
        if f.inputs != [Sort::Data(spine)] || f.result != Sort::Word {
            continue;
        }
        let Ok(Equations::Cases(rows)) = &f.equations else {
            continue;
        };
        let mut calls = BTreeSet::new();
        callees(&rows[link], &mut calls);
        if calls.contains(&id) {
            if let Some(lemma) = invariant(ir, id, *producer, &mut fuel) {
                plan.observers.push(lemma);
            }
        }
    }
    for tag in 0..ir.families[family].variants.len() {
        plan.cases.push(plan.step(ir, tag, spec, &mut fuel)?);
    }
    Some(Derivation::Cursor(Box::new(plan)))
}
