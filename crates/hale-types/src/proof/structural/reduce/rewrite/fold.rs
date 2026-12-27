//! Rewrite inside a constructor case before applying the tail hypothesis.
//! Helpers carry their own induction. A nested map can use a second
//! fold, whose helper must pass induction without another fold.
use super::*;

fn inputs(ir: &Program, f: usize) -> Option<usize> {
    let [Sort::Data(i), ..] = ir.functions[f].inputs.as_slice() else {
        return None;
    };
    Some(*i)
}

// Look at result positions only. Even a known test cannot justify
// an induction hypothesis about the test's own operands.
fn results(term: &Value, heads: &mut BTreeSet<usize>) {
    match term {
        Apply(head, _) => {
            heads.insert(*head);
        }
        Branch(_, _, yes, no) => {
            results(yes, heads);
            results(no, heads);
        }
        _ => {}
    }
}

// Rewrite only the result of a selected branch. Never use a test as
// an extra hypothesis, and never substitute through the test itself.
fn in_arms(
    v: &mut Value,
    hole: usize,
    fuel: &mut usize,
    rewrite: &mut impl FnMut(&Value, usize, &mut usize) -> Checked<Option<Value>>,
) -> Checked<()> {
    if let Branch(_, _, yes, no) = v {
        in_arms(yes, hole, fuel, rewrite)?;
        in_arms(no, hole, fuel, rewrite)?;
    } else if let Some(value) = rewrite(v, hole, fuel)? {
        *v = value;
    }
    Ok(())
}

pub(super) fn search(
    ir: &Program,
    target: usize,
    spec: usize,
    order: &mut Vec<usize>,
    hints: &[(usize, usize)],
) -> Option<Derivation> {
    attempt(ir, target, spec, order, hints, Mode::Single, None)
}

pub(super) fn prefixes(
    ir: &Program,
    target: usize,
    spec: usize,
    order: &mut Vec<usize>,
    hints: &[(usize, usize)],
) -> Option<Derivation> {
    if ir.functions[target].inputs.len() != 1 {
        return None;
    }
    attempt(ir, target, spec, order, hints, Mode::Grouped, None)
}

// Never expose a proof about a projected register as an equation on
// arbitrary inputs. Only the proved helper can be cached globally.
pub(super) fn restricted(
    ir: &Program,
    target: usize,
    spec: usize,
    order: &mut Vec<usize>,
    hints: &[(usize, usize)],
    hypothesis: Lemma,
) -> Option<RewriteProof> {
    let Derivation::FoldSteps { steps, outer } = attempt(
        ir,
        target,
        spec,
        order,
        hints,
        Mode::Single,
        Some(hypothesis),
    )?
    else {
        return None;
    };
    Some(RewriteProof::Restricted {
        lemma: *outer,
        steps,
    })
}

pub(super) fn nested(
    ir: &Program,
    target: usize,
    spec: usize,
    order: &mut Vec<usize>,
    hints: &[(usize, usize)],
) -> Option<Derivation> {
    attempt(ir, target, spec, order, hints, Mode::Nested, None)
}

#[derive(PartialEq)]
enum Mode {
    Single,
    Grouped,
    Nested,
}

fn attempt(
    ir: &Program,
    target: usize,
    spec: usize,
    order: &mut Vec<usize>,
    hints: &[(usize, usize)],
    mode: Mode,
    hypothesis: Option<Lemma>,
) -> Option<Derivation> {
    let family = inputs(ir, target)?;
    let grouped = mode == Mode::Grouped;
    let mut fuel = 131072;
    let scoped = hypothesis.is_some();
    let mut outer = match hypothesis {
        Some(lemma) => lemma,
        None => normal(ir, target, spec, &mut fuel).ok()?,
    };
    let branches = matches!(outer.left, Branch(..));
    let mut heads = BTreeSet::new();
    results(&outer.left, &mut heads);
    if heads.is_empty() {
        return None;
    }
    // A recursive definition can reveal a consumer only after the
    // induction input takes a constructor. Inspect one layer of
    // checked equations. These heads suggest candidates, never facts.
    let mut in_cases = BTreeSet::new();
    if !grouped {
        for head in &heads {
            if let Ok(Equations::Cases(arms)) = &ir.functions[*head].equations {
                for arm in arms {
                    spend(&mut fuel, size(arm)).ok()?;
                    results(arm, &mut in_cases);
                }
            }
        }
    }
    let mut attempts = 0;
    // Prefer an explicit call of the required function before
    // spending this induction's allowance normalizing wrappers that
    // might reveal it. Keep model order within each class.
    let mut candidates = hints.to_vec();
    if grouped {
        candidates.sort_by_key(|&(i, _)| {
            let head = match &ir.functions[i].equations {
                Ok(Equations::Return(Apply(f, _))) => *f,
                _ => i,
            };
            !heads.contains(&head)
        });
    }
    for (entry, reference) in candidates {
        if entry == target || entry == reference {
            continue;
        }
        let a = &ir.functions[entry];
        let b = &ir.functions[reference];
        if a.inputs != b.inputs || a.result != b.result {
            continue;
        }
        let Some(sub_family) = inputs(ir, entry) else {
            continue;
        };
        let room = fuel.min(4096);
        let mut local = room;
        let candidate = normal(ir, entry, reference, &mut local);
        spend(&mut fuel, room - local).ok()?;
        let Ok(helper) = candidate else { continue };
        let Apply(head, _) = &helper.left else {
            continue;
        };
        let under_case = !heads.contains(head);
        if (under_case && !in_cases.contains(head)) || helper.left == helper.right {
            continue;
        }
        if mode == Mode::Nested && !(under_case && moves_input(ir, &helper)) {
            continue;
        }
        attempts += 1;
        if attempts > MAX_TRIALS {
            return None;
        }
        let mut applied = false;
        let mut use_equation = |term: &Value, hole: usize, fuel: &mut usize| {
            let Some((matched, args)) =
                site(&helper.left, term, a.inputs.len(), None, false, fuel)?
            else {
                return Ok(None);
            };
            // Only existing slots can appear in the right-hand side.
            // The hole follows every public, parameter and pattern slot.
            let replacement = bind(&helper.right, &args, fuel)?;
            spend(fuel, size(term) + hole)?;
            let mut context = term.clone();
            holes(&mut context, matched, hole, false);
            let mut slots: Vec<_> = (0..hole).map(Slot).collect();
            slots.push(replacement);
            applied = true;
            bind(&context, &slots, fuel).map(Some)
        };
        let mut rewrite = |term: &Value, hole, fuel: &mut usize| {
            if branches || grouped || under_case {
                spend(fuel, size(term))?;
                let mut result = term.clone();
                in_arms(&mut result, hole, fuel, &mut use_equation)?;
                Ok(Some(result))
            } else {
                use_equation(term, hole, fuel)
            }
        };
        let cases = if grouped {
            let Some(cases) = prefix::using(ir, target, spec, &mut rewrite, &mut fuel) else {
                continue;
            };
            Some(cases)
        } else {
            if !induct_using(
                ir,
                family,
                &mut outer,
                &mut fuel,
                branches || under_case,
                rewrite,
            )
            .ok()?
            {
                continue;
            }
            None
        };
        if !applied {
            continue;
        }
        let mut deps = order.clone();
        let mut active = BTreeSet::new();
        if visit(ir, entry, &mut deps, &mut active).is_err()
            || visit(ir, reference, &mut deps, &mut active).is_err()
        {
            continue;
        }
        let mut helper = helper;
        if let Some(cases) = cases {
            let test = if let Some(test) = split::prove(ir, sub_family, &mut helper, &mut fuel) {
                Some(test)
            } else if induct_using(ir, sub_family, &mut helper, &mut fuel, true, |_, _, _| {
                Ok(None)
            })
            .ok()?
            {
                None
            } else {
                continue;
            };
            *order = deps;
            return Some(Derivation::FoldPrefixes {
                family: sub_family,
                helper: Box::new(helper),
                split: test,
                cases,
            });
        }
        let direct = induct_using(
            ir,
            sub_family,
            &mut helper,
            &mut fuel,
            branches,
            |_, _, _| Ok(None),
        )
        .ok()?;
        if direct && !scoped {
            *order = deps;
            return Some(Derivation::Fold {
                family: sub_family,
                helper: Box::new(helper),
                outer: Box::new(outer),
            });
        }
        // The outer induction already closed with this exact rewrite.
        // Its helper may need a stronger hypothesis on the result of
        // the recursive call. Preserve that proof in the usual step.
        let (left, right, proof) = if direct {
            (
                helper.left.clone(),
                helper.right.clone(),
                Derivation::Direct(helper),
            )
        } else if mode == Mode::Nested {
            // Search one level down with ordinary induction only.
            let Some(proof @ Derivation::Fold { .. }) =
                search(ir, entry, reference, &mut deps, hints)
            else {
                continue;
            };
            (helper.left, helper.right, proof)
        } else {
            let Some(plan) = reachable::discover(ir, entry, reference) else {
                continue;
            };
            (
                helper.left,
                helper.right,
                Derivation::FoldResults(Box::new(plan)),
            )
        };
        *order = deps;
        return Some(Derivation::FoldSteps {
            steps: vec![FoldStep {
                entry,
                reference,
                left,
                right,
                proof,
            }],
            outer: Box::new(outer),
        });
    }
    None
}

// Only a strict input map moves past the consumer. Its output
// map must not call back into the consumer or reinstate the pattern.
fn moves_input(ir: &Program, lemma: &Lemma) -> bool {
    let (Apply(f, xs), Apply(g, ys)) = (&lemma.left, &lemma.right) else {
        return false;
    };
    let ([Apply(h, inner), tail @ ..], [Apply(other, args)]) = (xs.as_slice(), ys.as_slice())
    else {
        return false;
    };
    f == other
        && inner == &[Slot(0)]
        && args.first() == Some(&Slot(0))
        && args[1..] == *tail
        && !reachable_callees(ir, &Apply(*g, vec![])).contains(f)
        && !reachable_callees(ir, &Apply(*f, vec![])).contains(h)
}

const MAX_FOLD_STEPS: usize = 4;

fn reachable_callees(ir: &Program, v: &Value) -> BTreeSet<usize> {
    let mut set = BTreeSet::new();
    callees(v, &mut set);
    let mut work: Vec<usize> = set.iter().copied().collect();
    while let Some(f) = work.pop() {
        if let Ok(eq) = &ir.functions[f].equations {
            let mut next = BTreeSet::new();
            match eq {
                Equations::Return(b) => callees(b, &mut next),
                Equations::Cases(rs) => rs.iter().for_each(|r| callees(r, &mut next)),
            }
            for g in next {
                if set.insert(g) {
                    work.push(g);
                }
            }
        }
    }
    set
}

fn rewrite_subterms(
    v: &Value,
    pattern: &Value,
    replacement: &Value,
    arity: usize,
    fuel: &mut usize,
    applied: &mut bool,
) -> Checked<Value> {
    spend(fuel, arity + 1)?;
    let rewritten = match v {
        Slot(_) | Lit(_) => v.clone(),
        Binary(op, a, b) => Binary(
            *op,
            rewrite_subterms(a, pattern, replacement, arity, fuel, applied)?.into(),
            rewrite_subterms(b, pattern, replacement, arity, fuel, applied)?.into(),
        ),
        Branch(op, test, yes, no) => Branch(
            *op,
            Box::new([
                rewrite_subterms(&test[0], pattern, replacement, arity, fuel, applied)?,
                rewrite_subterms(&test[1], pattern, replacement, arity, fuel, applied)?,
            ]),
            rewrite_subterms(yes, pattern, replacement, arity, fuel, applied)?.into(),
            rewrite_subterms(no, pattern, replacement, arity, fuel, applied)?.into(),
        ),
        Construct(t, k, xs) => Construct(
            *t,
            *k,
            xs.iter()
                .map(|x| rewrite_subterms(x, pattern, replacement, arity, fuel, applied))
                .collect::<Checked<_>>()?,
        ),
        Apply(f, xs) => Apply(
            *f,
            xs.iter()
                .map(|x| rewrite_subterms(x, pattern, replacement, arity, fuel, applied))
                .collect::<Checked<_>>()?,
        ),
    };
    let mut bindings = vec![None; arity];
    if matches(pattern, &rewritten, &mut bindings) {
        if let Some(xs) = bindings.into_iter().collect::<Option<Vec<_>>>() {
            let mut args = Vec::with_capacity(arity);
            for x in xs {
                spend(fuel, size(x))?;
                args.push(x.clone());
            }
            *applied = true;
            return bind(replacement, &args, fuel);
        }
    }
    Ok(rewritten)
}

// When the caller tests the result of a recursive predicate, a
// constructor can uncover a conditional inside that test. Lift it in
// both discovery and replay, even when no helper equation is needed.
pub(super) fn lifted(ir: &Program, target: usize, spec: usize) -> Option<Derivation> {
    let family = inputs(ir, target)?;
    let mut fuel = NORMALIZATION;
    let mut outer = normal(ir, target, spec, &mut fuel).ok()?;
    if ![&outer.left, &outer.right]
        .iter()
        .any(|v| matches!(v, Branch(Compare::Eq, t, ..) if matches!(t[0], Apply(..))))
    {
        return None;
    }
    let mut used = false;
    let open = induct_steps(
        ir,
        family,
        &mut outer,
        &mut fuel,
        |left, right, hyp, fuel| {
            used |= lift_tests(ir, left, right, hyp, fuel)?;
            Ok(())
        },
    )
    .ok()?;
    (used && open.is_none() && outer.bits.is_empty() && outer.guarded.is_empty()).then(|| {
        Derivation::FoldSteps {
            steps: Vec::new(),
            outer: Box::new(outer),
        }
    })
}

fn lift_tests(
    ir: &Program,
    left: &mut Value,
    right: &mut Value,
    hyp: &Hypothesis<'_>,
    fuel: &mut usize,
) -> Checked<bool> {
    let mut used = false;
    for side in [left, right] {
        let next = lift_eq_branch(side, fuel)?;
        if next != *side {
            *side = reduce_with(Reduction::Induction, ir, next, Some(hyp), DEPTH, fuel)?;
            used = true;
        }
    }
    Ok(used)
}

fn lift_eq_branch(v: &Value, fuel: &mut usize) -> Checked<Value> {
    spend(fuel, 1)?;
    Ok(match v {
        Slot(_) | Lit(_) => v.clone(),
        Binary(op, a, b) => Binary(
            *op,
            lift_eq_branch(a, fuel)?.into(),
            lift_eq_branch(b, fuel)?.into(),
        ),
        Construct(t, k, xs) => Construct(
            *t,
            *k,
            xs.iter()
                .map(|x| lift_eq_branch(x, fuel))
                .collect::<Checked<_>>()?,
        ),
        Apply(f, xs) => Apply(
            *f,
            xs.iter()
                .map(|x| lift_eq_branch(x, fuel))
                .collect::<Checked<_>>()?,
        ),
        Branch(op, test, yes, no) => {
            let a = lift_eq_branch(&test[0], fuel)?;
            let b = lift_eq_branch(&test[1], fuel)?;
            let yes = lift_eq_branch(yes, fuel)?;
            let no = lift_eq_branch(no, fuel)?;
            if *op == Compare::Eq {
                if let Branch(p_op, p_test, u, v) = a {
                    spend(fuel, size(&b) + size(&yes) + size(&no))?;
                    let t_arm = Branch(
                        Compare::Eq,
                        Box::new([*u, b.clone()]),
                        yes.clone().into(),
                        no.clone().into(),
                    );
                    let f_arm = Branch(Compare::Eq, Box::new([*v, b]), yes.into(), no.into());
                    return lift_eq_branch(
                        &Branch(p_op, p_test, t_arm.into(), f_arm.into()),
                        fuel,
                    );
                }
            }
            Branch(*op, Box::new([a, b]), yes.into(), no.into())
        }
    })
}

struct MultiCandidate {
    entry: usize,
    reference: usize,
    arity: usize,
    head: usize,
    left: Value,
    right: Value,
    rhs_reach: BTreeSet<usize>,
}

impl MultiCandidate {
    fn retains_head(&self) -> bool {
        self.rhs_reach.contains(&self.head)
    }

    // A reachable function need not be a reachable rewrite. A literal
    // in the pattern can exclude *every* call site, including nested
    // calls. The same formal on a self edge preserves this exclusion.
    // Any other argument, including a slot in the outer rule, may match.
    fn disjoint(&self, ir: &Program, later: &Self) -> bool {
        let Apply(_, pattern) = &later.left else {
            return false;
        };
        pattern.iter().enumerate().any(|(slot, arg)| {
            let Lit(value) = arg else { return false };
            let mut excluded = true;
            let mut scan = |body: &Value, self_call: bool| {
                visit_calls(body, &mut |f, args| {
                    if f == later.head {
                        excluded &= match args.get(slot) {
                            Some(Lit(x)) => x != value,
                            Some(Slot(i)) => self_call && *i == slot,
                            _ => false,
                        };
                    }
                })
            };
            scan(&self.right, false);
            for &f in &self.rhs_reach {
                match &ir.functions[f].equations {
                    Ok(Equations::Return(v)) => scan(v, f == later.head),
                    Ok(Equations::Cases(xs)) => {
                        for v in xs {
                            scan(v, f == later.head);
                        }
                    }
                    Err(_) => return false,
                }
            }
            excluded
        })
    }
}

fn matches_slot0(ir: &Program, v: &Value) -> bool {
    match v {
        Apply(f, args) => {
            matches!(ir.functions[*f].equations, Ok(Equations::Cases(_)))
                && args.first() == Some(&Slot(0))
        }
        Branch(_, _, yes, no) => matches_slot0(ir, yes) || matches_slot0(ir, no),
        _ => false,
    }
}

pub(super) fn recursive(ir: &Program, entry: usize) -> bool {
    inputs(ir, entry).is_some_and(|family| {
        ir.families[family]
            .variants
            .iter()
            .any(|(_, fs)| fs.contains(&Sort::Data(family)))
    })
}

pub(super) fn multi(
    ir: &Program,
    target: usize,
    spec: usize,
    order: &mut Vec<usize>,
    hints: &[(usize, usize)],
) -> Option<Derivation> {
    let family = inputs(ir, target)?;
    let mut fuel = 131072;
    let base_outer = normal(ir, target, spec, &mut fuel).ok()?;
    if !matches_slot0(ir, &base_outer.left) && !matches_slot0(ir, &base_outer.right) {
        return None;
    }
    let fresh_outer = || Lemma {
        params: base_outer.params.clone(),
        left: base_outer.left.clone(),
        right: base_outer.right.clone(),
        bits: vec![],
        guarded: vec![],
    };

    let mut seen = reachable_callees(ir, &base_outer.left);
    seen.extend(reachable_callees(ir, &base_outer.right));

    // A recursive case may use a helper directly at a case result.
    // Only the nonrecursive search can also follow a new head exposed
    // by a previous replacement and request one nested comparison.
    let recursive = recursive(ir, target);
    let mut arms = BTreeSet::new();
    for endpoint in [&base_outer.left, &base_outer.right] {
        if let Apply(f, _) = endpoint {
            if let Ok(Equations::Cases(rows)) = &ir.functions[*f].equations {
                for row in rows {
                    results(row, &mut arms);
                }
            }
        }
    }
    let mut pool = Vec::new();
    for &(entry, reference) in hints {
        if entry == target
            || entry == reference
            || (entry == spec && reference == target)
            || pool.len() >= MAX_TRIALS
        {
            continue;
        }
        let a = &ir.functions[entry];
        let b = &ir.functions[reference];
        if a.inputs != b.inputs || a.result != b.result || inputs(ir, entry).is_none() {
            continue;
        }
        let room = fuel.min(4096);
        let mut local = room;
        let candidate = normal(ir, entry, reference, &mut local);
        spend(&mut fuel, room - local).ok()?;
        let Ok(helper) = candidate else { continue };
        let Apply(head, lhs_args) = &helper.left else {
            continue;
        };
        let composed = matches!(lhs_args.first(), Some(Apply(..))) && seen.contains(head);
        let direct = !arms.is_empty()
            && (!recursive || arms.contains(head))
            && matches!(lhs_args.first(), Some(Slot(0)));
        if (!composed && !direct) || helper.left == helper.right {
            continue;
        }
        let Ok(Equations::Cases(rows)) = &ir.functions[*head].equations else {
            continue;
        };
        let mut head_callees = BTreeSet::new();
        rows.iter().for_each(|r| callees(r, &mut head_callees));
        if !head_callees.contains(head) && !matches!(ir.functions[*head].result, Sort::Data(_)) {
            continue;
        }
        let rhs_reach = reachable_callees(ir, &helper.right);
        let eliminates_head = !rhs_reach.contains(head);
        let peels_arg = size(&helper.right) < size(&helper.left)
            && matches!(&helper.right, Apply(rh, _) if rh == head)
            && lhs_args
                .iter()
                .any(|arg| matches!(arg, Apply(inner, _) if !rhs_reach.contains(inner)));
        if !eliminates_head && !(composed && peels_arg) {
            continue;
        }
        if pool
            .iter()
            .any(|c: &MultiCandidate| c.left == helper.left && c.right == helper.right)
        {
            continue;
        }
        pool.push(MultiCandidate {
            entry,
            reference,
            arity: a.inputs.len(),
            head: *head,
            left: helper.left,
            right: helper.right,
            rhs_reach,
        });
    }
    if pool.is_empty() {
        return None;
    }

    let sub_hints: Vec<(usize, usize)> = hints
        .iter()
        .copied()
        .filter(|&(a, b)| (a, b) != (target, spec) && (b, a) != (target, spec))
        .collect();

    let mut chosen_indices: Vec<usize> = Vec::new();
    let mut steps: Vec<FoldStep> = Vec::new();
    let mut deps = order.clone();
    let mut total_extra = 0usize;

    for _ in 0..MAX_FOLD_STEPS {
        let mut added = false;
        for (idx, cand) in pool.iter().enumerate() {
            if chosen_indices.contains(&idx) {
                continue;
            }
            // Discovery visits each rule once. Lean's simp repeats
            // them. Only head-eliminating rules on nonrecursive cases
            // may form a forward chain. Never return to an earlier
            // head, or mix a peeling rule with a rewrite of its result.
            let chaining = !recursive && !arms.is_empty();
            if chosen_indices.iter().any(|&prev| {
                let p = &pool[prev];
                if p.head == cand.head {
                    return p.left == cand.left
                        || p.retains_head()
                        || cand.retains_head()
                        || chosen_indices
                            .last()
                            .is_some_and(|&last| pool[last].head != cand.head);
                }
                cand.rhs_reach.contains(&p.head)
                    || (p.rhs_reach.contains(&cand.head)
                        && (p.retains_head()
                            || cand.retains_head()
                            || (!chaining && !p.disjoint(ir, cand))))
            }) {
                continue;
            }
            let direct = matches!(&cand.left, Apply(_, args) if args.first() == Some(&Slot(0)));
            if direct
                && !arms.contains(&cand.head)
                && (!chaining
                    || !chosen_indices
                        .iter()
                        .any(|&i| pool[i].rhs_reach.contains(&cand.head)))
            {
                continue;
            }
            let mut trial_outer = fresh_outer();
            let mut applied_cand = false;
            let trial_indices: Vec<usize> =
                chosen_indices.iter().copied().chain([idx]).collect();
            let open = induct_steps(
                ir,
                family,
                &mut trial_outer,
                &mut fuel,
                |left, right, hyp, fuel| {
                    for &s_idx in &trial_indices {
                        let rule = &pool[s_idx];
                        let mut hit_l = false;
                        let next_l = rewrite_subterms(
                            left,
                            &rule.left,
                            &rule.right,
                            rule.arity,
                            fuel,
                            &mut hit_l,
                        )?;
                        if hit_l {
                            *left = reduce_with(
                                Reduction::Induction,
                                ir,
                                next_l,
                                Some(hyp),
                                DEPTH,
                                fuel,
                            )?;
                        }
                        let mut hit_r = false;
                        let next_r = rewrite_subterms(
                            right,
                            &rule.left,
                            &rule.right,
                            rule.arity,
                            fuel,
                            &mut hit_r,
                        )?;
                        if hit_r {
                            *right = reduce_with(
                                Reduction::Induction,
                                ir,
                                next_r,
                                Some(hyp),
                                DEPTH,
                                fuel,
                            )?;
                        }
                        if s_idx == idx && (hit_l || hit_r) {
                            applied_cand = true;
                        }
                    }
                    lift_tests(ir, left, right, hyp, fuel)?;
                    Ok(())
                },
            )
            .ok()?;
            if !applied_cand {
                continue;
            }
            let mut next_deps = deps.clone();
            let mut active = BTreeSet::new();
            if visit(ir, cand.entry, &mut next_deps, &mut active).is_err()
                || visit(ir, cand.reference, &mut next_deps, &mut active).is_err()
            {
                continue;
            }
            let Some(proof) = discover(ir, cand.entry, cand.reference, &mut next_deps)
                .ok()
                .or_else(|| {
                    modular::discover(ir, cand.entry, cand.reference, true).map(Derivation::Modular)
                })
                .or_else(|| offset::derive(ir, cand.entry, cand.reference))
                .or_else(|| prefix::guarded_cases(ir, cand.entry, cand.reference))
                .or_else(|| {
                    super::search(ir, cand.entry, cand.reference, &mut next_deps, &sub_hints)
                })
                .or_else(|| {
                    if arms.is_empty() || recursive {
                        return None;
                    }
                    super::attempt(
                        ir,
                        cand.entry,
                        cand.reference,
                        &mut next_deps,
                        &sub_hints,
                        Pass::Nested,
                    )
                })
            else {
                continue;
            };
            let step_cost = 1 + proof.extra_inductions();
            if total_extra + step_cost > 64 {
                continue;
            }
            total_extra += step_cost;
            deps = next_deps;
            chosen_indices.push(idx);
            steps.push(FoldStep {
                entry: cand.entry,
                reference: cand.reference,
                left: cand.left.clone(),
                right: cand.right.clone(),
                proof,
            });
            added = true;
            if open.is_none() {
                *order = deps;
                return Some(Derivation::FoldSteps {
                    steps,
                    outer: Box::new(trial_outer),
                });
            }
            break;
        }
        if !added {
            break;
        }
    }
    None
}
