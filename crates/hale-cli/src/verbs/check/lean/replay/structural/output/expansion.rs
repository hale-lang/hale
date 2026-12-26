//! Recheck the uniform size by induction on the projected writer itself.
//! A copy preserves the entire value. Only a constructor changes its span.
use super::super::{literal, term, Proof, Value};
use hale_types::proof::structural::Expansion;
use std::fmt::Write;

fn byte_proof(heads: &[Value], tail: &str) -> String {
    let mut proof = tail.to_owned();
    for head in heads {
        let b = Expansion::bound(head).expect("checked byte producer");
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

/// Count records with their actual structural tails. The count never
/// projects out a field or assigns the row a byte layout.
pub(super) fn mapped(
    out: &mut String,
    n: u32,
    p: &Proof<'_>,
    ns: &str,
    m: &hale_types::proof::structural::MapSize,
) {
    use super::super::{sort, span};
    let k = p.family;
    let r = p.spec.1;
    let worker = m.worker;
    let stride = m.stride;
    let base = m.suffix;
    let size = format!("inputSpan x0 * {stride} + {base}");
    writeln!(out, "namespace {ns}").unwrap();
    span(out, p, k, &m.input_tails, "inputSpan");
    span(out, p, m.output, &m.output_tails, "span");
    writeln!(
        out,
        "theorem mapSpan (x0 : D{k}) : span (f{worker} x0) = {size} := by\n  induction x0 with"
    )
    .unwrap();
    for (tag, tail) in m.input_tails.iter().enumerate() {
        let fields = &p.program.families[k].variants[tag].1;
        let bind = (0..fields.len())
            .map(|i| if *tail == Some(i) { " xs" } else { " _" })
            .collect::<String>();
        if tail.is_some() {
            writeln!(
                out,
                "  | c{tag}{bind} ih =>
    change span (f{worker} xs) + {stride} = (inputSpan xs + 1) * {stride} + {base}
    rw [ih, Nat.add_mul, Nat.one_mul, Nat.add_right_comm]"
            )
            .unwrap();
        } else {
            writeln!(out, "  | c{tag}{bind} => rfl").unwrap();
        }
    }
    let inputs = &p.program.functions[r].inputs;
    let bind = inputs
        .iter()
        .enumerate()
        .map(|(j, t)| format!(" (x{j} : {})", sort(*t)))
        .collect::<String>();
    let names = (0..inputs.len())
        .map(|j| format!("x{j}"))
        .collect::<Vec<_>>();
    let args = names.join(" ");
    let tuple = format!("({})", names.join(", "));
    let mut goals = vec![format!("span (f{r} {args}) = {size}")];
    let mut results = vec!["size".to_owned()];
    for (_, i, _) in &p.entries {
        goals.push(format!(
            "(∀ y, Runs source (.call (.r{i} {args})) y → span y = {size})"
        ));
        results.push(format!("(fun y run => (congrArg span ((run.unique (run_{i} {args})).trans (returns_{i} {tuple} trivial))).trans size)"));
    }
    writeln!(
        out,
        "end {ns}
open {ns} HaleIR.Structural in
theorem c_{n}_map_size{bind} :
    {} := by
  have size : span (f{r} {args}) = {size} := mapSpan x0
  exact ⟨{}⟩",
        goals.join(" ∧\n    "),
        results.join(",\n    ")
    )
    .unwrap();
}
