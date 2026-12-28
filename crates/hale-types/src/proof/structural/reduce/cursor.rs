//! Compare a reader controlled by a separate finite sequence with an
//! ordinary structural specification. Generalize the allowance, keeping
//! the cursor fixed. Every recursive result must refer to the exact
//! residual cursor and have enough allowance for that cursor.
use super::*;
use std::collections::BTreeMap;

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
    pub prefix_rule: Option<(usize, Lemma)>,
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

pub(super) fn literal_fields(fields: &[Value], tail: usize) -> bool {
    fields
        .iter()
        .enumerate()
        .all(|(i, x)| i == tail || matches!(x, Lit(_)))
}

// For a cursor built by a unary traversal over another producer,
// compute the result from the inside out. Each reduction sees only
// the exact call on its child as known. A transformed recursive
// argument still needs its own reduction under the ordinary limits.
fn produce(plan: &CursorProof, ir: &Program, term: Value, fuel: &mut usize) -> Checked<Value> {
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
        let mut known = [Known {
            function: id,
            input: rest,
            nodes,
            result: Slot(0),
        }];
        // Slot zero is fresh in this arm. Carry the child opaquely
        // through a literal prefix and attach it once, without copying
        // the growing suffix through every intermediate constructor.
        let mut view = call(parent, &known, fuel)?;
        let mut end = &mut view;
        result = loop {
            match end {
                Slot(0) => {
                    *end = result;
                    break view;
                }
                Construct(family, link, fields)
                    if *family == plan.spine
                        && *link == plan.link
                        && literal_fields(fields, plan.tail) =>
                {
                    spend(fuel, 1 + fields.len())?;
                    end = &mut fields[plan.tail];
                }
                _ => {
                    // An observation of the child or a computed payload
                    // needs the actual result and ordinary reduction.
                    known[0].result = result;
                    break call(parent, &known, fuel)?;
                }
            }
        };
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

// Look for a subcall on the actual input cursor of the reader.
// It can be summarized on the literal prefix only if a fresh,
// uninspected suffix suffices, independent of the induction step.
fn direct(ir: &Program, plan: &CursorProof) -> BTreeMap<usize, usize> {
    let mut ids = BTreeMap::new();
    let reader = &ir.functions[plan.reader];
    if let Ok(Equations::Cases(rows)) = &reader.equations {
        visit_calls(&rows[plan.link], &mut |id, args| {
            if args == [Slot(1)] && matches!(ir.functions[id].result, Sort::Data(_)) {
                *ids.entry(id).or_insert(0) += 1;
            }
        });
    }
    ids
}

impl CursorProof {
    // A reader can cross several records before the recursive call
    // matches the induction hypothesis. Length locates a candidate.
    // Only the exact original suffix can be carried in slot zero.
    fn remaining(&self, prefix: &[&Value], cursor: &Value) -> Option<usize> {
        let mut xs = cursor;
        let mut len = 0;
        while let Construct(family, tag, fields) = xs {
            if *family != self.spine || *tag != self.link {
                break;
            }
            xs = fields.get(self.tail)?;
            len += 1;
        }
        let pos = prefix.len().checked_sub(len)?;
        (len > usize::from(DEPTH) && prefix[pos] == cursor).then_some(pos)
    }

    // A long literal prefix may require deeper evaluation than an
    // ordinary symbolic step. If a helper leaves its suffix unexamined,
    // propose a separate equation quantified over that suffix.
    fn observe<'a>(
        &self,
        ir: &Program,
        cells: &[&'a Value],
        nodes: usize,
        known: &mut Vec<Known<'a>>,
        table: &mut concrete::Table,
        fuel: &mut usize,
    ) -> Option<Lemma> {
        let input = cells[0];
        let literal = cells.iter().take(usize::from(DEPTH)).all(
            |cell| matches!(cell, Construct(_, _, fields) if literal_fields(fields, self.tail)),
        );
        for (function, uses) in direct(ir, self) {
            if literal {
                if let Some((rule, result)) =
                    concrete::prefix(table, ir, self, function, cells, fuel)
                {
                    known.push(Known {
                        function,
                        input,
                        nodes,
                        result,
                    });
                    return Some(rule);
                }
            } else if uses > 1 {
                // The result and its continuation often consume the
                // same observation. Preserve all symbolic fields.
                if let Ok(result) = reduce_with(
                    Reduction::Phase(Some(std::slice::from_ref(input)), known),
                    ir,
                    Apply(function, vec![Slot(0)]),
                    None,
                    DEPTH,
                    fuel,
                ) {
                    known.push(Known {
                        function,
                        input,
                        nodes,
                        result,
                    });
                }
            }
        }
        None
    }

    fn step(
        &self,
        ir: &Program,
        tag: usize,
        spec: usize,
        fuel: &mut usize,
        concrete: &mut concrete::Table,
    ) -> Option<Case> {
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
            if let Some(prefix) = concrete::terminal(concrete, ir, self, &input, &expected, fuel) {
                return Some(Case {
                    prefix,
                    steps: 1,
                    child: None,
                    bits: vec![],
                    closed: true,
                    prefix_rule: None,
                });
            }
        }
        let input = produce(self, ir, input, fuel).ok()?;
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
        // A long literal segment can follow an earlier symbolic payload.
        // Only summarize a helper on an actual reader argument. Its
        // input must be an exact suffix of this producer arm.
        let mut prefix_rule = None;
        let mut resume = Some(0);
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
            if let Some(offset) = resume.take() {
                let cursor = prefix[offset];
                let nodes = size(cursor);
                spend(fuel, nodes).ok()?;
                if steps > 1 {
                    // Slot zero is fresh. Keep the normalized suffix
                    // opaque until the exact call is reached.
                    spend(fuel, size(&left)).ok()?;
                    staged::replace(&mut left, cursor, 0);
                }
                frame[0] = cursor.clone();
                if child.is_some() && prefix.len() - offset > usize::from(DEPTH) {
                    prefix_rule = self
                        .observe(ir, &prefix[offset..], nodes, &mut known, concrete, fuel)
                        .map(|rule| (steps, rule));
                }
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
                if id != self.reader || args.first() != Some(&Slot(tail)) {
                    return;
                }
                let Some(xs) = args.get(1) else { return };
                waiting |= child.is_none() || xs != &suffix;
                if child.is_some()
                    && prefix_rule.is_none()
                    && resume.is_none()
                    && prefix.len() > usize::from(DEPTH)
                {
                    resume = self.remaining(&prefix, xs);
                }
            });
            if waiting {
                if resume.is_some() {
                    spend(fuel, size(&left)).ok()?;
                }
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
                prefix_rule,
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
    // Closed subcalls with exactly the same arguments can recur in
    // several arms. The cache is scoped to this induction, on this IR.
    let mut concrete = concrete::Table::default();
    for tag in 0..ir.families[family].variants.len() {
        plan.cases
            .push(plan.step(ir, tag, spec, &mut fuel, &mut concrete)?);
    }
    Some(Derivation::Cursor(Box::new(plan)))
}
