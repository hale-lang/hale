//! Connect ordered source operations to the same memory and result
//! observation as the symbolic buffer. Pure suffixes are HaleIR.Program.
use super::{super::refinement::flag, reports, word, ApplicationModel, Buffer, FunctionKind};
use hale_model::proof::{BufferSource, BufferStep, Sequence, Term, WordStore};
use serde_json::{json, Value};
use std::fmt::Write;

fn code(pure: bool, body: String) -> String {
    if pure {
        format!("(.pure {body})")
    } else {
        body
    }
}

pub(super) fn function(m: &ApplicationModel, name: &str) -> Option<usize> {
    let mut matches = m
        .entities
        .functions
        .iter()
        .enumerate()
        .filter(|(_, f)| f.kind == FunctionKind::Free && f.name == name);
    let id = matches.next()?.0;
    matches.next().is_none().then_some(id)
}

// Collect the typed targets in forward order independently of the
// backwards splitting of pure suffixes. Do not deduplicate calls or
// assign a callee's internal sites to the enclosing entry point.
fn trace(
    m: &ApplicationModel,
    owner: usize,
    source: &BufferSource,
    calls: &mut Vec<(usize, usize)>,
) {
    for step in &source.steps {
        match step {
            BufferStep::Call(name, _, child) => {
                let id = function(m, name).expect("callee resolved during source serialization");
                calls.push((owner, id));
                trace(m, id, child, calls);
            }
            BufferStep::Exit(_, body) => trace(m, owner, body, calls),
            _ => {}
        }
    }
}

// Work backwards. A pure call and its continuation can use the
// existing program evaluator without introducing memory instructions.
fn steps(m: &ApplicationModel, source: &BufferSource, inputs: usize) -> Option<(bool, String)> {
    let mut n = inputs + source.steps.iter().filter(|s| s.binds()).count();
    let mut pure = true;
    let mut tail = format!("(.result {})", word(&source.result));
    for step in source.steps.iter().rev() {
        if step.binds() {
            n -= 1;
        }
        tail = match step {
            BufferStep::Range(lo, hi, inclusive) => {
                let next = code(pure, tail);
                pure = false;
                format!("(.range {lo} {hi} {inclusive} {next})")
            }
            BufferStep::Iteration => {
                let next = code(pure, tail);
                pure = false;
                format!("(.iteration {next})")
            }
            BufferStep::Done => {
                let next = code(pure, tail);
                pure = false;
                format!("(.done {next})")
            }
            BufferStep::Save(x) => format!("(.save {} {tail})", word(x)),
            BufferStep::Store(p, i, x) => {
                let next = code(pure, tail);
                pure = false;
                format!("(.store {p} {} {} {next})", word(i), word(x))
            }
            BufferStep::Load(p, i) => {
                let next = code(pure, tail);
                pure = false;
                format!("(.load {p} {} {next})", word(i))
            }
            BufferStep::Exit(p, body) => {
                let (body_pure, body) = steps(m, body, n)?;
                let next = code(pure, tail);
                pure = false;
                format!("(.branch {} {} {next})", flag(p), code(body_pure, body))
            }
            BufferStep::Call(name, args, child) => {
                let id = function(m, name)?;
                let (callee_pure, body) = steps(m, child, child.params.len())?;
                let (callee, next) = if pure && callee_pure {
                    (body, tail)
                } else {
                    let next = code(pure, tail);
                    pure = false;
                    (code(callee_pure, body), next)
                };
                let actuals = args.iter().map(word).collect::<Vec<_>>().join(", ");
                let k = args.len();
                format!("(.call (k := {k}) {id} {callee} (fun i => ([{actuals}] : List (HaleIR.Expr {n} .word)).get i) {next})")
            }
        };
    }
    Some((pure, tail))
}

/// Whether every call of the source resolves, so that `emit` writes it.
pub(super) fn resolved(m: &ApplicationModel, source: &BufferSource) -> bool {
    steps(m, source, source.params.len()).is_some()
}

// Number of stores that precede each output load, including across calls.
fn read_times<'a>(source: &'a BufferSource, written: &mut usize, reads: &mut Vec<(usize, &'a Term)>) {
    for step in &source.steps {
        match step {
            BufferStep::Store(..) => *written += 1,
            BufferStep::Load(_, i) if *written != 0 => reads.push((*written, i)),
            BufferStep::Call(_, _, body) => read_times(body, written, reads),
            _ => {}
        }
    }
}

// When the closed destination is known and each slot has one read
// time, the kernel can compare against the result expression directly.
// Otherwise the proof indexes individual loads in the ordered body.
fn schedule(stores: &[WordStore], reads: &[(usize, &Term)]) -> Option<Vec<usize>> {
    let mut counts = vec![0; stores.len()];
    for &(k, index) in reads {
        let slot = stores.iter().position(|store| &store.index == index)?;
        if counts[slot] != 0 && counts[slot] != k {
            return None;
        }
        counts[slot] = k;
    }
    for k in &mut counts {
        if *k == 0 {
            *k = stores.len();
        }
    }
    Some(counts)
}

pub(super) fn emit(
    out: &mut String,
    m: &ApplicationModel,
    id: usize,
    b: &Buffer,
    sites: Option<&[(usize, usize)]>,
    definitions: &mut String,
) -> Value {
    let source = match b.source.as_ref().expect("ordered write projection") {
        Ok(source) => source,
        Err(reason) => return json!({"status":"open","reason":reason}),
    };
    let Some((pure, term)) = steps(m, source, source.params.len()) else {
        return json!({"status":"open","reason":"unresolved application callee"});
    };
    let body = code(pure, term);
    let params = source
        .params
        .iter()
        .map(usize::to_string)
        .collect::<Vec<_>>()
        .join(", ");
    let stores = &b.assignment.as_ref().expect("ordered write projection").stores;
    let mut reads = Vec::new();
    if stores.len() > 1 {
        read_times(source, &mut 0, &mut reads);
    }
    let projection = if reads.iter().any(|(k, _)| *k < stores.len()) {
        const READBACK: &str =
            include_str!("../../../../../../../../lean/Verification/Readback.lean");
        if !out.contains(READBACK) {
            out.push_str(READBACK);
        }
        if let Some(counts) = schedule(stores, &reads) {
            let counts = counts.iter().map(usize::to_string).collect::<Vec<_>>().join(", ");
            format!("(HaleIR.Buffer.Scatter.atReads source_{id} assign_{id} [{counts}] (by decide +kernel) (fun _ _ _ => rfl))")
        } else {
            format!("(HaleIR.Buffer.Scatter.readbacks source_{id} assign_{id} (by decide +kernel) (fun _ _ _ => rfl) (fun _ _ _ => rfl))")
        }
    } else {
        "(fun _ _ _ _ => rfl)".to_owned()
    };
    let (update, bytes) = if super::multiple(b) {
        (format!("assign_{id}.update"), format!("bytes_{id}.result"))
    } else {
        (
            format!("(HaleIR.Buffer.LittleEndian.update assign_{id})"),
            format!("(fun v m fits => (bytes_{id} v m fits).2.1)"),
        )
    };
    writeln!(
        out,
        "
def source_{id} : HaleIR.Buffer.Source.Routine shape_{id} :=
  ⟨[{params}], {body}⟩
set_option maxHeartbeats 4000000 in
theorem execution_{id} : HaleIR.Buffer.Source.Checked source_{id}
    (fun _ codec m => assign_{id}.run codec m) expanded_{id} {update} :=
  HaleIR.Buffer.Source.checked {projection} {bytes}"
    )
    .unwrap();
    let mut execution = reports::execution(id);
    let Some(sites) = sites else {
        return execution;
    };
    let mut calls = Vec::new();
    trace(m, id, source, &mut calls);
    if calls.is_empty() {
        return execution;
    }
    if !calls.iter().all(|site| sites.binary_search(site).is_ok()) {
        execution["calls"] = json!({"status":"open","reason":"missing direct typed call site"});
        return execution;
    }
    include_calls(definitions);
    let expected = calls
        .iter()
        .map(|(a, b)| format!("⟨{a}, {b}⟩"))
        .collect::<Vec<_>>()
        .join(", ");
    writeln!(
        definitions,
        "
set_option maxHeartbeats 4000000 in
theorem buffer_calls_{id} : HaleIR.Buffer.Source.Bound lower full {id} [{expected}] source_{id}
    (fun _ codec m => assign_{id}.run codec m) expanded_{id} {update} :=
  HaleIR.Buffer.Source.Checked.bind execution_{id} rfl (by decide +kernel)"
    )
    .unwrap();
    execution["calls"] = json!({"status":"proved","theorem":format!("buffer_calls_{id}")});
    execution
}

/// The routine of a function without a symbolic buffer, and the theorem
/// that it has a result wherever its arrays lie.
pub(super) fn sequence(out: &mut String, m: &ApplicationModel, id: usize, s: &Sequence) -> Value {
    let Some((pure, term)) = steps(m, &s.source, s.source.params.len()) else {
        return reports::unsequenced(id, "unresolved application callee");
    };
    if !hale_types::proof::bounds::hold(s) {
        return reports::unsequenced(id, "a subscript is not shown to be in bounds on every path");
    }
    let widths = s.widths.iter().map(|w| super::index(*w)).collect::<Vec<_>>().join(", ");
    let params = s.source.params.iter().map(usize::to_string).collect::<Vec<_>>().join(", ");
    writeln!(
        out,
        "
def shape_{id} : HaleIR.Buffer.Shape := ⟨[{widths}], [], []⟩
def source_{id} : HaleIR.Buffer.Source.Routine shape_{id} :=
  ⟨[{params}], {}⟩
theorem returns_{id} : HaleTrace.Arrays.Returns source_{id} := HaleTrace.Arrays.returns (by
    first
    | decide +kernel
    | fail \"the routine of source_{id} is not shown to stay in bounds\")",
        code(pure, term)
    )
    .unwrap();
    reports::sequence(id, &s.widths)
}

pub(super) fn include_calls(definitions: &mut String) {
    super::super::program::include_calls(definitions);
    const BINDING: &str =
        include_str!("../../../../../../../../lean/Verification/BufferCalls.lean");
    if !definitions.contains(BINDING) {
        definitions.push_str(BINDING);
    }
}
