//! Additional laws of a certified pure refinement. Find an additive
//! input of the reference, then ask Lean to check the operational
//! equation itself. No result of search is trusted by the theorem.
pub(in crate::verbs::check::lean) mod capacity;
pub(in crate::verbs::check::lean) mod sweep;
use super::refinement::word;
use hale_model::proof::Term;
use hale_types::proof::Evidence;

pub(in crate::verbs::check::lean) struct Law<'a> {
    ordinal: u32,
    slot: usize,
    inputs: usize,
    members: Vec<(usize, &'a Term)>,
    reference: String,
    refines_witness: String,
    spec: &'a Term,
    image: String,
    proof: String,
    pub row: serde_json::Value,
}

impl Law<'_> {
    /// Finalize only after all optional observations have been attached.
    /// The public theorem depends directly on the labeled proof.
    pub fn emit(&mut self, text: &mut String) {
        crate::verbs::lean_evidence::sampling::describe(&mut self.row);
        let label = crate::verbs::lean_evidence::label("sampling", &self.row);
        let Self {
            ordinal,
            slot,
            refines_witness,
            image,
            ..
        } = self;
        text.push_str(&format!(
            "
theorem {label} : {image} :=
  HaleIR.Sampling.checked {refines_witness} (by
    intro ρ a
    simp [HaleIR.Sampling.sample, HaleIR.eval, HaleIR.Sampling.put] <;> grind)

theorem c_{ordinal}_sampling_{slot} : {image} := {label}
"
        ));
        text.push_str(&self.proof);
    }
}

// Return true for a running total, false for a term independent of
// that input. A guard inspecting it or a second use invalidates the
// candidate, even if the term happens to agree at zero.
fn additive(t: &Term, slot: usize) -> Option<bool> {
    let independent = &mut |i: &usize| (*i != slot).then_some(Term::Arg(*i)).ok_or(());
    match t {
        Term::Arg(i) => Some(*i == slot),
        Term::Add(a, b) => match (additive(a, slot)?, additive(b, slot)?) {
            (true, true) => None,
            (x, y) => Some(x || y),
        },
        Term::Sub(a, b) => {
            b.bind(independent).ok()?;
            additive(a, slot)
        }
        Term::If(p, a, b) => {
            p.bind(independent).ok()?;
            let y = additive(a, slot)?;
            (y == additive(b, slot)?).then_some(y)
        }
        _ => t.bind(independent).ok().map(|_| false),
    }
}

pub(in crate::verbs::check::lean) fn discover<'a>(
    evidence: &[Evidence<'a>],
    ordinal: u32,
) -> Vec<Law<'a>> {
    // A checked execution projection precedes the refinement when present.
    // Use the equation, including its actual position in the conjunction.
    let (row, refinement) = match evidence {
        [row] => (row, format!("c_{ordinal}")),
        [Evidence::Projection(_), row] => (row, format!("c_{ordinal}.2")),
        _ => return vec![],
    };
    let Evidence::Refinement {
        group,
        inputs,
        reference,
        entries,
    } = row
    else {
        return vec![];
    };
    let mut laws = vec![];
    for slot in 0..*inputs {
        if additive(reference.1, slot) != Some(true) {
            continue;
        }
        let name = format!("c_{ordinal}_sampling_{slot}");
        let reference_code = word(reference.1);
        let members = entries
            .iter()
            .map(|(id, t, _)| format!("⟨{}, {}⟩", id.index(), word(t)))
            .collect::<Vec<_>>()
            .join(", ");
        let refines_witness =
            if super::quantity::refinement_uniform_quantity(entries).is_some() {
                format!("{refinement}.2")
            } else {
                refinement.clone()
            };
        let image = format!(
            "@HaleIR.Sampling.Image {inputs} model {} ⟨{}, {reference_code}⟩ [{members}] ⟨{slot}, by decide⟩",
            group.index(), reference.0.index()
        );
        let row = serde_json::json!({
            "ordinal": ordinal, "theorem": name, "inputs": inputs, "slot": slot,
            "reference": reference.0.index(), "group": group.index()
        });
        laws.push(Law {
            ordinal,
            slot,
            inputs: *inputs,
            members: entries.iter().map(|(id, t, _)| (id.index(), *t)).collect(),
            spec: reference.1,
            reference: format!("⟨{}, {reference_code}⟩", reference.0.index()),
            refines_witness,
            image,
            proof: String::new(),
            row,
        });
    }
    laws
}
