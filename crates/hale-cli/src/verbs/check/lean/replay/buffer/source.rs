//! Connect ordered source operations to the same memory and result
//! observation as the symbolic buffer. Pure suffixes are HaleIR.Program.
use super::{word, ApplicationModel, Buffer, FunctionKind, FITS};
use hale_model::proof::{BufferSource, BufferStep};
use serde_json::{json, Value};
use std::fmt::Write;

fn code(pure: bool, body: String) -> String {
    if pure {
        format!("(.pure {body})")
    } else {
        body
    }
}

// Work backwards. A pure call and its continuation can use the
// existing program evaluator without introducing memory instructions.
fn steps(m: &ApplicationModel, source: &BufferSource) -> Option<(bool, String)> {
    let mut n = source.params.len() + source.steps.iter().filter(|s| s.binds()).count();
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
            BufferStep::Call(name, args, child) => {
                let mut matches = m
                    .entities
                    .functions
                    .iter()
                    .enumerate()
                    .filter(|(_, f)| f.kind == FunctionKind::Free && &f.name == name);
                let id = matches.next()?.0;
                if matches.next().is_some() {
                    return None;
                }
                let (callee_pure, body) = steps(m, child)?;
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

pub(super) fn emit(out: &mut String, m: &ApplicationModel, id: usize, b: &Buffer) -> Value {
    let source = match b.source.as_ref().expect("ordered write projection") {
        Ok(source) => source,
        Err(reason) => return json!({"status":"open","reason":reason}),
    };
    let Some((pure, term)) = steps(m, source) else {
        return json!({"status":"open","reason":"unresolved application callee"});
    };
    let body = code(pure, term);
    let params = source
        .params
        .iter()
        .map(usize::to_string)
        .collect::<Vec<_>>()
        .join(", ");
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
  HaleIR.Buffer.Source.checked (fun _ _ _ _ => rfl) {bytes}"
    )
    .unwrap();
    json!({"theorem":format!("execution_{id}"), "status":"proved", "observation":"return_and_memory", "little_endian_requires":[FITS]})
}
