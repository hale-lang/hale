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

// Index this derivation by the exact program. In particular a call with
// an unused result must still bind the selected function and body.
fn resolved(p: &Projection<'_>, node: &Routine) -> String {
    match node {
        Routine::Result(_) => ".result".into(),
        Routine::Save(_, tail) => format!("(.save {})", resolved(p, tail)),
        Routine::Branch(_, yes, no) => {
            format!("(.branch {} {})", resolved(p, yes), resolved(p, no))
        }
        Routine::Call(name, _, tail) => {
            let id = p.ids[name.as_str()].index();
            let rest = resolved(p, tail);
            format!("(.call (fn := r{id}.fn) (body := r{id}.code) substitution_{id}.declared substitution_{id}.closed {rest})")
        }
    }
}

const CALL_SITES: &str = include_str!("../../../../../../../lean/Verification/CallSites.lean");

pub(crate) fn binds_calls(definitions: &str) -> bool {
    definitions.contains(CALL_SITES)
}

pub(super) fn include_calls(definitions: &mut String) {
    if !binds_calls(definitions) {
        definitions.push_str(CALL_SITES);
    }
}

// Only direct typed pairs qualify. A missing pair opens this extra
// obligation for the caller and its users, leaving sibling roots intact.
fn typed(
    p: &Projection<'_>,
    node: &Routine,
    owner: usize,
    sites: &[(usize, usize)],
    ready: &std::collections::BTreeSet<usize>,
) -> Option<(String, bool)> {
    let next = |node| typed(p, node, owner, sites, ready);
    Some(match node {
        Routine::Result(_) => (".result".into(), false),
        Routine::Save(_, tail) => {
            let (proof, any) = next(tail)?;
            (format!("(.save {proof})"), any)
        }
        Routine::Branch(_, yes, no) => {
            let (left, a) = next(yes)?;
            let (right, b) = next(no)?;
            (format!("(.branch {left} {right})"), a || b)
        }
        Routine::Call(name, _, tail) => {
            let id = p.ids[name.as_str()].index();
            if !ready.contains(&id) || sites.binary_search(&(owner, id)).is_err() {
                return None;
            }
            let (rest, _) = next(tail)?;
            (
                format!("(.call (by decide +kernel) calls_{id}.selected {rest})"),
                true,
            )
        }
    })
}

pub(super) fn statement(
    out: &mut String,
    ordinal: u32,
    p: &Projection<'_>,
    rows: &[hale_types::proof::Evidence<'_>],
    sites: Option<&[(usize, usize)]>,
) -> (String, String) {
    // Only packages that actually carry sequenced routines need these rules.
    const RESOLUTION: &str = include_str!("../../../../../../../lean/Verification/Resolution.lean");
    if !out.contains(RESOLUTION) {
        out.push_str(RESOLUTION);
    }
    let mut typed_proofs = Vec::new();
    if let Some(sites) = sites {
        let mut ready = std::collections::BTreeSet::new();
        for e in &p.order {
            let id = e.id.index();
            if let Some((proof, any)) = typed(p, e.routine, id, sites, &ready) {
                ready.insert(id);
                typed_proofs.push((id, proof, any));
            }
        }
        if !typed_proofs.iter().any(|(_, _, any)| *any) {
            typed_proofs.clear();
        } else {
            include_calls(out);
        }
    }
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
    // A declaration can be shared by many callers. Keep the lookup key
    // and arity separate from the candidate routine's fields.
    let table = p
        .order
        .iter()
        .map(|e| {
            let id = e.id.index();
            let n = e.body.inputs.len();
            format!("({id}, ⟨{n}, r{id}.code⟩)")
        })
        .collect::<Vec<_>>()
        .join(", ");
    writeln!(out, "def declarations : HaleIR.Declarations := [{table}]").unwrap();
    writeln!(
        out,
        "theorem unique_declarations : (declarations.map Prod.fst).Nodup := by decide +kernel"
    )
    .unwrap();
    goals.push(format!("({ns}.declarations.map Prod.fst).Nodup"));
    proofs.push(format!("{ns}.unique_declarations"));
    for e in &p.order {
        let id = e.id.index();
        let closed = resolved(p, e.routine);
        writeln!(
            out,
            "theorem substitution_{id} : HaleIR.Substitutable declarations r{id} b{id} :=
  HaleIR.Projects.substitutable projection_{id} rfl {closed}"
        )
        .unwrap();
        goals.push(format!(
            "HaleIR.Substitutable {ns}.declarations {ns}.r{id} {ns}.b{id}"
        ));
        proofs.push(format!("{ns}.substitution_{id}"));
    }
    for (id, calls, _) in typed_proofs {
        writeln!(
            out,
            "theorem calls_{id} : HaleIR.CallsChecked lower full r{id} :=
  HaleIR.CallsChecked.checked {calls}"
        )
        .unwrap();
        goals.push(format!("HaleIR.CallsChecked lower full {ns}.r{id}"));
        proofs.push(format!("{ns}.calls_{id}"));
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
        for (idx, (f, t, alg_proof)) in entries.iter().enumerate() {
            if !has(*f) {
                continue;
            }
            let mut extra_defs = String::new();
            let i = f.index();
            let lhs = word(t);
            let rhs = word(reference.1);
            let check = super::refinement::member_equality(
                &mut extra_defs,
                ordinal,
                idx,
                *n,
                t,
                reference.1,
                alg_proof.as_ref(),
            );
            out.push_str(&extra_defs);
            writeln!(out,"theorem execution_{i} : HaleIR.SameWord r{i}.code.run r{spec}.code.run := by
  have agree : ∀ ρ : HaleIR.Inputs {n}, (@HaleIR.eval {n} ρ .word {lhs}) = (@HaleIR.eval {n} ρ .word {rhs}) := {check}
  exact HaleIR.Projects.transfer projection_{i} projection_{spec} agree").unwrap();
            goals.push(format!(
                "HaleIR.SameWord {ns}.r{i}.code.run {ns}.r{spec}.code.run"
            ));
            proofs.push(format!("{ns}.execution_{i}"));
            writeln!(
                out,
                "theorem replaces_{i} : HaleIR.Replaces declarations r{i} r{spec} :=
  HaleIR.Substitutable.replaces substitution_{i} substitution_{spec} execution_{i}"
            )
            .unwrap();
            goals.push(format!(
                "HaleIR.Replaces {ns}.declarations {ns}.r{i} {ns}.r{spec}"
            ));
            proofs.push(format!("{ns}.replaces_{i}"));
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
