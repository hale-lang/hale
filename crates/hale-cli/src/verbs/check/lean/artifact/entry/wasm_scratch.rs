//! The word reader and the event proof use the same activation trace.
//! Select the additional proof only for operations representable in
//! HaleTrace.Term. The existing word and scope proofs also cover masks.
use super::*;
use hale_model::proof::Condition;

const WASM_SCRATCH: &str =
    include_str!("../../../../../../../../lean/Verification/WasmScratch.lean");

fn test(t: &Condition<usize>) -> bool {
    match t {
        Condition::Bool(_) => true,
        Condition::Compare(_, a, b) => supported(a) && supported(b),
        Condition::Not(q) => test(q),
        Condition::And(x, y) | Condition::Or(x, y) | Condition::Implies(x, y) => test(x) && test(y),
    }
}

pub(super) fn supported(e: &Term) -> bool {
    match e {
        Term::Arg(_) | Term::Lit(_) => true,
        Term::Neg(x) => supported(x),
        Term::Add(a, b) | Term::Mul(a, b) | Term::Sub(a, b) => supported(a) && supported(b),
        Term::If(c, a, b) => test(c) && supported(a) && supported(b),
        Term::Repeat(n, x, y) => supported(n) && supported(x) && supported(y),
        _ => false,
    }
}

pub(super) fn emit(
    text: &mut String,
    info: &mut serde_json::Value,
    f: usize,
    name: &str,
    arity: usize,
    create: &str,
    release: &str,
) -> String {
    session::events(text);
    if !text.contains(SCRATCH) {
        text.push_str(SCRATCH);
    }
    if !text.contains(WASM_SCRATCH) {
        text.push_str(WASM_SCRATCH);
    }
    let registers: Vec<_> = (1..=arity).collect();
    let regs = lean_list(&registers);
    info["regions"]["execution"] = json!(format!("scratch_{f}"));
    info["registers"] = json!(registers);
    format!(
        "def frame_{f} := HaleWasm.scratch artifactBytes {} {} {name} {arity}
def linked_{f} : Option HaleWord.Expr :=
  HaleTrace.bracket frame_{f}.create frame_{f}.release 0 {regs} frame_{f}.tree
def entry_{f} : Option HaleWord.Entry := frame_{f}.entry

theorem scratch_{f} :
    HaleTrace.Scratch frame_{f}.create frame_{f}.release 0 128 {regs} frame_{f}.tree (run linked_{f}) :=
  HaleTrace.bracket_checked (by decide +kernel) 128",
        lean_list(create.as_bytes()),
        lean_list(release.as_bytes())
    )
}
