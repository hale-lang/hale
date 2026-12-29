//! Discover pairs of prefix codes separated by little-endian fields.
//! Interpret each code path until it leaves the current register loop.
//! Extension bits and the saved first operand stay symbolic. Lean must
//! check each proposed field on the original reader with an arbitrary tail.
use super::*;

#[derive(Debug, PartialEq, Eq)]
pub struct FieldCode {
    pub width: usize,
    pub code: usize,
    pub extra: usize,
    pub base: i64,
}

pub struct TokenCodes {
    pub first: Vec<FieldCode>,
    pub second: Vec<FieldCode>,
    /// Reader arguments after the first field. Slot 0 is the forwarded
    /// control word, slot 1 is the first decoded field.
    pub between: Vec<Value>,
    pub builder: usize,
}

enum Step {
    Read(Vec<Value>),
    Emit(usize, Value),
    Other,
}

struct Reader<'a> {
    ir: &'a Program,
    id: usize,
    arm: &'a Value,
    initial: Vec<Value>,
    varying: [usize; 2],
    fuel: usize,
}

impl Reader<'_> {
    fn step(&mut self, state: &[Value], bit: Value) -> Option<Step> {
        let mut frame = vec![Slot(0)];
        frame.extend_from_slice(state);
        frame.push(bit);
        let tail = Slot(frame.len());
        let mut word = |v| {
            let value = bind(v, &frame, &mut self.fuel).ok()?;
            reduce_with(
                Reduction::Conversion,
                self.ir,
                value,
                None,
                DEPTH,
                &mut self.fuel,
            )
            .ok()
        };
        let mut v = self.arm;
        while let Branch(op, ab, yes, no) = v {
            let (Lit(a), Lit(b)) = (word(&ab[0])?, word(&ab[1])?) else {
                // A terminal may depend on the caller's flag. No code
                // through a symbolic test is included in the book.
                return Some(Step::Other);
            };
            v = if op.holds(a, b) { yes } else { no };
        }
        let Apply(i, args) = v else {
            return Some(Step::Other);
        };
        let mut output = None;
        let args = if *i == self.id {
            args
        } else {
            let [a, b, Apply(next, args)] = args.as_slice() else {
                return Some(Step::Other);
            };
            if *next != self.id || word(a)? != Slot(1) {
                return None;
            }
            output = Some((*i, word(b)?));
            args
        };
        if args.first() != Some(&tail) || args.len() != state.len() + 1 {
            return None;
        }
        let next = args[1..].iter().map(word).collect::<Option<Vec<_>>>()?;
        match output {
            Some((f, d)) => (next == self.initial).then_some(Step::Emit(f, d)),
            None => Some(Step::Read(next)),
        }
    }

    fn paths(&mut self, entry: &[Value]) -> Option<Vec<(usize, usize, usize, Step)>> {
        let mut pending = vec![(0, 0, entry.to_vec())];
        let mut result = Vec::new();
        while let Some((width, prefix, state)) = pending.pop() {
            // Only the finite alphabet is bounded, never the token stream.
            if width >= 16 {
                return None;
            }
            for b in [0, 1] {
                let code = 2 * prefix + b;
                let mut step = self.step(&state, Lit(b as i64))?;
                let extra = match &step {
                    Step::Other => continue,
                    Step::Emit(..) => 0,
                    Step::Read(args) => {
                        if args
                            .iter()
                            .enumerate()
                            .all(|(i, x)| self.varying.contains(&i) || *x == entry[i])
                        {
                            pending.push((width + 1, code, args.clone()));
                            continue;
                        }
                        let Lit(count) = args[self.varying[0]] else {
                            return None;
                        };
                        usize::try_from(count).ok().filter(|&n| n <= 16)?
                    }
                };
                for j in 0..extra {
                    let Step::Read(args) = step else { return None };
                    step = self.step(&args, Slot(j + 2))?;
                }
                result.push((width + 1, code, extra, step));
            }
        }
        result.sort_by_key(|(n, c, ..)| (*n, *c));
        (!result.is_empty()).then_some(result)
    }
}

// Peel the symbolic accumulator in reverse. A sample at zero would
// miss a swapped bit, a wrong multiplier or a skipped input position.
fn field(width: usize, code: usize, extra: usize, mut value: &Value) -> Option<FieldCode> {
    for j in (0..extra).rev() {
        let Binary(Op::Add, prev, term) = value else {
            return None;
        };
        let Binary(Op::Mul, bit, stride) = term.as_ref() else {
            return None;
        };
        if **bit != Slot(j + 2) || **stride != Lit(1 << j) {
            return None;
        }
        value = prev;
    }
    let Lit(base) = value else { return None };
    base.checked_add((1 << extra) - 1)?;
    Some(FieldCode {
        width,
        code,
        extra,
        base: *base,
    })
}

pub fn token_codes(
    ir: &Program,
    reader: usize,
    cell: usize,
    initial: &[i64],
    varying: [usize; 2],
    forwarded: usize,
) -> Option<TokenCodes> {
    let f = ir.functions.get(reader)?;
    let Equations::Cases(arms) = f.equations.as_ref().ok()? else {
        return None;
    };
    if initial.len() + 1 != f.inputs.len()
        || varying[0] == varying[1]
        || varying
            .iter()
            .any(|&i| i >= initial.len() || i == forwarded || initial[i] != 0)
    {
        return None;
    }
    let mut start = initial.iter().copied().map(Lit).collect::<Vec<_>>();
    *start.get_mut(forwarded)? = Slot(0);
    let mut decoder = Reader {
        ir,
        id: reader,
        arm: arms.get(cell)?,
        initial: start.clone(),
        varying,
        fuel: NORMALIZATION,
    };
    let transitions = decoder.paths(&start)?;
    // All first fields reach the same second reader, distinguished
    // only by the saved value. Infer its position, never an ABI slot.
    let Step::Read(entry) = &transitions.first()?.3 else {
        return None;
    };
    let carry = (0..entry.len()).find(|&i| {
        transitions
            .iter()
            .any(|(_, _, _, s)| matches!(s,Step::Read(xs) if xs[i]!=entry[i]))
    })?;
    if varying.contains(&carry) || carry == forwarded {
        return None;
    }
    let mut between = entry.clone();
    between[carry] = Slot(1);
    let mut first = vec![];
    for (width, code, extra, step) in transitions {
        let Step::Read(mut args) = step else {
            return None;
        };
        let value = std::mem::replace(&mut args[carry], Slot(1));
        if args != between {
            return None;
        }
        first.push(field(width, code, extra, &value)?);
    }
    let mut second = vec![];
    let mut builder = None;
    for (width, code, extra, step) in decoder.paths(&between)? {
        let Step::Emit(f, value) = step else {
            return None;
        };
        if builder.replace(f).is_some_and(|old| old != f) {
            return None;
        }
        second.push(field(width, code, extra, &value)?);
    }
    Some(TokenCodes {
        first,
        second,
        between,
        builder: builder?,
    })
}
