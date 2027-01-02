//! Infer sizes from the checked traversal, without charging for copies
//! or treating a machine word as a byte. The induction in replay checks
//! each candidate against the original equations, including helper calls.
use super::{range, spine, ByteOutput, Capacity, Program, Value};
pub use hale_model::proof::structural::{Expansion, Segment};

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

// `Expansion` and `Segment` are model data (`hale_model::proof::structural`); the
// byte bound and the search below stay here.
/// The checked byte bound of one emitted word, if it has one: the Lean
/// emitter asks it of every head and prefix word of a byte expansion.
pub fn expansion_bound(word: &Value) -> Option<range::Bound> {
    range::simple(word)
}

pub(super) fn discover_expansion(p: &Program, member: usize) -> Option<Expansion> {
    let w = spine::framed_writer(p, member)?;
    let cell = Capacity::cell(p, w.middle, &Capacity::tails(p, w.middle)?)?;
    let prefix = pushes(w.prefix, &cell)?;
    let mut arms = Vec::new();
    let (mut suffix, mut stride) = (None, None);
    let mut bytes = prefix.iter().all(|x| expansion_bound(x).is_some());
    for arm in w.arms {
        let (mut heads, next, count) = match arm.terminal {
            Some(end) => (pushes(end.pieces, &cell)?, None, &mut suffix),
            None => (Vec::new(), Some(arm.arguments), &mut stride),
        };
        heads.extend(pushes(arm.pieces, &cell)?);
        if count.replace(heads.len()).is_some_and(|n| n != heads.len()) {
            return None;
        }
        bytes &= heads.iter().all(|x| expansion_bound(x).is_some());
        arms.push(Segment { heads, next });
    }
    Some(Expansion {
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
