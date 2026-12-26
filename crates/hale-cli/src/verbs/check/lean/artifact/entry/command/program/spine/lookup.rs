//! Compose a checked producer with a read-only scalar query. The first
//! call may use a proper subset of the public words. The second takes
//! the whole vector, and its recursive updates need not be identical.
use super::*;
use replay::structural_term as term;
use spine::{Lookup, Step};

const READ: &str =
    include_str!("../../../../../../../../../../../lean/Verification/StructuralRead.lean");

fn discover(p: &Program, i: usize, bytes: &[u8]) -> Option<Lookup> {
    let a = spine::lookup(p, i)?;
    if !candidate(bytes, &copier(p, a.read.state)) {
        return None;
    }
    // Do not attempt a universal proof of an erased or unrolled worker.
    // This scan supplies no evidence. Both decoded plans are mandatory.
    for j in [a.producer.machine.worker, a.read.query] {
        if super::super::super::super::buffer::carries_register(bytes, &p.functions[j].name)
            != Some(true)
        {
            return None;
        }
    }
    Some(a)
}

pub(super) fn query(out: &mut String, p: &Program, a: &spine::Scalar, label: &str) {
    let k = a.state;
    let q = a.query;
    let words = machine::params(p.functions[q].inputs.len() - 1);
    let vars = words.join(" ");
    let ws = lean_list(&words);
    let head = words.len() + 1;
    let tail = head + 1;
    let mut cases = String::new();
    for (tag, step) in a.reads.iter().enumerate() {
        let empty = p.families[k].variants[tag].1.is_empty();
        let (bind, xs, fields, word, more, side) = if empty {
            (
                String::new(),
                "(.word 0)".into(),
                "[]".into(),
                "0".into(),
                String::new(),
                ".inl",
            )
        } else {
            (
                format!(" x{head} x{tail} ih"),
                format!("(Prior.Output.image x{tail})"),
                format!("[some x{head},none]"),
                format!("x{head}"),
                format!(" x{head}"),
                ".inr",
            )
        };
        writeln!(
            out,
            "theorem queryStep{tag} ({vars}{more} : BitVec 64) :
    act ({word} :: {ws}) (queryPlan artifactBytes Prior.entry entry {tag}) = {} := by
  conv => lhs; arg 2; checkedPlan",
            machine::action(step)
        )
        .unwrap();
        accumulator::simplify(out, &a.helpers, &a.masks, false);
        writeln!(
            cases,
            "  | c{tag}{bind} =>
    have h := queryStep{tag} {vars}{more}
    rw [f{q}]"
        )
        .unwrap();
        accumulator::prove(&mut cases, step, "    ", &|leaf| {
            let r = format!("(r := ⟨{tag},{fields}⟩) (x := {xs})");
            if let Step::Return {
                call: Some(next), ..
            } = leaf
            {
                let new = next.iter().map(term).collect::<Vec<_>>().join(" ");
                format!("ReadsWords.next {r} rfl rfl rfl h rfl (ih {new})")
            } else {
                format!("ReadsWords.stop {r} rfl rfl ({side} rfl) h")
            }
        });
    }
    writeln!(
        out,
        "theorem _root_.{label}_query (x : D{k}) ({vars} : BitVec 64) :
    ReadsWords artifactBytes Prior.entry entry (Prior.Output.image x) {ws} (f{q} x {vars}) := by
  induction x generalizing {vars} with
{cases}"
    )
    .unwrap();
}

pub(super) fn library(out: &mut String) {
    accumulator::library(out);
    if !out.contains(READ) {
        out.push_str(READ);
    }
}

pub(super) fn emit(
    n: u32,
    proof: &Proof<'_>,
    bytes: &[u8],
    out: &mut String,
    entries: &mut Vec<serde_json::Value>,
    bindings: &mut Vec<serde_json::Value>,
) {
    let p = proof.program;
    let k = proof.family;
    let reference = proof.spec.1;
    let Some(group) = proof
        .entries
        .iter()
        .map(|(_, i, _)| discover(p, *i, bytes))
        .collect::<Option<Vec<_>>>()
    else {
        return;
    };
    if !out.contains(TRACE) {
        wasm::libraries(out, false);
        out.push_str(TRACE);
    }
    library(out);
    for (position, ((id, i, _), a)) in proof.entries.iter().zip(group).enumerate() {
        let f = id.index();
        let q = a.read.query;
        let name = &p.functions[q].name;
        let first = a.producer.machine.worker;
        let before = &p.functions[first].name;
        let copy_name = copier(p, a.read.state);
        let count = p.functions[*i].inputs.len() - 1;
        let words = machine::params(count);
        let vars = words.join(" ");
        let ws = lean_list(&words);
        let fwd = a.slots.iter().map(|i| format!("x{i}")).collect::<Vec<_>>();
        let prior = fwd.join(" ");
        let args = lean_list(&fwd);
        let ns = format!("LinkedMap{n}_{f}");
        let label = format!("c_{n}_f{f}");
        let root = format!("{label}_bytes");
        let entry = json!({"function":f,"symbol":name,"abi":"hale-arena","arity":count+1,
            "evidence":"instruction-semantics","requires":format!("{REQUIRES}, first result remains live and immutable as the query input"),
            "invocation":format!("{label}_map"),"refinement":format!("{label}_query")});
        let binding = json!({"ordinal":n,"function":f,"symbol":name,"theorem":root,"observation":"recursive-scalar",
            "structural_member":i,"structural_reference":reference,"structural_worker":q,"forwarded_words":count,
            "copier":copy_name,"prior":{"structural_worker":first,"symbol":before,"arguments":a.slots}});
        let evidence = crate::verbs::lean_evidence::label("spine", &json!([binding, entry]));
        writeln!(
            out,
            "
namespace {ns}
open HaleWasm HaleWasm.Heap.Spine HaleIR.Equations{n}
namespace Prior"
        )
        .unwrap();
        images(out, p, k, a.read.state, false);
        writeln!(
            out,
            "def entry : HaleWasm.Heap.Spine.Entry := ⟨{},{},{},{},{}⟩",
            lean_list(before.as_bytes()),
            lean_list(copy_name.as_bytes()),
            layout(p, k),
            layout(p, a.read.state),
            a.slots.len()
        )
        .unwrap();
        let prior_label = format!("{label}_prior");
        copy(&prior_label, out, p, a.read.state);
        machine::forwarded(&prior_label, &prior_label, out, p, k, &a.producer, None);
        writeln!(
            out,
            "end Prior
def {evidence} : ScalarQuery := ⟨{},{count}⟩
def entry := {evidence}
set_option cbv.maxSteps 1000000
set_option linter.unusedSimpArgs false",
            lean_list(name.as_bytes())
        )
        .unwrap();
        query(out, p, &a.read, &label);
        let member = ".2".repeat(position);
        let tuple = words.join(", ");
        writeln!(out, "theorem _root_.{label}_map (x : D{k}) ({vars} : BitVec 64) :
    ReadAfter artifactBytes Prior.entry entry {args} {ws} (Prior.Input.image x) (f{i} x {vars}) :=
  ⟨_, {prior_label}_map x {prior}, {label}_query (f{first} x {prior}) {vars}⟩
end {ns}
open HaleIR.Equations{n} {ns} in
theorem {root} (x : D{k}) ({vars} : BitVec 64) :
    HaleWasm.Heap.Spine.ReadAfter artifactBytes {ns}.Prior.entry {ns}.entry {args} {ws} ({ns}.Prior.Input.image x) (f{reference} x {vars}) := by
  have same : f{i} x {vars} = f{reference} x {vars} := c_{n}.2.2{member}.1 (x, {tuple}) trivial
  rw [← same]
  exact {label}_map x {vars}").unwrap();
        entries.push(entry);
        bindings.push(binding);
    }
}
