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
    reverse: bool,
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
    // two comparisons on the same tuple take priority. Conversion verifies
    // the consumer at the other end, including every field.
    fn arm(
        &self,
        batch: &Evaluation<'a, '_>,
        current: &Value,
        expected: &Value,
        context: Value,
        work: &mut PeerSearch,
        fuel: &mut usize,
    ) -> Result<Option<Vec<Link>>, ProofBudget> {
        let ir = self.selection.ir;
        let link = |pair, args: &[Value], reverse| Link {
            pair,
            args: args.to_vec(),
            context: context.clone(),
            reverse,
        };
        let same = |v: &Value, fuel: &mut usize| {
            same_terms(ir, std::iter::once((current, v)), fuel)
                .or_else(|e| e.budget().map_or(Ok(false), Err))
        };
        if same(expected, fuel)? {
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
            if !work.pending(a, b) && same(&Apply(a, args.clone()), fuel)? {
                work.charge()?;
                return Ok(Some(vec![link((a, b), args, false)]));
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
        for &(x, y) in &prior {
            if !work.pending(x, y)
                && !work.pending(y, *dest)
                && same(&Apply(x, args.clone()), fuel)?
            {
                work.charge()?;
                work.charge()?;
                return Ok(Some(vec![
                    link((x, y), args, false),
                    link((y, *dest), args, false),
                ]));
            }
        }
        // An intermediate comparison can be a wrapper around a call on
        // a different tuple. Instantiate the wrapper once, then look for
        // a checked equality on exactly the operands of that inner call.
        // A common result permits a reversed second edge on that tuple.
        let mut calls = Vec::new();
        for &(outer, end) in &direct {
            let Ok(Equations::Return(body @ Apply(..))) = &ir.functions[outer].equations else {
                continue;
            };
            if work.pending(outer, end) {
                continue;
            }
            match instantiate(body, args, fuel) {
                Ok(Apply(inner, actual)) => calls.push((outer, inner, actual)),
                Ok(_) => continue,
                Err(e) => return e.budget().map_or(Ok(None), Err),
            }
        }
        if calls.is_empty() {
            return Ok(None);
        }
        let ends = self.dispatch_pairs(batch, |a, _| calls.iter().any(|(_, f, _)| a == *f))?;
        let starts = self.dispatch_pairs(batch, |a, b| {
            calls
                .iter()
                .any(|(_, f, _)| a != *f && (b == *f || ends.contains(&(*f, b))))
        })?;
        let count = count + starts.len() + ends.len();
        if count > MAX_PAIRS {
            return Err(limit("closure_pairs", MAX_PAIRS, count));
        }
        for (outer, inner, actual) in calls {
            for &(entry, reference) in &starts {
                if entry == inner
                    || work.pending(entry, reference)
                    || (inner != reference
                        && (!ends.contains(&(inner, reference)) || work.pending(inner, reference)))
                    || !same(&Apply(entry, actual.clone()), fuel)?
                {
                    continue;
                }
                work.charge()?;
                let mut chain = vec![link((entry, reference), &actual, false)];
                if inner != reference {
                    work.charge()?;
                    chain.push(link((inner, reference), &actual, true));
                }
                work.charge()?;
                chain.push(link((outer, *dest), args, false));
                return Ok(Some(chain));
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
                let then_ctx = Branch(*op, test.clone(), Slot(hole).into(), b.clone().into());
                let Some(first) = self.arm(batch, &a, yes, then_ctx, work, &mut fuel)? else {
                    continue;
                };
                let else_ctx = Branch(*op, test.clone(), yes.clone(), Slot(hole).into());
                let Some(second) = self.arm(batch, &b, no, else_ctx, work, &mut fuel)? else {
                    continue;
                };
                let mut links = vec![];
                if *f != g {
                    links.push(Link {
                        pair: (*f, g),
                        args: inputs.clone(),
                        context: Slot(hole),
                        reverse: false,
                    });
                }
                links.push(Link {
                    pair: (input, split),
                    args: xs.clone(),
                    context: wrap(Slot(hole)),
                    reverse: false,
                });
                let at = links.len();
                links.extend(first);
                links.extend(second);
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
                        reverse: link.reverse,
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
