//! Generate separate execution and projection terms for each routine.
//! Every callee definition precedes its users and appears only once.
use super::refinement::{flag, word};
use hale_model::proof::Routine;
use hale_types::proof::projection::Projection;
use std::fmt::Write;

fn code(p: &Projection<'_>, node: &Routine, n: usize) -> String {
    match node {
        Routine::Result(t) => format!("(.result {})", word(t)),
        Routine::Save(t, tail) => format!("(.save {} {})", word(t), code(p, tail, n + 1)),
        Routine::Branch(test, y, z) => format!(
            "(.branch {} {} {})",
            flag(test),
            code(p, y, n),
            code(p, z, n)
        ),
        Routine::Call(name, args, tail) => {
            let id = p.ids[name.as_str()].index();
            let actuals = args.iter().map(word).collect::<Vec<_>>().join(", ");
            let tail = code(p, tail, n + 1);
            format!("(.call r{id}.fn r{id}.code (fun i => ([{actuals}] : List (HaleIR.Expr {n} .word)).get i) {tail})")
        }
    }
}

pub(super) fn statement(
    out: &mut String,
    ordinal: u32,
    p: &Projection<'_>,
    rows: &[hale_types::proof::Evidence<'_>],
) -> (String, String) {
    let ns = format!("HaleIR.Routines{ordinal}");
    writeln!(out, "\nnamespace {ns}").unwrap();
    let mut goals = vec![];
    let mut proofs = vec![];
    for e in &p.order {
        let id = e.id.index();
        let n = e.body.inputs.len();
        let steps = code(p, e.routine, n);
        let expr = word(e.body.term.as_ref().unwrap());
        writeln!(out, "def r{id} : HaleIR.Routine {n} := ⟨{id}, {steps}⟩").unwrap();
        writeln!(out, "def b{id} : HaleIR.Body {n} := ⟨{id}, {expr}⟩").unwrap();
        writeln!(out,"theorem projection_{id} : HaleIR.Projects r{id} b{id} := HaleIR.Projects.checked rfl rfl").unwrap();
        goals.push(format!("HaleIR.Projects {ns}.r{id} {ns}.b{id}"));
        proofs.push(format!("{ns}.projection_{id}"));
    }
    // Transport this exact comparison only when both routines have
    // checked projections. Other entries keep their model obligations.
    for row in rows {
        let hale_types::proof::Evidence::Refinement {
            inputs: n,
            reference,
            entries,
            ..
        } = row
        else {
            continue;
        };
        let has = |id| p.order.iter().any(|e| e.id == id);
        if !has(reference.0) {
            continue;
        }
        let spec = reference.0.index();
        for (f, t) in entries {
            if !has(*f) {
                continue;
            }
            let i = f.index();
            let lhs = word(t);
            let rhs = word(reference.1);
            let check = super::refinement::agreement(t, reference.1);
            writeln!(out,"theorem execution_{i} : HaleIR.SameWord r{i}.code.run r{spec}.code.run := by
  have agree : ∀ ρ : HaleIR.Inputs {n}, (@HaleIR.eval {n} ρ .word {lhs}) = (@HaleIR.eval {n} ρ .word {rhs}) := {check}
  exact HaleIR.Projects.transfer projection_{i} projection_{spec} agree").unwrap();
            goals.push(format!(
                "HaleIR.SameWord {ns}.r{i}.code.run {ns}.r{spec}.code.run"
            ));
            proofs.push(format!("{ns}.execution_{i}"));
        }
    }
    writeln!(out, "end {ns}\n").unwrap();
    let proof = proofs
        .into_iter()
        .rev()
        .reduce(|rest, h| format!("And.intro {h} ({rest})"))
        .unwrap();
    (format!("({})", goals.join(" ∧ ")), proof)
}
