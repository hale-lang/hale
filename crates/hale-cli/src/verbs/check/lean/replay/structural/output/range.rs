//! Replay byte production with structural induction over the same
//! equations that implement the reference. All arithmetic is checked
//! before any conversion to a physical byte.
use super::super::{comparison, sort, term, Equations, Proof, Sort, Value};
use hale_types::proof::structural::range::{Bound, Domain, Step};
use std::fmt::Write;

fn predicate(domain: Domain, x: &str) -> String {
    match domain {
        Domain::Stream { .. } => format!("Exact (words {x})"),
        Domain::Word { exception: None } => format!("{x}.toNat < 256"),
        Domain::Word { exception: Some(k) } => {
            format!("{x}.toNat < 256 ∨ {x} = {}", super::super::literal(k))
        }
    }
}

fn helper(i: usize, args: &[Value], hypothesis: Option<usize>, premise: Option<String>) -> String {
    let mut s = match hypothesis {
        Some(k) => format!("(ih{k}"),
        None => format!("(octets_{i}"),
    };
    for a in args.iter().skip(usize::from(hypothesis.is_some())) {
        write!(s, " {}", term(a)).unwrap();
    }
    if let Some(h) = premise {
        write!(s, " {h}").unwrap();
    }
    s.push(')');
    s
}

pub(super) fn bound(rule: &Bound, v: &Value) -> String {
    match rule {
        Bound::Head => "(headExact hx)".into(),
        Bound::Literal => "(by decide +kernel)".into(),
        Bound::MaskLeft => "(leftExact (by decide +kernel))".into(),
        Bound::MaskRight => "(rightExact (by decide +kernel))".into(),
        Bound::Helper(guard) => {
            let Value::Apply(i, args) = v else {
                unreachable!()
            };
            let use_proof = helper(*i, args, None, None);
            if let Some(g) = guard {
                let h = format!("_gate{}", g.depth);
                let h = if g.reversed {
                    format!("(Ne.symm {h})")
                } else {
                    h
                };
                format!("(Or.resolve_right {use_proof} {h})")
            } else {
                use_proof
            }
        }
    }
}

fn proof(step: &Step, v: &Value, tail: usize, domain: Domain, depth: usize) -> String {
    let sub = |s, x| proof(s, x, tail, domain, depth);
    match (step, v) {
        (Step::Byte(rule), _) => {
            let exact = bound(rule, v);
            if matches!(domain, Domain::Word { exception: Some(_) }) {
                format!("(Or.inl {exact})")
            } else {
                exact
            }
        }
        (Step::Exception, _) => "(Or.inr rfl)".into(),
        (Step::Terminal, _) => "nilExact".into(),
        (Step::Input, _) => "hx".into(),
        (Step::Tail, _) => "(tailExact hx)".into(),
        (Step::Emit(head, rest), Value::Construct(_, _, xs)) => {
            let head = bound(head, &xs[1 - tail]);
            format!("(consExact {head} {})", sub(rest, &xs[tail]))
        }
        (Step::Either(l, r), Value::Branch(op, test, x, y)) => {
            let cond = comparison(*op, &term(&test[0]), &term(&test[1]));
            let binder = match domain {
                Domain::Word { .. } => "(w : BitVec 64)",
                Domain::Stream { .. } => "w",
            };
            format!(
                "(branchExact (fun {binder} => {}) {cond} {} {} (fun _gate{depth} => {}) (fun _gate{depth} => {}))",
                predicate(domain,"w"),
                term(x),
                term(y),
                proof(l, x, tail, domain, depth+1),
                proof(r, y, tail, domain, depth+1)
            )
        }
        (
            Step::Call {
                hypothesis,
                premise,
            },
            Value::Apply(i, args),
        ) => helper(
            *i,
            args,
            *hypothesis,
            premise.as_ref().map(|h| sub(h, &args[0])),
        ),
        _ => unreachable!("checked emission step has its original source expression"),
    }
}

mod indexed;
mod phase;
mod transport;

struct Inputs<'a> {
    premises: &'a str,
    names: &'a str,
    unfold: bool,
}

fn binders(types: &[Sort]) -> String {
    types
        .iter()
        .enumerate()
        .map(|(j, t)| format!(" (x{j} : {})", sort(*t)))
        .collect()
}

fn induction(
    out: &mut String,
    p: &Proof<'_>,
    i: usize,
    inputs: Inputs<'_>,
    predicate: impl FnOnce(&str) -> String,
    evidence: impl Fn(Option<(usize, usize)>, &Value) -> String,
) {
    let f = &p.program.functions[i];
    let n = f.inputs.len();
    let binders = binders(&f.inputs);
    let args = (0..n).map(|j| format!(" x{j}")).collect::<String>();
    let goal = predicate(&format!("(f{i}{args})"));
    writeln!(
        out,
        "theorem octets_{i}{binders} : {}{goal} := by",
        inputs.premises
    )
    .unwrap();
    match f.equations.as_ref().expect("projected") {
        Equations::Return(v) => {
            if !inputs.names.is_empty() {
                writeln!(out, "  intro{}", inputs.names).unwrap();
            }
            writeln!(out, "  exact {}", evidence(None, v)).unwrap();
        }
        Equations::Cases(rows) => {
            let Sort::Data(k) = f.inputs[0] else {
                unreachable!()
            };
            let general = if n == 1 {
                String::new()
            } else {
                format!(
                    " generalizing{}",
                    (1..n).map(|j| format!(" x{j}")).collect::<String>()
                )
            };
            writeln!(out, "  induction x0{general} with").unwrap();
            for (tag, v) in rows.iter().enumerate() {
                let fields = &p.program.families[k].variants[tag].1;
                let mut names = (n..n + fields.len())
                    .map(|j| format!(" x{j}"))
                    .collect::<String>();
                for (j, t) in fields.iter().enumerate() {
                    if *t == Sort::Data(k) {
                        write!(names, " ih{}", n + j).unwrap();
                    }
                }
                writeln!(out, "  | c{tag}{names} =>").unwrap();
                if !inputs.names.is_empty() {
                    writeln!(out, "    intro{}", inputs.names).unwrap();
                }
                if inputs.unfold {
                    writeln!(out, "    rw [selected_{k}] at h0").unwrap();
                }
                writeln!(
                    out,
                    "    rw [f{i}]\n    exact {}",
                    evidence(Some((k, tag)), v)
                )
                .unwrap();
            }
        }
    }
}

mod producer;

fn facts(
    out: &mut String,
    p: &Proof<'_>,
    ns: &str,
    tail: usize,
    batch: &hale_types::proof::structural::range::Plan,
) -> (String, String) {
    if let Some(t) = &batch.transport {
        if t.offsets {
            const OFFSET: &str = include_str!(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/../../lean/Verification/ByteOffset.lean"
            ));
            if !out.contains(OFFSET) {
                out.push_str(OFFSET);
            }
        }
        if !t.states.is_empty() || t.contracts.signed {
            phase::prelude(out);
        }
        if t.contracts.signed {
            indexed::prelude(out);
        }
    }
    writeln!(out, "namespace {ns}\nopen HaleIR.Structural.Output").unwrap();
    for plan in &batch.summaries {
        let inputs = if matches!(
            plan.domain,
            Domain::Stream {
                requires_input: true
            }
        ) {
            Inputs {
                premises: "Exact (words x0) → ",
                names: " hx",
                unfold: false,
            }
        } else {
            Inputs {
                premises: "",
                names: "",
                unfold: false,
            }
        };
        induction(
            out,
            p,
            plan.function,
            inputs,
            |x| predicate(plan.domain, x),
            |arm, v| {
                proof(
                    &plan.arms[arm.map_or(0, |(_, t)| t)],
                    v,
                    tail,
                    plan.domain,
                    0,
                )
            },
        );
    }
    let (premises, names) = batch
        .transport
        .as_ref()
        .map(|t| transport::emit(out, p, t, tail, batch.output))
        .unwrap_or_default();
    writeln!(out, "end {ns}").unwrap();
    (premises, names)
}

/// Observe every emitted word, including the prefix of a failed run.
/// No output quota, allocation or store is involved.
pub(super) fn standalone(
    out: &mut String,
    p: &Proof<'_>,
    ns: &str,
    n: u32,
    plan: &hale_types::proof::structural::range::Plan,
) {
    let (premises, _) = facts(out, p, ns, plan.cell.tail, plan);
    debug_assert!(premises.is_empty());
    let spec = p.spec.1;
    let inputs = &p.program.functions[spec].inputs;
    let bind = binders(inputs);
    let vars = (0..inputs.len())
        .map(|j| format!("x{j}"))
        .collect::<Vec<_>>();
    let args = vars.join(" ");
    let tuple = vars.join(", ");
    let mut goals = vec![format!("Exact (words (f{spec} {args}))")];
    let mut terms = vec!["fit".to_owned()];
    for (_, i, _) in &p.entries {
        goals.push(format!(
            "(∀ y, Runs source (.call (.r{i} {args})) y → Exact (words y))"
        ));
        terms.push(format!("(fun y run => ((run.unique (run_{i} {args})).trans (returns_{i} ({tuple}) trivial)).symm ▸ fit)"));
    }
    writeln!(
        out,
        "open {ns} HaleIR.Structural HaleIR.Structural.Output in
theorem c_{n}_word_fit{bind} :
    {} := by
  have fit := octets_{spec} {args}
  exact ⟨{}⟩",
        goals.join(" ∧\n    "),
        terms.join(",\n    ")
    )
    .unwrap();
}

pub(super) fn emit(out: &mut String, p: &Proof<'_>, ns: &str, tail: usize, parent: &str) {
    let Some(batch) = &p.bytes else { return };
    let (premises, names) = facts(out, p, ns, tail, batch);
    let spec = p.spec.1;
    let args = (0..p.program.functions[spec].inputs.len())
        .map(|j| format!(" x{j}"))
        .collect::<String>();
    let capacity = p.capacity.as_ref().unwrap().budget;
    // An explicit scalar premise may precede the call that fixes the
    // bit width of its argument.
    let variables = if batch.unconditional() {
        args.clone()
    } else {
        binders(&p.program.functions[spec].inputs)
    };
    let statement = |i| {
        format!("(∀{variables}, {premises}HaleIR.Structural.Output.Ready source (.r{i}{args}) stream (f{spec}{args}) x{capacity}.toNat)")
    };
    let piece = |idx, suffix: &str| {
        format!(
            "fun{args}{names} => ⟨{parent}_buffer{}{suffix}{args}, octets_{spec}{args}{names}⟩",
            ".2".repeat(idx)
        )
    };
    let mut goal = statement(spec);
    let mut derivation = piece(p.entries.len(), "");
    for (idx, (_, i, _)) in p.entries.iter().enumerate().rev() {
        goal = format!("{} ∧\n  {goal}", statement(*i));
        derivation = format!("And.intro ({}) ({derivation})", piece(idx, ".1"));
    }
    if batch.unconditional() {
        writeln!(
            out,
            "open {ns} in\ntheorem {parent}_bytes :\n  {goal} :=\n  {derivation}"
        )
        .unwrap();
    } else {
        producer::emit(out, p, ns, tail);
        // An auxiliary implication, never an unconditional inventory root.
        writeln!(out,"namespace {ns}\nopen HaleIR.Structural.Output\ntheorem conditionalReady :\n  {goal} :=\n  {derivation}\nend {ns}").unwrap();
    }
}
