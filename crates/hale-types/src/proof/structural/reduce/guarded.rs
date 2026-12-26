//! Sufficient word conditions for equality of residual results. A
//! constructor clash produces zero. It can disappear only under the
//! guard of a branch the universal indicator proof rules out.
use super::*;

/// A wrapper can inspect a short header and forward an opaque suffix.
/// Splitting the suffix first may unfold an unrelated recursive reader.
/// Reserve slot zero as in an induction case, but never introduce an IH.
pub(super) fn entry(ir: &Program, target: usize, spec: usize) -> Option<Derivation> {
    let inputs = &ir.functions[target].inputs;
    let params = inputs
        .iter()
        .enumerate()
        .map(|(i, &t)| (t, Slot(i + 1)))
        .collect::<Vec<_>>();
    let endpoints = |mode| {
        let mut fuel = NORMALIZATION;
        let mut endpoint = |f| {
            let call = Apply(f, (1..=inputs.len()).map(Slot).collect());
            reduce_with(mode, ir, call, None, DEPTH, &mut fuel).ok()
        };
        Some((endpoint(target)?, endpoint(spec)?, fuel))
    };
    // Only retry failed expansion. If both endpoints fit, retain the
    // original comparison and its remaining normalization allowance.
    let (left, right, mut fuel) = endpoints(Reduction::Conversion).or_else(|| {
        let output @ Sort::Data(_) = ir.functions[target].result else {
            return None;
        };
        endpoints(Reduction::KeepBuilders(output))
    })?;
    // Compare before splitting the suffix. A completed field can also
    // occur inside a plain constructor, with no remaining branch.
    match (&left, &right) {
        (Branch(..), _) | (_, Branch(..)) => {
            if let Some(proof) = compare_results(&left, &right, &params, &[], &mut fuel, true) {
                return Some(Derivation::Guard(Box::new(proof)));
            }
        }
        (Construct(a, i, _), Construct(b, j, _)) if a == b && i == j => {}
        _ => return None,
    }
    for mask in masked::windows(&left, &right, &mut fuel)? {
        let mut laws = vec![];
        let mut adapt = |v| masked::project_fields(v, &mask, &mut laws, &mut fuel, true);
        let Some((a, b)) = adapt(&left).zip(adapt(&right)) else {
            continue;
        };
        if laws.is_empty() {
            continue;
        }
        if let Some(mut proof) = compare_results(&a, &b, &params, &[], &mut fuel, true) {
            proof.recovery = Some(Recovery::Mask(left, right, laws));
            return Some(Derivation::Guard(Box::new(proof)));
        }
    }
    // Keep mask recovery first. A repeated multiply-and-add may
    // hide the entire input field, including in nested branch tests.
    let (mut proof, steps) = assembled(&left, &right, &params, &[], &mut fuel)?;
    proof.recovery = Some(Recovery::Fields(left, right, steps));
    Some(Derivation::Guard(Box::new(proof)))
}

fn assembled(
    left: &Value,
    right: &Value,
    params: &[(Sort, Value)],
    fields: &[Sort],
    fuel: &mut usize,
) -> Option<(Guarded, Vec<Packing>)> {
    let mut steps = vec![];
    // Entry compares whole inputs. In a constructor case only assemble
    // words that use an actual field. Splitting an unrelated suffix to
    // recover a parameter would preempt its existing entry proof.
    let first = if fields.is_empty() {
        1
    } else {
        params.len() + 1
    };
    let a = pack::assemble(left, first, &mut steps, fuel)?;
    let b = pack::assemble(right, first, &mut steps, fuel)?;
    if steps.is_empty() {
        return None;
    }
    let proof = compare_results(&a, &b, params, fields, fuel, true).or_else(|| {
        // Opposite branch orders can make the structural comparison
        // visit the full cross product. Try one shared field after its
        // packing proof, keeping the original order on each side.
        let masks = masked::windows(&a, &b, fuel)?;
        let [Binary(Op::BitAnd, source, mask)] = masks.as_slice() else {
            return None;
        };
        let (Slot(slot), Lit(top)) = (&**source, &**mask) else {
            return None;
        };
        let values = (0..=*top).collect::<Vec<_>>();
        compare_using(
            &a,
            &b,
            params,
            fields,
            fuel,
            true,
            Domain::Partition(*slot, &values),
        )
    })?;
    Some((proof, steps))
}

fn compare(
    x: &Value,
    y: &Value,
    names: &mut Vec<usize>,
    paired: bool,
    extended: bool,
    fuel: &mut usize,
) -> Option<(Term, Comparison)> {
    use Comparison as C;
    // Branch comparison can form a cross product. Charge every
    // copied test and leaf while building it, before allocating the
    // full table. A failed comparison is local to this candidate.
    spend(fuel, 1).ok()?;
    let one = || Term::Lit(1);
    let zero = || Term::Lit(0);
    if x == y {
        return Some((one(), C::Same));
    }
    let mut arguments = |a: &[Value], b: &[Value]| {
        let mut ok = one();
        let mut proof = C::Same;
        for (x, y) in a.iter().zip(b) {
            // Keep a complete word argument intact when a computed field
            // is compared with a table. Splitting the table into leaves
            // loses the shared mask that justifies the lookup.
            let whole = if paired
                && extended
                && x != y
                && matches!((x, y), (Branch(..), _) | (_, Branch(..)))
            {
                spend(fuel, size(x) + size(y)).ok()?;
                let mut inputs = names.clone();
                word(x, &mut inputs)
                    .zip(word(y, &mut inputs))
                    .and_then(|(a, b)| {
                        crate::proof::bits::window(&a, &b)?;
                        *names = inputs;
                        Some((one(), C::Routed(Box::new((a, b)))))
                    })
            } else {
                None
            };
            let (this, step) = whole.or_else(|| compare(x, y, names, paired, extended, fuel))?;
            if matches!(&step, C::Impossible) {
                return Some((zero(), C::Impossible));
            }
            ok = Term::If(
                Condition::Compare(Compare::Eq, ok, one()).into(),
                this.into(),
                zero().into(),
            );
            proof = C::Apply(Box::new(proof), Box::new(step));
        }
        Some((ok, proof))
    };
    match (x, y) {
        (Construct(f, i, a), Construct(g, j, b)) if f == g && i == j && a.len() == b.len() => {
            return arguments(a, b)
        }
        (Apply(f, a), Apply(g, b)) if f == g && a.len() == b.len() => return arguments(a, b),
        (Binary(f, a0, a1), Binary(g, b0, b1))
            if f == g && (word(x, &mut vec![]).is_none() || word(y, &mut vec![]).is_none()) =>
        {
            return arguments(
                &[(**a0).clone(), (**a1).clone()],
                &[(**b0).clone(), (**b1).clone()],
            )
        }
        _ => {}
    }
    // Keep the original test in both executable equations. We need no
    // truth table for that test if both possible branches agree for
    // every input. The extended pass can first prove two remainder
    // operands equal. Otherwise use ordinary path analysis.
    if let (Branch(op, args, a, b), Branch(other, tests, c, d)) = (x, y) {
        let opaque = word(&args[0], &mut vec![]).is_none() || word(&args[1], &mut vec![]).is_none();
        let aligned = if paired && extended && op == other && args != tests {
            (0..2).find_map(|i| {
                if args[1 - i] != tests[1 - i] {
                    return None;
                }
                modular::guard(&args[i], &tests[i], fuel)
            })
        } else {
            None
        };
        let balanced = if paired && extended && op == other && args != tests && aligned.is_none() {
            balance::guard(*op, args, tests, names, fuel)
        } else {
            None
        };
        if (paired || opaque)
            && op == other
            && (args == tests || aligned.is_some() || balanced.is_some())
        {
            let (yes, t) = compare(a, c, names, paired, extended, fuel)?;
            let (no, f) = compare(b, d, names, paired, extended, fuel)?;
            return Some((
                Term::If(
                    Condition::Compare(Compare::Eq, yes, one()).into(),
                    no.into(),
                    zero().into(),
                ),
                match (aligned, balanced) {
                    (Some(law), _) => C::Aligned(Box::new(law), t.into(), f.into()),
                    (_, Some(steps)) => C::Balanced(steps, t.into(), f.into()),
                    _ => C::Shared(t.into(), f.into()),
                },
            ));
        }
    }
    for (side, other, left) in [(x, y, true), (y, x, false)] {
        let Branch(op, test, yes, no) = side else {
            continue;
        };
        if word(&test[0], &mut vec![]).is_none() || word(&test[1], &mut vec![]).is_none() {
            continue;
        }
        spend(fuel, size(&test[0]) + size(&test[1])).ok()?;
        let mut child = |v| {
            if left {
                compare(v, other, names, paired, extended, fuel)
            } else {
                compare(other, v, names, paired, extended, fuel)
            }
        };
        let (a, t) = child(yes)?;
        let (b, f) = child(no)?;
        // When neither branch can match, the entire result contributes
        // zero. A surrounding guard must still exclude this path.
        if matches!((&t, &f), (C::Impossible, C::Impossible)) {
            return Some((zero(), C::Impossible));
        }
        let p = Condition::Compare(*op, word(&test[0], names)?, word(&test[1], names)?);
        let branch = if left { C::Left } else { C::Right };
        return Some((
            Term::If(p.into(), a.into(), b.into()),
            branch(t.into(), f.into()),
        ));
    }
    if matches!(x, Construct(..) | Apply(..)) || matches!(y, Construct(..) | Apply(..)) {
        return Some((zero(), C::Impossible));
    }
    spend(fuel, size(x) + size(y)).ok()?;
    if let (Some(a), Some(b)) = (word(x, names), word(y, names)) {
        if paired && extended {
            if let Some(facts) = balance::sum(&a, &b, fuel) {
                return Some((one(), C::Sum(facts)));
            }
        }
        if paired && extended && crate::proof::bits::agrees(&a, &b) {
            return Some((one(), C::Routed(Box::new((a, b)))));
        }
        return Some((
            Term::If(
                Condition::Compare(Compare::Eq, a, b).into(),
                one().into(),
                zero().into(),
            ),
            C::Words,
        ));
    }
    Some((zero(), C::Impossible))
}

fn collect(v: &Value, slots: &mut BTreeSet<usize>) {
    match v {
        Slot(i) => {
            slots.insert(*i);
        }
        Lit(_) => {}
        Branch(_, test, a, b) => {
            for x in test.iter() {
                collect(x, slots);
            }
            collect(a, slots);
            collect(b, slots);
        }
        Binary(_, a, b) => {
            collect(a, slots);
            collect(b, slots);
        }
        Construct(_, _, xs) | Apply(_, xs) => {
            for x in xs {
                collect(x, slots);
            }
        }
    }
}

pub(super) fn guarded(
    left: Value,
    right: Value,
    params: &[(Sort, Value)],
    fields: &[Sort],
    fuel: &mut usize,
    extended: bool,
) -> Option<Guarded> {
    let conditional = matches!((&left, &right), (Branch(..), _) | (_, Branch(..)));
    if !conditional && !extended {
        return None;
    }
    if let Some(evidence) = compare_results(&left, &right, params, fields, fuel, extended) {
        return Some(evidence);
    }

    if extended {
        let mut steps = vec![];
        let mut room = (*fuel).min(crate::proof::diagnostic::NODES);
        if let Some((x, y)) = pack::project(&left, &mut steps, &mut room)
            .zip(pack::project(&right, &mut steps, &mut room))
        {
            if !steps.is_empty() {
                if let Some(mut evidence) = compare_results(&x, &y, params, fields, fuel, true) {
                    evidence.recovery = Some(Recovery::Fields(left, right, steps));
                    return Some(evidence);
                }
            }
        }
        if fields.contains(&Sort::Word) {
            if let Some((mut proof, steps)) = assembled(&left, &right, params, fields, fuel) {
                proof.recovery = Some(Recovery::Fields(left, right, steps));
                return Some(proof);
            }
        }
    }
    // Packed sums may occur directly in a constructor payload.
    // Only try factoring arbitrary masks at a conditional root.
    if !conditional {
        return None;
    }
    // Reuse a small mask already present in the program. Charge each
    // insertion to the induction budget and require a word equality
    // recovering the original operand at every adjusted occurrence.
    use crate::proof::bits::{CANDIDATES, VALUES};
    let mut pending = vec![&left, &right];
    let mut candidates = vec![];
    while let Some(term) = pending.pop() {
        spend(fuel, 1).ok()?;
        match term {
            Binary(op, a, b) => {
                if let (Op::BitAnd, Lit(n)) = (op, b.as_ref()) {
                    if (0..VALUES as i64).contains(n) && !candidates.iter().any(|(_, v)| *v == term)
                    {
                        candidates.push((*n, term));
                        if candidates.len() == CANDIDATES {
                            break;
                        }
                    }
                }
                pending.push(a);
                pending.push(b);
            }
            Branch(_, test, a, b) => {
                pending.push(a);
                pending.push(b);
                pending.extend(test.iter());
            }
            Construct(_, _, xs) | Apply(_, xs) => pending.extend(xs),
            Slot(_) | Lit(_) => {}
        }
    }
    candidates.sort_by_key(|(n, _)| std::cmp::Reverse(*n));
    for (_, candidate) in candidates {
        let mut proofs = vec![];
        let Some(a) = masked::project(&left, candidate, &mut proofs, fuel) else {
            continue;
        };
        let Some(b) = masked::project(&right, candidate, &mut proofs, fuel) else {
            continue;
        };
        if proofs.is_empty() {
            continue;
        }
        if let Some(mut evidence) = compare_results(&a, &b, params, fields, fuel, extended) {
            evidence.recovery = Some(Recovery::Mask(left, right, proofs));
            return Some(evidence);
        }
    }
    None
}

fn compare_results(
    left: &Value,
    right: &Value,
    params: &[(Sort, Value)],
    fields: &[Sort],
    fuel: &mut usize,
    extended: bool,
) -> Option<Guarded> {
    compare_using(left, right, params, fields, fuel, extended, Domain::Full)
}

// Partition only to propose a proof tree. An empty bucket earns
// indicator zero, just like mismatching constructors. The word checker
// must still exclude every such branch under the actual conditions.
fn partition(
    x: &Value,
    y: &Value,
    names: &mut Vec<usize>,
    slot: usize,
    values: &[i64],
    fuel: &mut usize,
    work: &mut usize,
) -> Option<(Term, Comparison)> {
    use Comparison as C;
    spend(fuel, 1).ok()?;
    if values.is_empty() {
        return Some((Term::Lit(0), C::Impossible));
    }
    if x == y {
        return Some((Term::Lit(1), C::Same));
    }
    for (side, other, left) in [(x, y, true), (y, x, false)] {
        let Branch(op, args, yes, no) = side else {
            continue;
        };
        let mut inputs = names.clone();
        let Some((a, b)) = word(&args[0], &mut inputs).zip(word(&args[1], &mut inputs)) else {
            continue;
        };
        if inputs.as_slice() != [slot] {
            continue;
        }
        let cost = a.nodes() + b.nodes() + 1;
        spend(fuel, cost).ok()?;
        *work = work.checked_sub(cost.checked_mul(values.len())?)?;
        *names = inputs;
        let test = Condition::Compare(*op, a, b);
        let (taken, skipped): (Vec<_>, Vec<_>) =
            values.iter().copied().partition(|i| test.eval(&|_| *i));
        let mut child = |arm, group: &[i64]| {
            if left {
                partition(arm, other, names, slot, group, fuel, work)
            } else {
                partition(other, arm, names, slot, group, fuel, work)
            }
        };
        let (a, t) = child(yes, &taken)?;
        let (b, f) = child(no, &skipped)?;
        let rule = if left { C::Left } else { C::Right };
        return Some((
            Term::If(test.into(), a.into(), b.into()),
            rule(t.into(), f.into()),
        ));
    }
    compare(x, y, names, true, true, fuel)
}

#[derive(Clone, Copy)]
enum Domain<'a> {
    Full,
    Partition(usize, &'a [i64]),
    Aligned,
}

fn compare_using(
    left: &Value,
    right: &Value,
    params: &[(Sort, Value)],
    fields: &[Sort],
    fuel: &mut usize,
    extended: bool,
    domain: Domain<'_>,
) -> Option<Guarded> {
    let sort = |i: usize| {
        let pos = i.checked_sub(1)?;
        if pos < params.len() {
            Some(params[pos].0)
        } else {
            fields.get(pos - params.len()).copied()
        }
    };
    // Try the original rule first. A standalone branch may be invalid
    // when its enclosing condition excludes all the bad inputs.
    let attempts: &[bool] = if matches!(domain, Domain::Partition(..)) {
        &[true]
    } else {
        &[false, true]
    };
    let mut range = None;
    let (indicator, structure, names, offsets) = attempts.iter().find_map(|&paired| {
        let mut names = vec![];
        let mut room = crate::proof::diagnostic::NODES.min(*fuel);
        let (indicator, structure) = if let Domain::Partition(slot, values) = domain {
            let mut work = NORMALIZATION;
            partition(left, right, &mut names, slot, values, &mut room, &mut work)?
        } else {
            compare(left, right, &mut names, paired, extended, &mut room)?
        };
        let nodes = indicator.nodes();
        if nodes > crate::proof::diagnostic::NODES
            || names.iter().any(|&i| sort(i) != Some(Sort::Word))
        {
            return None;
        }
        spend(fuel, nodes).ok()?;
        // A full-width equality can discharge a constructor comparison
        // without a finite mask. Reuse the word checker on the complete
        // indicator, with no assumptions outside this equation.
        if matches!(domain, Domain::Partition(..)) {
            // Check coverage over all original inputs independently
            // of the trial values, including reads outside this mask.
            crate::proof::bits::window(&indicator, &Term::Lit(1))?;
            return Some((indicator, structure, names, vec![]));
        }
        let goal = Condition::Compare(Compare::Eq, indicator.clone(), Term::Lit(1));
        let used = if crate::proof::bits::certifies(&indicator, &Term::Lit(1))
            || crate::proof::decide::follows(&goal, &[], names.len())
        {
            vec![]
        } else if matches!(domain, Domain::Aligned) && paired {
            range = Some(crate::proof::bits::inferred(&indicator)?);
            vec![]
        } else if extended {
            offset::prove(&indicator, names.len(), fuel)?
        } else {
            return None;
        };
        Some((indicator, structure, names, used))
    })?;
    let mut used = BTreeSet::new();
    collect(left, &mut used);
    collect(right, &mut used);
    let slots = used
        .into_iter()
        .map(|i| Some((i, sort(i)?)))
        .collect::<Option<_>>()?;
    Some(Guarded {
        slots,
        left: left.clone(),
        right: right.clone(),
        recovery: None,
        offsets,
        names,
        indicator,
        range,
        structure,
    })
}

pub(super) fn aligned(
    left: Value,
    right: Value,
    types: &[Sort],
    fuel: &mut usize,
) -> Option<Guarded> {
    let mut steps = vec![];
    let a = pack::assemble(&left, 1, &mut steps, fuel)?;
    let b = pack::assemble(&right, 1, &mut steps, fuel)?;
    let mut proof = compare_using(&a, &b, &[], types, fuel, true, Domain::Aligned)?;
    if !steps.is_empty() {
        proof.recovery = Some(Recovery::Fields(left, right, steps));
    }
    Some(proof)
}
