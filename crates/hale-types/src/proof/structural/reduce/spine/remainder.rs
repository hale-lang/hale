//! A caller can establish a tighter domain than a private function's
//! declared signature. Look for one carried word initialized at a strict
//! call and reset on every recursive edge. No ambient range assumption.
use super::*;

#[derive(Debug)]
pub struct Remainder<'a> {
    pub member: usize,
    pub worker: usize,
    pub start: Vec<Value>,
    pub path: Vec<Reach>,
    pub order: Vec<usize>,
    pub register: usize,
    pub upper: i64,
    pub dividend: &'a Value,
    pub divisor: i64,
    pub fields: BTreeSet<usize>,
}

#[derive(Default)]
struct Uses<'a> {
    edges: Vec<&'a [Value]>,
    operations: Vec<(&'a Value, i64)>,
}

impl<'a> Uses<'a> {
    fn collect(&mut self, v: &'a Value, worker: usize, fuel: &mut usize) -> Option<()> {
        spend(fuel, 1).ok()?;
        match v {
            Apply(i, xs) | Construct(i, _, xs) => {
                if matches!(v, Apply(..)) && *i == worker {
                    self.edges.push(xs);
                }
                for x in xs {
                    self.collect(x, worker, fuel)?;
                }
            }
            Branch(_, test, a, b) => {
                for x in test.iter().chain([a.as_ref(), b.as_ref()]) {
                    self.collect(x, worker, fuel)?;
                }
            }
            Binary(op, a, b) => {
                if let (Op::Rem, Lit(m)) = (op, &**b) {
                    self.operations.push((a, *m));
                }
                self.collect(a, worker, fuel)?;
                self.collect(b, worker, fuel)?;
            }
            Slot(_) | Lit(_) => {}
        }
        Some(())
    }
}

// Every unmasked variable in the polynomial must denote the same
// carried word. Constructor fields can be arbitrary before masking.
fn operands(
    v: &Value,
    first: usize,
    register: &mut Option<usize>,
    fields: &mut BTreeSet<usize>,
) -> Option<()> {
    match v {
        Slot(i) if (1..first).contains(i) => {
            if register.replace(*i).is_some_and(|prev| prev != *i) {
                return None;
            }
        }
        Lit(_) => {}
        Binary(Op::BitAnd, x, _) => {
            let Slot(i) = **x else { return None };
            if i < first {
                return None;
            }
            fields.insert(i);
        }
        Binary(Op::Add | Op::Mul, x, y) => {
            operands(x, first, register, fields)?;
            operands(y, first, register, fields)?;
        }
        _ => return None,
    }
    Some(())
}

fn infer<'a>(
    ir: &'a Program,
    member: usize,
    body: &Value,
    worker: usize,
    fuel: &mut usize,
) -> Option<Remainder<'a>> {
    let f = &ir.functions[worker];
    let Equations::Cases(rows) = f.equations.as_ref().ok()? else {
        return None;
    };
    let mut uses = Uses::default();
    for v in rows {
        uses.collect(v, worker, fuel)?;
    }
    if uses.edges.is_empty() {
        return None;
    }
    spend(fuel, size(body)).ok()?;
    let (start, path) = caller::strict(body, worker)?;
    if !start.iter().all(|v| matches!(v, Slot(_) | Lit(_))) {
        return None;
    }
    let first = f.inputs.len();
    for (dividend, divisor) in uses.operations {
        let mut register = None;
        let mut fields = BTreeSet::new();
        if divisor <= 0 || operands(dividend, first, &mut register, &mut fields).is_none() {
            continue;
        }
        let Some(register) = register else { continue };
        let Lit(seed @ 0..) = start[register] else {
            continue;
        };
        spend(fuel, uses.edges.len()).ok()?;
        let Some(upper) = uses.edges.iter().try_fold(seed, |hi, args| {
            let Binary(Op::BitAnd, x, mask) = &args[register] else {
                return None;
            };
            let (Slot(_), Lit(k @ 0..)) = (&**x, &**mask) else {
                return None;
            };
            Some(hi.max(*k))
        }) else {
            continue;
        };
        // Use the same checked bounds as the modular fold. A large
        // product or sum must fail before the operation can be shared.
        if !modular::fits(dividend, first, upper, fuel) {
            continue;
        }
        let mut order = Vec::new();
        visit(ir, worker, &mut order, &mut BTreeSet::new()).ok()?;
        return Some(Remainder {
            member,
            worker,
            start,
            path,
            order,
            register,
            upper,
            dividend,
            divisor,
            fields,
        });
    }
    None
}

pub(crate) fn discover(ir: &Program, member: usize) -> Option<Remainder<'_>> {
    let Equations::Return(body) = ir.functions[member].equations.as_ref().ok()? else {
        return None;
    };
    let mut called = BTreeSet::new();
    callees(body, &mut called);
    let mut fuel = NORMALIZATION;
    called
        .into_iter()
        .find_map(|worker| infer(ir, member, body, worker, &mut fuel))
}
