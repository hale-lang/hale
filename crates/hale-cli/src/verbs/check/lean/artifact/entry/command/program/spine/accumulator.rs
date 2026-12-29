//! Two nested inductions for a loop carrying an immutable list.
//! First prove a scalar query on all states. Then universally quantify
//! that state at every step of the primary recursion, including updates.
use super::*;
use replay::{structural_comparison as comparison, structural_term as term};
use spine::{Accumulator, Step};

const LIBRARY: &str =
    include_str!("../../../../../../../../../../../lean/Verification/StructuralAccumulator.lean");

pub(super) fn library(text: &mut String) {
    machine::library(text);
    if !text.contains(LIBRARY) {
        text.push_str(LIBRARY);
    }
}

fn transition(
    out: &mut String,
    a: &Accumulator,
    tag: usize,
    step: &Step,
    reading: bool,
    bind: &str,
    env: &str,
) {
    let name = if reading { "queryStep" } else { "mainStep" };
    let mode = if reading { "true" } else { "false" };
    writeln!(
        out,
        "theorem {name}{tag} {bind} :
    act {env} (accumulated artifactBytes entry query {mode} {tag}) = {} := by
  conv => lhs; arg 2; checkedPlan",
        machine::action(step)
    )
    .unwrap();
    simplify(out, &a.helpers, &a.masks, false);
}

pub(super) fn simplify(
    out: &mut String,
    helpers: &std::collections::BTreeSet<usize>,
    masks: &std::collections::BTreeSet<u64>,
    temporaries: bool,
) {
    let mut rules = helpers
        .iter()
        .map(|i| format!(", f{i}"))
        .collect::<String>();
    let operation = if temporaries {
        rules.push_str(", List.cons_append, List.nil_append, List.length_cons, List.length_nil, BitVec.and_comm, BitVec.mul_comm");
        "word helper"
    } else {
        "query or accumulator update"
    };
    for &k in masks {
        write!(
            rules,
            ", withinMask ({k}#64) {} (by decide)",
            k.count_ones()
        )
        .unwrap();
    }
    simplify_action(out, &rules, operation);
}

pub(super) fn normalize_action(out: &mut String, rules: &str) {
    writeln!(out,"  first
  | rfl
  | simp (config := {{decide := true, ground := true}}) only [act, Plan.eval, HaleTrace.Test.holds, HaleTrace.Rel.test,
      HaleTrace.Term.eval, environment, HaleTrace.mask, ite_true, List.getElem?_cons_zero,
      List.getElem?_cons_succ, Option.getD_some, BitVec.and_allOnes, beq_iff_eq,
      List.map_cons, List.map_nil, Option.map_some, Option.map_none,
      BitVec.add_comm, BitVec.sub_eq_add_neg, BitVec.slt_iff_toInt_lt, bias{rules}]
    try simp only [show ∀ a : BitVec 64, a &&& (18446744073709551615#64) = a from fun _ => BitVec.and_allOnes, bias]").unwrap();
}

pub(super) fn simplify_action(out: &mut String, rules: &str, operation: &str) {
    normalize_action(out, rules);
    writeln!(out,"    repeat' first | (with_reducible rfl) | (split <;> try simp only [eq_self, ite_true]) | (exfalso; omega)
    all_goals fail \"could not verify the linked {operation}\"").unwrap();
}

// At each decision specialize both the decoded action and the source
// result. No constraint on the lookup result or other words is assumed.
pub(super) fn prove(out: &mut String, step: &Step, indent: &str, leaf: &impl Fn(&Step) -> String) {
    if let Step::Test(op, [x, y], yes, no) = step {
        writeln!(
            out,
            "{indent}by_cases selected : {}",
            comparison(*op, &term(x), &term(y))
        )
        .unwrap();
        for (law, next) in [("ite_eq_left", yes), ("ite_eq_right", no)] {
            writeln!(out, "{indent}· rw [{law} selected] at h ⊢").unwrap();
            prove(out, next, &format!("{indent}  "), leaf);
        }
    } else {
        writeln!(out, "{indent}exact {}", leaf(step)).unwrap();
    }
}

fn lookup(label: &str, out: &mut String, p: &Program, a: &Accumulator) {
    let q = a.query;
    let k = a.state;
    let mut cases = String::new();
    for (tag, step) in a.reads.iter().enumerate() {
        let empty = p.families[k].variants[tag].1.is_empty();
        let (vars, args, xs, env, fields) = if empty {
            ("x1", "", "(.word 0)", "[0,x1]", "[]")
        } else {
            (
                "x1 x2",
                " x2 x3 ih",
                "(State.image x3)",
                "[x2,x1]",
                "[some x2,none]",
            )
        };
        transition(
            out,
            a,
            tag,
            step,
            true,
            &format!("({vars} : BitVec 64)"),
            env,
        );
        writeln!(
            cases,
            "  | c{tag}{args} =>
    have h := queryStep{tag} {vars}
    rw [f{q}]"
        )
        .unwrap();
        prove(&mut cases, step, "    ", &|leaf| {
            let input = format!("(r := ⟨{tag},{fields}⟩) (x := {xs})");
            if let Step::Return {
                call: Some(more), ..
            } = leaf
            {
                format!("Reads.next {input} rfl h rfl (ih {})", term(&more[0]))
            } else {
                format!("Reads.stop {input} rfl h")
            }
        });
    }
    writeln!(
        out,
        "theorem _root_.{label}_query (x : D{k}) (x1 : BitVec 64) :
    Reads artifactBytes entry query (State.image x) x1 (f{q} x x1) := by
  induction x generalizing x1 with
{cases}"
    )
    .unwrap();
}

pub(super) fn emit(
    label: &str,
    out: &mut String,
    p: &Program,
    k: usize,
    i: usize,
    a: &Accumulator,
) {
    let state = a.state;
    let q = a.query;
    writeln!(out, "namespace State").unwrap();
    wasm::family_image(out, p, state);
    writeln!(
        out,
        "end State
def query : HaleWasm.Heap.Spine.Query := ⟨{},{},{}⟩
set_option cbv.maxSteps 1000000
set_option linter.unusedSimpArgs false",
        lean_list(p.functions[q].name.as_bytes()),
        layout(p, state),
        a.key - 2
    )
    .unwrap();
    lookup(label, out, p, a);
    let Sort::Data(output) = p.functions[i].result else {
        unreachable!()
    };
    let key = a.key;
    let arity = p.functions[i].inputs.len();
    let child = format!("x{arity}");
    let words = (2..arity).map(|j| format!("x{j}")).collect::<Vec<_>>();
    let params = words.join(" ");
    let args = lean_list(&words);
    let bind = format!("(x1 : D{state}) ({params} : BitVec 64)");
    let env = format!("[(f{q} x1 x{key}), {}]", words.join(", "));
    let mut cases = String::new();
    for (tag, step) in a.steps.iter().enumerate() {
        transition(out, a, tag, step, false, &bind, &env);
        let empty = p.families[k].variants[tag].1.is_empty();
        let (pattern, fields, xs, side) = if empty {
            (String::new(), "[]", "(.word 0)".to_string(), ".inl")
        } else {
            (
                format!(" {child} ih"),
                "[none]",
                format!("(Input.image {child})"),
                ".inr",
            )
        };
        writeln!(
            cases,
            "  | c{tag}{pattern} =>
    have h := mainStep{tag} x1 {params}
    rw [f{i}]"
        )
        .unwrap();
        prove(&mut cases, step, "    ", &|leaf| {
            let Step::Return {
                call,
                output: Some((t, fs)),
            } = leaf
            else {
                unreachable!()
            };
            let r = row(*t, fs);
            let read = format!("({label}_query x1 x{key})");
            let mut proof;
            let mut tail = String::new();
            if let Some(more) = call {
                let [Value::Construct(_, c, items), rest @ ..] = more.as_slice() else {
                    unreachable!()
                };
                let next = more.iter().map(term).collect::<Vec<_>>().join(" ");
                let words = lean_list(&rest.iter().map(term).collect::<Vec<_>>());
                let value = term(&items[0]);
                tail = format!("(f{i} {child} {next})");
                proof=format!("Accumulates.emit (tag := {tag}) (r := {r}) (t := {c}#64) (v := {value}) (more := {words}) rfl rfl rfl {read} h rfl rfl (ih {next})");
            } else {
                proof=format!("Accumulates.stop (tag := {tag}) (fields := {fields}) (xs := {xs}) (r := {r}) rfl ({side} rfl) rfl rfl {read} h rfl");
            }
            let result = fs
                .iter()
                .map(|v| format!(" {}", v.as_ref().map(term).unwrap_or_else(|| tail.clone())))
                .collect::<String>();
            write!(proof, " ({label}_copy (D{output}.c{t}{result}))").unwrap();
            proof
        });
    }
    writeln!(out,"theorem _root_.{label}_map (x : D{k}) {bind} :
    Accumulates artifactBytes entry query (Input.image x) (State.image x1) {args} (Output.image (f{i} x x1 {params})) := by
  induction x generalizing x1 {params} with
{cases}").unwrap();
}
