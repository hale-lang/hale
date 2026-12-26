//! Infer sizes from the checked traversal, without charging for copies
//! or treating a machine word as a byte. The induction in replay checks
//! each candidate against the original equations, including helper calls.
use super::{range, spine, ByteOutput, Capacity, Program, Value};

#[derive(Debug)]
pub struct Expansion {
    pub member: usize,
    pub worker: usize,
    pub output: usize,
    pub cell: ByteOutput,
    pub initial: Vec<i64>,
    pub fixed: Vec<bool>,
    pub prefix: Vec<Value>,
    pub arms: Vec<Segment>,
    pub suffix: usize,
    pub stride: usize,
    pub bytes: bool,
}

#[derive(Debug)]
pub struct Segment {
    /// In construction order, from suffix to head.
    pub heads: Vec<Value>,
    /// None for a leaf, otherwise the registers passed with the child.
    pub next: Option<Vec<Value>>,
}

fn pushes(pieces: Vec<spine::Piece>, cell: &ByteOutput) -> Option<Vec<Value>> {
    let mut words = Vec::new();
    for piece in pieces {
        match piece {
            spine::Piece::Push(t, w) if t == cell.tag && cell.tail == 1 => words.push(w),
            spine::Piece::Copy => (),
            _ => return None,
        }
    }
    Some(words)
}

impl Expansion {
    pub fn overhead(&self) -> usize {
        self.prefix.len() + self.suffix
    }

    pub fn bound(word: &Value) -> Option<range::Bound> {
        range::simple(word)
    }

    pub(super) fn discover(p: &Program, member: usize) -> Option<Self> {
        let w = spine::framed_writer(p, member)?;
        let cell = Capacity::cell(p, w.middle, &Capacity::tails(p, w.middle)?)?;
        let prefix = pushes(w.prefix, &cell)?;
        let mut arms = Vec::new();
        let (mut suffix, mut stride) = (None, None);
        let mut bytes = prefix.iter().all(|x| Self::bound(x).is_some());
        for arm in w.arms {
            let (mut heads, next, count) = match arm.terminal {
                Some(end) => (pushes(end.pieces, &cell)?, None, &mut suffix),
                None => (Vec::new(), Some(arm.arguments), &mut stride),
            };
            heads.extend(pushes(arm.pieces, &cell)?);
            if count.replace(heads.len()).is_some_and(|n| n != heads.len()) {
                return None;
            }
            bytes &= heads.iter().all(|x| Self::bound(x).is_some());
            arms.push(Segment { heads, next });
        }
        Some(Self {
            member,
            worker: w.worker,
            output: w.middle,
            cell,
            initial: w.initial,
            fixed: w.fixed,
            prefix,
            arms,
            suffix: suffix?,
            stride: stride?,
            bytes,
        })
    }
}

// Unlike a byte view, this count keeps each recursive row as one
// element regardless of its payload width. It applies to a projection
// of a reference or to the direct recursive reference itself.
#[derive(Debug)]
pub struct MapSize {
    pub worker: usize,
    pub input_tails: Vec<Option<usize>>,
    pub output: usize,
    pub output_tails: Vec<Option<usize>>,
    pub stride: usize,
    pub suffix: usize,
}

impl MapSize {
    pub(super) fn discover(p: &Program, reference: usize) -> Option<Self> {
        use super::{Equations, Sort};
        let f = &p.functions[reference];
        let ([Sort::Data(input), ..], Sort::Data(output)) = (f.inputs.as_slice(), f.result) else {
            return None;
        };
        let worker = match f.equations.as_ref().ok()? {
            Equations::Cases(_) => reference,
            Equations::Return(Value::Apply(i, xs)) if xs == &[Value::Slot(0)] => *i,
            _ => return None,
        };
        let step = &p.functions[worker];
        if step.inputs != [Sort::Data(*input)] || step.result != f.result {
            return None;
        }
        let Equations::Cases(arms) = step.equations.as_ref().ok()? else {
            return None;
        };
        let input_tails = Capacity::tails(p, *input)?;
        let output_tails = Capacity::tails(p, output)?;
        let (mut suffix, mut stride) = (None, None);
        for (&tail, mut value) in input_tails.iter().zip(arms) {
            let mut count = 0;
            let length = loop {
                match value {
                    Value::Construct(family, tag, fields) if *family == output => {
                        if let Some(next) = output_tails[*tag] {
                            count += 1;
                            value = &fields[next];
                        } else if tail.is_none() {
                            break &mut suffix;
                        } else {
                            return None;
                        }
                    }
                    Value::Apply(i, args) if *i == worker && args == &[Value::Slot(1 + tail?)] => {
                        break &mut stride
                    }
                    _ => return None,
                }
            };
            if length.replace(count).is_some_and(|n| n != count) {
                return None;
            }
        }
        let stride = stride?;
        if stride == 0 {
            return None;
        }
        Some(Self {
            worker,
            input_tails,
            output,
            output_tails,
            stride,
            suffix: suffix?,
        })
    }
}
