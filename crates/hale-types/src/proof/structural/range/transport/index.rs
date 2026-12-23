//! Check positional premises on the actual call, including indexed
//! recursion and the length of caller-supplied collections.
use super::{indexed, Arm, Fact, Need, Search, Sort, Value};

impl<'a> Search<'a> {
    pub(super) fn input(&mut self, frame: &Arm<'a>, i: usize, want: Need) -> Option<Fact> {
        let id = frame.owner;
        if want == Need::Nonnegative && self.needs.contracts.cursor(self.ir, id, i, frame.tag)? {
            self.needs.demand(id, i, Need::Position)?;
            Some(Fact::Current(i))
        } else {
            self.needs.demand(id, i, want)?;
            Some(Fact::Input(i))
        }
    }

    fn size(&mut self, frame: &mut Arm<'a>, v: &'a Value) -> Option<Fact> {
        match v {
            Value::Slot(j) if *j < self.ir.functions[frame.owner].inputs.len() => {
                self.input(frame, *j, Need::Length)
            }
            Value::Apply(i, args) => {
                self.needs.contracts.limit(self.ir, *i)?;
                let small = self.fact(frame, &args[1], Sort::Word, Need::Nonnegative)?;
                Some(Fact::Take(small.into()))
            }
            _ => None,
        }
    }

    pub(super) fn premise(
        &mut self,
        frame: &mut Arm<'a>,
        dest: usize,
        args: &'a [Value],
        j: usize,
    ) -> Option<Fact> {
        let kind = self.needs.contracts.inputs[&(dest, j)];
        let f = &self.ir.functions[dest];
        match kind {
            Need::Length => self.size(frame, &args[j]),
            Need::Position if dest == frame.owner => {
                let Sort::Data(k) = f.inputs[0] else {
                    return None;
                };
                let tail = self.needs.contracts.counts[&k][frame.tag?]?;
                if args[0] != Value::Slot(f.inputs.len() + tail) || !indexed::increment(&args[j], j)
                {
                    return None;
                }
                Some(Fact::Advance(j))
            }
            Need::Position => {
                if args[j] != Value::Lit(0) {
                    return None;
                }
                Some(Fact::Start(self.size(frame, &args[0])?.into()))
            }
            _ => self.fact(frame, &args[j], f.inputs[j], kind),
        }
    }
}
