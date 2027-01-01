//! Bit-level certificates as data. A `Window` names a shared finite
//! expression two terms agree on once its masked source is enumerated;
//! the search that finds one (`hale_types::proof::bits`) stays outside
//! this crate.
use super::Term;

/// Exhaustive checking over a shared finite expression. Replaying the
/// substitution must recover both original terms, including their tests.
#[derive(Debug)]
pub struct Window {
    pub source: Term,
    pub mask: i64,
    pub left: Term,
    pub right: Term,
}
