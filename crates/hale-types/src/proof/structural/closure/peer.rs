//! Reuse an unconditional equation under one unchanged test or at a
//! forwarding call. The peer must establish the same complete result.
//! No path assumptions or new equations enter the shared worklist.
use super::super::RewriteProof;
use super::*;
use Value::{Apply, Branch, Slot};

// One use in a consumer can follow a forwarding call and a guard.
// Each recursive request must move to a strictly smaller context.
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

fn site(ir: &Program, f: usize, g: usize) -> Option<Site<'_>> {
    let arity = ir.functions[f].inputs.len();
    let body = |i: usize| match &ir.functions[i].equations {
        Ok(Equations::Return(v)) => Some(v),
        _ => None,
    };
    let (x, y, context) = match (body(f)?, body(g)?) {
        (Branch(op, test, a, b), Branch(op2, test2, c, d)) if op == op2 && test == test2 => {
            if b == d {
                (
                    &**a,
                    &**c,
                    Branch(*op, test.clone(), Box::new(Slot(arity)), b.clone()),
                )
            } else if a == c {
                (
                    &**b,
                    &**d,
                    Branch(*op, test.clone(), a.clone(), Box::new(Slot(arity))),
                )
            } else {
                return None;
            }
        }
        (x @ Apply(i, a), y @ Apply(j, b)) if i == j => {
            let slot = a.iter().zip(b).position(|(p, q)| p != q)?;
            congruence_context(x, y, slot, arity)?
        }
        (x @ Apply(..), y @ Apply(..)) => (x, y, Slot(arity)),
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

pub(super) fn shared_call(ir: &Program, target: usize, peer: usize) -> bool {
    site(ir, target, peer).is_some_and(|s| matches!(s.context, Apply(..) | Slot(_)))
}

impl Plan<'_> {
    pub(super) fn via_peer(
        &self,
        target: usize,
        spec: usize,
        order: &mut Vec<usize>,
        layer: Layer,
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
        for peer in std::iter::once(spec).chain(peers) {
            if peer == target {
                continue;
            }
            let Some(s) = site(ir, target, peer) else {
                continue;
            };
            let inner = match (&s.context, layer) {
                (Branch(..), _) => None,
                (Slot(_), Layer::Forward | Layer::Argument) => Some(Layer::Guard),
                (Apply(..), Layer::Argument) => Some(Layer::Forward),
                _ => continue,
            };
            if !selected(s.entry, s.reference) {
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
            let proof = available(self.known(s.entry, s.reference, &mut deps))
                .or_else(|| available(self.via_peer(s.entry, s.reference, &mut deps, inner?)));
            let Some(proof) = proof else { continue };
            let mut steps = vec![Rewrite {
                entry: s.entry,
                reference: s.reference,
                reverse: false,
                context: s.context,
                args: s.args.to_vec(),
                proof: RewriteProof::Universal(proof),
            }];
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
