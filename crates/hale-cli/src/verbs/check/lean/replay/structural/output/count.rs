//! Recheck the discovered count over arbitrary constructor payloads.
use super::super::{literal, map_count, sort, span, Proof};
use hale_types::proof::structural::{MapCount, MapSize};
use std::fmt::Write;

/// Count all records, regardless of payload. In the aligned case the
/// induction proves all reachable phases together. The offset accounts
/// for earlier cells in the block, including a wrap back to the start.
pub(super) fn emit(out: &mut String, n: u32, p: &Proof<'_>, ns: &str, m: &MapSize) {
    let k = p.family;
    let r = p.spec.1;
    let worker = m.worker;
    let size = map_count(&m.count, "inputSpan x0");
    writeln!(out, "namespace {ns}").unwrap();
    span(out, p, k, &m.input_tails, "inputSpan");
    span(out, p, m.output, &m.output_tails, "span");
    let (invariant, proof) = match &m.count {
        MapCount::Fixed { .. } => (format!("span (f{worker} x0) = {size}"), "mapSpan x0"),
        MapCount::Aligned { phases } => {
            let parts = phases
                .iter()
                .enumerate()
                .map(|(i, &phase)| {
                    let count = map_count(&m.count, &format!("inputSpan x0 + {i}"));
                    format!("span (f{worker} x0 {}) + {i} = {count}", literal(phase))
                })
                .collect::<Vec<_>>();
            (parts.join(" ∧\n    "), "(mapSpan x0).1")
        }
    };
    writeln!(
        out,
        "theorem mapSpan (x0 : D{k}) : {invariant} := by\n  induction x0 with"
    )
    .unwrap();
    for (tag, tail) in m.input_tails.iter().enumerate() {
        let fields = &p.program.families[k].variants[tag].1;
        let bind = (0..fields.len())
            .map(|i| if *tail == Some(i) { " xs" } else { " _" })
            .collect::<String>();
        write!(out, "  | c{tag}{bind}").unwrap();
        match &m.count {
            MapCount::Fixed { stride, suffix } if tail.is_some() => {
                writeln!(
                    out,
                    " ih =>
    change span (f{worker} xs) + {stride} = (inputSpan xs + 1) * {stride} + {suffix}
    rw [ih, Nat.add_mul, Nat.one_mul, Nat.add_right_comm]"
                )
                .unwrap();
            }
            MapCount::Fixed { .. } => writeln!(out, " => rfl").unwrap(),
            MapCount::Aligned { phases } if tail.is_none() => {
                writeln!(out, " => exact ⟨{}⟩", vec!["rfl"; phases.len()].join(", ")).unwrap();
            }
            MapCount::Aligned { phases } => {
                let w = phases.len();
                writeln!(out, " ih =>\n    refine ⟨{}⟩", vec!["?_"; w].join(", ")).unwrap();
                for offset in 0..w {
                    let j = (offset + 1) % w;
                    let next = literal(phases[j]);
                    let path = ".2".repeat(j) + if j + 1 == w { "" } else { ".1" };
                    let bound = map_count(&m.count, &format!("inputSpan xs + 1 + {offset}"));
                    writeln!(
                        out,
                        "    · change span (f{worker} xs {next}) + 1 + {offset} = {bound}
      have child := ih{path}
      clear ih
      omega"
                    )
                    .unwrap();
                }
            }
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
  have size : span (f{r} {args}) = {size} := {proof}
  exact ⟨{}⟩",
        goals.join(" ∧\n    "),
        results.join(",\n    ")
    )
    .unwrap();
}
