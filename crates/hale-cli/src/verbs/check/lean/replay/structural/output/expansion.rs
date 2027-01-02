//! Recheck the uniform size by induction on the projected writer itself.
//! A copy preserves the entire value. Only a constructor changes its span.
use super::super::{literal, term, Proof, Value};
use hale_model::proof::structural::Expansion;
use hale_types::proof::structural::expansion_bound;
use std::fmt::Write;

fn byte_proof(heads: &[Value], tail: &str) -> String {
    let mut proof = tail.to_owned();
    for head in heads {
        let b = expansion_bound(head).expect("checked byte producer");
        let exact = super::range::bound(&b, head);
        proof = format!("(consExact (x := {}) {exact} {proof})", term(head));
    }
    proof
}

fn properties(call: &str, size: &str, bytes: bool) -> String {
    let mut r = format!("span ({call}) = {size}");
    if bytes {
        write!(r, " ∧ Exact (words ({call}))").unwrap();
    }
    r
}

pub(super) fn emit(out: &mut String, n: u32, p: &Proof<'_>, ns: &str, w: &Expansion) {
    let k = p.family;
    let j = w.output;
    let tag = w.cell.tag;
    writeln!(
        out,
        "namespace {ns}
def inputSpan : D{k} → Nat"
    )
    .unwrap();
    for (t, arm) in w.arms.iter().enumerate() {
        if arm.next.is_some() {
            writeln!(out, "  | .c{t} _ xs => inputSpan xs + 1").unwrap();
        } else {
            writeln!(out, "  | .c{t} => 0").unwrap();
        }
    }
    writeln!(
        out,
        "def span : D{j} → Nat
  | .c{tag} _ xs => span xs + 1
  | _ => 0
end {ns}"
    )
    .unwrap();
    super::view(out, ns, j, &w.cell);
    let worker = w.worker;
    let i = w.member;
    let reference = p.spec.1;
    let vars = w
        .fixed
        .iter()
        .enumerate()
        .filter_map(|(i, keep)| (!*keep).then_some(i))
        .collect::<Vec<_>>();
    let names = vars
        .iter()
        .map(|r| format!(" x{}", r + 1))
        .collect::<String>();
    let (bind, generalize) = if names.is_empty() {
        (String::new(), String::new())
    } else {
        (
            format!(" ({} : BitVec 64)", names.trim()),
            format!(" generalizing{names}"),
        )
    };
    let mut registers = w.initial.iter().map(|x| literal(*x)).collect::<Vec<_>>();
    let initial = registers.join(" ");
    let init = vars
        .iter()
        .map(|&r| format!(" {}", registers[r]))
        .collect::<String>();
    for &r in &vars {
        registers[r] = format!("x{}", r + 1);
    }
    let call = format!("f{worker} x {}", registers.join(" "));
    let stride = w.stride;
    let suffix = w.suffix;
    let size = format!("inputSpan x * {stride} + {}", w.overhead());
    let body = properties(
        &call,
        &format!("inputSpan x * {stride} + {suffix}"),
        w.bytes,
    );
    let payload = w.initial.len() + 1;
    writeln!(
        out,
        "namespace {ns}
open HaleIR.Structural.Output
theorem writerSpan (x : D{k}){bind} : {body} := by
  induction x{generalize} with"
    )
    .unwrap();
    for (t, arm) in w.arms.iter().enumerate() {
        if let Some(next) = &arm.next {
            let args = vars
                .iter()
                .map(|&r| format!(" {}", term(&next[r])))
                .collect::<String>();
            let next = next.iter().map(term).collect::<Vec<_>>().join(" ");
            writeln!(out, "  | c{t} x{payload} xs ih =>").unwrap();
            if w.bytes {
                writeln!(
                    out,
                    "    obtain ⟨len, fits⟩ := ih{args}
    refine ⟨?_, {}⟩",
                    byte_proof(&arm.heads, "fits")
                )
                .unwrap();
            } else {
                writeln!(out, "    have len := ih{args}").unwrap();
            }
            writeln!(out,"    change span (f{worker} xs {next}) + {stride} = (inputSpan xs + 1) * {stride} + {suffix}
    rw [len, Nat.add_mul, Nat.one_mul, Nat.add_right_comm]").unwrap();
        } else if w.bytes {
            writeln!(
                out,
                "  | c{t} => exact ⟨rfl, {}⟩",
                byte_proof(&arm.heads, "nilExact")
            )
            .unwrap();
        } else {
            writeln!(out, "  | c{t} => rfl").unwrap();
        }
    }
    let prop = properties(&format!("f{i} x"), &size, w.bytes);
    writeln!(out, "theorem emittedSpan (x : D{k}) : {prop} := by").unwrap();
    let (contract, proof) = if w.bytes {
        writeln!(
            out,
            "  obtain ⟨len, fits⟩ := writerSpan x{init}
  refine ⟨?_, {}⟩",
            byte_proof(&w.prefix, "fits")
        )
        .unwrap();
        ("Ready", "⟨written, fits⟩")
    } else {
        writeln!(out, "  have len := writerSpan x{init}").unwrap();
        ("Provides", "written")
    };
    writeln!(
        out,
        "  change span (f{worker} x {initial}) + {} = {size}
  rw [len]
end {ns}
open {ns} HaleIR.Structural.Output in
theorem c_{n}_size (x : {ns}.D{k}) :
    span (f{reference} x) = {size} ∧
    {contract} source (.r{i} x) stream (f{reference} x) ({size}) := by
  rw [← returns_{i} x trivial]",
        w.prefix.len()
    )
    .unwrap();
    if w.bytes {
        writeln!(out, "  obtain ⟨len, fits⟩ := emittedSpan x").unwrap();
    } else {
        writeln!(out, "  have len := emittedSpan x").unwrap();
    }
    writeln!(
        out,
        "  have written := provides (v := stream) (run_{i} x) rfl (Nat.le_of_eq len)
  exact ⟨len, {proof}⟩"
    )
    .unwrap();
}
