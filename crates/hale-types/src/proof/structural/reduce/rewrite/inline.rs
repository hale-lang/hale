//! Remove intermediate call equations by unfolding nonrecursive
//! definitions. Replay expands the same definitions on both sides.
//! Keep recursive inductions and every use of a remaining equality.
use super::*;

pub(super) fn shorten(ir: &Program, proof: &mut Derivation, fuel: &mut usize) -> Option<()> {
    match proof {
        Derivation::Rewrite {
            steps,
            through_cases: false,
        } => {
            for step in steps {
                if let RewriteProof::Universal(child) = &mut step.proof {
                    shorten(ir, child, fuel)?;
                }
            }
        }
        Derivation::Inspect {
            reader: Some(reader),
            ..
        } => shorten(ir, &mut reader.proof, fuel)?,
        // A second composition can exceed the limit even after
        // shortening a callee. Look inside its existing rule set for
        // two forwarding definitions around a single universal fold
        // equation. Recheck the whole set before using the new heads.
        Derivation::Inline { steps, unfold } => {
            let mut defs = unfold.iter().copied().collect::<BTreeSet<_>>();
            for s in steps.iter_mut() {
                if let Derivation::FoldSteps { steps: inner, .. } = &mut s.proof {
                    if let [rule] = inner.as_slice() {
                        let (a, b) = (s.entry, s.reference);
                        if forwards(ir, a, b, rule.entry, rule.reference, fuel)? {
                            defs.extend([a, b]);
                            *s = inner.pop()?;
                            let args = (0..ir.functions[s.entry].inputs.len()).map(Slot);
                            s.left = Apply(s.entry, args.clone().collect());
                            s.right = Apply(s.reference, args.collect());
                        }
                    }
                }
                shorten(ir, &mut s.proof, fuel)?;
            }
            check_rules(ir, steps, &defs, fuel)?;
            *unfold = defs.into_iter().collect();
        }
        Derivation::Aligned(steps) => {
            let mut pending = std::mem::take(steps);
            pending.reverse();
            let mut kept = Vec::new();
            let mut unfold = BTreeSet::new();
            while let Some(mut s) = pending.pop() {
                let (a, b) = (s.entry, s.reference);
                if acyclic(ir, a) && acyclic(ir, b) {
                    if let Derivation::Aligned(nested) = s.proof {
                        unfold.extend([a, b]);
                        pending.extend(nested.into_iter().rev());
                        continue;
                    }
                    if expose(ir, &s, &mut unfold, fuel).is_some() {
                        unfold.extend([a, b]);
                        let (entry, reference, proof) = match s.proof {
                            Derivation::Inspect {
                                reader: Some(r), ..
                            } => (r.entry, r.reference, r.proof),
                            Derivation::Rewrite { mut steps, .. }
                            | Derivation::Closure { mut steps, .. } => {
                                let link = steps.pop()?;
                                let RewriteProof::Universal(proof) = link.proof else {
                                    return None;
                                };
                                (link.entry, link.reference, proof)
                            }
                            _ => return None,
                        };
                        let call =
                            |f| Apply(f, (0..ir.functions[entry].inputs.len()).map(Slot).collect());
                        pending.push(FoldStep {
                            entry,
                            reference,
                            proof,
                            left: call(entry),
                            right: call(reference),
                        });
                        continue;
                    }
                }
                shorten(ir, &mut s.proof, fuel)?;
                kept.push(s);
            }
            if unfold.is_empty() {
                *steps = kept;
            } else {
                check_rules(ir, &kept, &unfold, fuel)?;
                *proof = Derivation::Inline {
                    steps: kept,
                    unfold: unfold.into_iter().collect(),
                };
            }
        }
        _ => {}
    }
    Some(())
}

// Compare both complete wrapper bodies, including every operand.
// The rule may normalize either side to the other in the simp set.
fn forwards(
    ir: &Program,
    a: usize,
    b: usize,
    entry: usize,
    reference: usize,
    fuel: &mut usize,
) -> Option<bool> {
    let body = |i: usize| ir.functions[i].equations.as_ref().ok();
    let (Some(Equations::Return(x @ Apply(f, xs))), Some(Equations::Return(y @ Apply(g, ys)))) =
        (body(a), body(b))
    else {
        return Some(false);
    };
    spend(fuel, size(x) + size(y)).ok()?;
    Some(
        xs == ys
            && [(*f, *g), (*g, *f)].contains(&(entry, reference))
            && acyclic(ir, a)
            && acyclic(ir, b),
    )
}

fn bodies(ir: &Program, f: usize) -> Option<&[Value]> {
    match ir.functions[f].equations.as_ref().ok()? {
        Equations::Cases(arms) => Some(arms),
        Equations::Return(body) => Some(std::slice::from_ref(body)),
    }
}

// The call-graph traversal has already refused mutual recursion.
fn acyclic(ir: &Program, f: usize) -> bool {
    let mut calls = BTreeSet::new();
    let Some(values) = bodies(ir, f) else {
        return false;
    };
    for v in values {
        callees(v, &mut calls);
    }
    !calls.contains(&f)
}

// Simultaneous simp rules must have disjoint heads. A replacement
// must not reintroduce a rule, even via a definition on the right.
// Count each visit separately, including repeated and nested calls.
fn check_rules(
    ir: &Program,
    steps: &[FoldStep],
    unfold: &BTreeSet<usize>,
    fuel: &mut usize,
) -> Option<()> {
    let mut heads = BTreeSet::new();
    for s in steps {
        if !heads.insert(s.entry) || unfold.contains(&s.entry) {
            return None;
        }
    }
    let mut pending: Vec<_> = unfold.iter().map(|&f| (f, false)).collect();
    pending.extend(steps.iter().map(|s| (s.reference, true)));
    while let Some((f, rhs)) = pending.pop() {
        if rhs && heads.contains(&f) {
            return None;
        }
        if unfold.contains(&f) {
            for v in bodies(ir, f)? {
                spend(fuel, size(v)).ok()?;
                visit_calls(v, &mut |g, _| pending.push((g, rhs)));
            }
        }
    }
    Some(())
}

// Do not assume matching call sites from the kind of proof. Recheck
// both bodies with the proposed replacement at the literal operands.
// Permit one extra definition on either side of the reference call.
fn expose(
    ir: &Program,
    step: &FoldStep,
    unfold: &mut BTreeSet<usize>,
    fuel: &mut usize,
) -> Option<()> {
    let (a, b) = match &step.proof {
        Derivation::Inspect {
            reader: Some(r), ..
        } => (r.entry, r.reference),
        Derivation::Rewrite {
            steps,
            through_cases: false,
        }
        | Derivation::Closure { steps, .. } => {
            let [link] = steps.as_slice() else {
                return None;
            };
            if link.reverse || !matches!(link.proof, RewriteProof::Universal(_)) {
                return None;
            }
            (link.entry, link.reference)
        }
        _ => return None,
    };
    let body = |i: usize| match &ir.functions[i].equations {
        Ok(Equations::Return(x)) => Some(x),
        _ => None,
    };
    let (x, y) = match (body(step.entry)?, body(step.reference)?) {
        (Branch(op, p, l, r), Branch(oq, q, u, v)) if op == oq && p == q && l == u => {
            (r.as_ref(), v.as_ref())
        }
        (Branch(op, p, l, r), Branch(oq, q, u, v)) if op == oq && p == q && r == v => {
            (l.as_ref(), u.as_ref())
        }
        (x, y) => (x, y),
    };
    let (Apply(f, args), Apply(g, ys)) = (x, y) else {
        return None;
    };
    if *f != a || a == b || a == step.entry || a == step.reference {
        return None;
    }
    if *g == b && args == ys {
        return Some(());
    }
    for (index, actual, expected, operands) in [(*g, ys, b, args), (b, args, *g, ys)] {
        let Some(v @ Apply(..)) = body(index) else {
            continue;
        };
        if !acyclic(ir, index) {
            continue;
        }
        let Apply(callee, inputs) = bind_with(Reduction::Conversion, v, actual, fuel).ok()? else {
            return None;
        };
        if callee == expected && &inputs == operands {
            unfold.insert(index);
            return Some(());
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use hale_model::proof::structural::Function;

    fn graph(bodies: Vec<Value>) -> Program {
        let mut ir = Program::default();
        for (i, body) in bodies.into_iter().enumerate() {
            ir.functions.push(Function {
                name: format!("f{i}"),
                inputs: vec![Sort::Word],
                result: Sort::Word,
                equations: Ok(Equations::Return(body)),
            });
        }
        ir
    }

    fn call(f: usize) -> Value {
        Apply(f, vec![Slot(0)])
    }

    #[test]
    fn a_reference_cannot_reach_a_rewrite_head_through_an_unfolded_call() {
        let ir = graph(vec![Slot(0), call(2), call(0), Slot(0)]);
        let step = |a, b| FoldStep {
            entry: a,
            reference: b,
            left: call(a),
            right: call(b),
            proof: Derivation::Aligned(vec![]),
        };
        let fits = |steps: &[FoldStep], defs: &[usize]| {
            let mut fuel = NORMALIZATION;
            check_rules(&ir, steps, &defs.iter().copied().collect(), &mut fuel).is_some()
        };
        assert!(fits(&[step(0, 1)], &[1]));
        assert!(!fits(&[step(0, 1)], &[1, 2]));
        assert!(!fits(&[step(0, 1), step(0, 3)], &[1]));
        assert!(!fits(&[step(0, 1), step(2, 3)], &[1]));
        assert!(!fits(&[step(0, 1)], &[0]));
    }

    #[test]
    fn forwarded_folds_keep_the_next_call_and_all_arguments() {
        let ir = graph(vec![
            Slot(0),
            Slot(0),
            call(0),
            call(1),
            Apply(1, vec![call(0)]),
            call(5),
        ]);
        let matches = |a, b, f, g| {
            let mut fuel = NORMALIZATION;
            forwards(&ir, a, b, f, g, &mut fuel)
        };
        assert_eq!(matches(2, 3, 0, 1), Some(true));
        assert_eq!(matches(2, 3, 1, 0), Some(true));
        assert_eq!(matches(2, 3, 0, 4), Some(false));
        assert_eq!(matches(2, 4, 0, 1), Some(false));
        assert_eq!(matches(2, 5, 0, 5), Some(false));
        let mut fuel = 3;
        assert_eq!(forwards(&ir, 2, 3, 0, 1, &mut fuel), None);
    }

    #[test]
    fn a_repeated_definition_spends_fuel_at_both_occurrences() {
        let ir = graph(vec![
            Binary(Op::Add, call(1).into(), call(1).into()),
            Slot(0),
        ]);
        let defs = BTreeSet::from([0, 1]);
        // Five nodes in the sum. Its two calls and the rule for f1
        // each expose a one-node body.
        let mut fuel = 8;
        assert!(check_rules(&ir, &[], &defs, &mut fuel).is_some());
        assert_eq!(fuel, 0);
        let mut fuel = 7;
        assert!(check_rules(&ir, &[], &defs, &mut fuel).is_none());
    }
}
