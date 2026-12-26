//! The structural projection includes a call invariant when the
//! member initializes a carried value and each update resets it on
//! the same input. This adds no linked or closed-command credit.
use super::*;

const LIBRARY: &str =
    include_str!("../../../../../../../../../lean/Verification/StructuralGuard.lean");

pub(super) fn emit(prior: &str, p: &Proof<'_>, ns: &str) -> (String, String, String) {
    let mut out = String::new();
    let mut goals = "True".to_owned();
    let mut proofs = "trivial".to_owned();
    for (member, g) in &p.state_guards {
        if out.is_empty() && !prior.contains(LIBRARY) {
            out.push_str(LIBRARY);
        }
        let worker = g.worker;
        let w = &p.program.functions[worker];
        let params = (0..w.inputs.len())
            .map(|j| format!(" x{j}"))
            .collect::<String>();
        let valid = format!("valid_{member}");
        let prefix = format!("calls_{member}_");
        let (control, input, state, stop) = (g.control, g.input, g.state, literal(g.stop));
        let empty = format!("D{}.c{}", g.family, g.empty);
        writeln!(
            out,
            "namespace {ns}
open HaleIR.Structural
set_option maxRecDepth 4096"
        )
        .unwrap();
        let mut bound = String::new();
        let mut conclusion = String::new();
        let mut initial_size = String::new();
        let mut update_size = String::new();
        if let Some((update, c)) = g.retained_bound(p.program) {
            let k = c.result;
            let pass = c.limiter;
            let size = format!("historySpan_{member}");
            let unfold = super::super::limiting_definitions(&c);
            super::super::span(&mut out, p, c.result, &c.tails, &size);
            writeln!(
                out,
                "theorem reserve_{member} (xs : D{k}) (n : BitVec 64) (nz : n ≠ 0#64) :
    {size} (f{pass} xs n) + 1 ≤ n.toNat := by
  induction xs generalizing n <;> simp only [{unfold}]
  all_goals repeat' split
  all_goals try simp only [{size}]
  all_goals solve_by_elim [HaleIR.boundStep, Nat.zero_le, Ne.symm]
theorem retained_{member} (x : BitVec 64) (xs : D{k}) (n : BitVec 64) :
    {size} (f{update} x xs n) ≤ n.toNat := by
  by_cases h : n = 0#64
  · simp only [f{update}, ite_eq_left h]
    exact Nat.zero_le _
  · simp only [f{update}, ite_eq_right h]
    exact reserve_{member} xs n h"
            )
            .unwrap();
            bound = format!(" ∧ {size} x{state} ≤ initial.toNat");
            conclusion = format!(" ∧ {size} y{state} ≤ x{input}.toNat");
            initial_size = ", Nat.zero_le _".to_owned();
            update_size = format!(", retained_{member} _ _ _");
        }
        writeln!(
            out,
            "def {valid} (initial : BitVec 64) : (A : Type) → Request A → Prop
  | _, .r{worker}{params} => x{control} = initial ∧ (initial = {stop} → x{state} = {empty}){bound}
  | _, _ => True"
        )
        .unwrap();
        for &i in &g.order {
            let f = &p.program.functions[i];
            let vars = f
                .inputs
                .iter()
                .enumerate()
                .map(|(j, s)| format!(" (x{j} : {})", sort(*s)))
                .collect::<String>();
            let xs = (0..f.inputs.len())
                .map(|j| format!(" x{j}"))
                .collect::<String>();
            // A helper cannot call back into a worker. Its body is safe
            // for any initial word, including across its own recursion.
            let (initial, extra) = if i == *member {
                (format!("x{input}"), "")
            } else if i == worker {
                (format!("x{control}"), "")
            } else {
                ("initial".to_owned(), " (initial : BitVec 64)")
            };
            writeln!(
                out,
                "theorem {prefix}{i}{extra}{vars} :
    AtCalls source ({valid} {initial}) (source _ (.r{i}{xs})) (f{i}{xs}) := by"
            )
            .unwrap();
            body(&mut String::new(), &mut out, p, i, "", |v| {
                Evaluation::with_calls(v, |j, args| {
                    let proof = if j == worker {
                        let reset = if let Value::Apply(k, _) = &args[state] {
                            format!("(by intro h; simp only [f{k}, h, ite_true]){update_size}")
                        } else {
                            format!("(fun _ => rfl){initial_size}")
                        };
                        let inside = application(i, j, args, &prefix);
                        format!("{inside} ⟨rfl, {reset}⟩")
                    } else if i == j {
                        format!("{} trivial", application(i, j, args, &prefix))
                    } else {
                        format!("({prefix}{j} {initial}{}) trivial", " _".repeat(args.len()))
                    };
                    format!("(.invoke {proof})")
                })
            });
            if i == *member {
                let ys = params.replace('x', "y");
                let bind = w
                    .inputs
                    .iter()
                    .enumerate()
                    .map(|(j, s)| format!(" (y{j} : {})", sort(*s)))
                    .collect::<String>();
                let goal = format!("∀{vars}{bind}, Makes source (.call (.r{i}{xs})) ⟨_, Request.r{worker}{ys}⟩ → y{control} = x{input} ∧ (x{input} = {stop} → y{state} = {empty}){conclusion}");
                writeln!(
                    out,
                    "theorem invariant_{i} : {goal} := by
  intro{xs}{ys} reached
  have all : AtCalls source ({valid} x{input}) (.call (.r{i}{xs})) (f{i}{xs}) :=
    .invoke ({prefix}{i}{xs}) trivial
  exact all.holds _ reached"
                )
                .unwrap();
                goals = format!("({goal}) ∧ {goals}");
                proofs = format!("And.intro invariant_{i} ({proofs})");
            }
        }
        writeln!(out, "end {ns}").unwrap();
    }
    for guard in &p.remainders {
        if out.is_empty() && !prior.contains(LIBRARY) {
            out.push_str(LIBRARY);
        }
        let (goal, proof) = super::remainder::emit(&mut out, p, ns, guard);
        goals = format!("({goal}) ∧ {goals}");
        proofs = format!("And.intro {proof} ({proofs})");
    }
    (out, goals, proofs)
}
