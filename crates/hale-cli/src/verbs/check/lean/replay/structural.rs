//! Reify constructor equations as structural definitions. All object
//! names are generated from indices. Discovery supplies a lemma statement,
//! never an axiom, evaluator result or application-specific proof script.
use hale_model::proof::structural::{BitLaw, Equations, Op, Sort, Value};
use hale_types::proof::structural::{
    Capacity, Comparison, Conversion, Derivation, FoldStep, Guarded, Lemma, Prefix, Proof, Recovery,
    RewriteProof,
};
use std::{
    cell::RefCell,
    collections::{BTreeMap, BTreeSet, VecDeque},
    fmt::Write,
};

mod execution;
pub(in crate::verbs::check::lean) use execution::{calls, reaches};
mod phases;
pub(in crate::verbs::check::lean) use phases::PhaseRoutes;
mod guarded;
mod modular;
mod measure;
mod output;
pub(in crate::verbs::check::lean) use output::prefix_lemma;
mod staged;
mod reachable;
mod transport;
mod supply;
mod cursor;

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

pub(in crate::verbs::check::lean) fn comparison(op: hale_model::proof::Compare, a: &str, b: &str) -> String {
    use hale_model::proof::Compare;
    match op {
        Compare::Eq => format!("({a} = {b})"),
        Compare::Ne => format!("({a} ≠ {b})"),
        c => format!("(({a}).toInt {} ({b}).toInt)", c.symbol()),
    }
}

pub(in crate::verbs::check::lean) fn term(v: &Value) -> String {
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

fn limiting_definitions(c: &Capacity) -> String {
    let mut unfold = format!("f{}", c.limiter);
    for constructor in &c.constructors {
        write!(unfold, ", f{constructor}").unwrap();
    }
    unfold
}

pub(in crate::verbs::check::lean) fn map_count(count: &hale_types::proof::structural::MapCount, n: &str) -> String {
    use hale_types::proof::structural::MapCount;
    match count {
        MapCount::Fixed { stride, suffix } => format!("{n} * {stride} + {suffix}"),
        MapCount::Aligned { phases } => {
            let width = phases.len();
            format!("({n} + {}) / {width} * {width}", width - 1)
        }
    }
}

fn span(out: &mut String, p: &Proof<'_>, k: usize, tails: &[Option<usize>], name: &str) {
    writeln!(out, "def {name} : D{k} → Nat").unwrap();
    for (tag, tail) in tails.iter().enumerate() {
        let args = (0..p.program.families[k].variants[tag].1.len())
            .map(|j| if *tail == Some(j) { " rest" } else { " _" })
            .collect::<String>();
        let rhs = if tail.is_some() {
            format!("{name} rest + 1")
        } else {
            "0".to_owned()
        };
        writeln!(out, "  | .c{tag}{args} => {rhs}").unwrap();
    }
}

// Size counts nonterminal constructors, irrespective of payload.
// The helper is selected in discovery, independently of this replay.
fn capacity(out: &mut String, ordinal: u32, p: &Proof<'_>, ns: &str) {
    let Some(c) = &p.capacity else { return };
    let f = c.limiter;
    let reference = p.spec.1;
    let t = c.input;
    writeln!(out, "namespace {ns}").unwrap();
    span(out, p, c.result, &c.tails, "span");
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
    let subject = c.subject;
    let mut state = String::new();
    let mut registers = String::new();
    let mut inferred = String::new();
    for (i, &s) in p.program.functions[f].inputs.iter().enumerate().skip(2) {
        write!(state, " (s{i} : {})", sort(s)).unwrap();
        write!(registers, " s{i}").unwrap();
        inferred.push_str(" _");
    }
    let unfold = limiting_definitions(c);
    let mut transfer = if subject == reference {
        String::new()
    } else {
        format!("  rw [← returns_{subject} ({tuple}) trivial]\n")
    };
    writeln!(transfer, "  unfold entry{subject}").unwrap();
    // The consumer may change the terminal or discard a suffix. Reuse
    // the payload relation without asserting equality of the two results.
    let mut prefix = String::new();
    if !p.delivery.is_empty() {
        writeln!(out, "end {ns}").unwrap();
        let cell = c.byte_output(p.program).expect("prefix proof requires a stream");
        output::view(out, ns, c.result, &cell);
        writeln!(out, "namespace {ns}").unwrap();
        for (j, step) in p.delivery.iter().enumerate() {
            let name = format!("kept{j}");
            prefix_lemma(out, p, step, ordinal, &name);
            let (vars, args) = measure::binders(&p.program.functions[step.function].inputs);
            let i = step.function;
            let a = step.input;
            writeln!(out, "private theorem shorter{j}{vars} : span (f{i}{args}) ≤ span x{a} := by
  change stream.span (f{i}{args}) ≤ stream.span x{a}
  rw [← stream.length, ← stream.length]
  exact ({name}{args}).length_le").unwrap();
            let holes = " _".repeat(step.args.len());
            if p.quota_case.is_some() {
                write!(prefix, "refine Nat.le_trans (shorter{j}{holes}) ?_\n    ").unwrap();
            } else {
                writeln!(transfer, "  refine Nat.le_trans (shorter{j}{holes}) ?_").unwrap();
            }
        }
    }
    let consume = format!("exact consumes _ x{n}{inferred}");
    let mut matched = String::new();
    let conclusion = match (&p.quota_case, &p.program.functions[subject].equations) {
        (Some(case), _) => {
            let i = case.function;
            let decl = &p.program.functions[i];
            let (parameters, values) = measure::binders(&decl.inputs);
            let a = case.argument;
            writeln!(
                matched,
                "private theorem matchedBound{parameters} :
    span (f{i}{values}) ≤ x{a}.toNat := by
  cases x0 <;> simp only [f{i}]"
            )
            .unwrap();
            let Ok(Equations::Cases(rows)) = &decl.equations else {
                unreachable!()
            };
            for tag in 0..rows.len() {
                if tag == case.arm {
                    writeln!(matched, "  · {prefix}exact consumes _ x{a}{inferred}").unwrap();
                } else {
                    writeln!(matched, "  · exact Nat.zero_le _").unwrap();
                }
            }
            let mut actual = String::from("exact matchedBound");
            for j in 0..decl.inputs.len() {
                if j == a {
                    write!(actual, " x{n}").unwrap();
                } else {
                    actual.push_str(" _");
                }
            }
            actual
        }
        (_, Ok(Equations::Return(Value::Branch(op, test, yes, _)))) => {
            // The other arm is a checked terminal. Split on the actual
            // condition, with no premise from the branch in either proof.
            let stop = "exact Nat.zero_le _";
            let (left, right) = if matches!(**yes, Value::Apply(..)) {
                (consume.as_str(), stop)
            } else {
                (stop, consume.as_str())
            };
            // Reduce the tuple pattern in entry before selecting the
            // conditional. A bare split can instead select that pattern.
            let condition = comparison(*op, &term(&test[0]), &term(&test[1]));
            format!(
                "change span (f{subject} {args}) ≤ x{n}.toNat
  unfold f{subject}
  by_cases h : {condition}
  · rw [if_pos h]
    {left}
  · rw [if_neg h]
    {right}"
            )
        }
        _ => consume,
    };
    writeln!(
        out,
        "theorem consumes (xs : D{t}) (n : BitVec 64){state} :
    span (f{f} xs n{registers}) ≤ n.toNat := by
  induction xs generalizing n{registers} <;> simp only [{unfold}]
  all_goals repeat' split
  all_goals try simp only [span]
  all_goals solve_by_elim [HaleIR.boundStep, Nat.zero_le, Ne.symm]
{matched}theorem referenceBound {binders} :
    span (entry{reference} ({tuple})) ≤ x{n}.toNat := by
{transfer}  {conclusion}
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
    scoped_routes(out, i, laws, finish, "")
}

fn scoped_routes(
    out: &mut String,
    i: &str,
    laws: &[BitLaw],
    finish: &str,
    scope: &str,
) -> Vec<(usize, String)> {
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
        writeln!(
            out,
            "theorem {name}{bind} : {lhs} {relation} {rhs} := by
  have h : ∀ ρ : HaleIR.Inputs {width}, (@HaleIR.eval {width} ρ .word {a}) {relation} (@HaleIR.eval {width} ρ .word {b}) := by
    have checked := {proof}
    exact checked
  have result := h (fun i => ([{env}] : List (BitVec 64)).get i)
  {finish}"
        )
        .unwrap();
        let name = format!("{scope}{name}");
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
    route_steps(route_rules(out, i, laws, finish), guards)
}

fn route_steps(mut rules: Vec<(usize, String)>, guards: &str) -> String {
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
    replay: &Replay<'_>,
    scope: &str,
    cases: &[Prefix],
    defs: &str,
) -> String {
    let inputs = &replay.program.functions[i].inputs;
    let (vars, actual) = measure::binders(inputs);
    let mut params = String::new();
    let mut arguments = String::new();
    for (j, t) in inputs.iter().enumerate().skip(1) {
        write!(params, " (x{j} : {})", sort(*t)).unwrap();
        write!(arguments, " x{j}").unwrap();
    }
    // The recursive proof applies to all caller arguments on the strict
    // tail. Slots reserved for those arguments precede the pattern fields.
    let general = if params.is_empty() {
        String::new()
    } else {
        format!("∀{params}, ")
    };
    let mut arms = String::new();
    // Short endings and the last arbitrary tail use the same reduction
    // of closed phase tests. Otherwise a reader may unfold both arms.
    let config = if inputs.len() > 1 || cases.iter().any(|case| case.guard.is_some()) {
        " (config := { decide := true })"
    } else {
        ""
    };
    for (k, case) in cases.iter().enumerate() {
        let id = format!("prefix_{i}_{k}");
        let route = replay
            .phase_routes
            .steps(out, scope, &id, Some(k), &case.laws, replay.guards);
        let mut binders = String::new();
        let mut args = String::new();
        for (j, t) in case.fields.iter().enumerate() {
            let j = j + 1;
            write!(binders, " (x{j} : {})", sort(*t)).unwrap();
            write!(args, " x{j}").unwrap();
        }
        let mut prepare = String::new();
        if let Some(j) = case.tail {
            write!(
                binders,
                " (ih : {general}f{i} x{j}{arguments} = f{reference} x{j}{arguments})"
            )
            .unwrap();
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
            "theorem {id}{binders} : f{i} {pat}{arguments} = f{reference} {pat}{arguments} := by{prepare}
  {finish}"
        )
        .unwrap();
        writeln!(arms, "  | {pat} => exact {id}{args}").unwrap();
    }
    writeln!(
        out,
        "theorem induction_{i}{vars} : f{i}{actual} = f{reference}{actual} := by
  match x0 with
{arms}termination_by structural x0"
    )
    .unwrap();
    format!("exact induction_{i}{actual}")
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
    replay: &Replay,
) -> String {
    let mut direct = String::new();
    let mut branches_checked = String::new();
    for (k, law) in lemma.guarded.iter().enumerate() {
        let name = format!("guarded_{i}_{k}");
        guarded::emit_case(out, &name, law, Some(&replay.phase_routes.tables));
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
    let route = routes(out, i, &lemma.bits, replay.guards);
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

// A nonrecursive match unfolds to a bare match even on a variable.
// Preserve its head until a constructor or a checked distribution
// rule can fire. This also lets helper equations match inside an IH.
fn value_calls(v: &Value, id: usize) -> bool {
    let sub = |x: &Value| value_calls(x, id);
    match v {
        Value::Apply(i, xs) => *i == id || xs.iter().any(sub),
        Value::Construct(_, _, xs) => xs.iter().any(sub),
        Value::Binary(_, a, b) => sub(a) || sub(b),
        Value::Branch(_, test, a, b) => test.iter().any(sub) || sub(a) || sub(b),
        _ => false,
    }
}

fn def_rule(program: &hale_model::proof::structural::Program, i: usize) -> String {
    let f = &program.functions[i];
    if let Ok(Equations::Cases(rows)) = &f.equations {
        if matches!(f.result, Sort::Data(_)) && !rows.iter().any(|r| value_calls(r, i)) {
            return (1..=rows.len())
                .map(|j| format!("f{i}.eq_{j}"))
                .collect::<Vec<_>>()
                .join(", ");
        }
    }
    format!("f{i}")
}

fn collect_value_fns(v: &Value, out: &mut BTreeSet<usize>) {
    match v {
        Value::Apply(i, xs) => {
            out.insert(*i);
            for x in xs {
                collect_value_fns(x, out);
            }
        }
        Value::Construct(_, _, xs) => {
            for x in xs {
                collect_value_fns(x, out);
            }
        }
        Value::Binary(_, a, b) => {
            collect_value_fns(a, out);
            collect_value_fns(b, out);
        }
        Value::Branch(_, test, a, b) => {
            for x in test.iter() {
                collect_value_fns(x, out);
            }
            collect_value_fns(a, out);
            collect_value_fns(b, out);
        }
        Value::Slot(_) | Value::Lit(_) => {}
    }
}

fn collect_comparison_fns(c: &Comparison, out: &mut BTreeSet<usize>) {
    match c {
        Comparison::Aligned(law, a, b) => {
            collect_value_fns(&law.left, out);
            collect_value_fns(&law.right, out);
            collect_comparison_fns(a, out);
            collect_comparison_fns(b, out);
        }
        Comparison::Balanced(_, a, b)
        | Comparison::Left(a, b)
        | Comparison::Right(a, b)
        | Comparison::Shared(a, b)
        | Comparison::Apply(a, b) => {
            collect_comparison_fns(a, out);
            collect_comparison_fns(b, out);
        }
        Comparison::Same
        | Comparison::Impossible
        | Comparison::Words
        | Comparison::Routed(..)
        | Comparison::Sum(..) => {}
    }
}

fn collect_guarded_fns(g: &Guarded, out: &mut BTreeSet<usize>) {
    collect_value_fns(&g.left, out);
    collect_value_fns(&g.right, out);
    collect_comparison_fns(&g.structure, out);
    if let Some(Recovery::Mask(a, b, _) | Recovery::Fields(a, b, _)) = &g.recovery {
        collect_value_fns(a, out);
        collect_value_fns(b, out);
    }
}

fn collect_lemma_fns(l: &Lemma, out: &mut BTreeSet<usize>) {
    collect_value_fns(&l.left, out);
    collect_value_fns(&l.right, out);
    for (_, v) in &l.params {
        collect_value_fns(v, out);
    }
    for g in &l.guarded {
        collect_guarded_fns(g, out);
    }
}

fn collect_prefix_fns(p: &Prefix, out: &mut BTreeSet<usize>) {
    collect_value_fns(&p.input, out);
    if let Some(g) = &p.guard {
        collect_guarded_fns(g, out);
    }
}

fn collect_step_fns(steps: &[FoldStep], seeds: &mut BTreeSet<usize>) {
    for step in steps {
        seeds.extend([step.entry, step.reference]);
        collect_value_fns(&step.left, seeds);
        collect_value_fns(&step.right, seeds);
    }
}

fn collect_derivation_seeds(derivation: &Derivation, seeds: &mut BTreeSet<usize>) {
    match derivation {
        Derivation::Modular(m) => {
            seeds.extend([m.fold, m.formula]);
            seeds.extend(m.summaries.iter().copied());
            if let Some(obs) = m.observe {
                seeds.insert(obs);
            }
            if let Some((actual, _)) = &m.terminal {
                seeds.insert(*actual);
            }
        }
        Derivation::Cursor(plan) => {
            seeds.insert(plan.reader);
            collect_value_fns(&plan.cursor, seeds);
            for (_, law) in &plan.observers {
                collect_lemma_fns(law, seeds);
            }
        }
        Derivation::Supply(plan) => {
            seeds.extend([plan.fold, plan.extension]);
            seeds.extend(plan.summaries.iter().map(|(k, _)| *k));
            collect_value_fns(&plan.advance, seeds);
            collect_value_fns(&plan.exposed, seeds);
            collect_value_fns(&plan.original, seeds);
            collect_value_fns(&plan.extra, seeds);
        }
        Derivation::Transport(plan) => {
            seeds.extend([plan.producer, plan.consumer]);
            for &(id, _) in &plan.helpers {
                seeds.insert(id);
            }
            collect_lemma_fns(&plan.lemma, seeds);
        }
        Derivation::Guard(law) => collect_guarded_fns(law, seeds),
        Derivation::Measure(m) => {
            seeds.insert(m.observer);
            for s in &m.steps {
                seeds.insert(s.function);
                for p in &s.parameters {
                    collect_value_fns(p, seeds);
                }
                collect_value_fns(&s.delta, seeds);
            }
            if let Some(cd) = &m.countdown {
                if let Some(rep) = &cd.repetition {
                    for cell in &rep.cells {
                        collect_value_fns(cell, seeds);
                    }
                    collect_value_fns(&rep.result, seeds);
                }
                if let Some((a, b)) = &cd.factored {
                    collect_value_fns(a, seeds);
                    collect_value_fns(b, seeds);
                }
            }
        }
        Derivation::Rewrite { steps, .. }
        | Derivation::Closure { steps, .. }
        | Derivation::Dispatch { steps, .. } => {
            if let Derivation::Dispatch { call, .. } = derivation {
                collect_value_fns(call, seeds);
            }
            for step in steps {
                seeds.extend([step.entry, step.reference]);
                collect_value_fns(&step.context, seeds);
                if let RewriteProof::Restricted { lemma, steps } = &step.proof {
                    collect_lemma_fns(lemma, seeds);
                    collect_step_fns(steps, seeds);
                }
                for arg in &step.args {
                    collect_value_fns(arg, seeds);
                }
            }
        }
        Derivation::FoldPrefixes { helper, cases, .. } => {
            collect_lemma_fns(helper, seeds);
            for case in cases {
                collect_prefix_fns(case, seeds);
            }
        }
        Derivation::Inspect { cases, reader } => {
            if let Some(step) = reader.as_deref() {
                collect_step_fns(std::slice::from_ref(step), seeds);
            }
            for case in cases {
                for link in case.paths.iter().flatten() {
                    match link {
                        Conversion::Reduce { left, right, suffix } => {
                            collect_value_fns(left, seeds);
                            collect_value_fns(right, seeds);
                            if let Some((_, t)) = suffix {
                                collect_value_fns(t, seeds);
                            }
                        }
                        Conversion::Reader { context, args } => {
                            collect_value_fns(context, seeds);
                            for arg in args {
                                collect_value_fns(arg, seeds);
                            }
                        }
                        Conversion::Word { context, equation } => {
                            collect_value_fns(context, seeds);
                            collect_guarded_fns(equation, seeds);
                        }
                    }
                }
                if let Some(g) = &case.guard {
                    collect_guarded_fns(g, seeds);
                }
            }
        }
        Derivation::Prefixes(cases) => {
            for case in cases {
                collect_prefix_fns(case, seeds);
            }
        }
        Derivation::Fold { helper, outer, .. } => {
            collect_lemma_fns(helper, seeds);
            collect_lemma_fns(outer, seeds);
        }
        Derivation::Aligned(steps) => collect_step_fns(steps, seeds),
        Derivation::Inline { steps, unfold } => {
            seeds.extend(unfold);
            collect_step_fns(steps, seeds);
        }
        Derivation::FoldSteps { steps, outer } => {
            collect_lemma_fns(outer, seeds);
            collect_step_fns(steps, seeds);
        }
        Derivation::FoldResults(plan) => {
            for step in &plan.steps {
                collect_value_fns(step, seeds);
            }
            for state in &plan.states {
                collect_value_fns(&state.result, seeds);
                if let Some(guard) = &state.equality {
                    collect_guarded_fns(guard, seeds);
                }
                for v in &state.witnesses {
                    collect_value_fns(v, seeds);
                }
            }
        }
        Derivation::Phases(lemmas) => {
            for l in lemmas {
                collect_lemma_fns(l, seeds);
            }
        }
        Derivation::Staged(plan) => {
            collect_value_fns(&plan.left, seeds);
            collect_value_fns(&plan.right, seeds);
            for lemma in &plan.lemmas {
                collect_lemma_fns(lemma, seeds);
            }
            for arm in &plan.arms {
                if let Some((_, reader)) = &arm.continuation {
                    collect_value_fns(reader, seeds);
                }
                for step in &arm.steps {
                    if let Some([a, b]) = &step.actual {
                        collect_value_fns(a, seeds);
                        collect_value_fns(b, seeds);
                    }
                }
            }
        }
        Derivation::Congruence { context, lemma, .. } => {
            collect_value_fns(context, seeds);
            collect_lemma_fns(lemma, seeds);
        }
        Derivation::Split { lemma, .. } | Derivation::Direct(lemma) => {
            collect_lemma_fns(lemma, seeds);
        }
        Derivation::Precompose { producer, outer } => {
            seeds.insert(*producer);
            collect_lemma_fns(outer, seeds);
        }
        Derivation::Compose(c) => {
            seeds.extend([
                c.producer,
                c.consumer,
                c.intermediate,
                c.reference_producer,
                c.reference_consumer,
            ]);
            collect_lemma_fns(&c.outer, seeds);
            collect_lemma_fns(&c.inner, seeds);
        }
    }
}

struct Replay<'a> {
    phase_routes: &'a PhaseRoutes,
    program: &'a hale_model::proof::structural::Program,
    order: &'a [usize],
    top_wrappers: &'a [usize],
    stage: &'a str,
    defs: &'a str,
    guards: &'a str,
    proved: RefCell<BTreeMap<(usize, usize), String>>,
}

impl Replay<'_> {
    fn scoped_rules(
        &self,
        i: usize,
        reference: usize,
        derivation: &Derivation,
    ) -> (String, String, Option<String>) {
        let mut seeds = BTreeSet::from([i, reference]);
        collect_derivation_seeds(derivation, &mut seeds);
        let mut scope = seeds.clone();
        let mut queue: VecDeque<usize> = seeds.into_iter().collect();
        while let Some(fn_id) = queue.pop_front() {
            if let Some(f) = self.program.functions.get(fn_id) {
                let mut callees = BTreeSet::new();
                match &f.equations {
                    Ok(Equations::Return(v)) => collect_value_fns(v, &mut callees),
                    Ok(Equations::Cases(rows)) => {
                        for row in rows {
                            collect_value_fns(row, &mut callees);
                        }
                    }
                    Err(_) => {}
                }
                for callee in callees {
                    if scope.insert(callee) {
                        queue.push_back(callee);
                    }
                }
            }
        }
        let mut def_items = Vec::new();
        let mut cases = Vec::new();
        let mut distribution = Vec::new();
        let mut branches = String::new();
        for &fn_id in self.order {
            if !scope.contains(&fn_id) {
                continue;
            }
            def_items.push(def_rule(self.program, fn_id));
            let f = &self.program.functions[fn_id];
            let Ok(Equations::Cases(rows)) = &f.equations else {
                if matches!(f.result, Sort::Data(_)) {
                    distribution.push(format!("f{fn_id}"));
                }
                continue;
            };
            if matches!(f.result, Sort::Data(_)) {
                cases.push(def_rule(self.program, fn_id));
                distribution.extend((1..=rows.len()).map(|j| format!("f{fn_id}.eq_{j}")));
            }
            write!(branches, ", branch_{fn_id}").unwrap();
        }
        for &fn_id in self.top_wrappers {
            if scope.contains(&fn_id) {
                cases.push(format!("f{fn_id}"));
            }
        }
        let local_stage = if !branches.is_empty() && !cases.is_empty() {
            format!(" <;> (try simp only [{}{branches}])", cases.join(", "))
        } else {
            String::new()
        };
        let local_distribution = (!branches.is_empty() && !distribution.is_empty())
            .then(|| format!("{}{branches}", distribution.join(", ")));
        let local_defs = if def_items.is_empty() {
            format!("{ARITHMETIC}, {}{branches}", self.guards)
        } else {
            format!(
                "{}, {ARITHMETIC}, {}{branches}",
                def_items.join(", "),
                self.guards
            )
        };
        (local_defs, local_stage, local_distribution)
    }

    fn cached_equality(&self, a: usize, b: usize, args: &str) -> Option<String> {
        let proved = self.proved.borrow();
        if let Some(thm) = proved.get(&(a, b)) {
            return Some(format!("exact {thm}{args}"));
        }
        if let Some(thm) = proved.get(&(b, a)) {
            return Some(format!("exact ({thm}{args}).symm"));
        }
        None
    }

    fn record_equality(&self, a: usize, b: usize, theorem: String) {
        if a == b {
            return;
        }
        let mut proved = self.proved.borrow_mut();
        if !proved.contains_key(&(a, b)) && !proved.contains_key(&(b, a)) {
            proved.insert((a, b), theorem);
        }
    }

    fn fold_rules(
        &self,
        out: &mut String,
        ns_path: &str,
        i: usize,
        steps: &[FoldStep],
        defs: &str,
        depth: usize,
    ) -> String {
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
            self.emit_step(out, ns_path, &ns, step, defs, depth);
            write!(rules, ", {ns}.step_rule").unwrap();
        }
        rules
    }

    fn emit_step(
        &self,
        out: &mut String,
        ns_path: &str,
        ns: &str,
        step: &FoldStep,
        defs: &str,
        depth: usize,
    ) {
        let child_ns = format!("{ns_path}.{ns}");
        writeln!(out, "namespace {ns}").unwrap();
        let (a, b) = (step.entry, step.reference);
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
        let evidence = self
            .cached_equality(a, b, &args)
            .unwrap_or_else(|| self.evidence_in(out, &child_ns, a, b, &step.proof, "", depth + 1));
        let lhs = term(&step.left);
        let rhs = term(&step.right);
        // A seeded modular summary eliminates identity factors in
        // the normalized equation. Trying definitional equality
        // first can expand the signed remainder on symbolic words.
        let direct = if matches!(step.proof, Derivation::Modular(_)) {
            String::new()
        } else {
            format!("first | exact equality{args} | ")
        };
        writeln!(
            out,
            "theorem equality{binders} : f{a}{args} = f{b}{args} := by
  {evidence}
theorem step_rule{binders} : {lhs} = {rhs} := by
  {direct}simpa (config := {{ decide := true, failIfUnchanged := false }}) only [{defs}] using equality{args}
end {ns}"
        )
        .unwrap();
        self.record_equality(a, b, format!("{child_ns}.equality"));
    }

    fn evidence_in(
        &self,
        out: &mut String,
        ns_path: &str,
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
        let (local_defs, local_stage, local_distribution) =
            self.scoped_rules(i, reference, derivation);
        let stage = if arity > 1 { local_stage.as_str() } else { "" };
        let (defs, guards) = (local_defs.as_str(), self.guards);
        let prove = |out: &mut String, name: &str, data: usize, l: &Lemma| {
            induction(out, name, data, l, stage, defs, self)
        };
        let literal = |j: usize| {
            matches!(
                &self.program.functions[j].equations,
                Ok(Equations::Return(Value::Apply(_, xs))) if xs.iter().any(|x| matches!(x, Value::Lit(_)))
            )
        };
        match derivation {
            Derivation::Modular(m) => modular::emit(out, family, i, m),
            Derivation::Cursor(plan) => cursor::emit(out, self, i, reference, defs, plan),
            Derivation::Supply(plan) => supply::emit(out, self, i, plan),
            Derivation::Transport(plan) => transport::emit(out, self, i, family, plan),
            Derivation::Guard(law) => {
                let name = format!("guarded_entry_{i}");
                // A call left intact by conversion still denotes the
                // same definition. Let Lean check the endpoints without
                // expanding the builder in an unreachable alternative.
                let mut residual = BTreeSet::new();
                collect_guarded_fns(law, &mut residual);
                let retained = residual.into_iter().any(|j| {
                    matches!(
                        self.program.functions[j].equations,
                        Ok(Equations::Return(_))
                    )
                });
                let staged =
                    retained || law.recovery.is_some() && (literal(i) || literal(reference));
                guarded::emit_with(out, &name, law, staged, None);
                // Discovery reserved slot zero for the constructor subject.
                // This equation still quantifies over the whole subject.
                let args = law.slots.iter()
                    .map(|(n, _)| format!(" x{}", n - 1))
                    .collect::<String>();
                if staged {
                    format!("exact {name}{args}")
                } else {
                    format!("simpa only [{defs}{extra}] using {name}{args}")
                }
            }
            Derivation::Measure(m) => {
                measure::emit(out, self.program, i, reference, m, extra, guards)
            }
            Derivation::Rewrite { steps, .. }
            | Derivation::Closure { steps, .. }
            | Derivation::Dispatch { steps, .. } => {
                let mut terms = vec![];
                for (j, step) in steps.iter().enumerate() {
                    // Fresh names for auxiliary inductions. All steps use
                    // the same types and the same executable definitions.
                    // A composed seed can start with the same entry
                    // and step number as its parent. Distinguish them
                    // so Lean resolves the child equality unambiguously.
                    let ns = format!("Cut_{i}_{j}_{depth}");
                    let child_ns = format!("{ns_path}.{ns}");
                    writeln!(out, "namespace {ns}").unwrap();
                    let (a, b) = (step.entry, step.reference);
                    let entry = &self.program.functions[a];
                    let actual = step
                        .args
                        .iter()
                        .map(|v| format!(" {}", term(v)))
                        .collect::<String>();
                    let context = term(&step.context);
                    let ty = sort(entry.result);
                    let mut equality = match &step.proof {
                        RewriteProof::Restricted { lemma, steps } => {
                            // This induction quantifies a projected register. Apply
                            // it at this site only. Conversion checks the arguments
                            // on both ends of the enclosing transitivity step.
                            let Sort::Data(k) = entry.inputs[0] else {
                                unreachable!()
                            };
                            let rules = if steps.is_empty() {
                                defs.to_owned()
                            } else {
                                self.fold_rules(out, &child_ns, a, steps, defs, depth + 1)
                            };
                            induction(out, &a.to_string(), k, lemma, stage, &rules, self);
                            writeln!(out, "end {ns}").unwrap();
                            format!("({ns}.induction_{a}{actual})")
                        }
                        RewriteProof::Universal(proof) => {
                            let binders = entry
                                .inputs
                                .iter()
                                .enumerate()
                                .map(|(n, t)| format!(" (x{n} : {})", sort(*t)))
                                .collect::<String>();
                            let args = (0..entry.inputs.len())
                                .map(|n| format!(" x{n}"))
                                .collect::<String>();
                            let evidence = self.cached_equality(a, b, &args).unwrap_or_else(|| {
                                self.evidence_in(out, &child_ns, a, b, proof, "", depth + 1)
                            });
                            writeln!(
                                out,
                                "theorem equality{binders} : f{a}{args} = f{b}{args} := by
  {evidence}
end {ns}"
                            )
                            .unwrap();
                            self.record_equality(a, b, format!("{child_ns}.equality"));
                            format!("({ns}.equality{actual})")
                        }
                    };
                    if step.reverse {
                        equality = format!("(Eq.symm {equality})");
                    }
                    terms.push(format!(
                        "(congrArg (fun x{arity} : {ty} => {context}) {equality})"
                    ));
                }
                if let Derivation::Dispatch { at, call, .. } = derivation {
                    let Value::Apply(f, xs) = call.as_ref() else {
                        unreachable!()
                    };
                    let [Value::Branch(op, test, yes, no), rest @ ..] = xs.as_slice() else {
                        unreachable!("checked conditional argument")
                    };
                    let ty = sort(self.program.functions[*f].inputs[0]);
                    let tail = rest
                        .iter()
                        .map(|v| format!(" {}", term(v)))
                        .collect::<String>();
                    let guard = comparison(*op, &term(&test[0]), &term(&test[1]));
                    let lifted = format!(
                        "(apply_ite (fun x{arity} : {ty} => f{f} x{arity}{tail}) {guard} {} {})",
                        term(yes),
                        term(no)
                    );
                    terms.insert(*at, lifted);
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
                induction(
                    out,
                    &name,
                    *sub,
                    helper,
                    test.as_deref().unwrap_or(""),
                    defs,
                    self,
                );
                let rules = format!("{defs}, induction_{name}");
                prefixes(out, i, reference, self, ns_path, cases, &rules)
            }
            Derivation::Inspect { cases, reader } => {
                let reader_ns = format!("Reader_{i}_{depth}");
                if let Some(step) = reader.as_deref() {
                    self.emit_step(out, ns_path, &reader_ns, step, defs, depth);
                }
                let mut proof = String::from("match x0 with");
                for (k, case) in cases.iter().enumerate() {
                    let name = format!("inspect_{i}_{k}");
                    let mut binders = String::new();
                    let mut args = String::new();
                    for (slot, t) in (1..).zip(&case.fields) {
                        write!(binders, " (x{slot} : {})", sort(*t)).unwrap();
                        write!(args, " x{slot}").unwrap();
                    }
                    let checked = |out: &mut String, label: &str, law: &Guarded| {
                        guarded::emit_with(out, label, law, true, None);
                        let used = law
                            .slots
                            .iter()
                            .map(|(slot, _)| format!(" x{slot}"))
                            .collect::<String>();
                        format!("({label}{used})")
                    };
                    let mut chain = case.guard.as_ref().map_or_else(
                        || "rfl".to_string(),
                        |law| checked(out, &name, law),
                    );
                    // Each step checks just a few case reductions. Use
                    // opaque equality proofs so replay need never unfold a
                    // whole recursive prefix in one conversion.
                    for (side, path) in case.paths.iter().enumerate() {
                        for (j, pair) in path.iter().enumerate().rev() {
                            let link = format!("{name}_step_{side}_{j}");
                            let compose = |step: String, rest: &str| {
                                if side == 0 {
                                    format!("(Eq.trans {step} {rest})")
                                } else {
                                    format!("(Eq.trans {rest} (Eq.symm {step}))")
                                }
                            };
                            let (left, right, tail) = match pair {
                                Conversion::Reduce { left, right, suffix } => (left, right, suffix),
                                Conversion::Reader { context, args } => {
                                    let actual = args
                                        .iter()
                                        .map(|v| format!(" {}", term(v)))
                                        .collect::<String>();
                                    let hole = case.fields.len() + 1;
                                    let body = term(context);
                                    let ty = sort(f.result);
                                    let step = format!("(congrArg (fun x{hole} : {ty} => {body}) ({reader_ns}.step_rule{actual}))");
                                    chain = compose(step, &chain);
                                    continue;
                                }
                                Conversion::Word { context, equation } => {
                                    let eq = checked(out, &link, equation);
                                    let hole = case.fields.len() + 1;
                                    let body = term(context);
                                    let step = format!("(congrArg (fun x{hole} : BitVec 64 => {body}) {eq})");
                                    chain = compose(step, &chain);
                                    continue;
                                }
                            };
                            let (x, y) = (term(left), term(right));
                            let (suffix, actual) = if let Some((ty, tail)) = tail {
                                let var = case.fields.len() + 1;
                                (
                                    format!(" (x{var} : {})", sort(*ty)),
                                    format!(" {}", term(tail)),
                                )
                            } else {
                                (String::new(), String::new())
                            };
                            // Replay the matched reader equations explicitly. A single
                            // conversion can force both copies of a large continuation
                            // before comparing their arguments in an independent kernel.
                            let mut dispatch = BTreeSet::new();
                            if tail.is_some() {
                                collect_value_fns(left, &mut dispatch);
                                dispatch.retain(|&id| {
                                    let g = &self.program.functions[id];
                                    g.result == f.result
                                        && matches!(g.equations, Ok(Equations::Cases(_)))
                                });
                            }
                            let by = if dispatch.is_empty() {
                                "rfl".to_string()
                            } else {
                                let rules = dispatch
                                    .iter()
                                    .map(|id| format!("f{id}, "))
                                    .collect::<String>();
                                format!("by simp (config := {{ decide := true, failIfUnchanged := false }}) only [{rules}Int.lt_irrefl, ite_false, ite_true, BitVec.reduceEq, BitVec.reduceAdd, BitVec.reduceMul] <;> rfl")
                            };
                            writeln!(out, "theorem {link}{binders}{suffix} : {x} = {y} := {by}")
                                .unwrap();
                            chain = compose(format!("({link}{args}{actual})"), &chain);
                        }
                    }
                    write!(proof, "\n  | {} => exact {chain}", term(&case.input)).unwrap();
                }
                proof
            }
            Derivation::Prefixes(cases) => {
                prefixes(out, i, reference, self, ns_path, cases, defs)
            }
            Derivation::Fold { family: sub, helper, outer } => {
                let name = format!("helper_{i}");
                prove(out, &name, *sub, helper);
                let rules = format!("{defs}, induction_{name}");
                let args = induction(out, &i.to_string(), family, outer, stage, &rules, self);
                format!("simpa only [{defs}{extra}] using induction_{i} x0{args}")
            }
            Derivation::Aligned(steps) | Derivation::Inline { steps, .. } => {
                let mut rules = String::new();
                if let Derivation::Inline { unfold, .. } = derivation {
                    for f in unfold {
                        write!(rules, ", f{f}.eq_def").unwrap();
                    }
                }
                for (j, step) in steps.iter().enumerate() {
                    let mut ns = format!("Aligned_{i}_{depth}");
                    if j != 0 {
                        write!(ns, "_{j}").unwrap();
                    }
                    self.emit_step(out, ns_path, &ns, step, defs, depth);
                    write!(rules, ", {ns}.step_rule").unwrap();
                }
                // Expose the fully applied entries before induction. The
                // public theorem can package its arguments in a tuple.
                // Only unfold these entries and any explicitly selected
                // wrappers. Each rule must match the discovered calls.
                let cases = matches!(f.equations, Ok(Equations::Cases(_)));
                let args = (0..arity).map(|n| format!(" x{n}")).collect::<String>();
                let mut start = format!("change f{i}{args} = f{reference}{args}\n  ");
                if cases {
                    start.push_str("induction x0");
                    if arity > 1 {
                        start.push_str(" generalizing");
                        for j in 1..arity {
                            write!(start, " x{j}").unwrap();
                        }
                    }
                    start.push_str(" <;> ");
                }
                format!("{start}simp only [f{i}, f{reference}{rules}, *]")
            }
            Derivation::FoldSteps { steps, outer } => {
                let rules = self.fold_rules(out, ns_path, i, steps, defs, depth);
                let args = induction(out, &i.to_string(), family, outer, stage, &rules, self);
                if steps.is_empty() {
                    // simp may unfold a word-valued guard but leave the
                    // original decision instance attached to the test.
                    // Reduce the same guard inside that instance before
                    // moving the nested test to the outside.
                    let mut tests = BTreeSet::new();
                    for term in [&outer.left, &outer.right] {
                        if let Value::Branch(_, test, ..) = term {
                            if let Value::Apply(f, _) = test[0] {
                                tests.insert(format!("f{f}"));
                            }
                        }
                    }
                    let tests = tests.into_iter().collect::<Vec<_>>().join(", ");
                    writeln!(out, "  all_goals try dsimp +instances only [{tests}]\n  all_goals simp only [↓ite_lift_{i}_{depth}, BitVec.reduceEq, ite_true, ite_false]").unwrap();
                }
                format!("simpa only [{defs}{extra}] using induction_{i} x0{args}")
            }
            Derivation::Phases(lemmas) => phases::emit(out, self, ns_path, i, family, lemmas, defs),
            Derivation::FoldResults(plan) => reachable::emit(out, self.program, i, reference, plan),
            Derivation::Staged(plan) => {
                let scoped = Replay {
                    phase_routes: self.phase_routes,
                    program: self.program,
                    order: self.order,
                    top_wrappers: self.top_wrappers,
                    stage: &local_stage,
                    defs,
                    guards,
                    proved: RefCell::new(BTreeMap::new()),
                };
                staged::emit(out, &scoped, i, family, plan)
            }
            Derivation::Split { lemma, slot, value } => {
                let test = split_test(*slot, *value);
                let args = induction(out, &i.to_string(), family, lemma, &test, defs, self);
                format!("simpa only [{defs}{extra}] using induction_{i} x0{args}")
            }
            Derivation::Congruence {
                context,
                hole,
                lemma,
            } => {
                let args = prove(out, &i.to_string(), family, lemma);
                let ty = sort(*hole);
                let body = term(context);
                format!("simpa only [{defs}{extra}] using congrArg (fun x{arity} : {ty} => {body}) (induction_{i} x0{args})")
            }
            Derivation::Direct(lemma) => {
                let args = prove(out, &i.to_string(), family, lemma);
                // The induction discharges closed branch tests before
                // unfolding both continuations. Use the same order at
                // a guarded wrapper that supplies a literal argument.
                let staged = !lemma.guarded.is_empty()
                    && (matches!(lemma.left, Value::Branch(..)) && literal(i)
                        || matches!(lemma.right, Value::Branch(..)) && literal(reference));
                let config = if staged {
                    " (config := { decide := true })"
                } else {
                    ""
                };
                // Specializing a replacement accumulator at its original
                // value recovers the unchanged result on both branches.
                let restore = if matches!(&lemma.right,
                    Value::Branch(hale_model::proof::Compare::Eq, test, yes, no)
                        if test[0] == **no && **yes == Value::Slot(arity)
                            && matches!(**no, Value::Apply(f, _) if f == reference)
                            && lemma.params.last().is_some_and(|(_, seed)| *seed == test[1]))
                    && lemma.params.len() == arity
                {
                    ", show ∀ x k : BitVec 64, (if x = k then k else x) = x from by intro x k; split <;> simp_all"
                } else {
                    ""
                };
                let check = format!(
                    "simpa{config} only [{defs}{extra}{restore}] using induction_{i} x0{args}"
                );
                // At the public equation a data producer may still be
                // hidden behind a constructor helper. Unfolding a lookup
                // in its guard first can prevent branch_i from matching.
                // In that case distribute while word helpers are opaque.
                match local_distribution.as_deref() {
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

pub(super) fn statement(
    out: &mut String,
    n: u32,
    p: &Proof<'_>,
    modules: &mut super::equations::Modules,
) -> (String, String) {
    let phase_routes = modules.start();
    let start = out.len();
    let ns = format!("HaleIR.Equations{n}");
    // Keep this local to the emitted equations. A single constructor
    // can expose several layers of recursive conditionals.
    writeln!(
        out,
        "\nnamespace {ns}\nset_option maxRecDepth 2048\nset_option linter.unusedSimpArgs false\nset_option linter.unusedVariables false"
    )
    .unwrap();
    // The command's own observers are defined here too. The rewriting
    // below names the claim's functions only.
    let functions = super::super::structural_functions(p);
    for k in hale_types::proof::structural::families(p.program, &functions) {
        writeln!(out, "inductive D{k} where").unwrap();
        for (j, (_, fields)) in p.program.families[k].variants.iter().enumerate() {
            let args = fields
                .iter()
                .map(|t| format!("{} → ", sort(*t)))
                .collect::<String>();
            writeln!(out, "  | c{j} : {args}D{k}").unwrap();
        }
    }
    for &i in &functions {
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
    // The recursive argument of a consumer can be conditional. Keep
    // the rewrite at that argument only. Splitting arbitrary parameters
    // would duplicate unrelated state on both branches.
    for &i in &p.order {
        let f = &p.program.functions[i];
        let Ok(Equations::Cases(_)) = &f.equations else {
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
    let mut top_wrappers = Vec::new();
    for i in std::iter::once(reference).chain(p.entries.iter().map(|(_, i, _)| *i)) {
        if matches!(p.program.functions[i].equations, Ok(Equations::Return(_))) {
            top_wrappers.push(i);
        }
    }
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
    let root_ns = format!("_root_.{ns}");
    let replay = Replay {
        phase_routes,
        program: p.program,
        order: &p.order,
        top_wrappers: &top_wrappers,
        stage: "",
        defs: "",
        guards,
        proved: RefCell::new(BTreeMap::new()),
    };
    let inputs = &p.program.functions[reference].inputs;
    let entry_binders = inputs
        .iter()
        .enumerate()
        .map(|(k, t)| format!(" (x{k} : {})", sort(*t)))
        .collect::<String>();
    let entry_args = (0..arity).map(|k| format!(" x{k}")).collect::<String>();
    let entry_witness = if arity == 1 {
        "x0".to_string()
    } else {
        let tuple = (0..arity)
            .map(|k| format!("x{k}"))
            .collect::<Vec<_>>()
            .join(", ");
        format!("({tuple})")
    };
    for (_, i, derivation) in &p.entries {
        let target = run(*i);
        let extra = if arity > 1 {
            format!(", {target}, {spec_run}")
        } else {
            String::new()
        };
        let evidence = replay.evidence_in(out, &root_ns, *i, reference, derivation, &extra, 0);
        writeln!(
            out,
            "theorem returns_{i} : HaleIR.{relation} {target} {spec_run} := by
  {intro}
  {evidence}"
        )
        .unwrap();
        if *i != reference {
            writeln!(
                out,
                "private theorem entry_eq_{i}{entry_binders} : f{i}{entry_args} = f{reference}{entry_args} := returns_{i} {entry_witness} trivial"
            )
            .unwrap();
            replay.record_equality(*i, reference, format!("{root_ns}.entry_eq_{i}"));
        }
    }
    writeln!(out, "end {ns}\n").unwrap();
    let equations = start..out.len();
    capacity(out, n, p, &ns);
    let start = out.len();
    let end = execution::emit(out, p, n, &ns);
    modules.record(equations, start..end);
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
