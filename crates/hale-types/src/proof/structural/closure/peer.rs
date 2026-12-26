//! Reuse an unconditional equation under one unchanged test or at a
//! forwarding call. The peer must establish the same complete result.
//! No path assumptions or new equations enter the shared worklist.
use super::super::RewriteProof;
use super::*;
use Value::{Apply, Branch, Slot};

// After the consumer argument and forwarding call, only guarded
// results may be decomposed. Each such step follows a direct callee.
#[derive(Clone, Copy)]
pub(super) enum Layer {
    Argument,
    Forward,
    Guard,
}

// An exact call site. Leave the guard, its operands and the other
// result in the context reconstructed by Lean's congrArg.
struct Site<'a> {
    entry: usize,
    reference: usize,
    args: &'a [Value],
    context: Value,
}

// A call can differ directly, or in one argument of a shared consumer.
// Its two producers must still be applied to the very same arguments.
fn call<'a>(x: &'a Value, y: &'a Value, arity: usize) -> Option<Site<'a>> {
    let (x, y, context) = match (x, y) {
        (Apply(i, a), Apply(j, b)) if i == j => {
            let slot = a.iter().zip(b).position(|(p, q)| p != q)?;
            congruence_context(x, y, slot, arity)?
        }
        (Apply(..), Apply(..)) => (x, y, Slot(arity)),
        _ => return None,
    };
    let (Apply(entry, args), Apply(reference, others)) = (x, y) else {
        return None;
    };
    (entry != reference && args == others).then_some(Site {
        entry: *entry,
        reference: *reference,
        args,
        context,
    })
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

pub(super) fn shared_call(ir: &Program, target: usize, peer: usize) -> bool {
    sites(ir, target, peer).is_some_and(|ss| matches!(ss[0].context, Apply(..) | Slot(_)))
}

pub(super) fn guarded_pair(ir: &Program, f: usize, g: usize) -> bool {
    matches!(ir.functions[f].equations, Ok(Equations::Return(Branch(..))))
        && sites(ir, f, g).is_some()
}

impl Plan<'_> {
    pub(super) fn via_peer(
        &self,
        target: usize,
        spec: usize,
        order: &mut Vec<usize>,
        layer: Layer,
        expansions: &mut usize,
    ) -> Result<Option<Derivation>, ProofBudget> {
        let candidates = &self.selection.candidates;
        let ir = self.selection.ir;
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
            let Some(sites) = sites(ir, target, peer) else {
                continue;
            };
            let inner = match (&sites[0].context, layer) {
                (Branch(..), _) => Layer::Guard,
                (Slot(_), Layer::Forward | Layer::Argument) => Layer::Guard,
                (Apply(..), Layer::Argument) => Layer::Forward,
                _ => continue,
            };
            if !sites.iter().all(|s| selected(s.entry, s.reference)) {
                continue;
            }
            let mut deps = order.clone();
            if visit(ir, peer, &mut deps, &mut BTreeSet::new()).is_err() {
                continue;
            }
            // The ordinary searches cannot call this pass. A failed
            // alternative must not consume another peer's replay budget.
            let mut available = |result: Result<Option<Derivation>, ProofBudget>| {
                result.unwrap_or_else(|budget| {
                    exhausted.get_or_insert(budget);
                    None
                })
            };
            let mut steps = vec![];
            for s in sites {
                let proof = available(self.known(s.entry, s.reference, &mut deps)).or_else(|| {
                    // A nested guard may itself dispatch to checked readers.
                    // Bound these additional searches across both arms and
                    // failed alternatives, independently of the replay tree.
                    if matches!(s.context, Branch(..)) {
                        if s.entry == target {
                            return None;
                        }
                        if *expansions >= MAX_USES {
                            return available(Err(limit(
                                "closure_guard_expansions",
                                MAX_USES,
                                *expansions + 1,
                            )));
                        }
                        *expansions += 1;
                    }
                    available(self.via_peer(s.entry, s.reference, &mut deps, inner, expansions))
                });
                let Some(proof) = proof else { continue 'peers };
                steps.push(Rewrite {
                    entry: s.entry,
                    reference: s.reference,
                    reverse: false,
                    context: s.context,
                    args: s.args.to_vec(),
                    proof: RewriteProof::Universal(proof),
                });
            }
            if peer != spec {
                let Some(proof) = available(self.known(peer, spec, &mut deps)) else {
                    continue;
                };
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
                exhausted.get_or_insert_with(|| limit("closure_replay_uses", MAX_USES, used));
                continue;
            }
            *order = deps;
            return Ok(Some(result));
        }
        exhausted.map_or(Ok(None), Err)
    }
}
