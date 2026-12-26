//! Restrict an arithmetic correspondence to the subtree of an actual
//! initialized call. Keep the all-input source equations unchanged.
use super::super::{measure, modular, term};
use super::*;
use hale_types::proof::structural::spine::Remainder;

pub(super) fn emit(
    out: &mut String,
    p: &Proof<'_>,
    ns: &str,
    g: &Remainder<'_>,
) -> (String, String) {
    let member = g.member;
    let f = g.worker;
    let k = g.register;
    let limit = g.upper + 1;
    let worker = &p.program.functions[f];
    let (binders, params) = measure::binders(&worker.inputs);
    let prefix = format!("inside_{member}_");
    let scope = format!("Initialized_{member}");
    let library = modular::RESIDUE;
    writeln!(
        out,
        "
namespace {ns}.{scope}
open HaleIR.Structural
set_option maxRecDepth 4096
{library}
def valid : (A : Type) → Request A → Prop
  | _, .r{f}{params} => x{k}.toNat < {limit}
  | _, _ => True"
    )
    .unwrap();
    for &i in &g.order {
        let (args, xs) = measure::binders(&p.program.functions[i].inputs);
        writeln!(
            out,
            "private theorem {prefix}{i}{args} :
    AtCalls source valid (source _ (.r{i}{xs})) (f{i}{xs}) := by"
        )
        .unwrap();
        body(&mut String::new(), out, p, i, "", |v| {
            Evaluation::with_calls(v, |j, args| {
                let run = application(i, j, args, &prefix);
                let proof = if j == f {
                    let Value::Binary(Op::BitAnd, x, m) = &args[k] else {
                        unreachable!()
                    };
                    let Value::Lit(mask) = **m else {
                        unreachable!()
                    };
                    format!("(Nat.lt_of_le_of_lt (Residue.mask 1 {mask} {}).bound (by decide : {mask} < {limit}))", term(x))
                } else {
                    "trivial".to_owned()
                };
                format!("(.invoke {run} {proof})")
            })
        });
    }
    // Outer binders describe the actual caller. The inner quantifiers
    // range over every reached invocation and arbitrary payload words.
    let caller = &p.program.functions[member];
    let mut vars = String::new();
    let mut xs = String::new();
    for (i, t) in caller.inputs.iter().enumerate() {
        write!(vars, " (z{i} : {})", sort(*t)).unwrap();
        write!(xs, " z{i}").unwrap();
    }
    let initial = g
        .start
        .iter()
        .map(|v| match v {
            Value::Slot(i) => format!(" z{i}"),
            Value::Lit(n) => format!(" {}", literal(*n)),
            _ => unreachable!("strict scalar initialization"),
        })
        .collect::<String>();
    let fields = g
        .fields
        .iter()
        .map(|j| format!(" x{j}"))
        .collect::<String>();
    let all = if fields.is_empty() {
        String::new()
    } else {
        format!("∀ ({} : BitVec 64), ", fields.trim_start())
    };
    let seed = term(&g.start[k]);
    let a = term(g.dividend);
    let m = literal(g.divisor);
    let path = reaches(&g.path);
    let range = modular::track(g.dividend, limit);
    let goal = format!(
        "∀{vars}, Makes source (.call (.r{member}{xs})) ⟨_, Request.r{f}{initial}⟩ ∧ \
         (∀{binders}, Makes source (.call (.r{f}{initial})) ⟨_, Request.r{f}{params}⟩ → \
         x{k}.toNat < {limit} ∧ ({all}BitVec.srem {a} {m} = BitVec.umod {a} {m}))"
    );
    writeln!(
        out,
        "theorem reached : {goal} := by
  intro{xs}
  refine ⟨{path}, ?_⟩
  intro{params} used
  have checked : AtCalls source valid (.call (.r{f}{initial})) (f{f}{initial}) :=
    .invoke ({prefix}{f}{initial}) (by decide : {seed}.toNat < {limit})
  have u{k} : x{k}.toNat < {limit} := checked.holds _ used
  refine ⟨u{k}, ?_⟩"
    )
    .unwrap();
    if !fields.is_empty() {
        writeln!(out, "  intro{fields}").unwrap();
    }
    writeln!(
        out,
        "  have nonnegative : {a}.msb = false := by
    have h := {range}.bound
    rw [BitVec.msb_eq_decide, decide_eq_false_iff_not]
    omega
  rw [BitVec.srem_eq, nonnegative, show {m}.msb = false by decide]
  rfl
end {ns}.{scope}"
    )
    .unwrap();
    (goal, format!("{scope}.reached"))
}
