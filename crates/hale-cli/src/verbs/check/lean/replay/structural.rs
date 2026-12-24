//! Reify constructor equations as structural definitions. All object
//! names are generated from indices. Discovery supplies a lemma statement,
//! never an axiom, evaluator result or application-specific proof script.
use hale_model::proof::structural::{Equations, Op, Sort, Value};
use hale_types::proof::structural::{BitLaw, Derivation, Lemma, Prefix, Proof};
use std::{collections::BTreeSet, fmt::Write};

mod execution;
pub(in crate::verbs::check::lean) use execution::calls;
mod guarded;
mod modular;
mod measure;
mod output;
mod staged;
mod transport;
mod supply;

const ARITHMETIC: &str = "BitVec.add_assoc, BitVec.add_zero, BitVec.zero_add, BitVec.mul_assoc, BitVec.mul_one, BitVec.one_mul";

fn sort(s: Sort) -> String {
    match s {
        Sort::Word => "BitVec 64".into(),
        Sort::Data(i) => format!("D{i}"),
    }
}

// BitVec's identity lemmas use the explicit-width literal. Preserve
// that form in both the equations and their payload rewrite rules.
fn literal(x: i64) -> String {
    format!("({}#64)", x as u64)
}

fn comparison(op: hale_model::proof::Compare, a: &str, b: &str) -> String {
    use hale_model::proof::Compare;
    match op {
        Compare::Eq => format!("({a} = {b})"),
        Compare::Ne => format!("({a} ≠ {b})"),
        c => format!("(({a}).toInt {} ({b}).toInt)", c.symbol()),
    }
}

fn term(v: &Value) -> String {
    let args = |xs: &[Value]| {
        xs.iter()
            .map(|x| format!(" {}", term(x)))
            .collect::<String>()
    };
    match v {
        Value::Slot(i) => format!("x{i}"),
        Value::Lit(x) => literal(*x),
        Value::Branch(op, test, yes, no) => format!(
            "(if {} then {} else {})",
            comparison(*op, &term(&test[0]), &term(&test[1])),
            term(yes),
            term(no)
        ),
        Value::Binary(op, a, b) => {
            let sym = match op {
                Op::Add => "+",
                Op::Sub => "-",
                Op::Mul => "*",
                Op::Rem => return format!("(BitVec.srem {} {})", term(a), term(b)),
                Op::BitAnd => "&&&",
                Op::BitOr => "|||",
                Op::BitXor => "^^^",
                Op::Shl | Op::Shr => {
                    let Value::Lit(k) = **b else {
                        unreachable!("checked shift")
                    };
                    let shift = if matches!(op, Op::Shl) { "<<<" } else { ">>>" };
                    return format!("({} {shift} ({k} : Nat))", term(a));
                }
            };
            format!("({} {sym} {})", term(a), term(b))
        }
        Value::Apply(i, xs) => format!("(f{i}{})", args(xs)),
        Value::Construct(t, k, xs) => format!("(D{t}.c{k}{})", args(xs)),
    }
}

// Size counts nonterminal constructors, irrespective of payload.
// The helper is selected in discovery, independently of this replay.
fn capacity(out: &mut String, ordinal: u32, p: &Proof<'_>, ns: &str) {
    let Some(c) = &p.capacity else { return };
    let k = c.result;
    let f = c.limiter;
    let reference = p.spec.1;
    let t = c.input;
    writeln!(out, "namespace {ns}\ndef span : D{k} → Nat").unwrap();
    for (tag, tail) in c.tails.iter().enumerate() {
        let args = (0..p.program.families[k].variants[tag].1.len())
            .map(|j| if *tail == Some(j) { " rest" } else { " _" })
            .collect::<String>();
        let rhs = if tail.is_some() { "span rest + 1" } else { "0" };
        writeln!(out, "  | .c{tag}{args} => {rhs}").unwrap();
    }
    let inputs = &p.program.functions[reference].inputs;
    let vars = (0..inputs.len())
        .map(|i| format!("x{i}"))
        .collect::<Vec<_>>();
    let binders = inputs
        .iter()
        .enumerate()
        .map(|(i, &s)| format!("(x{i} : {})", sort(s)))
        .collect::<Vec<_>>()
        .join(" ");
    let tuple = vars.join(", ");
    let args = vars.join(" ");
    let n = c.budget;
    writeln!(
        out,
        "theorem consumes (xs : D{t}) (n : BitVec 64) :
    span (f{f} xs n) ≤ n.toNat := by
  induction xs generalizing n <;> simp only [f{f}]
  all_goals repeat' split
  all_goals try simp only [span]
  all_goals solve_by_elim [HaleIR.boundStep, Nat.zero_le, Ne.symm]
theorem referenceBound {binders} :
    span (entry{reference} ({tuple})) ≤ x{n}.toNat := by
  unfold entry{reference}
  exact consumes _ x{n}
end {ns}"
    )
    .unwrap();
    let bound = |i| format!("(∀ {args}, {ns}.span ({ns}.entry{i} ({tuple})) ≤ x{n}.toNat)");
    let mut goal = bound(reference);
    let mut proof = format!("{ns}.referenceBound");
    for (_, i, _) in p.entries.iter().rev() {
        goal = format!("{} ∧ {goal}", bound(*i));
        proof = format!("And.intro (fun {args} => by rw [{ns}.returns_{i} ({tuple}) trivial]; exact {ns}.referenceBound {args}) ({proof})");
    }
    writeln!(out, "theorem {} : {goal} := {proof}", c.theorem(ordinal)).unwrap();
}

fn routes(out: &mut String, i: &str, laws: &[BitLaw], guards: &str) -> String {
    routes_with(
        out,
        i,
        laws,
        guards,
        "first | exact result | simpa [HaleIR.eval] using result",
    )
}

fn route_rules(out: &mut String, i: &str, laws: &[BitLaw], finish: &str) -> Vec<(usize, String)> {
    let mut rules = Vec::new();
    for (k, law) in laws.iter().enumerate() {
        let width = law.inputs;
        let name = format!("route_{i}_{k}");
        let args: Vec<_> = (0..width).map(|j| format!("x{j}")).collect();
        let bind = if width > 0 {
            format!(" ({} : BitVec 64)", args.join(" "))
        } else {
            String::new()
        };
        let env = args.join(", ");
        let lhs = super::render_expr(&law.left, None, literal);
        let rhs = super::render_expr(&law.right, None, literal);
        let a = super::refinement::word(&law.left);
        let b = super::refinement::word(&law.right);
        let (relation, proof) = match law.different_at {
                None => (
                    "=",
                    super::refinement::bit_equality(width, &law.left, &law.right)
                        .expect("discovered word equality"),
                ),
                Some(bit) => (
                    "≠",
                    format!(
                        "HaleIR.Bits.different {bit} (n := {width}) (x := {a}) (y := {b}) (by decide +kernel)"
                    ),
                ),
            };
        writeln!(out,"theorem {name}{bind} : {lhs} {relation} {rhs} := by
  have h : ∀ ρ : HaleIR.Inputs {width}, (@HaleIR.eval {width} ρ .word {a}) {relation} (@HaleIR.eval {width} ρ .word {b}) := by
    have checked := {proof}
    exact checked
  have result := h (fun i => ([{env}] : List (BitVec 64)).get i)
  {finish}").unwrap();
        // Substitute toward the smaller word expression. An expanding
        // rule can match its own result at the same position, for
        // example after inserting a redundant input mask.
        if law.different_at.is_none() && law.right.nodes() > law.left.nodes() {
            rules.push((law.right.nodes(), format!("← {name}")));
        } else {
            rules.push((law.left.nodes(), name));
        }
    }
    rules
}

fn routes_with(out: &mut String, i: &str, laws: &[BitLaw], guards: &str, finish: &str) -> String {
    let mut rules = route_rules(out, i, laws, finish);
    // First expose the case equations. Then try the whole word
    // before its children. A route for a payload may otherwise
    // rewrite part of the guard before the guard's own rule fires.
    if rules.is_empty() {
        String::new()
    } else {
        // The generic mask of x also matches a mask of a shift.
        // Try structurally larger routes first, in separate passes.
        rules.sort_by_key(|(n, _)| std::cmp::Reverse(*n));
        let mut passes = String::new();
        for group in rules.chunk_by(|a, b| a.0 == b.0) {
            let first = group
                .iter()
                .map(|(_, r)| format!("↓{r}"))
                .collect::<Vec<_>>()
                .join(", ");
            write!(passes, "\n  all_goals try simp only [{first}, {guards}, *]").unwrap();
        }
        format!("{passes}\n  all_goals try rfl")
    }
}

// The equations compiler checks exhaustive coverage of all shorter
// endings and structural decrease of the recursive theorem. Keep word
// rewrite rules local to the prefix whose payloads they relate.
fn prefixes(
    out: &mut String,
    i: usize,
    reference: usize,
    family: usize,
    cases: &[Prefix],
    defs: &str,
    guards: &str,
) {
    let mut arms = String::new();
    // Short endings and the last arbitrary tail use the same reduction
    // of closed phase tests. Otherwise a reader may unfold both arms.
    let config = if cases.iter().any(|case| case.guard.is_some()) {
        " (config := { decide := true })"
    } else {
        ""
    };
    for (k, case) in cases.iter().enumerate() {
        let id = format!("prefix_{i}_{k}");
        let route = routes(out, &id, &case.laws, guards);
        let mut binders = String::new();
        let mut args = String::new();
        for (j, t) in case.fields.iter().enumerate() {
            let j = j + 1;
            write!(binders, " (x{j} : {})", sort(*t)).unwrap();
            write!(args, " x{j}").unwrap();
        }
        let mut prepare = String::new();
        if let Some(j) = case.tail {
            write!(binders, " (ih : f{i} x{j} = f{reference} x{j})").unwrap();
            write!(args, " (induction_{i} x{j})").unwrap();
            prepare = format!("\n  try simp only [{defs}] at ih");
        }
        let finish = if let Some(law) = &case.guard {
            let step = format!("guarded_{id}");
            guarded::emit(out, &step, law);
            let xs = law
                .slots
                .iter()
                .map(|(j, _)| format!(" x{j}"))
                .collect::<String>();
            format!("simp{config} only [{defs}, *] <;> exact {step}{xs}")
        } else {
            format!("simp{config} only [{defs}, *] <;> try rfl{route}")
        };
        let pat = term(&case.input);
        writeln!(
            out,
            "theorem {id}{binders} : f{i} {pat} = f{reference} {pat} := by{prepare}
  {finish}"
        )
        .unwrap();
        writeln!(arms, "  | {pat} => exact {id}{args}").unwrap();
    }
    writeln!(
        out,
        "theorem induction_{i} (x0 : D{family}) : f{i} x0 = f{reference} x0 := by
  match x0 with
{arms}termination_by structural x0"
    )
    .unwrap();
}

// Split after generalizing the parameters, so no decision about this
// invocation can restrict an induction hypothesis on the tail.
fn split_test(slot: usize, value: i64) -> String {
    // A guard can put the literal first. In the unequal case, give
    // simp the reversed disequality as well as the original one.
    format!(
        " <;> (by_cases h : x{slot} = {}) <;> (try have hs := Ne.symm h)",
        literal(value)
    )
}

fn induction(
    out: &mut String,
    i: &str,
    family: usize,
    lemma: &Lemma,
    stage: &str,
    defs: &str,
    guards: &str,
) -> String {
    let mut direct = String::new();
    let mut branches_checked = String::new();
    for (k, law) in lemma.guarded.iter().enumerate() {
        let name = format!("guarded_{i}_{k}");
        guarded::emit(out, &name, law);
        // Match the entire residual equation, before rewriting any of
        // its subexpressions. An induction may have several cases.
        let args = " _".repeat(law.slots.len());
        write!(direct, "\n  all_goals try with_reducible exact {name}{args}").unwrap();
        write!(branches_checked, "\n  all_goals try exact {name}{args}").unwrap();
    }
    // A failed reflexivity test or case match can unfold a recursive
    // continuation. Try all the checked equations at low transparency
    // first. Keep the ordinary conversions for remaining goals.
    let close = if direct.is_empty() {
        " <;> try rfl"
    } else {
        "\n  all_goals try rfl"
    };
    // The first simplification pass can leave exactly the bit
    // obligation for a checked route, with nothing left to simplify.
    let progress = if lemma.bits.is_empty() && lemma.guarded.is_empty() {
        ""
    } else {
        ", failIfUnchanged := false"
    };
    let route = routes(out, i, &lemma.bits, guards);
    let vars = lemma
        .params
        .iter()
        .enumerate()
        .map(|(i, (t, _))| format!(" (x{} : {})", i + 1, sort(*t)))
        .collect::<String>();
    let args = lemma
        .params
        .iter()
        .map(|(_, x)| format!(" {}", term(x)))
        .collect::<String>();
    let general = if lemma.params.is_empty() {
        String::new()
    } else {
        format!(
            " generalizing{}",
            (1..=lemma.params.len())
                .map(|i| format!(" x{i}"))
                .collect::<String>()
        )
    };
    // Decide closed guards before expanding their two arms. Reducing
    // toInt on just the literal side of a symbolic comparison would
    // change the pattern of a subsequent word certificate.
    let (left, right) = (term(&lemma.left), term(&lemma.right));
    writeln!(
        out,
        "theorem induction_{i} (x0 : D{family}){vars} : {left} = {right} := by
  induction x0{general}{stage} <;> simp (config := {{ decide := true{progress} }}) only [{defs}, *]{direct}{close}{branches_checked}{route}"
    )
    .unwrap();
    args
}

struct Replay<'a> {
    program: &'a hale_model::proof::structural::Program,
    stage: &'a str,
    defs: &'a str,
    guards: &'a str,
    distribution: Option<&'a str>,
}

impl Replay<'_> {
    fn evidence(
        &self,
        out: &mut String,
        i: usize,
        reference: usize,
        derivation: &Derivation,
        extra: &str,
        depth: usize,
    ) -> String {
        let f = &self.program.functions[i];
        let Sort::Data(family) = f.inputs[0] else {
            unreachable!()
        };
        let arity = f.inputs.len();
        let stage = if arity > 1 { self.stage } else { "" };
        let (defs, guards) = (self.defs, self.guards);
        let prove = |out: &mut String, name: &str, data: usize, l: &Lemma| {
            induction(out, name, data, l, &stage, &defs, guards)
        };
        match derivation {
            Derivation::Modular(m) => modular::emit(out, family, i, m),
            Derivation::Supply(plan) => supply::emit(out, self, i, plan),
            Derivation::Transport(plan) => transport::emit(out, self, i, family, plan),
            Derivation::Guard(law) => {
                let name = format!("guarded_entry_{i}");
                guarded::emit(out, &name, law);
                // Discovery reserved slot zero for the constructor subject.
                // This equation still quantifies over the whole subject.
                let args = law.slots.iter()
                    .map(|(n, _)| format!(" x{}", n - 1))
                    .collect::<String>();
                format!("simpa only [{defs}{extra}] using {name}{args}")
            }
            Derivation::Measure(m) => {
                measure::emit(out, self.program, i, reference, m, extra, guards)
            }
            Derivation::Rewrite { steps, .. } | Derivation::Closure { steps, .. } => {
                let mut terms = vec![];
                for (j, step) in steps.iter().enumerate() {
                    // Fresh names for auxiliary inductions. All steps use
                    // the same types and the same executable definitions.
                    // A composed seed can start with the same entry
                    // and step number as its parent. Distinguish them
                    // so Lean resolves the child equality unambiguously.
                    let ns = format!("Cut_{i}_{j}_{depth}");
                    writeln!(out, "namespace {ns}").unwrap();
                    let (a, b) = (step.entry, step.reference);
                    let evidence = self.evidence(out, a, b, &step.proof, "", depth + 1);
                    let entry = &self.program.functions[a];
                    let binders = entry
                        .inputs
                        .iter()
                        .enumerate()
                        .map(|(n, t)| format!(" (x{n} : {})", sort(*t)))
                        .collect::<String>();
                    let args = (0..entry.inputs.len())
                        .map(|n| format!(" x{n}"))
                        .collect::<String>();
                    writeln!(
                        out,
                        "theorem equality{binders} : f{a}{args} = f{b}{args} := by
  {evidence}
end {ns}"
                    )
                    .unwrap();
                    let actual = step
                        .args
                        .iter()
                        .map(|v| format!(" {}", term(v)))
                        .collect::<String>();
                    let context = term(&step.context);
                    let ty = sort(entry.result);
                    let mut equality = format!("({ns}.equality{actual})");
                    if step.reverse {
                        equality = format!("(Eq.symm {equality})");
                    }
                    terms.push(format!(
                        "(congrArg (fun x{arity} : {ty} => {context}) {equality})"
                    ));
                }
                if matches!(derivation, Derivation::Rewrite { through_cases: true, .. }) {
                    // Leave each gap as an explicit equality. Replay must
                    // close every one, including the two public endpoints.
                    let chain = terms.iter().rev().fold("?_".to_string(), |rest, eq| {
                        format!("(Eq.trans ?_ (Eq.trans {eq} {rest}))")
                    });
                    return format!(
                        "refine {chain}
  all_goals first | rfl | simp (config := {{ decide := true, failIfUnchanged := false }}) only [{defs}{extra}] <;> rfl"
                    );
                }
                let proof = terms
                    .into_iter()
                    .reduce(|l, r| format!("(Eq.trans {l} {r})"))
                    .expect("nonempty chain");
                format!("exact {proof}")
            }

            Derivation::FoldPrefixes { family: sub, helper, split, cases } => {
                let name = format!("aux_{i}");
                let test = split.map(|(slot, value)| split_test(slot, value));
                induction(out, &name, *sub, helper, test.as_deref().unwrap_or(""), defs, guards);
                let rules = format!("{defs}, induction_{name}");
                prefixes(out, i, reference, family, cases, &rules, guards);
                format!("exact induction_{i} x0")
            }
            Derivation::Prefixes(cases) => {
                prefixes(out, i, reference, family, cases, &defs, guards);
                format!("exact induction_{i} x0")
            }
            Derivation::Fold { family: sub, helper, outer } => {
                let name = format!("helper_{i}");
                prove(out, &name, *sub, helper);
                let rules = format!("{defs}, induction_{name}");
                let args = induction(out, &i.to_string(), family, outer, stage, &rules, guards);
                format!("simpa only [{defs}{extra}] using induction_{i} x0{args}")
            }
            Derivation::FoldSteps { steps, outer } => {
                let lift_name = format!("ite_lift_{i}_{depth}");
                writeln!(
                    out,
                    "private theorem {lift_name} {{A : Type}} (p : Prop) [Decidable p] (a b c : BitVec 64) (x y : A) :
    (if (if p then a else b) = c then x else y) = (if p then (if a = c then x else y) else (if b = c then x else y)) := by
  split <;> rfl"
                )
                .unwrap();
                let mut rules = format!("{defs}, ↓{lift_name}");
                for (j, step) in steps.iter().enumerate() {
                    let ns = format!("Cut_fold_{i}_{j}_{depth}");
                    writeln!(out, "namespace {ns}").unwrap();
                    let (a, b) = (step.entry, step.reference);
                    let evidence = self.evidence(out, a, b, &step.proof, "", depth + 1);
                    let entry = &self.program.functions[a];
                    let binders = entry
                        .inputs
                        .iter()
                        .enumerate()
                        .map(|(n, t)| format!(" (x{n} : {})", sort(*t)))
                        .collect::<String>();
                    let args = (0..entry.inputs.len())
                        .map(|n| format!(" x{n}"))
                        .collect::<String>();
                    let lhs = term(&step.left);
                    let rhs = term(&step.right);
                    writeln!(
                        out,
                        "theorem equality{binders} : f{a}{args} = f{b}{args} := by
  {evidence}
theorem step_rule{binders} : {lhs} = {rhs} := by
  first | exact equality{args} | simpa (config := {{ decide := true, failIfUnchanged := false }}) only [{defs}] using equality{args}
end {ns}"
                    )
                    .unwrap();
                    write!(rules, ", {ns}.step_rule").unwrap();
                }
                let args = induction(out, &i.to_string(), family, outer, stage, &rules, guards);
                format!("simpa only [{defs}{extra}] using induction_{i} x0{args}")
            }
            Derivation::Staged(plan) => staged::emit(out, self, i, family, plan),
            Derivation::Split { lemma, slot, value } => {
                let test = split_test(*slot, *value);
                let args = induction(out, &i.to_string(), family, lemma, &test, defs, guards);
                format!("simpa only [{defs}{extra}] using induction_{i} x0{args}")
            }
            Derivation::Direct(lemma) => {
                let args = prove(out, &i.to_string(), family, lemma);
                let check = format!("simpa only [{defs}{extra}] using induction_{i} x0{args}");
                // At the public equation a data producer may still be
                // hidden behind a constructor helper. Unfolding a lookup
                // in its guard first can prevent branch_i from matching.
                // In that case distribute while word helpers are opaque.
                match self.distribution {
                    Some(data) => {
                        format!("first | {check} | (simp only [{data}{extra}] <;> {check})")
                    }
                    None => check,
                }
            }
            Derivation::Precompose { producer, outer } => {
                let Sort::Data(mid) = self.program.functions[*producer].result else {
                    unreachable!()
                };
                let args = prove(out, &format!("input_{i}"), mid, outer);
                format!(
                    "simpa only [{defs}{extra}] using induction_input_{i} (f{producer} x0){args}"
                )
            }
            Derivation::Compose(c) => {
                let (h, k, m, a, b) = (
                    c.consumer,
                    c.reference_consumer,
                    c.intermediate,
                    c.producer,
                    c.reference_producer,
                );
                let Sort::Data(mid) = self.program.functions[a].result else {
                    unreachable!()
                };
                let outer = prove(out, &format!("outer_{i}"), mid, &c.outer);
                let inner = prove(out, &format!("inner_{i}"), family, &c.inner);
                let args = (1..arity).map(|j| format!(" x{j}")).collect::<String>();
                format!(
                    "have first : f{h} (f{a} x0){args} = f{k} (f{m} (f{a} x0)){args} := by
    simpa only [{defs}] using induction_outer_{i} (f{a} x0){outer}
  have second : f{m} (f{a} x0) = f{b} x0 := by
    simpa only [{defs}] using induction_inner_{i} x0{inner}
  exact first.trans (congrArg (fun z => f{k} z{args}) second)"
                )
            }
        }
    }
}

pub(super) fn statement(out: &mut String, n: u32, p: &Proof<'_>) -> (String, String) {
    let ns = format!("HaleIR.Equations{n}");
    // Keep this local to the emitted equations. A single constructor
    // can expose several layers of recursive conditionals.
    writeln!(out, "\nnamespace {ns}\nset_option maxRecDepth 2048").unwrap();
    for k in hale_types::proof::structural::families(p.program, &p.order) {
        writeln!(out, "inductive D{k} where").unwrap();
        for (j, (_, fields)) in p.program.families[k].variants.iter().enumerate() {
            let args = fields
                .iter()
                .map(|t| format!("{} → ", sort(*t)))
                .collect::<String>();
            writeln!(out, "  | c{j} : {args}D{k}").unwrap();
        }
    }
    for &i in &p.order {
        let f = &p.program.functions[i];
        let result = sort(f.result);
        match f
            .equations
            .as_ref()
            .expect("validated constructor equations")
        {
            Equations::Return(v) => {
                let args = f
                    .inputs
                    .iter()
                    .enumerate()
                    .map(|(i, t)| format!(" (x{i} : {})", sort(*t)))
                    .collect::<String>();
                writeln!(out, "def f{i}{args} : {result} := {}", term(v)).unwrap();
            }
            Equations::Cases(rows) => {
                let Sort::Data(k) = f.inputs[0] else {
                    unreachable!()
                };
                let args = f
                    .inputs
                    .iter()
                    .map(|t| format!("{} → ", sort(*t)))
                    .collect::<String>();
                let tail = (1..f.inputs.len())
                    .map(|i| format!(", x{i}"))
                    .collect::<String>();
                writeln!(out, "def f{i} : {args}{result}").unwrap();
                for (j, body) in rows.iter().enumerate() {
                    let vars = (0..p.program.families[k].variants[j].1.len())
                        .map(|v| format!(" x{}", f.inputs.len() + v))
                        .collect::<String>();
                    writeln!(out, "  | .c{j}{vars}{tail} => {}", term(body)).unwrap();
                }
            }
        }
    }
    // A nonrecursive match unfolds to a bare match even on a variable.
    // Preserve its head until a constructor or a checked distribution
    // rule can fire. This also lets helper equations match inside an IH.
    fn calls(v: &Value, id: usize) -> bool {
        let sub = |x: &Value| calls(x, id);
        match v {
            Value::Apply(i, xs) => *i == id || xs.iter().any(sub),
            Value::Construct(_, _, xs) => xs.iter().any(sub),
            Value::Binary(_, a, b) => sub(a) || sub(b),
            Value::Branch(_, test, a, b) => test.iter().any(sub) || sub(a) || sub(b),
            _ => false,
        }
    }
    let rules = |i: usize| {
        let f = &p.program.functions[i];
        if let Ok(Equations::Cases(rows)) = &f.equations {
            if matches!(f.result, Sort::Data(_)) && !rows.iter().any(|r| calls(r, i)) {
                return (1..=rows.len()).map(|j| format!("f{i}.eq_{j}")).collect::<Vec<_>>().join(", ");
            }
        }
        format!("f{i}")
    };
    let defs = p
        .order
        .iter()
        .map(|&i| rules(i))
        .collect::<Vec<_>>()
        .join(", ");
    // The recursive argument of a consumer can be conditional. Keep
    // the rewrite at that argument only. Splitting arbitrary parameters
    // would duplicate unrelated state on both branches.
    let mut cases = Vec::new();
    let mut distribution = Vec::new();
    let mut branches = String::new();
    for &i in &p.order {
        let f = &p.program.functions[i];
        let Ok(Equations::Cases(rows)) = &f.equations else {
            if matches!(f.result, Sort::Data(_)) {
                distribution.push(format!("f{i}"));
            }
            continue;
        };
        let ty = sort(f.inputs[0]);
        let vars = f
            .inputs
            .iter()
            .enumerate()
            .skip(1)
            .map(|(j, t)| format!(" (x{j} : {})", sort(*t)))
            .collect::<String>();
        let args = (1..f.inputs.len())
            .map(|j| format!(" x{j}"))
            .collect::<String>();
        writeln!(
            out,
            "private theorem branch_{i} (p : Prop) [Decidable p] (a b : {ty}){vars} :
    f{i} (if p then a else b){args} = (if p then f{i} a{args} else f{i} b{args}) := by
  split <;> rfl"
        )
        .unwrap();
        // Keep word-valued lookups opaque until the surrounding
        // producer and consumer have distributed over each guard.
        if matches!(f.result, Sort::Data(_)) {
            cases.push(rules(i));
            // A nonrecursive match unfolds even on a conditional
            // scrutinee. Use its equations so the head stays visible
            // to branch_i until a constructor is available.
            distribution.extend((1..=rows.len()).map(|j| format!("f{i}.eq_{j}")));
        }
        write!(branches, ", branch_{i}").unwrap();
    }
    let family = p.family;
    let (spec_id, reference) = p.spec;
    let arity = p.program.functions[reference].inputs.len();
    let mut domain = format!("{ns}.D{family}");
    let mut intro = "intro x0 _".to_string();
    let run = |i: usize| {
        if arity == 1 {
            format!("f{i}")
        } else {
            format!("entry{i}")
        }
    };
    if arity > 1 {
        // The observation compares functions on the same product. The
        // structural equations stay curried for induction on the tree.
        let inputs = &p.program.functions[reference].inputs;
        let fields = inputs.iter().copied().map(sort).collect::<Vec<_>>();
        let qualified = inputs
            .iter()
            .map(|t| match t {
                Sort::Word => sort(*t),
                Sort::Data(i) => format!("{ns}.D{i}"),
            })
            .collect::<Vec<_>>();
        domain = format!("({})", qualified.join(" × "));
        let vars = (0..arity).map(|j| format!("x{j}")).collect::<Vec<_>>();
        intro = format!("rintro ⟨{}⟩ _", vars.join(", "));
        for i in std::iter::once(reference)
            .chain(p.entries.iter().map(|(_, i, _)| *i))
            .collect::<BTreeSet<_>>()
        {
            writeln!(
                out,
                "def entry{i} : {} → {}\n  | ⟨{}⟩ => f{i} {}",
                fields.join(" × "),
                sort(p.program.functions[i].result),
                vars.join(", "),
                vars.join(" ")
            )
            .unwrap();
        }
    }
    // Move the consumer through guards before simplifying the guard
    // expressions. Unfolding a helper can otherwise change the Decidable
    // instance visible to the rewrite matcher.
    // The public definition can wrap the consumer. Expose that
    // application before simplifying predicates buried in its input.
    for i in std::iter::once(reference).chain(p.entries.iter().map(|(_, i, _)| *i)) {
        if matches!(p.program.functions[i].equations, Ok(Equations::Return(_))) {
            cases.push(format!("f{i}"));
        }
    }
    let stage = if !branches.is_empty() && !cases.is_empty() {
        format!(" <;> (try simp only [{}{branches}])", cases.join(", "))
    } else {
        String::new()
    };
    let distribution = (!branches.is_empty() && !distribution.is_empty())
        .then(|| format!("{}{branches}", distribution.join(", ")));
    let spec_run = run(reference);
    let (relation, result) = match p.program.functions[reference].result {
        Sort::Word => ("SameWord", "(BitVec 64)".to_owned()),
        Sort::Data(k) => ("SameResult", format!("{ns}.D{k}")),
    };
    writeln!(
        out,
        "private theorem maskAgain (x m : BitVec 64) : (x &&& m) &&& m = x &&& m := by
  rw [BitVec.and_assoc, BitVec.and_self]
private theorem notDifferent (x : BitVec 64) : ¬ (x ≠ x) := fun h => h rfl
private theorem notGreater (x : Int) : ¬ (x > x) := Int.lt_irrefl x
private theorem atLeastSelf (x : Int) : x ≥ x := Int.le_refl x"
    )
    .unwrap();
    let guards = "↓ite_eq_left, ↓ite_eq_right, eq_self, ite_self, notDifferent, Int.lt_irrefl, Int.le_refl, notGreater, atLeastSelf, BitVec.reduceEq, ite_true, ite_false, maskAgain, BitVec.reduceAnd, BitVec.reduceOr, BitVec.reduceXOr, BitVec.reduceHShiftLeft, BitVec.reduceHShiftRight, BitVec.reduceAdd, BitVec.reduceSub, BitVec.reduceMul, BitVec.reduceSRem";
    let defs = format!("{defs}, {ARITHMETIC}, {guards}{branches}");
    for (_, i, derivation) in &p.entries {
        let target = run(*i);
        let extra = if arity > 1 {
            format!(", {target}, {spec_run}")
        } else {
            String::new()
        };
        let replay = Replay {
            program: p.program,
            stage: &stage,
            defs: &defs,
            guards,
            distribution: distribution.as_deref(),
        };
        let evidence = replay.evidence(out, *i, reference, derivation, &extra, 0);
        writeln!(
            out,
            "theorem returns_{i} : HaleIR.{relation} {target} {spec_run} := by
  {intro}
  {evidence}"
        )
        .unwrap();
    }
    writeln!(out, "end {ns}\n").unwrap();
    capacity(out, n, p, &ns);
    execution::emit(out, p, n, &ns);
    output::emit(out, n, p, &ns);
    let entries = p
        .entries
        .iter()
        .map(|(id, i, _)| format!("⟨{}, {ns}.{}⟩", id.index(), run(*i)))
        .collect::<Vec<_>>()
        .join(", ");
    let agree = p
        .entries
        .iter()
        .rev()
        .fold("HaleIR.MembersAgree.nil".to_string(), |rest, (_, i, _)| {
            format!("HaleIR.MembersAgree.cons {ns}.returns_{i} ({rest})")
        });
    let goal = format!(
        "(@HaleIR.ReturnsLike {domain} {result} model {} ⟨{}, {ns}.{spec_run}⟩ [{entries}])",
        p.group.index(),
        spec_id.index()
    );
    (
        goal,
        format!("⟨by decide +kernel, by decide +kernel, {agree}⟩"),
    )
}
