//! Sufficient word conditions for equality of residual results. A
//! constructor clash produces zero. It can disappear only under the
//! guard of a branch the universal indicator proof rules out.
use super::*;

fn compare(
    x: &Value,
    y: &Value,
    names: &mut Vec<usize>,
    paired: bool,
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
            let (this, step) = compare(x, y, names, paired, fuel)?;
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
        _ => {}
    }
    // Keep the original test in both executable equations. We need no
    // truth table for that test if both possible branches agree for
    // every input. Different tests require the ordinary path analysis.
    if let (Branch(op, args, a, b), Branch(other, tests, c, d)) = (x, y) {
        if paired && op == other && args == tests {
            let (yes, t) = compare(a, c, names, paired, fuel)?;
            let (no, f) = compare(b, d, names, paired, fuel)?;
            return Some((
                Term::If(
                    Condition::Compare(Compare::Eq, yes, one()).into(),
                    no.into(),
                    zero().into(),
                ),
                C::Shared(t.into(), f.into()),
            ));
        }
    }
    for (side, other, left) in [(x, y, true), (y, x, false)] {
        let Branch(op, test, yes, no) = side else {
            continue;
        };
        spend(fuel, size(&test[0]) + size(&test[1])).ok()?;
        let mut child = |v| {
            if left {
                compare(v, other, names, paired, fuel)
            } else {
                compare(other, v, names, paired, fuel)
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
) -> Option<Guarded> {
    if !matches!((&left, &right), (Branch(..), _) | (_, Branch(..))) {
        return None;
    }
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
    let (indicator, structure, names) = [false, true].into_iter().find_map(|paired| {
        let mut names = vec![];
        let mut room = crate::proof::diagnostic::NODES.min(*fuel);
        let (indicator, structure) = compare(&left, &right, &mut names, paired, &mut room)?;
        let nodes = indicator.nodes();
        if nodes > crate::proof::diagnostic::NODES
            || names.iter().any(|&i| sort(i) != Some(Sort::Word))
        {
            return None;
        }
        spend(fuel, nodes).ok()?;
        crate::proof::bits::certifies(&indicator, &Term::Lit(1))
            .then_some((indicator, structure, names))
    })?;
    let mut used = BTreeSet::new();
    collect(&left, &mut used);
    collect(&right, &mut used);
    let slots = used
        .into_iter()
        .map(|i| Some((i, sort(i)?)))
        .collect::<Option<_>>()?;
    Some(Guarded {
        slots,
        left,
        right,
        names,
        indicator,
        structure,
    })
}
