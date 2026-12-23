//! Houdini-style inference over the state relations of the application
//! model. Candidate facts are provisional until an entire pass leaves
//! the same set. Mutually supporting facts are proved by joint induction.
use super::decide;
use hale_model::proof::{Compare, Condition, Saturation, Term, Write};
use std::collections::BTreeSet;

const LIMIT: usize = 64;
const CHECKS: usize = 16384;

pub(super) fn infer(
    initial: &[Vec<Term>],
    writes: &[Write],
    lengths: impl Iterator<Item = (usize, usize)>,
) -> Saturation {
    let mut summary = Saturation::default();
    let Some(first) = initial.first() else {
        return summary;
    };
    let width = first.len();
    let values = initial
        .iter()
        .map(|row| {
            row.iter()
                .map(|x| x.eval(&|_| unreachable!("closed constructor")))
                .collect::<Vec<_>>()
        })
        .collect::<Vec<_>>();
    let constants = std::iter::once(0)
        .chain(values.iter().flatten().copied())
        .collect::<BTreeSet<_>>();
    // Start with bounds common to every initial state and both directions
    // of field order. Round-robin bounds prevent the first field from
    // using the entire budget on a large constructor table.
    let mut candidate = |a: Term, b: Term| {
        if summary.basis.len() == LIMIT {
            summary.limited = true;
            return false;
        }
        let p = Condition::Compare(Compare::Le, a, b);
        if values.iter().all(|v| p.eval(&|i| v[*i])) {
            summary.basis.push(p);
        }
        true
    };
    // A capacity is a candidate, checked against every constructor
    // and transition exactly like the other inferred constants.
    for (slot, cap) in lengths {
        if !candidate(Term::Arg(slot), Term::Lit(cap as i64)) {
            break;
        }
    }
    'bounds: for k in std::iter::once(0).chain(constants.into_iter().filter(|k| *k != 0)) {
        for i in 0..width {
            if !candidate(Term::Lit(k), Term::Arg(i)) || !candidate(Term::Arg(i), Term::Lit(k)) {
                break 'bounds;
            }
        }
    }
    'pairs: for i in 0..width {
        for j in 0..width {
            if i != j && !candidate(Term::Arg(i), Term::Arg(j)) {
                break 'pairs;
            }
        }
    }
    summary.candidates = summary.basis.len();
    let mut budget = CHECKS;
    loop {
        let mut next = vec![];
        'candidate: for p in &summary.basis {
            for w in writes {
                if budget == 0 {
                    // An unfinished elimination pass is not evidence.
                    summary.basis.clear();
                    summary.limited = true;
                    return summary;
                }
                budget -= 1;
                let post = p.bind(&mut |x| Ok::<_, ()>(w.after[*x].clone())).unwrap();
                if post != *p && !decide::follows(&post, &summary.basis, width + w.parameters) {
                    continue 'candidate;
                }
            }
            next.push(p.clone());
        }
        let removed = summary.basis.len() - next.len();
        summary.removed_per_round.push(removed);
        if removed == 0 {
            return summary;
        }
        summary.basis = next;
    }
}
