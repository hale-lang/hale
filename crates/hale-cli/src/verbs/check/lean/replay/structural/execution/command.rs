//! Observe the ordered equality checks and final print argument in
//! the same execution relation as the universal structural proof.
use super::{super::term, Evaluation};
use hale_model::proof::structural::Command;
use std::fmt::Write;

pub(super) fn emit(out: &mut String, c: &Command, owner: usize, ordinal: u32, ns: &str) {
    let printed = Evaluation::lower(&c.printed, owner);
    let word = term(&c.printed);
    let mut program = format!("(.signed {})", printed.code);
    let mut result = format!("(some {word})");
    let mut proof = format!("(Command.finish (a := {word}) {})", printed.evidence);
    for (a, b) in c.equalities.iter().rev() {
        let left = Evaluation::lower(a, owner);
        let right = Evaluation::lower(b, owner);
        let x = term(a);
        let y = term(b);
        program = format!("(.check {} {} {program})", left.code, right.code);
        result = format!("(if {x} = {y} then {result} else none)");
        proof = format!(
            "(Command.step (a := {x}) (b := {y}) {} {} {proof})",
            left.evidence, right.evidence
        );
    }
    writeln!(
        out,
        "namespace {ns}
open HaleIR.Structural
set_option maxRecDepth 4096
def command : Command Request := {program}
def commandResult : Option (BitVec 64) := {result}
end {ns}
open {ns} HaleIR.Structural in
theorem c_{ordinal}_command : Command.Projects source command commandResult := by
  unfold command commandResult
  exact {proof}"
    )
    .unwrap();
}
