//! Reuse the ordinary unconditional and guarded pass proofs. Their
//! inputs come from different points in the retained call chain.
use super::*;

pub(super) const START: &str =
    include_str!("../../../../../../../../../../../../lean/Verification/StructuralStart.lean");

pub(super) fn retained(p: &Program, member: usize, a: &Stream, bytes: &[u8]) -> bool {
    let t = a.trimmed.as_ref().unwrap();
    let f = &p.functions[member];
    buffer::stream_signature(bytes, &f.name, f.inputs.len()) == Some(true)
        && f.result != Sort::Data(a.state)
        && candidate(bytes, &copier(p, a.state))
        && !candidate(bytes, &p.functions[a.update].name)
        && [t.prepare.machine.worker, t.prepend.pass.machine.worker]
            .iter()
            .all(|i| buffer::carries_register(bytes, &p.functions[*i].name) == Some(true))
}

pub(super) fn passes(out: &mut String, p: &Program, a: &Stream, prefix: &str) {
    let t = a.trimmed.as_ref().unwrap();
    let k = a.state;
    let fields = layout(p, k);
    let entry = |out: &mut String, i: usize| {
        writeln!(
            out,
            "def entry : HaleWasm.Heap.Spine.Entry := ⟨{},{},{fields},{fields},1⟩",
            lean_list(p.functions[i].name.as_bytes()),
            lean_list(copier(p, k).as_bytes())
        )
        .unwrap();
    };
    let history = format!("{prefix}_history");
    let prepare = format!("{prefix}_prepare");
    entry(out, t.prepend.pass.machine.worker);
    copy(&history, out, p, k);
    machine::induction(
        &format!("{prefix}_trim"),
        &history,
        out,
        p,
        k,
        &t.prepend.pass,
        true,
    );
    writeln!(out, "namespace Prior").unwrap();
    entry(out, t.prepare.machine.worker);
    copy(&prepare, out, p, k);
    machine::registers(
        &prepare,
        &prepare,
        out,
        p,
        k,
        &t.prepare.machine,
        &t.prepare.steps,
        None,
    );
    writeln!(out, "end Prior").unwrap();
}

// The reset branch cannot apply a guarded pass to arbitrary history.
// Require a proof of nonzero control on each path that actually recurs.
pub(super) fn advance(
    facts: &mut String,
    a: &Stream,
    arm: &StreamArm,
    prefix: &str,
    history: &str,
    read: &str,
    word: &str,
) {
    let t = a.trimmed.as_ref().unwrap();
    let ws = arm.update.as_ref().unwrap();
    let next = updated(a, arm);
    let k = a.state;
    let tag = t.prepend.tag;
    let w = term(&ws[1]);
    let value = term(&ws[0]);
    let pass = t.prepend.pass.machine.worker;
    let update = a.update;
    let head = term(&t.prepend.head);
    writeln!(
        facts,
        "  have advanceState (ne : {w} ≠ 0#64) :
      Calls artifactBytes frame ({history}.Output.image x2) {read} {word}
        [.trim {w}, .prepend {tag} (let x0 := {value}; {head})]
        (some ({history}.Output.image {next})) := by
    have pass := {prefix}_trim_all x2 {w} (fun eq => (ne eq).elim)
    rw [stateImage] at pass
    rw [f{update}, ite_eq_right ne]
    let x0 := {value}
    exact .trimmed pass ({prefix}_history_copy (D{k}.c{tag} {head} (f{pass} x2 {w}))) .nil"
    )
    .unwrap();
}

// Check the signed guard at the same operands as the actual query.
// A mask on a predecessor may make an otherwise implicit lower bound
// available. No assumption about the range of caller words is needed.
pub(super) fn discharge(proof: &mut String, arm: &StreamArm) {
    proof.push_str(" | exact advanceState (by intro eq; have hz := congrArg BitVec.toInt eq; rw [BitVec.toInt_zero] at hz; first | omega");
    for x in arm.query.iter().flatten() {
        write!(proof, " | (have := positiveOrLarge {}; omega)", term(x)).unwrap();
    }
    proof.push(')');
}
