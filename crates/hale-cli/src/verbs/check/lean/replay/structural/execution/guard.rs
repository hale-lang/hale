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
set_option maxRecDepth 4096
def {valid} (initial : BitVec 64) : (A : Type) → Request A → Prop
  | _, .r{worker}{params} => x{control} = initial ∧ (initial = {stop} → x{state} = {empty})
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
                            format!("(by intro h; simp only [f{k}, h, ite_true])")
                        } else {
                            "(fun _ => rfl)".to_owned()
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
                let goal = format!("∀{vars}{bind}, Makes source (.call (.r{i}{xs})) ⟨_, Request.r{worker}{ys}⟩ → y{control} = x{input} ∧ (x{input} = {stop} → y{state} = {empty})");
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
    (out, goals, proofs)
}
