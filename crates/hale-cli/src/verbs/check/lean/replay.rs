//! Lean statements for per-member evidence. All binders are positional.
//! No source identifier is interpolated as Lean code.
use hale_model::proof::{Compare, Condition, Term};
use hale_types::proof::Evidence;

mod program;
pub(super) use program::binds_calls;
mod records;
pub(super) mod refinement;
pub(super) mod sampling;

pub(crate) fn expr(t: &Term, changed: Option<usize>) -> String {
    render_expr(t, changed, |k| format!("({k} : BitVec 64)"))
}

fn render_expr(t: &Term, changed: Option<usize>, literal: fn(i64) -> String) -> String {
    named_word(t, &|i| parameter(i, changed), literal)
}

fn parameter(i: usize, changed: Option<usize>) -> String {
    if Some(i) == changed { "other".into() } else { format!("x{i}") }
}

// Use the same operations, literal representation and signed comparisons
// for positional proof roots and the public definitions in Main.
pub(super) fn named_word(t: &Term, arg: &dyn Fn(usize) -> String, literal: fn(i64) -> String) -> String {
    let child = |x| named_word(x, arg, literal);
    match t {
        Term::Arg(i) => arg(*i),
        Term::Lit(k) => literal(*k),
        Term::Neg(x) => format!("(-{})", child(x)),
        Term::BitNot(x) => format!("({} ^^^ {})",child(x),literal(-1)),
        Term::Shl(x,k) => format!("({} <<< ({k} : Nat))",child(x)),
        Term::Shr(x,k) => format!("({} >>> ({k} : Nat))",child(x)),
        Term::BitAnd(x,y) => format!("({} &&& {})",child(x),child(y)),
        Term::BitOr(x,y) => format!("({} ||| {})",child(x),child(y)),
        Term::BitXor(x,y) => format!("({} ^^^ {})",child(x),child(y)),
        Term::Add(x, y) => format!("({} + {})", child(x), child(y)),
        Term::Sub(x, y) => format!("({} - {})", child(x), child(y)),
        Term::If(p, x, y) => format!(
            "(if {} then {} else {})",
            named_condition(p, arg, literal),
            child(x),
            child(y)
        ),
        Term::Mul(x, y) => format!("({} * {})", child(x), child(y)),
        Term::Repeat(n, x, s) => format!(
            "(HaleControl.repeatAdd {} {} {})",
            child(n),
            child(x),
            child(s)
        ),
    }
}

pub(crate) fn condition(c: &Condition<usize>, changed: Option<usize>) -> String {
    named_condition(c, &|i| parameter(i, changed), |k| format!("({k} : BitVec 64)"))
}

// Keep the word representation the same inside and outside guards.
// Structural rewrites need exact literal syntax on both sides.
pub(super) fn named_condition(c: &Condition<usize>, arg: &dyn Fn(usize) -> String, literal: fn(i64) -> String) -> String {
    let sub = |p| named_condition(p, arg, literal);
    match c {
        Condition::Bool(b) => if *b { "True" } else { "False" }.into(),
        Condition::Compare(op, a, b) => {
            let x = named_word(a, arg, literal);
            let y = named_word(b, arg, literal);
            match op {
                Compare::Eq => format!("({x} = {y})"),
                Compare::Ne => format!("({x} ≠ {y})"),
                c => format!("(({x}).toInt {} ({y}).toInt)", c.symbol()),
            }
        }
        Condition::Not(p) => format!("(¬ {})", sub(p)),
        Condition::And(p, q) => format!("({} ∧ {})", sub(p), sub(q)),
        Condition::Or(p, q) => format!("({} ∨ {})", sub(p), sub(q)),
        Condition::Implies(p, q) => format!("({} → {})", sub(p), sub(q)),
    }
}

mod position;
pub(super) mod quantity;
mod structural;
pub(super) use structural::PhaseRoutes;
pub(super) use structural::{map_count, prefix_lemma};
pub(super) use structural::{comparison as structural_comparison,term as structural_term};
pub(in crate::verbs::check::lean) use structural::{calls as structural_calls, reaches};
mod invocation;
mod interval;
pub(super) mod buffer;

pub(super) fn uses_position(ev: &Evidence<'_>) -> bool {
    match ev {
        Evidence::Position(_) => true,
        Evidence::Buffer { scalar, .. } => uses_position(scalar),
        _ => false,
    }
}

pub(super) fn uses_interval(ev: &Evidence<'_>) -> bool {
    match ev {
        Evidence::Universal { interval: Some(_), .. } => true,
        Evidence::Buffer { scalar, .. } => uses_interval(scalar),
        _ => false,
    }
}

pub(super) fn uses_algebra(ev: &Evidence<'_>) -> bool {
    match ev {
        Evidence::Algebra(_) => true,
        Evidence::Universal {
            interval: Some(cert),
            ..
        } => hale_types::proof::interval::uses_algebra_cert(cert),
        Evidence::Refinement { entries, .. } => entries.iter().any(|(_, _, p)| p.is_some()),
        Evidence::Buffer { scalar, .. } => uses_algebra(scalar),
        _ => false,
    }
}

// Retry without the global hint database when expansion of nonlinear
// signed guards into remainders exhausts recursion before a case split.
// Comparing a selected word can require more than the default nine
// splits. Keep a bounded fallback for that proof on the original goal.
const SOLVE: &str = "by first | grind | grind [BitVec.eq_of_toInt_eq] | grind only | grind (splits := 18) [BitVec.eq_of_toInt_eq]";

fn control(p: &Condition<usize>) -> String {
    match p {
        Condition::Bool(_) => ".atom".into(),
        Condition::Compare(_, a, b) => format!("(.binary {} {})", flow(a), flow(b)),
        Condition::Not(x) => format!("(.unary {})", control(x)),
        Condition::And(a, b) | Condition::Or(a, b) | Condition::Implies(a, b) => {
            format!("(.binary {} {})", control(a), control(b))
        }
    }
}

fn flow(t: &Term) -> String {
    match t {
        Term::Arg(_) | Term::Lit(_) => ".atom".into(),
        Term::Repeat(n, x, s) => format!("(.binary {} (.range {} {}))", flow(s), flow(n), flow(x)),
        Term::If(p, x, y) => format!("(.branch {} {} {})", control(p), flow(x), flow(y)),
        Term::Neg(x) | Term::BitNot(x) => format!("(.unary {})", flow(x)),
        Term::Shl(x,_) | Term::Shr(x,_) => format!("(.binary {} .atom)",flow(x)),
        Term::BitAnd(x,y) | Term::BitOr(x,y) | Term::BitXor(x,y) => format!("(.binary {} {})",flow(x),flow(y)),
        Term::Add(x, y) | Term::Sub(x, y) | Term::Mul(x, y) => {
            format!("(.binary {} {})", flow(x), flow(y))
        }
    }
}

fn equality(n: usize, lhs: &Term, rhs: &Term, changed: Option<usize>) -> String {
    let mut binders = (0..n).map(|i| format!("x{i}")).collect::<Vec<_>>();
    if changed.is_some() {
        binders.push("other".into())
    }
    let forall = if binders.is_empty() {
        String::new()
    } else {
        format!("∀ {} : BitVec 64, ", binders.join(" "))
    };
    format!("({forall}{} = {})", expr(lhs, None), expr(rhs, changed))
}

/// Instantiate the reachable-state eliminator with the requested law
/// and its inferred support. No fact is added as an assumption.
pub(super) fn induction_witness(
    machine: &hale_model::proof::StateMachine,
    strengthened: bool,
    fields: &str,
    property: &str,
    proof: &str,
) -> String {
    if !strengthened {
        return format!("h (fun {fields} => {property}) ({proof})");
    }
    let support = basis(machine);
    format!("(h (fun {fields} => {property} ∧ {support}) ({proof})).1")
}

pub(super) fn basis(machine: &hale_model::proof::StateMachine) -> String {
    machine
        .saturation
        .basis
        .iter()
        .map(|p| condition(p, None))
        .collect::<Vec<_>>()
        .join(" ∧ ")
}

/// Check the entire nonempty fixed point as the reachable property.
/// This uses exactly the constructors and writes of explicit state laws.
pub(super) fn inferred(machine: &hale_model::proof::StateMachine) -> (String, String) {
    induction(false, machine, machine.fields.len(), basis(machine))
}

fn induction(
    strengthened: bool,
    machine: &hale_model::proof::StateMachine,
    inputs: usize,
    property: String,
) -> (String, String) {
    let fields = vars(machine.fields.len());
    let args = vars(inputs);
    let table = table(machine);
    let statement = format!("(∀ {args} : BitVec 64, HaleHistory.reachable {table} (fun inv => inv {fields}) → {property})");
    let proof = (1..machine.initial.len() + machine.writes.len())
        .fold("by grind".to_owned(), |rest, _| {
            format!("And.intro (by grind) ({rest})")
        });
    (
        statement,
        format!(
            "fun {args} h => {}",
            induction_witness(machine, strengthened, &fields, &property, &proof)
        ),
    )
}

fn vars(n: usize) -> String {
    (0..n)
        .map(|i| format!("x{i}"))
        .collect::<Vec<_>>()
        .join(" ")
}

/// Give the prefix certificate a list of individually addressable write
/// rules. Folding this list recovers the induction table by reduction.
pub(super) fn frame_rules(machine: &hale_model::proof::StateMachine, locus: usize) -> String {
    let (predicate, mut cases) = table_cases(machine);
    let writes = cases.split_off(machine.initial.len());
    let rules = writes
        .iter()
        .map(|w| format!("fun inv => {w}"))
        .collect::<Vec<_>>()
        .join(",\n    ");
    cases.push(format!("HaleIR.frameRules frame_rules_{locus} inv"));
    format!("def frame_rules_{locus} : List (({predicate}) → Prop) :=\n  [ {rules} ]\n\
        def frame_closed_{locus} (inv : {predicate}) : Prop :=\n  {}", cases.join(" ∧ "))
}

fn table(machine: &hale_model::proof::StateMachine) -> String {
    let (predicate, cases) = table_cases(machine);
    format!("(fun inv : {predicate} => {})", cases.join(" ∧ "))
}

/// The same initial states and visible transitions for every consumer.
fn table_cases(machine: &hale_model::proof::StateMachine) -> (String, Vec<String>) {
    let d = machine.fields.len();
    let fields = vars(d);
    let predicate_type = format!("{}Prop", "BitVec 64 → ".repeat(d));
    let app = |values: &[Term]| {
        let words = values
            .iter()
            .map(|t| expr(t, None))
            .collect::<Vec<_>>()
            .join(" ");
        format!("(inv {words})")
    };
    let mut cases = machine.initial.iter().map(|s| app(s)).collect::<Vec<_>>();
    for w in &machine.writes {
        cases.push(format!(
            "(∀ {} : BitVec 64, inv {fields} → {})",
            vars(d + w.parameters),
            app(&w.after)
        ));
    }
    (predicate_type, cases)
}

pub(super) fn uses_bits(ev: &Evidence<'_>) -> bool {
    use hale_types::proof::bits::certifies;
    match ev {
        Evidence::Buffer {scalar, ..} => uses_bits(scalar),
        Evidence::Structural(p) => p.entries.iter().any(|(_,_,proof)| proof.uses_bits()),
        Evidence::Universal {goal: Condition::Compare(Compare::Eq,x,y), ..} => certifies(x,y),
        Evidence::Refinement {entries, reference, ..} =>
            entries.iter().any(|(_, t, ap)| ap.is_none() && certifies(t, reference.1)),
        _ => false,
    }
}

/// One conjunct per member. Even multiple members with identical
/// arithmetic have their own obligation.
pub(super) fn statement(
    rows: &[Evidence<'_>],
    ordinal: u32,
    definitions: &mut String,
    routine_sites: Option<&[(usize, usize)]>,
    phase_routes: &PhaseRoutes,
) -> (String, String, Vec<serde_json::Value>) {
    statements(rows, ordinal, 0, definitions, None, routine_sites, phase_routes)
}

fn statements(
    rows: &[Evidence<'_>],
    ordinal: u32,
    first: usize,
    definitions: &mut String,
    array: Option<(usize, &hale_model::proof::Buffer)>,
    routine_sites: Option<&[(usize, usize)]>,
    phase_routes: &PhaseRoutes,
) -> (String, String, Vec<serde_json::Value>) {
    let mut adapters = Vec::new();
    assert!(!rows.is_empty());
    let mut goals = Vec::new();
    let mut proofs = Vec::new();
    for row in rows.iter().rev() {
        let (goal, tactic) = match row {
            Evidence::Buffer {function, source, post, scalar} => {
                let member = first + rows.len() - goals.len() - 1;
                let (goal, proof, extra) = buffer::statement(definitions, ordinal, member, function.index(), source, post, scalar);
                adapters.extend(extra);
                goals.push(goal);
                proofs.push(proof);
                continue;
            }
            Evidence::Returns { function } => (
                format!("(HaleTrace.Arrays.Returns source_{})", function.index()),
                "HaleTrace.Arrays.returns (by decide +kernel)",
            ),
            Evidence::Algebra(proof) => {
                let member = first + rows.len() - goals.len() - 1;
                let helper = format!("algebra_{ordinal}_{member}");
                let (stmt, body) =
                    hale_types::proof::algebra::emit_lean_statement_and_proof(proof)
                        .expect("checked Carrier::INT algebraic certificate");
                definitions.push_str(&format!("\ntheorem {helper} : {stmt} := {body}\n"));
                if let Some(info) = quantity::uniform_quantity_domain(
                    &proof.domains,
                    proof.result_domain.as_ref(),
                ) {
                    let prefix = format!("measure_{ordinal}_{member}");
                    quantity::define_unit_from_domain(definitions, &prefix, info);
                    goals.push(format!(
                        "(HaleIR.Quantity.ExactArithmetic {prefix} ∧ {stmt})"
                    ));
                    proofs.push(format!(
                        "⟨HaleIR.Quantity.arithmetic {prefix} (by decide +kernel), {helper}⟩"
                    ));
                } else {
                    goals.push(stmt);
                    proofs.push(helper);
                }
                continue;
            }
            Evidence::Measured { domain, inputs, goal } => {
                let prefix = format!("measure_{ordinal}_{}", rows.len() - goals.len() - 1);
                let (statement, proof) = quantity::arithmetic(definitions, &prefix, domain, *inputs, goal);
                goals.push(statement);
                proofs.push(proof);
                continue;
            }
            Evidence::Conversion { source, target, d, reference, implementations } => {
                let prefix = format!("measure_{ordinal}_{}", rows.len() - goals.len() - 1);
                let (statement, proof) = quantity::conversion(definitions, &prefix, source, target, *d, *reference, implementations);
                goals.push(statement);
                proofs.push(proof);
                continue;
            }
            Evidence::Index(candidate) => {
                goals.push(candidate.proposition.clone());
                proofs.push(candidate.proof.clone());
                continue;
            }
            Evidence::Position(p) => {
                let member = first + rows.len() - goals.len() - 1;
                let (goal, proof) = position::statement(definitions, ordinal, member, p);
                goals.push(goal);
                proofs.push(proof);
                continue;
            }
            Evidence::Invocation { function, method, inputs, post } => {
                let (goal, proof) = invocation::statement(function.index(), method, *inputs, post);
                goals.push(goal);
                proofs.push(proof);
                continue;
            }
            Evidence::Projection(p) => {
                let (goal, proof) = program::statement(definitions, ordinal, p, rows, routine_sites);
                goals.push(goal);
                proofs.push(proof);
                continue;
            }
            Evidence::Structural(p) => {
                let (goal, proof) = structural::statement(definitions, ordinal, p, phase_routes);
                goals.push(goal);
                proofs.push(proof);
                continue;
            }
            Evidence::Refinement {
                group,
                inputs,
                reference,
                entries,
            } => {
                let (goal, proof) =
                    refinement::statement(definitions, ordinal, *group, *inputs, *reference, entries);
                goals.push(goal);
                proofs.push(proof);
                continue;
            }
            Evidence::Linear { update, spec } => (
                format!(
                    "(HaleHistory.linearizable (fun x0 x1 => {}) (fun x0 x1 => {}))",
                    expr(update, None),
                    expr(spec, None)
                ),
                "HaleHistory.byCommit (by grind)",
            ),
            Evidence::Universal { inputs, goal, interval } => {
                let names = (0..*inputs).map(|i| format!("x{i}")).collect::<Vec<_>>();
                let vars = names.join(" ");
                let body = condition(goal, None);
                // Linked consumers apply each source theorem to positional
                // words. Keep the typed environment internal to the proof.
                goals.push(if vars.is_empty() { body } else { format!("(∀ {vars} : BitVec 64, {body})") });
                if let Some(cert) = interval {
                    let member = first + rows.len() - goals.len();
                    let (proof, exact) = interval::statement(definitions, ordinal, member, &vars, goal, cert);
                    proofs.push(proof);
                    if let Some((id, src)) = array {
                        adapters.extend(buffer::transfer(definitions, ordinal, member, id, src, &exact));
                    }
                    continue;
                }
                if let Condition::Compare(Compare::Eq, x, y) = goal {
                    if let Some(theorem) = refinement::bit_equality(*inputs, x, y) {
                        let intro = if names.is_empty() { String::new() } else { format!("fun {vars} => ") };
                        let args = names.join(", ");
                        proofs.push(format!("{intro}by have h := {theorem} (fun i => ([{args}] : List (BitVec 64)).get i); first | exact h | simpa [HaleIR.subst, HaleIR.eval] using h"));
                        continue;
                    }
                }
                proofs.push(SOLVE.to_owned());
                continue;
            }
            Evidence::Equal {
                inputs,
                actual,
                expected,
            } => (equality(*inputs, actual, expected, None), "by grind"),
            Evidence::Independent { inputs, term, slot } => {
                (equality(*inputs, term, term, Some(*slot)), "by grind")
            }
            Evidence::Range { width, minimum } => (
                format!(
                    "(∀ x : BitVec {width}, ({} : Int) ≤ (x.toNat : Int))",
                    minimum
                ),
                "by intro x; omega",
            ),
            Evidence::ConstantTrace { term } => (
                format!(
                    "(∀ a b : Nat → Bool, HaleControl.observe {} a = HaleControl.observe {} b)",
                    flow(term),
                    flow(term)
                ),
                "by intros; rfl",
            ),
            Evidence::Steps { term, limit } => (
                format!(
                    "((HaleControl.steps {}).any (fun n => n ≤ {limit}) = true)",
                    flow(term)
                ),
                "by decide +kernel",
            ),
            Evidence::Cost {
                term,
                ns,
                step,
                delay,
            } => (
                format!(
                    "((HaleControl.steps {}).any (fun n => {delay} + {step} * n ≤ {ns}) = true)",
                    flow(term)
                ),
                "by decide +kernel",
            ),
            Evidence::Inductive {
                state,
                inputs,
                property,
                strengthened,
            } => {
                let (statement, proof) = induction(*strengthened, state, *inputs, condition(property, None));
                goals.push(statement);
                proofs.push(proof);
                continue;
            }
            Evidence::KeyedSession { rule, key, .. } => {
                let (goal, proof) = records::statement(definitions, ordinal, rule, key);
                goals.push(goal);
                proofs.push(proof);
                continue;
            }
            Evidence::Session { key, rule, reply } => {
                let rule = format!(
                    "⟨{},{},{},({reply} : BitVec 64)⟩",
                    rule.initial, rule.suppress, rule.mark
                );
                let k = format!("({key} : BitVec 64)");
                goals.push(format!("(HaleHistory.once {k} {rule} ∧ (∀ p : HaleHistory.Storage, HaleHistory.recoveryOnce {k} {rule} p ↔ p.retains = true ∧ p.atomicCommit = true))"));
                proofs.push(format!(
                    "⟨HaleHistory.deduplicated {k}, HaleHistory.recovery_iff {k}⟩"
                ));
                continue;
            }
            Evidence::Ranked(r) => {
                let cmp = if r.strict { ">" } else { "≥" };
                let k = r.amount;
                goals.push(format!("(WellFounded (HaleControl.decrease (fun x => x.toInt {cmp} ({} : Int)) (fun x => x - ({k} : BitVec 64))))",r.threshold));
                proofs.push(format!("HaleControl.countdown (by decide +kernel) (by intro x hx; change ({k} : Int) ≤ _; omega)"));
                continue;
            }
            Evidence::NoWaitGraph { graph } => (
                format!("(HaleControl.noWait {graph:?})"),
                "HaleControl.noWait_of_closed (by decide +kernel)",
            ),
            Evidence::StraightLine {
                term,
                no_wait: true,
            } => (
                format!("(HaleControl.mayWait {} = false)", flow(term)),
                "by decide +kernel",
            ),
            Evidence::StraightLine {
                term,
                no_wait: false,
            } => {
                let control = flow(term);
                let finite = format!("(HaleControl.steps {control}).isSome = true");
                if control.contains("(.range ") {
                    (
                        format!("({finite} ∧ ∀ n : BitVec 64, n.toInt.toNat < 2^63)"),
                        "⟨by decide +kernel, HaleControl.range_bound⟩",
                    )
                } else {
                    (format!("({finite})"), "by decide +kernel")
                }
            }
        };
        goals.push(goal);
        proofs.push(tactic.to_owned());
    }
    let proof = proofs
        .into_iter()
        .reduce(|rest, p| format!("And.intro ({p}) ({rest})"))
        .unwrap();
    goals.reverse();
    (goals.join(" ∧ "), proof, adapters)
}

pub(super) fn keyed_restart(ordinal: u32, key: &hale_model::proof::meaning::Meaning) -> String {
    use hale_model::proof::meaning::Meaning;
    if let Meaning::Scalar(name) = key {
        let domain = super::lean_string(name);
        return format!("
open HaleHistory HaleHistory.Keyed in
theorem counterexample_{ordinal} :
    (∀ k : Keyed.Identity {domain}, (Keyed.recover Keyed.direct ⟨false,false⟩
      (retryAfterRestart.map (Keyed.onlyKey k.bits))).replies.map
      (Keyed.Identity.mk (domain := {domain})) = [k,k]) ∧
    ¬ Keyed.recoveryOnce Keyed.direct ⟨false,false⟩ := by
  refine ⟨fun _ => rfl, ?_⟩
  rw [Keyed.recovery_iff]
  decide
");
    }
    format!("
open HaleHistory HaleHistory.Keyed in
theorem counterexample_{ordinal} :
    (∀ k, (Keyed.recover Keyed.direct ⟨false,false⟩
      (retryAfterRestart.map (Keyed.onlyKey k))).replies = [k,k]) ∧
    ¬ Keyed.recoveryOnce Keyed.direct ⟨false,false⟩ := by
  refine ⟨fun _ => rfl, ?_⟩
  rw [Keyed.recovery_iff]
  decide
")
}

pub(super) fn restart(ordinal: u32, key: i64) -> String {
    let key = format!("({key} : BitVec 64)");
    format!(
        "
theorem counterexample_{ordinal} :
    (HaleHistory.recovered ⟨false,true,true,{key}⟩ ⟨false,false⟩
      HaleHistory.retryAfterRestart).replies = [{key},{key}] ∧
    ¬ HaleHistory.recoveryOnce {key} ⟨false,true,true,{key}⟩ ⟨false,false⟩ := by
  refine ⟨rfl, ?_⟩
  rw [HaleHistory.recovery_iff]
  decide
"
    )
}
