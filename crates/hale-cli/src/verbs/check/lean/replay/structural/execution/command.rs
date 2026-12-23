//! Observe the ordered equality checks and final print argument in
//! the same execution relation as the universal structural proof.
use super::{super::term, Evaluation, Proof};
use hale_model::proof::structural::Command;
use std::fmt::Write;

pub(super) fn emit(out: &mut String, c: &Command, claim: &Proof<'_>, ordinal: u32, ns: &str) {
    let owner = claim.program.functions.len();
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
    let Some(obs) = claim.observation(c) else {
        return;
    };
    let reference = claim.spec.1;
    let mut observed = format!("(some {})", term(&obs.printed));
    for (x, y) in obs.checks.iter().rev() {
        observed = format!("(if {} = {} then {observed} else none)", term(x), term(y));
    }
    // Use the checked equations as functions. Rewriting a member under
    // another call, a guard or an operator uses homogeneous congruence.
    // No fixture values need to be reduced to prove the observation.
    let arity = claim.program.functions[reference].inputs.len();
    let args = (0..arity).map(|j| format!("x{j}")).collect::<Vec<_>>();
    let tuple = args.join(", ");
    let vars = args.join(" ");
    let mut lemmas = String::new();
    let mut rules = Vec::new();
    for i in obs.members {
        writeln!(lemmas, "  have eq{i} : f{i} = f{reference} := by\n    funext {vars}\n    exact returns_{i} ({tuple}) trivial").unwrap();
        rules.push(format!("eq{i}"));
    }
    let rules = rules.join(", ");
    writeln!(
        out,
        "namespace {ns}
def specifiedResult : Option (BitVec 64) := {observed}
end {ns}
open {ns} HaleIR.Structural in
theorem c_{ordinal}_outcome : Command.Projects source command specifiedResult := by
  apply Command.Projects.transport c_{ordinal}_command
{lemmas}  simp only [commandResult, specifiedResult, {rules}, eq_self, ite_true]"
    )
    .unwrap();
}
