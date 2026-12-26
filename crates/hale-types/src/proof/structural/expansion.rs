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
