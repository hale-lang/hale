//! Replay a structural bound on the number of iterations. Only links
//! in the selected spine count, even under other constructors.
use super::*;
use hale_model::proof::structural::{Limit, Supply};
use hale_types::proof::structural::supply::tracked;

fn limit(out: &mut String, plan: &Limit, indent: &str) {
    match plan {
        Limit::Zero => writeln!(out, "{indent}exact Nat.zero_le _").unwrap(),
        Limit::Given(i) => writeln!(out, "{indent}exact h{i}").unwrap(),
        Limit::Either(a, b) => {
            writeln!(out, "{indent}apply choice").unwrap();
            limit(out, a, indent);
            limit(out, b, indent);
        }
        Limit::Call(i, args) | Limit::Child(i, args) => {
            let name = if matches!(plan, Limit::Call(..)) {
                "bound"
            } else {
                "ih"
            };
            writeln!(out, "{indent}apply {name}{i}").unwrap();
            for arg in args {
                limit(out, arg, indent);
            }
        }
    }
}

fn names(prefix: &str, start: usize, end: usize) -> String {
    (start..end).map(|i| format!(" {prefix}{i}")).collect()
}

fn summaries(out: &mut String, replay: &Replay<'_>, s: &Supply) {
    for (&k, tags) in &s.spans {
        writeln!(out, "private def rank{k} : D{k} → Nat").unwrap();
        for (tag, &field) in tags.iter().enumerate() {
            let fields = &replay.program.families[k].variants[tag].1;
            let args = names("x", 0, fields.len());
            let size = match field {
                None => "0".to_string(),
                Some((j, ty)) if k == s.spine => format!("Nat.succ (rank{ty} x{j})"),
                Some((j, ty)) => format!("rank{ty} x{j}"),
            };
            writeln!(out, "  | .c{tag}{args} => {size}").unwrap();
        }
    }
    out.push_str(
        "private theorem choice {A : Type} {m : A → Nat} {n : Nat}
    {p : Prop} [Decidable p] {x y : A} (a : m x ≤ n) (b : m y ≤ n) :
    m (if p then x else y) ≤ n := by split <;> assumption\n",
    );
    for (i, arms) in &s.summaries {
        let f = &replay.program.functions[*i];
        let k = tracked(&s.spans, f.result).unwrap();
        let arity = f.inputs.len();
        let mut vars = String::new();
        let mut hypotheses = String::new();
        for (j, &ty) in f.inputs.iter().enumerate() {
            write!(vars, " (x{j} : {})", sort(ty)).unwrap();
            if let Some(t) = tracked(&s.spans, ty) {
                write!(hypotheses, " (h{j} : rank{t} x{j} ≤ n)").unwrap();
            }
        }
        let args = names("x", 0, arity);
        writeln!(
            out,
            "private theorem bound{i}{vars} (n : Nat){hypotheses} :
    rank{k} (f{i}{args}) ≤ n := by"
        )
        .unwrap();
        if matches!(f.equations, Ok(Equations::Return(_))) {
            writeln!(out, "  unfold f{i}").unwrap();
            limit(out, &arms[0], "  ");
            continue;
        }
        let Sort::Data(input) = f.inputs[0] else {
            unreachable!()
        };
        let params = names("x", 1, arity);
        writeln!(out, "  induction x0 generalizing{params} n with").unwrap();
        let rows = &replay.program.families[input].variants;
        for (tag, (proof, (_, fields))) in arms.iter().zip(rows).enumerate() {
            let xs = names("x", arity, arity + fields.len());
            let mut hypotheses = String::new();
            for (j, &ty) in fields.iter().enumerate() {
                if ty == Sort::Data(input) {
                    write!(hypotheses, " ih{}", arity + j).unwrap();
                }
            }
            writeln!(
                out,
                "  | c{tag}{xs}{hypotheses} =>\n    rw [f{i}.eq_{}]",
                tag + 1
            )
            .unwrap();
            if let Some(Some((j, ty))) = s.spans.get(&input).map(|tags| tags[tag]) {
                let index = j + arity;
                let bound = if input == s.spine {
                    "Nat.le_of_succ_le h0"
                } else {
                    "h0"
                };
                writeln!(out, "    have h{index} : rank{ty} x{index} ≤ n := {bound}").unwrap();
            }
            limit(out, proof, "    ");
        }
    }
}

pub(super) fn emit(out: &mut String, replay: &Replay<'_>, i: usize, plan: &Supply) -> String {
    writeln!(out, "namespace Supply{i}").unwrap();
    summaries(out, replay, plan);
    let (k, fold, add) = (plan.spine, plan.fold, plan.extension);
    let (empty, link) = (plan.empty, plan.link);
    let arity = replay.program.families[k].variants[link].1.len();
    let fields = names("x", 2, 2 + arity);
    let first = names("a", 2, 2 + arity);
    let second = names("b", 2, 2 + arity);
    let tail = plan.tail + 2;
    let eqn = link + 1;
    let next = term(&plan.advance);
    let exposed = term(&plan.exposed);
    writeln!(
        out,
        "private theorem extend (xs more : D{k}) :
    rank{k} xs ≤ rank{k} (f{add} xs more) := by
  induction xs with
  | c{empty} => exact Nat.zero_le _
  | c{link}{fields} ih => exact Nat.succ_le_succ ih

private theorem stop (budget : D{k}) :
    f{fold} budget .c{empty} = f{fold} .c{empty} .c{empty} := by
  cases budget <;> rfl

theorem sufficient (a xs b : D{k}) (ha : rank{k} xs ≤ rank{k} a) (hb : rank{k} xs ≤ rank{k} b) :
    f{fold} a xs = f{fold} b xs := by
  induction a generalizing xs b with
  | c{empty} =>
    cases xs with
    | c{empty} => exact (stop b).symm
    | c{link}{fields} => exact False.elim (Nat.not_succ_le_zero _ ha)
  | c{link}{first} ih =>
    cases xs with
    | c{empty} => exact (stop _).trans (stop b).symm
    | c{link}{fields} =>
      cases b with
      | c{empty} => exact False.elim (Nat.not_succ_le_zero _ hb)
      | c{link}{second} =>
        have decrease : rank{k} {next} ≤ rank{k} x{tail} := by
          change rank{k} {exposed} ≤ rank{k} x{tail}
          have h{tail} := Nat.le_refl (rank{k} x{tail})"
    )
    .unwrap();
    limit(out, &plan.step, "          ");
    writeln!(
        out,
        "        have step := ih {next} b{tail}
          (Nat.le_trans decrease (Nat.le_of_succ_le_succ ha))
          (Nat.le_trans decrease (Nat.le_of_succ_le_succ hb))
        rw [f{fold}.eq_{eqn}, f{fold}.eq_{eqn}, step]
end Supply{i}"
    )
    .unwrap();
    let t = term(&plan.original);
    let spare = term(&plan.extra);
    format!("exact Supply{i}.sufficient {t} {t} (f{add} {t} {spare}) (Nat.le_refl _) (Supply{i}.extend {t} {spare})")
}
