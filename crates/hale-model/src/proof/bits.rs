//! Bit-level evidence the emitter reads by name: a shared finite
//! expression (`Window`) over which two terms are compared exhaustively.
//! The check that produces it stays with the analyzer (`proof::bits`).
use super::Term;

/// A shared finite expression: `source` masked to `mask` bits is the one
/// variable both `left` and `right` are written over.
#[derive(Debug)]
pub struct Window {
    pub source: Term,
    pub mask: i64,
    pub left: Term,
    pub right: Term,
}
