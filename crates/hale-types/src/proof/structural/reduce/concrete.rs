//! Concrete evaluation of projected constructor equations. Command
//! preflight and terminal induction cases both need the exact result.
//! Neither check is evidence on its own. Lean checks the generated term.
use super::{spend, Equations, Op, Program, Value};
use hale_model::proof::{structural::Command, Compare, ProjectionIssue};
use std::{collections::BTreeMap, rc::Rc};

const CALLS: usize = 2048;
const DEPTH: usize = 256;

// The iterative evaluator can outlast recursive kernel reduction.
// Keep room for the generated equation wrappers and matching inside
// the existing 2048-level Lean profile. This only limits the concrete
// candidate. The ordinary symbolic step remains available.
const MAX_VALUE_DEPTH: usize = 512;
const MAX_CALL_DEPTH: usize = 1024;

/// Check whether a closed command passes its assertions and prints
/// within the command profile. Count every call, including repeats.
pub fn command_succeeds(program: &Program, c: &Command) -> Result<(), String> {
    let mut budget = Budget::Command(CALLS);
    for (a, b) in &c.equalities {
        let mut table = Table::default();
        if table.run(program, a, &mut budget)? != table.run(program, b, &mut budget)? {
            return Err("a source assertion fails, so the command prints no result".into());
        }
    }
    Table::default()
        .run(program, &c.printed, &mut budget)
        .map(drop)
}

// At a terminal constructor there is no recursive hypothesis. Only
// the cursor is known. The payload and tail of the first allowance
// cell remain arbitrary, so do not bind either of them.
pub(super) fn terminal(
    table: &mut Table,
    program: &Program,
    plan: &super::cursor::CursorProof,
    input: &Value,
    expected: &Value,
    fuel: &mut usize,
) -> Option<usize> {
    let Equations::Cases(rows) = program
        .functions
        .get(plan.reader)?
        .equations
        .as_ref()
        .ok()?
    else {
        return None;
    };
    let mut budget = Budget::Reduction(fuel);
    let cursor = table.run(program, input, &mut budget).ok()?;
    // The allowance inequality must use the length of the actual
    // cursor, including cells that will be consumed in a single call.
    let mut prefix = 0;
    let mut rest = cursor;
    loop {
        let Datum::Node {
            family,
            tag,
            fields,
            ..
        } = rest
        else {
            return None;
        };
        if family != plan.spine {
            return None;
        }
        if tag == plan.empty {
            break;
        }
        if tag != plan.link {
            return None;
        }
        budget.charge().ok()?;
        prefix += 1;
        rest = *table.fields[fields].get(plan.tail)?;
    }
    if prefix == 0 {
        return None;
    }
    let argument = [Datum::Missing, cursor];
    let actual = table
        .eval(program, rows.get(plan.link)?, &argument, &mut budget)
        .ok()?;
    let reference = table.run(program, expected, &mut budget).ok()?;
    (actual == reference).then_some(prefix)
}

// If a unary call can read a literal prefix without inspecting the
// rest, record the open equation. Treat the unread input as opaque:
// matching, comparing or computing with it fails. The only way to
// use it in a result is to carry it unchanged.
pub(super) fn prefix(
    table: &mut Table,
    program: &Program,
    plan: &super::cursor::CursorProof,
    function: usize,
    cells: &[&Value],
    fuel: &mut usize,
) -> Option<(super::Lemma, Value)> {
    use Value::*;
    let mut heads = Vec::new();
    let mut suffix = None;
    for &cell in cells {
        let Construct(k, tag, fields) = cell else {
            return None;
        };
        if *k != plan.spine || *tag != plan.link {
            return None;
        }
        spend(fuel, 1 + fields.len()).ok()?;
        if !super::cursor::literal_fields(fields, plan.tail) {
            break;
        }
        if heads.len() >= MAX_VALUE_DEPTH {
            return None;
        }
        suffix = fields.get(plan.tail);
        heads.push(fields);
    }
    let suffix = suffix?;
    let mut input = Slot(0);
    for fields in heads.into_iter().rev() {
        let (before, rest) = fields.split_at(plan.tail);
        let args = before
            .iter()
            .cloned()
            .chain([input])
            .chain(rest[1..].iter().cloned())
            .collect();
        input = Construct(plan.spine, plan.link, args);
    }
    let left = Apply(function, vec![input]);
    let v = table
        .eval(
            program,
            &left,
            &[Datum::Unread],
            &mut Budget::Reduction(fuel),
        )
        .ok()?;
    let right = table.reify(v, fuel)?;
    let replacement = super::bind(&right, std::slice::from_ref(suffix), fuel).ok()?;
    Some((
        super::Lemma {
            left,
            right,
            params: vec![],
            bits: vec![],
            guarded: vec![],
        },
        replacement,
    ))
}

enum Budget<'a> {
    Command(usize),
    Reduction(&'a mut usize),
}

impl Budget<'_> {
    // Each visited expression and cursor link costs one step. The
    // command profile counts calls and active scopes separately.
    fn charge(&mut self) -> Result<(), String> {
        if let Self::Reduction(fuel) = self {
            spend(fuel, 1).map_err(|_| "structural normalization budget exceeded")?;
        }
        Ok(())
    }
}

fn equations(program: &Program, index: usize) -> Result<&Equations, String> {
    let function = program
        .functions
        .get(index)
        .ok_or("missing structural function")?;
    function.equations.as_ref().map_err(|issue| match issue {
        ProjectionIssue::Unsupported(what) => {
            format!("a called function has no equations: {what} is unsupported")
        }
        ProjectionIssue::Limit(what, limit, ..) => {
            format!("a called function has no equations: {what} passes {limit}")
        }
    })
}

// Index children by their entire field vector. Constructor equality
// compares the family, tag and canonical field index in the same
// table. Traversing or dropping a long value needs no Rust recursion.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Datum {
    Missing,
    Unread,
    Word(i64),
    Node {
        family: usize,
        tag: usize,
        fields: usize,
        depth: usize,
    },
}

#[derive(Default)]
pub(super) struct Table {
    fields: Vec<Rc<[Datum]>>,
    cache: BTreeMap<(usize, Vec<Datum>), Datum>,
    ids: BTreeMap<Rc<[Datum]>, usize>,
}

enum Task<'a> {
    Eval(&'a Value),
    Build(usize, usize, usize),
    Call(usize, usize),
    Return(usize, usize),
    Binary(Op),
    Choose(Compare, &'a Value, &'a Value),
}

impl Table {
    fn reify(&self, d: Datum, fuel: &mut usize) -> Option<Value> {
        spend(fuel, 1).ok()?;
        match d {
            Datum::Missing => None,
            Datum::Unread => Some(Value::Slot(0)),
            Datum::Word(x) => Some(Value::Lit(x)),
            Datum::Node {
                family,
                tag,
                fields,
                depth,
            } if depth <= usize::from(super::DEPTH) => {
                let fields = self.fields[fields]
                    .iter()
                    .map(|&x| self.reify(x, fuel))
                    .collect::<Option<_>>()?;
                Some(Value::Construct(family, tag, fields))
            }
            _ => None,
        }
    }

    fn run(
        &mut self,
        program: &Program,
        value: &Value,
        budget: &mut Budget<'_>,
    ) -> Result<Datum, String> {
        self.eval(program, value, &[], budget)
    }

    fn eval(
        &mut self,
        program: &Program,
        value: &Value,
        initial: &[Datum],
        budget: &mut Budget<'_>,
    ) -> Result<Datum, String> {
        use Task::*;
        let mut scopes = vec![initial.to_vec()];
        let mut pending = vec![Eval(value)];
        let mut stack = Vec::<Datum>::new();
        let word = |x: Datum| match x {
            Datum::Word(n) => Ok(n),
            _ => Err("the command computes with a constructor"),
        };
        while let Some(task) = pending.pop() {
            if matches!(task, Eval(_)) {
                budget.charge()?;
            }
            match task {
                Eval(Value::Slot(i)) => match scopes.last().and_then(|frame| frame.get(*i)) {
                    None | Some(Datum::Missing) => {
                        return Err("the command has an open input".into())
                    }
                    Some(d) => stack.push(*d),
                },
                Eval(Value::Lit(n)) => stack.push(Datum::Word(*n)),
                Eval(Value::Binary(op, a, b)) => pending.extend([Binary(*op), Eval(b), Eval(a)]),
                Eval(Value::Branch(op, test, yes, no)) => {
                    pending.extend([Choose(*op, yes, no), Eval(&test[1]), Eval(&test[0])])
                }
                Eval(Value::Construct(k, tag, xs)) => {
                    pending.push(Build(*k, *tag, xs.len()));
                    pending.extend(xs.iter().rev().map(Eval));
                }
                Eval(Value::Apply(i, xs)) => {
                    pending.push(Call(*i, xs.len()));
                    pending.extend(xs.iter().rev().map(Eval));
                }
                Binary(op) => {
                    let b = word(stack.pop().unwrap())?;
                    let a = word(stack.pop().unwrap())?;
                    stack.push(Datum::Word(match op {
                        Op::Add => a.wrapping_add(b),
                        Op::Sub => a.wrapping_sub(b),
                        Op::Mul => a.wrapping_mul(b),
                        Op::Rem if b == 0 => return Err("the command divides by zero".into()),
                        Op::Rem => a.wrapping_rem(b),
                        Op::BitAnd => a & b,
                        Op::BitOr => a | b,
                        Op::BitXor => a ^ b,
                        Op::Shl => a.wrapping_shl(b as u32),
                        Op::Shr => ((a as u64).wrapping_shr(b as u32)) as i64,
                    }));
                }
                Choose(op, yes, no) => {
                    let b = word(stack.pop().unwrap())?;
                    let a = word(stack.pop().unwrap())?;
                    pending.push(Eval(if op.holds(a, b) { yes } else { no }));
                }
                Build(k, tag, n) => {
                    let xs: Rc<[Datum]> = stack.split_off(stack.len() - n).into();
                    let depth = 1 + xs
                        .iter()
                        .filter_map(|d| match d {
                            Datum::Node { depth, .. } => Some(*depth),
                            _ => None,
                        })
                        .max()
                        .unwrap_or(0);
                    if matches!(budget, Budget::Reduction(_)) && depth > MAX_VALUE_DEPTH {
                        return Err("terminal value exceeds the replay depth".into());
                    }
                    let id = self.ids.entry(xs.clone()).or_insert_with(|| {
                        self.fields.push(xs);
                        self.fields.len() - 1
                    });
                    stack.push(Datum::Node {
                        family: k,
                        tag,
                        fields: *id,
                        depth,
                    });
                }
                Call(i, n) => {
                    if let Budget::Command(left) = budget {
                        if *left == 0 || scopes.len() > DEPTH {
                            return Err(format!("the command makes more than {CALLS} calls, or nests them past {DEPTH}"));
                        }
                        *left -= 1;
                    } else if scopes.len() > MAX_CALL_DEPTH {
                        return Err("terminal call exceeds the replay depth".into());
                    }
                    let mut inner = stack.split_off(stack.len() - n);
                    // Reuse only a finished call in this reduction, on
                    // the exact argument vector before destructuring.
                    if let Budget::Reduction(_) = budget {
                        if let Some(d) = self.cache.get(&(i, inner.clone())) {
                            stack.push(*d);
                            continue;
                        }
                    }
                    let body = match equations(program, i)? {
                        Equations::Return(v) => v,
                        Equations::Cases(rows) => {
                            let Some(Datum::Node { tag, fields, .. }) = inner.first().copied()
                            else {
                                return Err("the command matches on a word".into());
                            };
                            inner.extend_from_slice(&self.fields[fields]);
                            rows.get(tag).ok_or("missing constructor equation")?
                        }
                    };
                    scopes.push(inner);
                    pending.extend([Return(i, n), Eval(body)]);
                }
                Return(i, n) => {
                    let mut arg = scopes.pop().unwrap();
                    if let Budget::Reduction(_) = budget {
                        arg.truncate(n);
                        self.cache.insert((i, arg), *stack.last().unwrap());
                    }
                }
            }
        }
        stack.pop().ok_or_else(|| "missing equation result".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hale_model::proof::structural::{Function, Sort};
    use Value::*;

    fn chain(n: usize) -> Program {
        let mut p = Program::default();
        for i in 0..n {
            let body = if i == 0 {
                Slot(0)
            } else {
                Apply(i - 1, vec![Slot(0)])
            };
            p.functions.push(Function {
                name: format!("step{i}"),
                inputs: vec![Sort::Word],
                result: Sort::Word,
                equations: Ok(Equations::Return(body)),
            });
        }
        p
    }

    #[test]
    fn command_counts_repeated_calls_both_operands_and_the_final_print() {
        let p = chain(1);
        let call = Apply(0, vec![Lit(-1)]);
        let mut command = Command {
            equalities: vec![(call.clone(), call.clone()); CALLS / 2],
            printed: Lit(0),
            order: vec![0],
        };
        command_succeeds(&p, &command).unwrap();
        command.printed = call;
        assert!(command_succeeds(&p, &command)
            .unwrap_err()
            .contains("2048 calls"));
    }

    #[test]
    fn command_depth_and_reduction_fuel_are_separate() {
        let p = chain(DEPTH + 1);
        let mut command = Command {
            equalities: vec![],
            printed: Apply(DEPTH - 1, vec![Lit(1)]),
            order: (0..DEPTH).collect(),
        };
        command_succeeds(&p, &command).unwrap();
        command.printed = Apply(DEPTH, vec![Lit(1)]);
        command.order.push(DEPTH);
        assert!(command_succeeds(&p, &command)
            .unwrap_err()
            .contains("past 256"));
        // Each call and its argument, then the identity body.
        let mut fuel = 2 * (DEPTH + 1);
        let run =
            |n: &mut usize| Table::default().run(&p, &command.printed, &mut Budget::Reduction(n));
        assert!(run(&mut fuel).is_err());
        assert_eq!(fuel, 0);
        let mut fuel = 2 * (DEPTH + 1) + 1;
        assert!(matches!(run(&mut fuel), Ok(Datum::Word(1))));
        assert_eq!(fuel, 0);
    }
}
