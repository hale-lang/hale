//! Reify the ordered evaluation of every resolved structural call.
//! Its equations are rendered separately in the enclosing module.
mod calls;
mod command;
mod guard;
mod remainder;
use super::super::super::{structural_command, structural_functions, word_transfers};
use super::{literal, sort, Equations, Op, Proof, Sort, Value};
pub(in crate::verbs::check::lean) use calls::calls;
use std::fmt::Write;

struct Evaluation {
    code: String,
    evidence: String,
}

impl Evaluation {
    fn ret(x: String) -> Self {
        Self {
            code: format!("(.ret {x})"),
            evidence: "(.ret _)".into(),
        }
    }

    fn args(mut self, args: &[&Value], call: impl Fn(usize, &[Value]) -> String + Copy) -> Self {
        // Each argument has its own expression scope. Earlier argument
        // values are used only in the innermost continuation.
        for (i, x) in args.iter().enumerate().rev() {
            let arg = Self::with_calls(x, call);
            self.code = format!("(.bind {} (fun v{i} => {}))", arg.code, self.code);
            self.evidence = format!("(.bind {} {})", arg.evidence, self.evidence);
        }
        self
    }

    fn lower(v: &Value, owner: usize) -> Self {
        Self::with_calls(v, |i, xs| application(owner, i, xs, "run_"))
    }

    fn with_calls(v: &Value, call: impl Fn(usize, &[Value]) -> String + Copy) -> Self {
        match v {
            Value::Slot(i) => Self::ret(format!("x{i}")),
            Value::Lit(x) => Self::ret(literal(*x)),
            Value::Binary(op, a, b) => {
                let instruction = match op {
                    Op::Add => "add",
                    Op::Mul => "mul",
                    Op::Sub => "sub",
                    Op::BitAnd => "band",
                    Op::BitOr => "bor",
                    Op::BitXor => "bxor",
                    Op::Rem => return Self::ret("(BitVec.srem v0 v1)".into()).args(&[a, b], call),
                    Op::Shl | Op::Shr => {
                        let Value::Lit(k) = **b else {
                            unreachable!("checked shift")
                        };
                        let op = if *op == Op::Shl { "shl" } else { "shr" };
                        return Self::ret(format!(
                            "(@HaleIR.eval 0 Fin.elim0 .word (.{op} (.lit v0) ⟨{k}, by decide⟩))"
                        ))
                        .args(&[a], call);
                    }
                };
                Self::ret(format!(
                    "(@HaleIR.eval 0 Fin.elim0 .word (.{instruction} (.lit v0) (.lit v1)))"
                ))
                .args(&[a, b], call)
            }
            Value::Branch(op, test, yes, no) => {
                let a = Self::with_calls(yes, call);
                let b = Self::with_calls(no, call);
                Self {
                    code: format!(
                        "(.guard {} {} {})",
                        super::comparison(*op, "v0", "v1"),
                        a.code,
                        b.code
                    ),
                    evidence: format!("(.select {} {})", a.evidence, b.evidence),
                }
                .args(&[&test[0], &test[1]], call)
            }
            Value::Apply(i, xs) => {
                let args = (0..xs.len()).map(|j| format!(" v{j}")).collect::<String>();
                let evidence = call(*i, xs);
                Self {
                    code: format!("(.call (.r{i}{args}))"),
                    evidence,
                }
                .args(&xs.iter().collect::<Vec<_>>(), call)
            }
            Value::Construct(t, k, xs) => {
                let args = (0..xs.len()).map(|j| format!(" v{j}")).collect::<String>();
                Self::ret(format!("(D{t}.c{k}{args})")).args(&xs.iter().collect::<Vec<_>>(), call)
            }
        }
    }
}

fn application(owner: usize, i: usize, xs: &[Value], prefix: &str) -> String {
    if i == owner {
        let Value::Slot(slot) = xs[0] else {
            unreachable!("checked child")
        };
        format!("(ih{slot}{})", " _".repeat(xs.len() - 1))
    } else {
        format!("({prefix}{i}{})", " _".repeat(xs.len()))
    }
}

// The execution and reachability proofs use the same induction and the
// same ordered evaluation. Only the evidence at calls differs.
fn body(
    out: &mut String,
    runs: &mut String,
    p: &Proof<'_>,
    i: usize,
    invoke: &str,
    evaluate: impl Fn(&Value) -> Evaluation,
) {
    let f = &p.program.functions[i];
    let arity = f.inputs.len();
    match f.equations.as_ref().expect("checked equations") {
        Equations::Return(v) => {
            let e = evaluate(v);
            writeln!(out, "{}", e.code).unwrap();
            writeln!(runs, "  exact {invoke}{}", e.evidence).unwrap();
        }
        Equations::Cases(rows) => {
            let Sort::Data(t) = f.inputs[0] else {
                unreachable!()
            };
            let extra = if arity > 1 {
                format!(
                    " generalizing{}",
                    (1..arity).map(|j| format!(" x{j}")).collect::<String>()
                )
            } else {
                String::new()
            };
            writeln!(out, "match x0 with").unwrap();
            writeln!(runs, "  induction x0{extra} with").unwrap();
            for (k, v) in rows.iter().enumerate() {
                let fields = &p.program.families[t].variants[k].1;
                let args = (arity..arity + fields.len())
                    .map(|j| format!(" x{j}"))
                    .collect::<String>();
                let ih = fields
                    .iter()
                    .enumerate()
                    .filter(|(_, s)| **s == Sort::Data(t))
                    .map(|(j, _)| format!(" ih{}", arity + j))
                    .collect::<String>();
                let e = evaluate(v);
                writeln!(out, "    | .c{k}{args} => {}", e.code).unwrap();
                writeln!(runs, "  | c{k}{args}{ih} => exact {invoke}{}", e.evidence).unwrap();
            }
        }
    }
}

// Lean's runtime can encode constructor tags 0..=243 with payloads.
// A projection combines the dependency lists of several independent
// comparisons, so the traversal limit on a single comparison is not
// a limit on the size of this family. Keep the same indexed requests
// and patterns, grouping only when the flat declaration would fail.
const TAGS: usize = 244;

fn requests(out: &mut String, p: &Proof<'_>, functions: &[usize]) {
    let grouped = functions.len() > TAGS;
    for (part, chunk) in functions.chunks(TAGS).enumerate() {
        let name = if grouped {
            format!("RequestPart{part}")
        } else {
            "Request".to_owned()
        };
        writeln!(out, "inductive {name} : Type → Type where").unwrap();
        for &i in chunk {
            let f = &p.program.functions[i];
            let args = f
                .inputs
                .iter()
                .map(|t| format!("{} → ", sort(*t)))
                .collect::<String>();
            writeln!(out, "  | r{i} : {args}{name} ({})", sort(f.result)).unwrap();
        }
    }
    if !grouped {
        return;
    }
    // Parameterizing the outer family keeps the result in Type.
    // Each public name unfolds to exactly one constructor pair.
    writeln!(out, "inductive Request (α : Type) : Type where").unwrap();
    for part in 0..functions.len().div_ceil(TAGS) {
        writeln!(out, "  | part{part} : RequestPart{part} α → Request α").unwrap();
    }
    for (index, &i) in functions.iter().enumerate() {
        let f = &p.program.functions[i];
        let mut binders = String::new();
        let mut args = String::new();
        for (j, t) in f.inputs.iter().enumerate() {
            write!(binders, " (x{j} : {})", sort(*t)).unwrap();
            write!(args, " x{j}").unwrap();
        }
        writeln!(
            out,
            "@[match_pattern] def Request.r{i}{binders} : Request ({}) := .part{} (.r{i}{args})",
            sort(f.result),
            index / TAGS
        )
        .unwrap();
    }
}

pub(super) fn emit(out: &mut String, p: &Proof<'_>, ordinal: u32, ns: &str) -> usize {
    let functions = structural_functions(p);
    writeln!(
        out,
        "namespace {ns}\nopen HaleIR.Structural\nset_option maxRecDepth 4096"
    )
    .unwrap();
    requests(out, p, &functions);
    writeln!(out, "def source : Bodies Request").unwrap();
    let mut runs = String::new();
    let (guards, mut goals, mut proofs) = guard::emit(out, p, ns);
    for &i in &functions {
        let f = &p.program.functions[i];
        let xs = (0..f.inputs.len())
            .map(|j| format!(" x{j}"))
            .collect::<String>();
        let vars = f
            .inputs
            .iter()
            .enumerate()
            .map(|(j, t)| format!(" (x{j} : {})", sort(*t)))
            .collect::<String>();
        write!(out, "  | _, .r{i}{xs} => ").unwrap();
        writeln!(
            runs,
            "theorem run_{i}{vars} : Runs source (.call (.r{i}{xs})) (f{i}{xs}) := by"
        )
        .unwrap();
        body(out, &mut runs, p, i, ".invoke ", |v| {
            Evaluation::lower(v, i)
        });
        goals = format!("(∀{vars}, Projects source (.r{i}{xs}) (f{i}{xs})) ∧ {goals}");
        proofs = format!("And.intro (fun{xs} => (run_{i}{xs}).projects) ({proofs})");
    }
    let reference = p.spec.1;
    let inputs = &p.program.functions[reference].inputs;
    let vars = inputs
        .iter()
        .enumerate()
        .map(|(j, t)| format!(" (x{j} : {})", sort(*t)))
        .collect::<String>();
    let names = (0..inputs.len())
        .map(|j| format!("x{j}"))
        .collect::<Vec<_>>();
    let xs = format!(" {}", names.join(" "));
    let value = if inputs.len() > 1 {
        format!("({})", names.join(", "))
    } else {
        "x0".into()
    };
    for (_, i, _) in p.entries.iter().rev() {
        goals = format!("(∀{vars} value, Runs source (.call (.r{i}{xs})) value ↔ Runs source (.call (.r{reference}{xs})) value) ∧ {goals}");
        proofs = format!("And.intro (fun{xs} => Projects.substitute (run_{i}{xs}).projects (run_{reference}{xs}).projects (returns_{i} {value} trivial)) ({proofs})");
    }
    // The projection collects every run in one conjunction. With a
    // grouped family keep the source's elaboration depth in scope for
    // this theorem too, without changing its type or the order of runs.
    let scope = if functions.len() > TAGS {
        "set_option maxRecDepth 4096 in\n"
    } else {
        ""
    };
    writeln!(out, "{runs}end {ns}").unwrap();
    let end = out.len();
    writeln!(out, "{guards}{scope}open {ns} HaleIR.Structural in\ntheorem c_{ordinal}_projection : {goals} := {proofs}").unwrap();

    if let Some(entry) = structural_command(p) {
        command::emit(out, entry, p, ordinal, ns);
    }

    // Decoders may project several arguments from one host input. A
    // target only owes execution and output for inputs satisfying pre.
    let decoders = inputs
        .iter()
        .enumerate()
        .map(|(j, t)| format!(" (x{j} : H → {})", sort(*t)))
        .collect::<String>();
    let args = names.iter().map(|x| format!("({x} h)")).collect::<Vec<_>>();
    let apply = args.join(" ");
    let tuple = args.join(", ");
    for (i, theorem) in word_transfers(p, ordinal) {
        writeln!(
            out,
            "open {ns} HaleIR.Structural in
theorem {theorem} {{H O : Type}}{decoders}
    {{stdout : O → String}} {{status : O → Option Int}}
    {{pre : H → Prop}} {{run : H → O}} {{word : H → BitVec 64}}
    (result : ∀ h, pre h → Runs source (.call (.r{i} {apply})) (word h))
    (printed : HaleIR.PrintsWord stdout status pre run word) :
    HaleIR.PrintsWord stdout status pre run (fun h => f{reference} {apply}) := by
  have member : HaleIR.PrintsWord stdout status pre run (fun h => f{i} {apply}) := by
    intro h ready
    dsimp only
    rw [← ((run_{i} {apply}).projects _).mp (result h ready)]
    exact printed h ready
  exact member.transfer (fun h _ => returns_{i} ({tuple}) trivial)"
        )
        .unwrap();
    }
    end
}

/// A checked strict call path. Each completed operand must supply the
/// value that the enclosing call actually uses in its continuation.
pub(in crate::verbs::check::lean) fn reaches(
    steps: &[hale_types::proof::structural::spine::Reach],
) -> String {
    use hale_types::proof::structural::spine::Reach;
    let mut result = "(.call _)".to_owned();
    for step in steps.iter().rev() {
        result = match step {
            Reach::Inside => format!("(.inside {result})"),
            Reach::First => format!("(.first {result})"),
            Reach::Next(value) => {
                // Arguments are outside the recursive worker. Each call
                // already has a closed execution theorem.
                let run = Evaluation::with_calls(value, |i, xs| {
                    format!("(run_{i}{})", " _".repeat(xs.len()))
                });
                format!("(.next {} {result})", run.evidence)
            }
        }
    }
    result
}
