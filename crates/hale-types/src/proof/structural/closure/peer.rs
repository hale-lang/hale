//! Reuse an unconditional equation under an unchanged test, at a
//! forwarding call, or through matching structural definitions. The peer must establish the same complete result.
//! No path assumptions or new equations enter the shared worklist.
use super::super::{Refusal, RewriteProof};
use super::*;
use Value::{Apply, Branch, Slot};

mod dispatch;

// An exact call site. Leave the guard, its operands and the other
// result in the context reconstructed by Lean's congrArg.
struct Site<'a> {
    entry: usize,
    reference: usize,
    args: &'a [Value],
    context: Value,
}

// Follow the single differing argument through shared consumers. Keep
// every sibling in the context and stop at the actual producer calls.
// A fresh hole follows all source slots, just as in closure replay.
fn call<'a>(mut x: &'a Value, mut y: &'a Value, arity: usize) -> Option<Site<'a>> {
    let mut context = Slot(arity);
    // Each step takes a strict subterm of both projected bodies.
    loop {
        let (Apply(entry, args), Apply(reference, others)) = (x, y) else {
            return None;
        };
        if entry != reference {
            return (args == others).then_some(Site {
                entry: *entry,
                reference: *reference,
                args,
                context,
            });
        }
        let slot = args.iter().zip(others).position(|(p, q)| p != q)?;
        let (l, r, next) = congruence_context(x, y, slot, arity)?;
        context = substitute_hole(&context, arity, &next)?;
        (x, y) = (l, r);
    }
}

fn sites(ir: &Program, f: usize, g: usize) -> Option<Vec<Site<'_>>> {
    let arity = ir.functions[f].inputs.len();
    let body = |i: usize| match &ir.functions[i].equations {
        Ok(Equations::Return(v)) => Some(v),
        _ => None,
    };
    match (body(f)?, body(g)?) {
        (Branch(op, test, a, b), Branch(op2, test2, c, d)) if op == op2 && test == test2 => {
            // The two contexts meet at exactly "if test then c else b".
            // Neither proof receives an assumption about the guard.
            let mut sites = vec![];
            if a != c {
                let mut s = call(a, c, arity)?;
                s.context = Branch(*op, test.clone(), Box::new(s.context), b.clone());
                sites.push(s);
            }
            if b != d {
                let mut s = call(b, d, arity)?;
                s.context = Branch(*op, test.clone(), c.clone(), Box::new(s.context));
                sites.push(s);
            }
            (!sites.is_empty()).then_some(sites)
        }
        (x, y) => Some(vec![call(x, y, arity)?]),
    }
}

// Consecutive equalities for a changed consumer and one changed
// operand. First compare the consumers with all original operands.
// Then change the operand in the reference consumer. Every sibling
// and every nested call argument must still match.
fn paired_calls(ir: &Program, f: usize, g: usize) -> Option<Vec<Site<'_>>> {
    let body = |i: usize| match &ir.functions[i].equations {
        Ok(Equations::Return(Apply(h, xs))) => Some((*h, xs)),
        _ => None,
    };
    let (a, xs) = body(f)?;
    let (b, ys) = body(g)?;
    if a == b || xs.len() != ys.len() || ir.functions[a].inputs != ir.functions[b].inputs {
        return None;
    }
    let mut changes = xs.iter().zip(ys).enumerate().filter(|(_, (x, y))| x != y);
    let (k, (x, y)) = changes.next()?;
    if changes.next().is_some() {
        return None;
    }
    let hole = ir.functions[f].inputs.len();
    let mut operand = call(x, y, hole)?;
    let mut fields = xs.clone();
    fields[k] = operand.context;
    operand.context = Apply(b, fields);
    Some(vec![
        Site {
            entry: a,
            reference: b,
            args: xs,
            context: Slot(hole),
        },
        operand,
    ])
}

pub(super) fn shared_call(ir: &Program, target: usize, peer: usize) -> bool {
    sites(ir, target, peer).is_some_and(|ss| matches!(ss[0].context, Apply(..) | Slot(_)))
}

pub(super) fn guarded_pair(ir: &Program, f: usize, g: usize) -> bool {
    matches!(ir.functions[f].equations, Ok(Equations::Return(Branch(..))))
        && sites(ir, f, g).is_some()
}

// Independent orders are topological in one immutable program.
// Never use a partially visited root or skip a failed projection.
fn include_root(ir: &Program, root: usize, order: &mut Vec<usize>) -> Option<()> {
    if !order.contains(&root) {
        let mut own = Vec::new();
        visit(ir, root, &mut own, &mut BTreeSet::new()).ok()?;
        for i in own {
            if !order.contains(&i) {
                order.push(i);
            }
        }
    }
    Some(())
}

impl<'a> Plan<'a> {
    // Normal discovery consults only this plan. During the overflow
    // fallback an exact callee gets its own ordinary discovery pass.
    // That pass cannot request another independently focused lookup.
    fn lookup(
        &self,
        local: Option<&Evaluation<'a, '_>>,
        f: usize,
        g: usize,
        order: &mut Vec<usize>,
        expansions: &mut PeerSearch,
    ) -> Result<Option<Derivation>, ProofBudget> {
        let Some(batch) = local else {
            return match self.known(f, g, order)? {
                Some(proof) => Ok(Some(proof)),
                None => self.aligned(f, g, order),
            };
        };
        expansions.charge()?;
        if let Some(miss) = self.misses.borrow().get(&(f, g, expansions.fallback)) {
            return miss.clone().map_or(Ok(None), Err);
        }
        // Reconstruct the complete comparison in isolation. Keep the
        // dependency limits on each lookup, including both endpoints.
        // Do not charge the producer for the caller's unrelated code.
        let mut own = Vec::new();
        for root in [g, f] {
            if let Err(reason) = visit(self.selection.ir, root, &mut own, &mut BTreeSet::new()) {
                if let Refusal::Open(diagnostic) = reason {
                    if let Some(budget) = diagnostic.budgets.into_iter().next() {
                        return Err(budget);
                    }
                }
                return Ok(None);
            }
        }
        let mut exhausted = None;
        let proof = self
            .in_scope(batch, f, g, &mut own, &mut exhausted, false)
            .or_else(|| {
                if !expansions.fallback {
                    return None;
                }
                self.in_scope(batch, f, g, &mut own, &mut exhausted, true)
            });
        let Some(proof) = proof else {
            let mut misses = self.misses.borrow_mut();
            if misses.len() < MAX_USES {
                misses.insert((f, g, expansions.fallback), exhausted.clone());
            }
            return exhausted.map_or(Ok(None), Err);
        };
        // Both lists are topologically sorted in the same immutable
        // model. A shared definition and all its callees occur once.
        for i in own {
            if !order.contains(&i) {
                order.push(i);
            }
        }
        Ok(Some(proof))
    }

    // A strict call can use a declared comparison that itself needed a
    // guarded replacement or a common result. Rebuild that proof under
    // the same bounds. A pending pair in either direction is no fact.
    fn linked_comparison(
        &self,
        local: Option<&Evaluation<'a, '_>>,
        f: usize,
        g: usize,
        order: &mut Vec<usize>,
        work: &mut PeerSearch,
    ) -> Result<Option<Derivation>, ProofBudget> {
        let prior = self.lookup(local, f, g, order, work);
        let Some(batch) = local else {
            return prior;
        };
        if matches!(prior, Ok(Some(_))) || work.path.is_empty() || work.pending(f, g) {
            return prior;
        }
        let bound = SearchLimits::default().depth;
        if work.path.len() > bound {
            return Err(limit("closure_depth", bound, work.path.len()));
        }
        work.charge()?;
        let ir = self.selection.ir;
        let mut deps = Vec::new();
        let mut visiting = BTreeSet::new();
        if visit(ir, g, &mut deps, &mut visiting).is_err()
            || visit(ir, f, &mut deps, &mut visiting).is_err()
        {
            return prior;
        }
        // A single substitution under a guard cannot ask for another.
        let path = std::mem::take(&mut work.path);
        let conditional = [f, g]
            .iter()
            .any(|&i| matches!(ir.functions[i].equations, Ok(Equations::Return(Branch(..)))));
        let direct = if conditional {
            // Direct conditionals have no unconditional worklist entry.
            // Retry the same induction that can prove the original row.
            reduce::discover_with_search(ir, f, g, &mut deps, true).ok()
        } else {
            None
        };
        let direct = match direct {
            Some(d) => Ok(Some(d)),
            None => match self.guarded_call(batch, f, g, &mut deps, work) {
                Ok(Some(d)) => Ok(Some(d)),
                // The independent proof of a strict callee can itself
                // use an equation at a forwarded argument. The cleared
                // path above prevents it from depending on this caller.
                prior if work.fallback => match self.after_call(batch, f, g, &mut deps, work) {
                    Ok(Some(d)) => Ok(Some(d)),
                    Err(budget) if prior.is_ok() => Err(budget),
                    _ => prior,
                },
                prior => prior,
            },
        };
        work.path = path;
        let proof = if let Ok(Some(d)) = direct {
            d
        } else {
            work.path.push((f, g));
            let nested = self.through_declared(batch, f, g, &mut deps, work);
            work.path.pop();
            let Some(d) = nested? else {
                direct?;
                return prior;
            };
            d
        };
        for i in deps {
            if !order.contains(&i) {
                order.push(i);
            }
        }
        Ok(Some(proof))
    }

    // Try an independently proved call under a conditional result.
    // A forwarding comparison can use the ordinary two-step search,
    // but neither lookup is allowed to request this pass recursively.
    pub(super) fn guarded_call(
        &self,
        batch: &Evaluation<'a, '_>,
        target: usize,
        spec: usize,
        order: &mut Vec<usize>,
        work: &mut PeerSearch,
    ) -> Result<Option<Derivation>, ProofBudget> {
        let ir = self.selection.ir;
        let mut exhausted = None;
        let site = reduce::rewrite::guarded_site(ir, target, spec, |heads| {
            let mut pairs = self.matching(batch, |f, g| {
                heads.contains(&f)
                    && f != g
                    && ![target, spec].contains(&f)
                    && ![target, spec].contains(&g)
                    && ir.functions[f].result == ir.functions[target].result
            });
            if pairs.len() > MAX_PAIRS {
                exhausted = Some(limit("closure_pairs", MAX_PAIRS, pairs.len()));
                pairs.truncate(MAX_PAIRS);
            }
            pairs
        });
        let (entry, reference, context, args) = match site {
            Ok(Some(found)) => found,
            Ok(None) => return exhausted.map_or(Ok(None), Err),
            Err(error) => return error.budget().or(exhausted).map_or(Ok(None), Err),
        };
        let mut deps = order.clone();
        let mut checked = |r: Result<Option<_>, _>| {
            r.unwrap_or_else(|b| {
                exhausted.get_or_insert(b);
                None
            })
        };
        let proof =
            checked(self.lookup(Some(batch), entry, reference, &mut deps, work)).or_else(|| {
                // Unlike a top-level comparison the named reference
                // can be absent from both original call graphs. Its
                // declaration and all of its callees must replay too.
                include_root(ir, reference, &mut deps)?;
                checked(self.after_call(batch, entry, reference, &mut deps, work))
            });
        let Some(proof) = proof else {
            return exhausted.map_or(Ok(None), Err);
        };
        let d = Derivation::Rewrite {
            steps: vec![Rewrite {
                entry,
                reference,
                args,
                context,
                reverse: false,
                proof: RewriteProof::Universal(proof),
            }],
            through_cases: false,
        };
        let used = 1 + d.extra_inductions();
        if used > MAX_USES {
            return Err(limit("closure_replay_uses", MAX_USES, used));
        }
        *order = deps;
        Ok(Some(d))
    }

    // Replace a complete forwarding call and then one expression
    // inside its result. Check both equations without making the
    // intermediate result or the caller available as a premise.
    pub(super) fn after_call(
        &self,
        batch: &Evaluation<'a, '_>,
        target: usize,
        spec: usize,
        order: &mut Vec<usize>,
        work: &mut PeerSearch,
    ) -> Result<Option<Derivation>, ProofBudget> {
        let ir = self.selection.ir;
        let caller = &ir.functions[target];
        let Ok(Equations::Return(Apply(f, inputs))) = &caller.equations else {
            return Ok(None);
        };
        if *f == target || !inputs.iter().any(|v| matches!(v, Apply(..))) {
            return Ok(None);
        }
        let choices = self.matching(batch, |a, b| a == *f && b != target && b != a);
        let mut exhausted =
            (choices.len() > MAX_PAIRS).then(|| limit("closure_pairs", MAX_PAIRS, choices.len()));
        for &(entry, next) in choices.iter().take(MAX_PAIRS) {
            let Ok(Equations::Return(body @ Apply(..))) = &ir.functions[next].equations else {
                continue;
            };
            work.charge()?;
            let mut heads = BTreeSet::new();
            super::super::callees(body, &mut heads);
            let pairs = self.matching(batch, |a, b| {
                a != b
                    && ![a, b].contains(&target)
                    && a != entry
                    && matches!(
                        &ir.functions[a].equations,
                        Ok(Equations::Return(Apply(h, _))) if heads.contains(h)
                    )
            });
            if pairs.len() > MAX_PAIRS {
                exhausted.get_or_insert_with(|| limit("closure_pairs", MAX_PAIRS, pairs.len()));
            }
            let (a, b, context, args) = match reduce::rewrite::after_call(
                ir,
                target,
                spec,
                next,
                &pairs[..pairs.len().min(MAX_PAIRS)],
            ) {
                Ok(Some(site)) => site,
                Ok(None) => continue,
                Err(error) => {
                    exhausted = exhausted.or_else(|| error.budget());
                    continue;
                }
            };
            let mut deps = order.clone();
            if include_root(ir, next, &mut deps).is_none() {
                continue;
            }
            let mut checked = |proof: Result<Option<Derivation>, ProofBudget>| {
                proof.unwrap_or_else(|budget| {
                    exhausted.get_or_insert(budget);
                    None
                })
            };
            let Some(second) = checked(self.lookup(Some(batch), a, b, &mut deps, work)) else {
                continue;
            };
            let first = checked(self.lookup(Some(batch), entry, next, &mut deps, work))
                .or_else(|| checked(self.through_declared(batch, entry, next, &mut deps, work)));
            let Some(first) = first else { continue };
            let proof = Derivation::Rewrite {
                steps: vec![
                    Rewrite {
                        entry,
                        reference: next,
                        args: inputs.clone(),
                        context: Slot(caller.inputs.len()),
                        reverse: false,
                        proof: RewriteProof::Universal(first),
                    },
                    Rewrite {
                        entry: a,
                        reference: b,
                        args,
                        context,
                        reverse: false,
                        proof: RewriteProof::Universal(second),
                    },
                ],
                through_cases: false,
            };
            let used = 1 + proof.extra_inductions();
            if used > MAX_USES {
                let shorter = reduce::rewrite::compose_at(ir, caller.inputs.len(), proof);
                if let Some(shorter) = shorter.filter(|d| 1 + d.extra_inductions() <= MAX_USES) {
                    *order = deps;
                    return Ok(Some(shorter));
                }
                exhausted.get_or_insert_with(|| limit("closure_replay_uses", MAX_USES, used));
                continue;
            }
            *order = deps;
            return Ok(Some(proof));
        }
        exhausted.map_or(Ok(None), Err)
    }

    // The operands of a forwarding comparison can fit individually
    // while their union does not. Only substitute checked equations at
    // the actual call sites. Never resume ordinary discovery on this
    // larger order or admit an opaque or unchecked function.
    pub(in crate::proof::structural) fn forwarding(
        &self,
        batch: &Evaluation<'a, '_>,
        target: usize,
        spec: usize,
        order: &mut Vec<usize>,
    ) -> Option<Derivation> {
        let ir = self.selection.ir;
        if ![target, spec]
            .iter()
            .all(|&i| matches!(ir.functions[i].equations, Ok(Equations::Return(Apply(..)))))
        {
            return None;
        }
        include_root(ir, target, order)?;
        let mut work = PeerSearch {
            fallback: true,
            ..PeerSearch::default()
        };
        self.via_peer(target, spec, order, &mut work, Some(batch), true)
            .ok()?
    }

    // A private helper can be absent from the reference altogether.
    // Given two declared comparisons f = h and h = g, independently
    // reconstruct both on the entire input tuple. The middle function is
    // only a hint. Only the bounded final pass can expand another pair.
    pub(super) fn through_declared(
        &self,
        batch: &Evaluation<'a, '_>,
        target: usize,
        spec: usize,
        order: &mut Vec<usize>,
        expansions: &mut PeerSearch,
    ) -> Result<Option<Derivation>, ProofBudget> {
        let local = Some(batch);
        let mut exhausted = match self.via_peer(target, spec, order, expansions, local, true) {
            Ok(Some(d)) => return Ok(Some(d)),
            Ok(None) => None,
            Err(limit) => Some(limit),
        };
        let choices = self.matching(batch, |a, b| a == target && b != target && b != spec);
        let arity = self.selection.ir.functions[target].inputs.len();
        let step = |entry, reference, reverse, proof| Rewrite {
            entry,
            reference,
            reverse,
            context: Slot(arity),
            args: (0..arity).map(Slot).collect(),
            proof: RewriteProof::Universal(proof),
        };
        for &(_, middle) in choices.iter().take(MAX_PAIRS) {
            if expansions.pending(target, middle) || expansions.pending(middle, spec) {
                continue;
            }
            // Equality to an explicit common result is usable only after
            // proving both complete comparisons over the same input tuple.
            let edges = self.matching(batch, |a, b| {
                (a, b) == (middle, spec) || (expansions.fallback && (a, b) == (spec, middle))
            });
            let reverse = !edges.contains(&(middle, spec)) && edges.contains(&(spec, middle));
            let (right, end) = if reverse {
                (spec, middle)
            } else if !edges.is_empty() {
                (middle, spec)
            } else {
                if !expansions.fallback || expansions.path.is_empty() {
                    continue;
                }
                // A unique additional declared link can connect the
                // two sides. Prove each edge separately in this scope.
                // No implicit intermediate becomes a reusable fact.
                let peers = self.matching(batch, |x, y| {
                    x == middle && y != target && y != middle && !expansions.pending(x, y)
                });
                if peers.len() > MAX_PAIRS {
                    exhausted.get_or_insert_with(|| limit("closure_pairs", MAX_PAIRS, peers.len()));
                    continue;
                }
                let next = self.matching(batch, |x, y| {
                    y == spec && peers.contains(&(middle, x)) && !expansions.pending(x, y)
                });
                let [pair] = next.as_slice() else {
                    continue;
                };
                *pair
            };
            let mut deps = order.clone();
            let mut checked = |result: Result<Option<Derivation>, ProofBudget>| {
                result.unwrap_or_else(|budget| {
                    exhausted.get_or_insert(budget);
                    None
                })
            };
            let mut link = |f, g, descend: bool| {
                checked(self.linked_comparison(local, f, g, &mut deps, expansions)).or_else(|| {
                    if !descend {
                        return None;
                    }
                    if let Err(budget) = expansions.charge() {
                        return checked(Err(budget));
                    }
                    // A common reference may require an intermediate
                    // equality inside a proper callee of the left side.
                    // Only a strict call can start another search.
                    let nested = reverse && f == target;
                    checked(self.via_peer(f, g, &mut deps, expansions, local, nested))
                })
            };
            let Some(first) = link(target, middle, reverse) else {
                continue;
            };
            let mut steps = vec![step(target, middle, false, first)];
            if !reverse && right != middle {
                let Some(bridge) = link(middle, right, false) else {
                    continue;
                };
                steps.push(step(middle, right, false, bridge));
            }
            let Some(second) = link(right, end, true) else {
                continue;
            };
            steps.push(step(right, end, reverse, second));
            let proof = Derivation::Rewrite {
                steps,
                through_cases: false,
            };
            let used = 1 + proof.extra_inductions();
            if used > MAX_USES {
                if expansions.fallback {
                    if let Some(shorter) =
                        reduce::rewrite::compose_at(self.selection.ir, arity, proof)
                            .filter(|p| 1 + p.extra_inductions() <= MAX_USES)
                    {
                        *order = deps;
                        return Ok(Some(shorter));
                    }
                }
                exhausted.get_or_insert_with(|| limit("closure_replay_uses", MAX_USES, used));
                continue;
            }
            *order = deps;
            return Ok(Some(proof));
        }
        // Aligned callers may depend on a guarded reader whose two
        // implementations use different initial states. A focused
        // lookup can recover the reader proof from another module.
        // Rebuild just this pair, never the entire caller's order.
        if expansions.fallback
            && !self
                .matching(batch, |f, g| (f, g) == (target, spec))
                .is_empty()
        {
            let mut deps = Vec::new();
            if visit(self.selection.ir, target, &mut deps, &mut BTreeSet::new()).is_ok()
                && visit(self.selection.ir, spec, &mut deps, &mut BTreeSet::new()).is_ok()
            {
                let result = self.aligned_calls(
                    (target, spec),
                    &mut deps,
                    &mut BTreeSet::new(),
                    &mut 1,
                    Some((batch, expansions)),
                );
                match result {
                    Ok(Some(proof)) => {
                        for i in deps {
                            if !order.contains(&i) {
                                order.push(i);
                            }
                        }
                        return Ok(Some(proof));
                    }
                    Err(budget) => {
                        exhausted.get_or_insert(budget);
                    }
                    _ => (),
                }
            }
        }
        exhausted.map_or(Ok(None), Err)
    }

    pub(super) fn via_peer(
        &self,
        target: usize,
        spec: usize,
        order: &mut Vec<usize>,
        expansions: &mut PeerSearch,
        local: Option<&Evaluation<'a, '_>>,
        allow_intermediate: bool,
    ) -> Result<Option<Derivation>, ProofBudget> {
        let ir = self.selection.ir;
        // For a saturated caller, select only the declared comparisons
        // with this result and an exact differing call. Each such call
        // must still be proved from its own bounded selection.
        let comparison = |peer| sites(ir, target, peer).or_else(|| paired_calls(ir, target, peer));
        let scoped;
        let candidates = if let Some(batch) = local {
            scoped = self.matching(batch, |a, b| {
                b == spec && (a == target || comparison(a).is_some())
            });
            &scoped[..scoped.len().min(MAX_PAIRS)]
        } else {
            &self.selection.candidates[..]
        };
        let selected = |a, b| candidates.contains(&(a, b));
        let mut exhausted = None;
        if !selected(target, spec) {
            return Ok(None);
        }
        let peers = candidates
            .iter()
            .filter(|&&(_, g)| g == spec)
            .map(|&(f, _)| f);
        'peers: for peer in std::iter::once(spec).chain(peers) {
            if peer == target {
                continue;
            }
            // In the final pass, avoid proving a callee via a caller
            // that explicitly names it as the intermediate. This back
            // edge can consume the entire frontier before the forward
            // comparison is tried. Ordinary lookup still tries both.
            if peer != spec && !expansions.path.is_empty() {
                if expansions.pending(peer, spec)
                    || local.is_some_and(|b| {
                        // A peer can point back to an earlier caller of the
                        // same result, even through a different operand.
                        !self
                            .matching(b, |x, y| {
                                x == peer && (y == target || expansions.pending(y, spec))
                            })
                            .is_empty()
                    })
                {
                    continue;
                }
            }
            let actual;
            let sites = if let Some(sites) = comparison(peer) {
                sites
            } else if let Some(batch) =
                local.filter(|_| peer == spec && expansions.fallback && !expansions.path.is_empty())
            {
                let found = reduce::rewrite::forwarded(ir, target, spec, |a, b| {
                    let mut pairs = self.matching(batch, |f, g| {
                        f != g
                            && ((a.contains(&f) && b.contains(&g))
                                || (b.contains(&f) && a.contains(&g)))
                    });
                    if pairs.len() > MAX_PAIRS {
                        exhausted
                            .get_or_insert_with(|| limit("closure_pairs", MAX_PAIRS, pairs.len()));
                        pairs.truncate(MAX_PAIRS);
                    }
                    pairs
                });
                let (entry, reference, args) = match found {
                    Ok(Some(found)) => found,
                    Ok(None) => continue,
                    Err(reason) => {
                        if let Some(budget) = reason.budget() {
                            exhausted.get_or_insert(budget);
                        }
                        continue;
                    }
                };
                actual = args;
                vec![Site {
                    entry,
                    reference,
                    args: &actual,
                    context: Slot(ir.functions[target].inputs.len()),
                }]
            } else {
                continue;
            };
            // A caller can replace the consumer and an operand in
            // opposite directions. Use the declared orientation for
            // discovery. Replay takes Eq.symm only at the actual site.
            let mut oriented = Vec::with_capacity(sites.len());
            for site in sites {
                let (a, b) = (site.entry, site.reference);
                let matches;
                let choices = if let Some(batch) = local {
                    matches = self.matching(batch, |x, y| (x, y) == (a, b) || (x, y) == (b, a));
                    &matches[..]
                } else {
                    candidates
                };
                let forward = choices.contains(&(a, b));
                let reverse = !forward && choices.contains(&(b, a));
                // For a direct comparison, a differing callee can have
                // two declarations through a third function instead of
                // an explicit comparison. Never assume this of a chosen
                // peer or use a caller as its own supporting equality.
                let through = allow_intermediate && peer == spec && a != target && local.is_some();
                if !forward && !(expansions.fallback && (reverse || through)) {
                    continue 'peers;
                }
                oriented.push((site, reverse, forward || reverse));
            }
            let mut deps = order.clone();
            // Only the opt-in substitution pass has independent
            // boundaries. A nested call may refer to a peer that the
            // enclosing caller never reaches. Project it in full before
            // using any of its sites, even if it is itself the reference.
            if expansions.fallback && local.is_some() {
                if include_root(ir, peer, &mut deps).is_none() {
                    continue;
                }
            } else if visit(ir, peer, &mut deps, &mut BTreeSet::new()).is_err() {
                continue;
            }
            // Keep a failed alternative's diagnostic, never its proof
            // dependencies. Only a successful alternative commits them.
            let mut available = |result: Result<Option<Derivation>, ProofBudget>| {
                result.unwrap_or_else(|budget| {
                    exhausted.get_or_insert(budget);
                    None
                })
            };
            // At the outer call the last step must have its own proof.
            // Check it before spending lookups on substituting callees.
            // Keep its dependencies separate until that step is replayed.
            let mut tail = Vec::new();
            let last = if peer != spec && local.is_some() && expansions.path.is_empty() {
                let Some(proof) =
                    available(self.linked_comparison(local, peer, spec, &mut tail, expansions))
                else {
                    continue;
                };
                Some(proof)
            } else {
                None
            };
            let mut steps = vec![];
            for (s, reverse, declared) in oriented {
                let (entry, reference) = if reverse {
                    (s.reference, s.entry)
                } else {
                    (s.entry, s.reference)
                };
                // Without a declared pair, only compose actual declarations
                // at a strict callee. The caller supplies no premise.
                let proof = declared
                    .then(|| {
                        available(
                            self.linked_comparison(local, entry, reference, &mut deps, expansions),
                        )
                    })
                    .flatten()
                    .or_else(|| {
                        // Only descend to a selected callee of the current
                        // implementation. The work limit is shared between
                        // alternatives and is distinct from the proof size.
                        if reverse || s.entry == target {
                            return None;
                        }
                        if let Err(budget) = expansions.charge() {
                            return available(Err(budget));
                        }
                        // A comparison of the actual producer can
                        // itself need a third implementation. Only the
                        // strict call site can start a new comparison.
                        if let Some(batch) = local.filter(|_| allow_intermediate) {
                            available(self.through_declared(
                                batch,
                                s.entry,
                                s.reference,
                                &mut deps,
                                expansions,
                            ))
                        } else {
                            available(self.via_peer(
                                s.entry,
                                s.reference,
                                &mut deps,
                                expansions,
                                local,
                                false,
                            ))
                        }
                    });
                let Some(proof) = proof else { continue 'peers };
                steps.push(Rewrite {
                    entry,
                    reference,
                    reverse,
                    context: s.context,
                    args: s.args.to_vec(),
                    proof: RewriteProof::Universal(proof),
                });
            }
            if peer != spec {
                let Some(proof) = last.or_else(|| {
                    available(self.linked_comparison(local, peer, spec, &mut deps, expansions))
                }) else {
                    continue;
                };
                for i in tail {
                    if !deps.contains(&i) {
                        deps.push(i);
                    }
                }
                let arity = ir.functions[target].inputs.len();
                steps.push(Rewrite {
                    entry: peer,
                    reference: spec,
                    reverse: false,
                    context: Slot(arity),
                    args: (0..arity).map(Slot).collect(),
                    proof: RewriteProof::Universal(proof),
                });
            }
            let result = Derivation::Rewrite {
                steps,
                through_cases: false,
            };
            let used = 1 + result.extra_inductions();
            if used > MAX_USES {
                // Only the bounded, opt-in fallback composes existing
                // equality chains. Check the actual replacement proof.
                let arity = ir.functions[target].inputs.len();
                let shorter = local
                    .and_then(|_| reduce::rewrite::compose_at(ir, arity, result))
                    .filter(|d| 1 + d.extra_inductions() <= MAX_USES);
                if let Some(proof) = shorter {
                    *order = deps;
                    return Ok(Some(proof));
                }
                exhausted.get_or_insert_with(|| limit("closure_replay_uses", MAX_USES, used));
                continue;
            }
            *order = deps;
            return Ok(Some(result));
        }
        exhausted.map_or(Ok(None), Err)
    }
}

// Compare all calls (including tests and siblings) before unfolding
// helpers. Only recursive calls on the same field may use the IH.
fn changed_callees(ir: &Program, f: usize, g: usize) -> Option<BTreeMap<usize, usize>> {
    use Value::{Binary, Construct, Lit};
    let (left, right) = (&ir.functions[f], &ir.functions[g]);
    if left.inputs != right.inputs || left.result != right.result {
        return None;
    }
    let Sort::Data(family) = *left.inputs.first()? else {
        return None;
    };
    let mut replacements = BTreeMap::new();
    let mut check = |x: &Value, y: &Value, fields: &[Sort]| {
        let mut pending = vec![(x, y)];
        while let Some((x, y)) = pending.pop() {
            match (x, y) {
                (Slot(a), Slot(b)) if a == b => {}
                (Lit(a), Lit(b)) if a == b => {}
                (Binary(p, a, b), Binary(q, c, d)) if p == q => {
                    pending.push((a, c));
                    pending.push((b, d));
                }
                (Branch(c, xs, a, b), Branch(d, ys, u, v)) if c == d => {
                    pending.extend(xs.iter().zip(ys.iter()));
                    pending.push((a, u));
                    pending.push((b, v));
                }
                (Construct(t, k, xs), Construct(u, l, ys))
                    if (t, k) == (u, l) && xs.len() == ys.len() =>
                {
                    pending.extend(xs.iter().zip(ys));
                }
                (Apply(i, xs), Apply(j, ys)) if xs.len() == ys.len() => {
                    if (*i, *j) == (f, g) {
                        // An induction hypothesis is available only for
                        // the very same recursive field on both sides.
                        // Other arguments can use the callee equation.
                        let Slot(k) = xs.first()? else { return None };
                        if xs.first() != ys.first()
                            || fields.get(k.checked_sub(left.inputs.len())?)
                                != Some(&Sort::Data(family))
                        {
                            return None;
                        }
                    } else if [*i, *j].iter().any(|&a| a == f || a == g) {
                        return None;
                    } else if i != j {
                        // Replay uses these equations simultaneously. A
                        // head cannot change to two targets or rewrite
                        // the result of another rule in the same case.
                        if (!replacements.contains_key(i) && replacements.len() == MAX_PAIRS)
                            || replacements.contains_key(j)
                            || replacements.values().any(|v| v == i)
                            || replacements.insert(*i, *j).is_some_and(|k| k != *j)
                        {
                            return None;
                        }
                    }
                    pending.extend(xs.iter().zip(ys));
                }
                _ => return None,
            }
        }
        Some(())
    };
    match (
        left.equations.as_ref().ok()?,
        right.equations.as_ref().ok()?,
    ) {
        (Equations::Return(x), Equations::Return(y)) => check(x, y, &[])?,
        (Equations::Cases(xs), Equations::Cases(ys)) => {
            let tags = &ir.families[family].variants;
            if xs.len() != tags.len() || ys.len() != tags.len() {
                return None;
            }
            for ((x, y), (_, fields)) in xs.iter().zip(ys).zip(tags) {
                check(x, y, fields)?;
            }
        }
        _ => return None,
    }
    (!replacements.is_empty()).then_some(replacements)
}

impl<'a> Plan<'a> {
    pub(super) fn aligned(
        &self,
        target: usize,
        spec: usize,
        order: &mut Vec<usize>,
    ) -> Result<Option<Derivation>, ProofBudget> {
        if !self.selection.candidates.contains(&(target, spec)) {
            return Ok(None);
        }
        let mut deps = order.clone();
        let mut used = 1;
        let proof = self.aligned_calls(
            (target, spec),
            &mut deps,
            &mut BTreeSet::new(),
            &mut used,
            None,
        )?;
        if proof.is_some() {
            *order = deps;
        }
        Ok(proof)
    }

    // Every branch must end at an independently proved equation. Keep
    // the same replay allowance across siblings and count repeated uses.
    fn aligned_calls(
        &self,
        pair: (usize, usize),
        order: &mut Vec<usize>,
        pending: &mut BTreeSet<(usize, usize)>,
        used: &mut usize,
        mut local: Option<(&Evaluation<'a, '_>, &mut PeerSearch)>,
    ) -> Result<Option<Derivation>, ProofBudget> {
        let ir = self.selection.ir;
        let Some(heads) = changed_callees(ir, pair.0, pair.1) else {
            let Some((batch, work)) = local else {
                return Ok(None);
            };
            // An initialized worker may require several proved equations
            // rather than the ordinary one-step prefix induction.
            let mut left = BTreeSet::new();
            let Ok(Equations::Return(body @ Branch(..))) = &ir.functions[pair.0].equations else {
                return Ok(None);
            };
            // Match only calls of the actual guard and its arms.
            // Transitive dependencies may examine an unrelated prefix.
            super::super::callees(body, &mut left);
            let candidates = self.matching(batch, |f, _| {
                f != pair.0
                    && left.contains(&f)
                    && ir.functions[f].result == ir.functions[pair.0].result
            });
            if candidates.is_empty() {
                return Ok(None);
            }
            if candidates.len() > MAX_PAIRS {
                return Err(limit("closure_pairs", MAX_PAIRS, candidates.len()));
            }
            let mut exhausted = None;
            let proof = reduce::prefix::inspect_with(
                ir,
                pair.0,
                pair.1,
                &candidates,
                order,
                |f, g, deps| match self.lookup(Some(batch), f, g, deps, work) {
                    Ok(proof) => proof,
                    Err(b) => {
                        exhausted.get_or_insert(b);
                        None
                    }
                },
            );
            if let Some(proof) = proof {
                *used += proof.extra_inductions();
                if *used > MAX_USES {
                    return Err(limit("closure_replay_uses", MAX_USES, *used));
                }
                return Ok(Some(proof));
            }
            return exhausted.map_or(Ok(None), Err);
        };
        pending.insert(pair);
        let mut steps = Vec::new();
        for (entry, reference) in heads {
            let a = &ir.functions[entry];
            let b = &ir.functions[reference];
            let edge = (entry, reference);
            if a.inputs != b.inputs
                || a.result != b.result
                || !matches!(a.inputs.first(), Some(Sort::Data(_)))
                || pending.contains(&edge)
            {
                return Ok(None);
            }
            let selected = if let Some((batch, _)) = &local {
                !self.matching(batch, |a, b| (a, b) == edge).is_empty()
            } else {
                self.selection.candidates.contains(&edge)
            };
            if !selected {
                return Ok(None);
            }
            *used += 1;
            if *used > MAX_USES {
                return Err(limit("closure_replay_uses", MAX_USES, *used));
            }
            // A truncated selection can still have a complete proof
            // through the direct callees. Preserve its diagnostic if
            // that alternative does not prove the equation.
            let mut truncated = None;
            let candidate = if let Some((batch, work)) = &mut local {
                // A matching constructor may call a guarded producer that
                // needs a proved comparison outside the caller's scope.
                // Keep the same pending pairs and total use limit.
                let proof = if work.callees.contains(&entry) {
                    self.linked_comparison(Some(batch), entry, reference, order, work)
                } else {
                    self.lookup(Some(batch), entry, reference, order, work)
                };
                match proof {
                    Ok(v) => v,
                    Err(budget) if budget.name == "closure_pairs" => {
                        truncated = Some(budget);
                        None
                    }
                    Err(budget) => return Err(budget),
                }
            } else {
                self.known(entry, reference, order)?
            };
            let proof = if let Some(lemma) = candidate {
                *used += lemma.extra_inductions();
                if *used > MAX_USES {
                    return Err(limit("closure_replay_uses", MAX_USES, *used));
                }
                lemma
            } else if let Some(sub) = self.aligned_calls(
                edge,
                order,
                pending,
                used,
                local.as_mut().map(|(b, w)| (*b, &mut **w)),
            )? {
                sub
            } else {
                return truncated.map_or(Ok(None), Err);
            };
            let call = |k| Apply(k, (0..a.inputs.len()).map(Slot).collect());
            steps.push(super::super::FoldStep {
                entry,
                reference,
                left: call(entry),
                right: call(reference),
                proof,
            });
        }
        pending.remove(&pair);
        Ok(Some(Derivation::Aligned(steps)))
    }
}
