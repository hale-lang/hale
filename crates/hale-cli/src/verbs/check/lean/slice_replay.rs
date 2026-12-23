//! Bound the kernel's live reduction state for large edge slices. The
//! chunk theorems use the very lists emitted by `chunked`. Their conjunction
//! must prove the original `sliceOk` proposition at the execution lift.
use super::{lean_list, opt, RunsOperands, CHUNK};
use std::fmt::Write;

const BLOCK: usize = 64;

/// One theorem per table definition. Split only the decisions within a
/// definition, leaving the entire last remainder for the final decision.
fn all(out: &mut String, table: &str, len: usize, name: &str, predicate: &str) -> String {
    let mut proof = String::new();
    for (i, start) in (0..len).step_by(CHUNK).enumerate() {
        let part = format!("{name}_{i}");
        let count = (len - start).min(CHUNK).div_ceil(BLOCK);
        let mut check = "(by decide +kernel)".to_string();
        for _ in 1..count {
            check = format!("(HaleSlice.split {BLOCK} (by decide +kernel) {check})");
        }
        writeln!(
            out,
            "private theorem {part} : {table}_{i}.all ({predicate}) = true :=\n  {check}"
        )
        .unwrap();
        proof = if i == 0 {
            part
        } else {
            format!("(HaleSlice.append {proof} {part})")
        };
    }
    proof
}

pub(super) fn emit(
    out: &mut String,
    loaded: &mut bool,
    n: u32,
    ro: &RunsOperands,
    edges: usize,
    full: usize,
) -> String {
    if !*loaded {
        out.push_str(
            include_str!("../../../../../../lean/Verification/Slice.lean")
                .strip_prefix("import HaleCore\n")
                .unwrap(),
        );
        *loaded = true;
    }
    let avoid = lean_list(&ro.avoid);
    let during = opt(ro.during);
    let src = ro.s;
    let via = format!("⟨{}, {}⟩", ro.via.0, ro.via.1);
    // Keep decisions from running concurrently. The option is local to
    // this namespace and leaves the kernel and its limits unchanged.
    writeln!(
        out,
        "
namespace Slice_{n}
set_option Elab.async false
private def roots := full.reachRoots {src} {during} {avoid}
private def members : List Fn := match cert_{n} with | .closure S => S | _ => []"
    )
    .unwrap();
    let sub = all(
        out,
        &format!("edges_{n}"),
        edges,
        "sub",
        "HaleSlice.subset full",
    );
    let kept = all(
        out,
        "edgesAll",
        full,
        "kept",
        &format!("HaleSlice.kept model_{n} roots members"),
    );
    let closed = all(
        out,
        "edgesAll",
        full,
        "closed",
        &format!("HaleSlice.closed {via} {avoid} roots members"),
    );
    writeln!(
        out,
        "private theorem ok : sliceOk model_{n} full {via} {avoid} roots members = true :=
  HaleSlice.checked {sub} {kept} {closed}
end Slice_{n}"
    )
    .unwrap();
    format!("Slice_{n}.ok")
}
