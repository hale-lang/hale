//! Names shared by the proof emitter, linked evidence, and package reader.
use hale_model::proof::structural::{Capacity, MAX_INPUTS};

/// Slot zero carries the structural input. Preserve the original name for
/// argument one and identify every later budget by its public slot.
pub fn theorem_at(ordinal: u64, slot: u64) -> Option<String> {
    match slot {
        1 => Some(format!("c_{ordinal}_capacity")),
        k if (2..MAX_INPUTS as u64).contains(&k) => Some(format!("c_{ordinal}_capacity_arg{k}")),
        _ => None,
    }
}

/// Project the name from the same slot used by the compiler's bound.
///
/// # Panics
///
/// Panics if `bound.budget` is outside `1..MAX_INPUTS`. The compiler
/// checks this range in `discover_capacity` before emitting a bound.
pub fn theorem(bound: &Capacity, ordinal: u32) -> String {
    theorem_at(ordinal.into(), bound.budget as u64)
        .expect("a discovered capacity has a projected word slot")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_public_argument_selects_the_capacity_name() {
        assert_eq!(theorem_at(7, 1).as_deref(), Some("c_7_capacity"));
        assert_eq!(theorem_at(7, 2).as_deref(), Some("c_7_capacity_arg2"));
        assert_eq!(theorem_at(7, 7).as_deref(), Some("c_7_capacity_arg7"));
        for slot in [0, MAX_INPUTS as u64, u64::MAX] {
            assert_eq!(theorem_at(7, slot), None);
        }
    }
}
