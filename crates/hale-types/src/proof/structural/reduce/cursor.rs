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
    pub closed: bool,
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

#[derive(Debug, PartialEq, Eq)]
pub(super) struct Known<'a> {
    function: usize,
    input: &'a Value,
    nodes: usize,
    result: Value,
}

// Prefixes can be long. Compare sizes once per call, then require
// structural equality before using any previously reduced suffix.
pub(super) fn lookup(
    known: &[Known<'_>],
    function: usize,
    arg: &Value,
    fuel: &mut usize,
) -> Checked<Option<Value>> {
    if known.is_empty() {
        return Ok(None);
    }
    spend(fuel, known.len())?;
    let mut nodes = None;
    for item in known {
        if item.function != function {
            continue;
        }
        let count = match nodes {
            Some(n) => n,
            None => {
                let n = size(arg);
                spend(fuel, n)?;
                nodes = Some(n);
                n
            }
        };
        if count == item.nodes {
            spend(fuel, count)?;
            if arg == item.input {
                spend(fuel, size(&item.result))?;
                return Ok(Some(item.result.clone()));
            }
        }
    }
    Ok(None)
}

// For a cursor built by a unary traversal over another producer,
// compute the result from the inside out. Each reduction sees only
// the exact call on its child as known. A transformed recursive
// argument still needs its own reduction under the ordinary limits.
fn produce(ir: &Program, term: Value, fuel: &mut usize) -> Checked<Value> {
    let ordinary = |x: Value, fuel: &mut usize| {
        reduce_with(Reduction::Phase(None, &[]), ir, x, None, DEPTH, fuel)
    };
    let Apply(id, mut args) = term else {
        return ordinary(term, fuel);
    };
    let [Sort::Data(k)] = ir.functions[id].inputs[..] else {
        return ordinary(Apply(id, args), fuel);
    };
    if !matches!(args.as_slice(), [Apply(..)]) {
        return ordinary(Apply(id, args), fuel);
    }
    let input = ordinary(args.remove(0), fuel)?;
    let mut path = vec![];
    let mut rest = &input;
    while let Construct(_, tag, fields) = rest {
        let mut children = ir.families[k].variants[*tag]
            .1
            .iter()
            .enumerate()
            .filter(|(_, ty)| **ty == Sort::Data(k));
        let Some((j, _)) = children.next() else { break };
        if children.next().is_some() {
            break;
        }
        spend(fuel, 1)?;
        path.push(rest);
        rest = &fields[j];
    }
    let call = |x: &Value, known: &[Known<'_>], fuel: &mut usize| {
        reduce_with(
            Reduction::Phase(Some(std::slice::from_ref(x)), known),
            ir,
            Apply(id, vec![Slot(0)]),
            None,
            DEPTH,
            fuel,
        )
    };
    let mut result = call(rest, &[], fuel)?;
    for parent in path.into_iter().rev() {
        let nodes = size(rest);
        spend(fuel, nodes)?;
        let known = Known {
            function: id,
            input: rest,
            nodes,
            result,
        };
        result = call(parent, &[known], fuel)?;
        rest = parent;
    }
    Ok(result)
}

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
    let Some(Construct(_, _, fields)) = prefix.last() else {
        return None;
    };
    let mut nodes = size(&fields[tail]);
    spend(fuel, nodes).ok()?;
    for &v in prefix.iter().rev() {
        let Construct(k, tag, fields) = v else {
            return None;
        };
        // Copy just the payload. Copying the entire suffix at every
        // position would make the summary quadratic in prefix length.
        let mut args = Vec::with_capacity(fields.len());
        nodes += 1;
        for (j, field) in fields.iter().enumerate() {
            if j == tail {
                args.push(Slot(0));
            } else {
                let n = size(field);
                spend(fuel, n).ok()?;
                nodes += n;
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
        known.push(Known {
            function: id,
            input: v,
            nodes,
            result: Lit(x),
        });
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
        if fields.is_empty() {
            // A terminal case has no induction hypothesis. A first
            // step which ignores every allowance field can be checked
            // directly, even when it builds deep intermediate data.
            let expected = Apply(spec, vec![arg.clone()]);
            if let Some(prefix) = concrete::terminal(ir, self, &input, &expected, fuel) {
                return Some(Case {
                    prefix,
                    steps: 1,
                    child: None,
                    bits: vec![],
                    closed: true,
                });
            }
        }
        let input = produce(ir, input, fuel).ok()?;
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
        let mut tail = start;
        // Slot zero is free inside a constructor case. Supply the
        // already normalized input there on entry. The phase frame
        // returns it verbatim, avoiding another walk of the prefix.
        let mut left = Apply(self.reader, vec![Slot(tail), Slot(0)]);
        for steps in 1..=prefix.len() {
            let first = start + (steps - 1) * arity;
            let hole = first + arity;
            spend(fuel, hole).ok()?;
            let mut frame: Vec<_> = (0..=first).map(Slot).collect();
            if steps == 1 {
                spend(fuel, size(&input)).ok()?;
                frame[0] = input.clone();
            }
            let fields = (first..hole).map(Slot).collect();
            frame[tail] = Construct(self.spine, self.link, fields);
            left = reduce_with(
                Reduction::Phase(Some(&frame), &known),
                ir,
                left,
                None,
                DEPTH,
                fuel,
            )
            .ok()?;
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
                closed: false,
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
