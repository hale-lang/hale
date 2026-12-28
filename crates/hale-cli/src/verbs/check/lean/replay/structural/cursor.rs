//! Induct on the source, for every allowance large enough to cover the
//! real cursor. The decrease and both endpoints are checked per arm.
use super::*;
use hale_types::proof::structural::cursor::CursorProof;

fn names(start: usize, n: usize) -> String {
    (start..start + n).map(|i| format!(" x{i}")).collect()
}

pub(super) fn emit(
    out: &mut String,
    replay: &Replay<'_>,
    i: usize,
    reference: usize,
    defs: &str,
    plan: &CursorProof,
) -> String {
    let (k, s, reader) = (plan.family, plan.spine, plan.reader);
    let (empty, link) = (plan.empty, plan.link);
    let arity = replay.program.families[s].variants[link].1.len();
    let input = term(&plan.cursor);
    writeln!(out, "namespace Cursor{i}").unwrap();
    let mut rules = defs.to_string();
    for (j, (family, lemma)) in plan.observers.iter().enumerate() {
        induction(
            out,
            &format!("invariant{j}"),
            *family,
            lemma,
            "",
            defs,
            replay,
        );
        write!(rules, ", induction_invariant{j}").unwrap();
    }
    let mut arms = String::new();
    for (tag, case) in plan.cases.iter().enumerate() {
        let n = replay.program.families[k].variants[tag].1.len();
        let vars = names(1, n);
        let allowance = names(n + 1, arity);
        let close = routes(out, &format!("cursor_{tag}"), &case.bits, replay.guards);
        let mut local = rules.clone();
        let (hyp, rest, step) = match case.child {
            None => ("", "0".to_string(), String::new()),
            Some(j) => {
                write!(local, ", next").unwrap();
                let tail = n + 1 + plan.tail;
                (
                    " ih",
                    format!("rank (cursor x{j})"),
                    format!("\n      have next := ih x{tail} (Nat.le_of_succ_le_succ enough)\n      unfold cursor at next"),
                )
            }
        };
        let count = case.prefix;
        let finish = close.replace("\n  ", "\n      ");
        writeln!(
            arms,
            "  | c{tag}{vars}{hyp} =>
    have consumed : {rest} + {count} ≤ rank fuel := budget
    have enough : Nat.succ ({rest}) ≤ rank fuel :=
      Nat.le_trans (Nat.add_le_add_left (show 1 ≤ {count} by decide) _) consumed
    cases fuel with
    | c{empty} => exact False.elim (Nat.not_succ_le_zero _ enough)
    | c{link}{allowance} =>{step}
      simp (config := {{ decide := true }}) only [cursor, {local}] <;> try rfl{finish}"
        )
        .unwrap();
    }
    let args = names(0, arity);
    let tail = plan.tail;
    writeln!(
        out,
        "private def rank : D{s} → Nat
  | .c{empty} => 0
  | .c{link}{args} => Nat.succ (rank x{tail})

private def cursor (x0 : D{k}) : D{s} := {input}

theorem consume (x0 : D{k}) (fuel : D{s}) (budget : rank (cursor x0) ≤ rank fuel) :
    f{reader} fuel (cursor x0) = f{reference} x0 := by
  induction x0 generalizing fuel with
{arms}end Cursor{i}"
    )
    .unwrap();
    format!("exact Cursor{i}.consume x0 {input} (Nat.le_refl _)")
}
