//! Route one output bit to its input bit or residual Boolean circuit.
//! Only a structural match at all 64 positions proves equality. Lean
//! recomputes the routing from the original typed expressions.
use hale_model::proof::Term;

mod window;
pub use window::{window, Window};
pub(super) use window::{inferred, search, Outcome, CANDIDATES, VALUES};

pub fn certifies(x: &Term, y: &Term) -> bool {
    agrees(x, y) || window(x, y).is_some()
}

#[derive(PartialEq, Eq)]
enum Wire {
    Fixed(bool),
    Input(usize, u8),
    And(Box<Wire>, Box<Wire>),
    Or(Box<Wire>, Box<Wire>),
    Xor(Box<Wire>, Box<Wire>),
}
use Wire::*;

pub(super) fn supported(t: &Term) -> bool {
    match t {
        Term::Lit(_) | Term::Arg(_) => true,
        Term::BitNot(x) => supported(x),
        Term::Shl(x, k) | Term::Shr(x, k) => *k < 64 && supported(x),
        Term::BitAnd(x, y) | Term::BitOr(x, y) | Term::BitXor(x, y) => supported(x) && supported(y),
        _ => false,
    }
}

fn parity(a: Wire, b: Wire) -> Wire {
    if a == b {
        return Fixed(false);
    }
    match (a, b) {
        (Fixed(false), x) | (x, Fixed(false)) => x,
        (x, y) => Xor(x.into(), y.into()),
    }
}

fn route(t: &Term, i: u8) -> Wire {
    if i >= 64 {
        return Fixed(false);
    }
    match t {
        Term::Lit(x) => Fixed(((*x as u64 >> i) & 1) != 0),
        Term::Arg(v) => Input(*v, i),
        Term::Shl(x, k) => i.checked_sub(*k).map_or(Fixed(false), |j| route(x, j)),
        Term::Shr(x, k) => route(x, i + k),
        Term::BitNot(x) => parity(route(x, i), Fixed(true)),
        Term::BitXor(x, y) => parity(route(x, i), route(y, i)),
        Term::BitAnd(x, y) => match (route(x, i), route(y, i)) {
            (Fixed(false), _) | (_, Fixed(false)) => Fixed(false),
            (Fixed(true), v) | (v, Fixed(true)) => v,
            (x, y) => And(x.into(), y.into()),
        },
        Term::BitOr(x, y) => match (route(x, i), route(y, i)) {
            (Fixed(true), _) | (_, Fixed(true)) => Fixed(true),
            (Fixed(false), v) | (v, Fixed(false)) => v,
            (x, y) => Or(x.into(), y.into()),
        },
        _ => unreachable!("checked bit expressions"),
    }
}

const ROUTE_NODES: usize = 512;

/// Whether to emit the general bit-extensionality certificate for this
/// equality. Ordinary arithmetic keeps its own discovery and replay.
pub fn agrees(x: &Term, y: &Term) -> bool {
    x != y
        && x.nodes() + y.nodes() <= ROUTE_NODES
        && supported(x)
        && supported(y)
        && (0..64).all(|i| route(x, i) == route(y, i))
}

/// Return a bit whose values must be opposite. A mere mismatch of
/// circuit shapes is insufficient to prove a comparison false.
pub(super) fn separates(x: &Term, y: &Term) -> Option<u8> {
    if x.nodes() + y.nodes() > 256 || !supported(x) || !supported(y) {
        return None;
    }
    (0..64).find(|&i| {
        route(x, i) == parity(route(y, i), Fixed(true))
            || route(y, i) == parity(route(x, i), Fixed(true))
    })
}
