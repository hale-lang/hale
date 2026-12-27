//! A strict use of a proved reader inside an ordinary source expression.
//! The outer layers are calls in tail position. The innermost layer can
//! also consume the result. Record evaluated predecessors for Makes.
use super::*;

pub struct ReaderUse {
    /// Outermost caller first. Every index belongs to this projection.
    pub path: Vec<usize>,
    pub arguments: Vec<Value>,
    /// The reader's result replaces the first slot after the caller inputs.
    pub context: Value,
    pub steps: Vec<Reach>,
}

#[derive(Clone, Debug)]
pub enum Reach {
    Inside,
    First,
    Next(Value),
}

/// A single call in a projected return expression, in the caller's
/// argument scope. Two occurrences can have the same function and inputs
/// but different evaluation steps.
#[derive(Debug)]
pub struct StrictCall<'a> {
    pub function: usize,
    pub arguments: &'a [Value],
    pub steps: Vec<Reach>,
}

/// Select an occurrence in a checked equation by its argument positions.
/// An empty path selects the return call. Each descent evaluates earlier
/// arguments before entering the chosen one. Never pick a branch, cross
/// into a callee's body, or infer that this is the only use of a result.
///
/// Replay the steps against the enclosing projection's execution proofs.
/// `Makes` witnesses reachability, not a count of linked invocations.
pub fn strict_call<'a>(p: &'a Program, caller: usize, path: &[usize]) -> Option<StrictCall<'a>> {
    let Equations::Return(body) = p.functions.get(caller)?.equations.as_ref().ok()? else {
        return None;
    };
    let mut value = body;
    let mut steps = vec![Reach::Inside];
    let mut positions = path.iter();
    loop {
        let Apply(function, arguments) = value else {
            return None;
        };
        let callee = p.functions.get(*function)?;
        if callee.equations.is_err() || arguments.len() != callee.inputs.len() {
            return None;
        }
        let Some(&j) = positions.next() else {
            steps.extend(arguments.iter().cloned().map(Reach::Next));
            return Some(StrictCall {
                function: *function,
                arguments,
                steps,
            });
        };
        value = arguments.get(j)?;
        steps.extend(arguments[..j].iter().cloned().map(Reach::Next));
        steps.push(Reach::First);
    }
}

// No choice of an arm under unknown inputs. A recursive walk, a second
// use or an ambiguous path leaves this observation open.
fn locate(v: &Value, member: usize, hits: &mut usize) -> Option<()> {
    match v {
        Slot(_) | Lit(_) => (),
        Apply(i, args) => {
            *hits += usize::from(*i == member);
            for arg in args {
                locate(arg, member, hits)?;
            }
        }
        _ => return None,
    }
    Some(())
}

fn replace(
    value: &mut Value,
    member: usize,
    hole: usize,
    steps: &mut Vec<Reach>,
) -> Option<Vec<Value>> {
    let Apply(i, args) = value else { return None };
    if *i == member {
        let actual = std::mem::take(args);
        *value = Slot(hole);
        steps.extend(actual.iter().cloned().map(Reach::Next));
        return Some(actual);
    }
    for arg in args {
        let mut hits = 0;
        locate(arg, member, &mut hits)?;
        if hits == 1 {
            steps.push(Reach::First);
            return replace(arg, member, hole, steps);
        }
        steps.push(Reach::Next(arg.clone()));
    }
    None
}

/// Evidence for one immediate call site. The surrounding expression
/// must be strict and the invocation must be unambiguous.
pub(super) fn strict(body: &Value, worker: usize) -> Option<(Vec<Value>, Vec<Reach>)> {
    let mut hits = 0;
    locate(body, worker, &mut hits)?;
    if hits != 1 {
        return None;
    }
    let mut steps = vec![Reach::Inside];
    let args = replace(&mut body.clone(), worker, 0, &mut steps)?;
    Some((args, steps))
}

impl ReaderUse {
    /// Reuse the enclosing calls, then evaluate every argument of the
    /// consumer in its own frame. Substituted arguments can have a
    /// different evaluation trace from the local parameter they fill.
    pub fn consumer_steps(&self, p: &Program, member: usize, worker: usize) -> Option<Vec<Reach>> {
        let Equations::Return(body) = p.functions[*self.path.last()?].equations.as_ref().ok()?
        else {
            return None;
        };
        let (args, tail) = strict(body, worker)?;
        if !matches!(args.first(), Some(Apply(i, _)) if *i == member) {
            return None;
        }
        let frame = self
            .steps
            .iter()
            .rposition(|r| matches!(r, Reach::Inside))?;
        Some(self.steps[..frame].iter().cloned().chain(tail).collect())
    }
}

fn route(
    p: &Proof<'_>,
    member: usize,
    caller: usize,
    scope: &BTreeSet<usize>,
    budget: usize,
    fuel: &mut usize,
) -> Option<ReaderUse> {
    let functions = &p.program.functions;
    let f = &functions[caller];
    if f.result != functions[member].result
        || !matches!(f.inputs.first(), Some(Sort::Data(_)))
        || caller == member
        || caller == p.spec.1
    {
        return None;
    }
    let mut path = Vec::new();
    let mut steps = Vec::new();
    let mut current = caller;
    let mut inputs: Vec<_> = (0..f.inputs.len()).map(Slot).collect();
    while path.len() < CONTEXT && scope.contains(&current) && !path.contains(&current) {
        let Equations::Return(body) = functions[current].equations.as_ref().ok()? else {
            return None;
        };
        path.push(current);
        steps.push(Reach::Inside);
        let mut hits = 0;
        locate(body, member, &mut hits)?;
        // An inner argument slot evaluates by return, even when its
        // supplied value came from another call in an outer frame.
        spend(fuel, size(body)).ok()?;
        let mut context = body.clone();
        if hits == 1 {
            let args = replace(&mut context, member, inputs.len(), &mut steps)?;
            let arguments = args
                .iter()
                .map(|v| bind_with(Reduction::Conversion, v, &inputs, fuel).ok())
                .collect::<Option<Vec<_>>>()?;
            inputs.push(Slot(f.inputs.len()));
            let observed = bind_with(Reduction::Conversion, &context, &inputs, fuel).ok()?;
            let Slot(room) = arguments.get(budget)? else {
                return None;
            };
            if f.inputs.get(*room) != Some(&Sort::Word)
                || !matches!(arguments.first(), Some(Apply(..)))
            {
                return None;
            }
            return Some(ReaderUse {
                path,
                arguments,
                context: observed,
                steps,
            });
        }
        let Apply(next, args) = context else {
            return None;
        };
        if hits != 0 || next == member || next == p.spec.1 {
            return None;
        }
        steps.extend(args.iter().cloned().map(Reach::Next));
        inputs = args
            .iter()
            .map(|v| bind_with(Reduction::Conversion, v, &inputs, fuel).ok())
            .collect::<Option<Vec<_>>>()?;
        current = next;
    }
    None
}

pub fn reader_uses(p: &Proof<'_>, member: usize, order: &[usize]) -> Vec<ReaderUse> {
    let Some(bound) = &p.capacity else {
        return vec![];
    };
    let scope = order.iter().copied().collect();
    let mut fuel = NORMALIZATION;
    order
        .iter()
        .rev()
        .filter_map(|&i| route(p, member, i, &scope, bound.budget, &mut fuel))
        .take(CONTEXT)
        .collect()
}
