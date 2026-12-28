//! A case consumer can be passed the result of a conditional producer.
//! Apply checked equations to the actual calls, push the consumer through
//! the conditional once, then check both complete results. No hypothesis
//! about the outcome of the test enters the search.
use super::*;
use reduce::rewrite::{instantiate, same_terms};

type PairId = (usize, usize);

struct Link {
    pair: PairId,
    args: Vec<Value>,
    context: Value,
}

impl<'a> Plan<'a> {
    fn dispatch_pairs(
        &self,
        batch: &Evaluation<'a, '_>,
        select: impl Fn(usize, usize) -> bool,
    ) -> Result<Vec<PairId>, ProofBudget> {
        let pairs = self.matching(batch, |a, b| a != b && select(a, b));
        if pairs.len() > MAX_PAIRS {
            return Err(limit("closure_pairs", MAX_PAIRS, pairs.len()));
        }
        Ok(pairs)
    }

    // Work backwards from the call on this arm. A direct comparison or
    // two consecutive comparisons must cover the same tuple. Conversion
    // verifies the consumer at the other end, including every field.
    fn arm(
        &self,
        batch: &Evaluation<'a, '_>,
        current: &Value,
        expected: &Value,
        work: &mut PeerSearch,
        fuel: &mut usize,
    ) -> Result<Option<Vec<PairId>>, ProofBudget> {
        let ir = self.selection.ir;
        let mut same = |v: &Value| {
            same_terms(ir, std::iter::once((current, v)), fuel)
                .or_else(|e| e.budget().map_or(Ok(false), Err))
        };
        if same(expected)? {
            return Ok(Some(vec![]));
        }
        let Apply(dest, args) = expected else {
            return Ok(None);
        };
        // Filter by conversion on the same bounded normalization allowance.
        // Only a matching call can request a proof expansion. Cap both
        // levels together, even for a heavily shared result.
        let direct = self.dispatch_pairs(batch, |_, b| b == *dest)?;
        for &(a, b) in &direct {
            if !work.pending(a, b) && same(&Apply(a, args.clone()))? {
                work.charge()?;
                return Ok(Some(vec![(a, b)]));
            }
        }
        if direct.is_empty() {
            return Ok(None);
        }
        let prior =
            self.dispatch_pairs(batch, |x, y| x != *dest && direct.contains(&(y, *dest)))?;
        let count = direct.len() + prior.len();
        if count > MAX_PAIRS {
            return Err(limit("closure_pairs", MAX_PAIRS, count));
        }
        for (x, y) in prior {
            if !work.pending(x, y) && !work.pending(y, *dest) && same(&Apply(x, args.clone()))? {
                work.charge()?;
                work.charge()?;
                return Ok(Some(vec![(x, y), (y, *dest)]));
            }
        }
        Ok(None)
    }

    pub(in crate::proof::structural::closure) fn dispatch(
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
        let Some(Apply(p, xs)) = inputs.first() else {
            return Ok(None);
        };
        let Ok(Equations::Return(Branch(op, test, yes, no))) = &ir.functions[spec].equations else {
            return Ok(None);
        };
        let producers = self.dispatch_pairs(batch, |a, b| {
            a == *p
                && ![target, spec].contains(&b)
                && matches!(
                    &ir.functions[b].equations,
                    Ok(Equations::Return(Branch(..)))
                )
        })?;
        if producers.is_empty() {
            return Ok(None);
        }
        let mut consumers = vec![*f];
        consumers.extend(
            self.dispatch_pairs(batch, |a, b| a == *f && ![target, spec].contains(&b))?
                .into_iter()
                .map(|(_, b)| b),
        );
        let hole = caller.inputs.len();
        let mut fuel = reduce::NORMALIZATION;
        for (input, split) in producers {
            let Ok(Equations::Return(body)) = &ir.functions[split].equations else {
                continue;
            };
            let choice = match instantiate(body, xs, &mut fuel) {
                Ok(v) => v,
                Err(e) => return e.budget().map_or(Ok(None), Err),
            };
            let Branch(c, pred, left, right) = &choice else {
                continue;
            };
            if op != c || test != pred {
                continue;
            }
            for &g in &consumers {
                if !matches!(ir.functions[g].equations, Ok(Equations::Cases(_))) {
                    continue;
                }
                work.charge()?;
                let wrap = |v: Value| {
                    let mut args = inputs.clone();
                    args[0] = v;
                    Apply(g, args)
                };
                let a = wrap(left.as_ref().clone());
                let b = wrap(right.as_ref().clone());
                let Some(first) = self.arm(batch, &a, yes, work, &mut fuel)? else {
                    continue;
                };
                let Some(second) = self.arm(batch, &b, no, work, &mut fuel)? else {
                    continue;
                };
                let mut links = vec![];
                if *f != g {
                    links.push(Link {
                        pair: (*f, g),
                        args: inputs.clone(),
                        context: Slot(hole),
                    });
                }
                links.push(Link {
                    pair: (input, split),
                    args: xs.clone(),
                    context: wrap(Slot(hole)),
                });
                let at = links.len();
                for (pairs, arm, ctx) in [
                    (
                        first,
                        yes,
                        Branch(*op, test.clone(), Slot(hole).into(), b.into()),
                    ),
                    (
                        second,
                        no,
                        Branch(*op, test.clone(), yes.clone(), Slot(hole).into()),
                    ),
                ] {
                    if let Apply(_, args) = arm.as_ref() {
                        for pair in pairs {
                            links.push(Link {
                                pair,
                                args: args.clone(),
                                context: ctx.clone(),
                            });
                        }
                    }
                }
                let mut deps = order.clone();
                let mut steps = Vec::new();
                for link in &links {
                    let (entry, reference) = link.pair;
                    if work.pending(entry, reference) {
                        break;
                    }
                    let Some(proof) =
                        self.linked_comparison(Some(batch), entry, reference, &mut deps, work)?
                    else {
                        break;
                    };
                    steps.push(Rewrite {
                        entry,
                        reference,
                        reverse: false,
                        context: link.context.clone(),
                        args: link.args.clone(),
                        proof: RewriteProof::Universal(proof),
                    });
                }
                if steps.len() != links.len() {
                    continue;
                }
                let proof = Derivation::Dispatch {
                    steps,
                    at,
                    call: Box::new(wrap(choice.clone())),
                };
                let uses = 1 + proof.extra_inductions();
                if uses > MAX_USES {
                    return Err(limit("closure_replay_uses", MAX_USES, uses));
                }
                *order = deps;
                return Ok(Some(proof));
            }
        }
        Ok(None)
    }
}
