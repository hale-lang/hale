//! Bound the kernel's live reduction state for large edge slices. The
//! chunk theorems use the very lists emitted by `chunked`. Their conjunction
//! must establish the original `check` or `sliceOk` proposition.
use super::{lean_list, opt, Destination, RunsOperands, CHUNK};
use std::fmt::Write;

const BLOCK: usize = 64;

/// A single declaration can exhaust elaboration heartbeats even when
/// each individual kernel decision fits. Check the exact head and tail
/// of each split separately, leaving the final remainder untruncated.
fn decisions(out: &mut String, part: &str, table: &str, predicate: &str, len: usize) -> String {
    if len <= BLOCK {
        return "(by decide +kernel)".to_string();
    }
    let mut rest = table.to_string();
    let mut proof = String::new();
    let count = len.div_ceil(BLOCK);
    for i in 0..count {
        let last = i + 1 == count;
        let rows = if last {
            rest.clone()
        } else {
            format!("({rest}.take {BLOCK})")
        };
        let name = format!("{part}_block_{i}");
        writeln!(
            out,
            "private theorem {name} : {rows}.all ({predicate}) = true := by decide +kernel"
        )
        .unwrap();
        if last {
            proof.push_str(&name);
        } else {
            write!(proof, "(HaleSlice.split {BLOCK} {name} ").unwrap();
            rest = format!("({rest}.drop {BLOCK})");
        }
    }
    proof + &")".repeat(count - 1)
}

fn all(out: &mut String, table: &str, len: usize, name: &str, predicate: &str) -> String {
    let mut proof = String::new();
    for (i, start) in (0..len).step_by(CHUNK).enumerate() {
        let part = format!("{name}_{i}");
        let rows = format!("{table}_{i}");
        let check = decisions(out, &part, &rows, predicate, (len - start).min(CHUNK));
        writeln!(
            out,
            "private theorem {part} : {rows}.all ({predicate}) = true :=\n  {check}"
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

fn helpers(out: &mut String) {
    out.push_str(
        include_str!("../../../../../../lean/Verification/Slice.lean")
            .strip_prefix("import HaleCore\n")
            .unwrap(),
    );
}

/// Check a reachability certificate over the slice itself. Unlike the later
/// lift to the full graph, this also runs for packages without a derivation.
pub(super) fn certificate(
    out: &mut String,
    first: bool,
    n: u32,
    ro: &RunsOperands,
    edges: usize,
) -> String {
    if first {
        helpers(out);
        out.push_str(
            include_str!("../../../../../../lean/Verification/Closure.lean")
                .strip_prefix("import HaleCore\n")
                .unwrap(),
        );
    }
    let avoid = lean_list(&ro.avoid);
    let during = opt(ro.during);
    let src = ro.s;
    let via = format!("⟨{}, {}⟩", ro.via.0, ro.via.1);
    writeln!(
        out,
        "
namespace Closure_{n}
set_option Elab.async false
private def roots := model_{n}.reachRoots {src} {during} {avoid}
private def members : List Fn := match cert_{n} with | .closure S => S | _ => []"
    )
    .unwrap();
    let included = all(
        out,
        &format!("edges_{n}"),
        edges,
        "included",
        &format!("HaleClosure.included {via} {avoid} roots members"),
    );
    let (lemma, dest) = match &ro.d {
        Destination::Group(d) => ("group", d.to_string()),
        Destination::Effects { atoms, .. } => ("effects", lean_list(atoms)),
    };
    writeln!(
        out,
        "private theorem ok : check claim_{n} model_{n} cert_{n} = true :=
  HaleClosure.{lemma} model_{n} {src} {dest} {via} {avoid} {during} members
    (HaleClosure.closed model_{n} {via} {avoid} roots members {included})
    (by decide +kernel)
end Closure_{n}"
    )
    .unwrap();
    format!("Closure_{n}.ok")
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
        helpers(out);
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
