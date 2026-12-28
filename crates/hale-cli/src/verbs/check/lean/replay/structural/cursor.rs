//! Induct on the source, for every allowance large enough to cover the
//! real cursor. The decrease and both endpoints are checked per arm.
use super::*;
use hale_types::proof::structural::cursor::CursorProof;

fn names(start: usize, n: usize) -> String {
    (start..start + n).map(|i| format!(" x{i}")).collect()
}

// Only producer conditionals can require a propositional reduction of
// the cursor length. Follow helper calls too, visiting each body once.
fn conditional(replay: &Replay<'_>, v: &Value, seen: &mut BTreeSet<usize>) -> bool {
    match v {
        Value::Branch(..) => true,
        Value::Apply(i, args) => {
            args.iter().any(|x| conditional(replay, x, seen))
                || (seen.insert(*i)
                    && match &replay.program.functions[*i].equations {
                        Ok(Equations::Return(x)) => conditional(replay, x, seen),
                        Ok(Equations::Cases(rows)) => {
                            rows.iter().any(|x| conditional(replay, x, seen))
                        }
                        Err(_) => false,
                    })
        }
        Value::Construct(_, _, xs) => xs.iter().any(|x| conditional(replay, x, seen)),
        Value::Binary(_, a, b) => conditional(replay, a, seen) || conditional(replay, b, seen),
        Value::Lit(_) | Value::Slot(_) => false,
    }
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
    // An if with identical arms need not reduce definitionally on a
    // symbolic field. Simplify the actual producer in the premise and
    // still require the resulting rank inequality to match exactly.
    let budget = if conditional(replay, &plan.cursor, &mut BTreeSet::new()) {
        format!(
            "by
      first
      | exact budget
      | simp (config := {{ decide := true }}) only [cursor, {rules}] at budget
        exact budget"
        )
    } else {
        "budget".to_owned()
    };
    let mut arms = String::new();
    for (tag, case) in plan.cases.iter().enumerate() {
        let n = replay.program.families[k].variants[tag].1.len();
        let vars = names(1, n);
        let close = routes(out, &format!("cursor_{tag}"), &case.bits, replay.guards);
        let mut local = rules.clone();
        if let Some((_, rule)) = &case.prefix_rule {
            writeln!(
                out,
                "private theorem prefix_{tag} (x0 : D{s}) : {} = {} := by cbv",
                term(&rule.left),
                term(&rule.right)
            )
            .unwrap();
        }
        let (hyp, rest) = match case.child {
            None => ("", "0".to_string()),
            Some(j) => {
                write!(local, ", next").unwrap();
                (" ih", format!("rank (cursor x{j})"))
            }
        };
        let count = case.prefix;
        let steps = case.steps;
        let needed = if steps == 1 {
            format!("Nat.succ ({rest})")
        } else {
            format!("{rest} + {steps}")
        };
        write!(
            arms,
            "  | c{tag}{vars}{hyp} =>
    have consumed : {rest} + {count} ≤ rank fuel := {budget}
    have enough : {needed} ≤ rank fuel :=
      Nat.le_trans (Nat.add_le_add_left (show {steps} ≤ {count} by decide) _) consumed"
        )
        .unwrap();
        // Split the actual allowance. Each link spends one unit of
        // the same inequality, without constraining the payload.
        let mut indent = "    ".to_string();
        let mut tail = "fuel".to_string();
        for offset in 0..steps {
            let first = n + 1 + offset * arity;
            let allowance = names(first, arity);
            if offset > 0 {
                write!(
                    arms,
                    "\n{indent}have enough := Nat.le_of_succ_le_succ enough"
                )
                .unwrap();
            }
            write!(
                arms,
                "
{indent}cases {tail} with
{indent}| c{empty} => exact False.elim (Nat.not_succ_le_zero _ enough)
{indent}| c{link}{allowance} =>"
            )
            .unwrap();
            tail = format!("x{}", first + plan.tail);
            indent.push_str("  ");
        }
        if case.child.is_some() {
            write!(arms, "\n{indent}have next := ih {tail} (Nat.le_of_succ_le_succ enough)\n{indent}unfold cursor at next").unwrap();
        }
        if case.closed {
            writeln!(arms, "\n{indent}cbv").unwrap();
            continue;
        }
        if let Some((step, _)) = &case.prefix_rule {
            // Expose the producer alone, then a single reader step.
            // Match the entire prefix on the actual remaining input
            // before simplification can expand the helper body.
            write!(
                arms,
                "
{indent}conv => lhs; arg 2; simp (config := {{ decide := true }}) only [cursor, {rules}]"
            )
            .unwrap();
            if *step > 1 {
                // Between iterations simplify the call arguments, keeping
                // the next reader at its original head until the subcall
                // can be rewritten on the exact remaining suffix.
                let blocked = def_rule(replay.program, reader);
                let before = rules
                    .split(", ")
                    .filter(|item| !blocked.split(", ").any(|rule| rule == *item))
                    .collect::<Vec<_>>()
                    .join(", ");
                for _ in 1..*step {
                    write!(arms, "\n{indent}rw [f{reader}]\n{indent}simp (config := {{ decide := true }}) only [cursor, {before}]").unwrap();
                }
            }
            write!(
                arms,
                "\n{indent}rw [f{reader}]\n{indent}simp only [prefix_{tag}]"
            )
            .unwrap();
        }
        let finish = close.replace("\n  ", &format!("\n{indent}"));
        writeln!(arms, "\n{indent}simp (config := {{ decide := true }}) only [cursor, {local}] <;> try rfl{finish}").unwrap();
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
