//! Executable frame shared by retry and functional observations. The
//! call occurs between two sequences of pure bindings. Its result is
//! saved at the next slot before evaluating the second sequence.
use super::{replay::refinement::word, tuple, ty};
use hale_model::proof::{Adapter, Facts, MethodSource, Term};
use std::collections::BTreeSet;
use std::fmt::Write;

fn locals(xs: &[Term], base: usize) -> String {
    let steps = xs
        .iter()
        .enumerate()
        .map(|(i, x)| format!("⟨⟨{}, by decide⟩, {}⟩", base + i, word(x)))
        .collect::<Vec<_>>();
    format!("[{}]", steps.join(", "))
}

fn emit_one(out: &mut String, id: usize, a: &Adapter) {
    let start = a.frame.len() + a.arguments.len();
    let reply = start + a.before.len();
    let width = reply + 1 + a.after.len();
    let mut slots = vec![];
    for (src, n) in [("p", a.frame.len()), ("a", a.arguments.len())] {
        slots.extend((0..n).map(|i| format!("{src}{}.1", ".2".repeat(i))));
    }
    slots.resize(width, "0".to_owned());
    let args = format!(
        "(p : {}) (a : {})",
        ty(a.frame.len()),
        ty(a.arguments.len())
    );
    let before = locals(&a.before, start);
    let after = locals(&a.after, reply + 1);
    let request = tuple(a.prepare.len(), |i| {
        format!("(HaleIR.eval saved {})", word(&a.prepare[i]))
    });
    let result = word(&a.response);
    let initial = slots.join(", ");
    writeln!(
        out,
        "
def capture_{id} {args} : HaleIR.Inputs {width} :=
  let start : HaleIR.Inputs {width} := fun i => ([{initial}] : List (BitVec 64)).get i
  HaleIR.runWrites {before} start

def request_{id} {args} :=
  let saved := capture_{id} p a
  {request}

def resume_{id} {args} (v : BitVec 64) : BitVec 64 :=
  let saved := capture_{id} p a
  let resumed := HaleIR.write ⟨⟨{reply}, by decide⟩, .lit v⟩ saved
  let finish := HaleIR.runWrites {after} resumed
  HaleIR.eval finish {result}"
    )
    .unwrap();
    if let Some(fallback) = &a.fallback {
        let other = word(fallback);
        writeln!(
            out,
            "
def adapt_{id} {args} (r : Except String (Option (BitVec 64))) : Option (BitVec 64) :=
  match r with
  | .ok x => x.map (resume_{id} p a)
  | .error _ => some (resume_{id} p a (HaleIR.eval (capture_{id} p a) {other}))"
        )
        .unwrap();
    }
}

pub(super) fn emit(out: &mut String, facts: &Facts) {
    out.push_str(include_str!(
        "../../../../../../../lean/Verification/Writes.lean"
    ));
    let mut done = BTreeSet::new();
    for (id, step) in &facts.adapters {
        if let Ok(a) = step {
            emit_one(out, id.index(), a);
            done.insert(*id);
        }
    }
    for (id, method) in &facts.subjects {
        if let Ok(m) = method {
            if let MethodSource::Call(a) = &m.program {
                if done.insert(*id) {
                    emit_one(out, id.index(), a);
                }
            }
        }
    }
}
