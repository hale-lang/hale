//! The invariant is a family of constructor results. Lean checks the
//! initial value, equality of both steps on each state, and the witnesses
//! for the next state before applying induction on the actual input.
use super::*;
use hale_types::proof::structural::FoldResults;

fn names(sorts: &[Sort], first: usize) -> (String, String) {
    let mut bind = String::new();
    let mut args = String::new();
    for (i, &t) in sorts.iter().enumerate() {
        let x = first + i;
        write!(bind, " (x{x} : {})", sort(t)).unwrap();
        write!(args, " x{x}").unwrap();
    }
    (bind, args)
}

pub(super) fn emit(
    out: &mut String,
    ir: &hale_model::proof::structural::Program,
    f: usize,
    g: usize,
    plan: &FoldResults,
) -> String {
    let decl = &ir.functions[f];
    let n = decl.inputs.len();
    let input = sort(decl.inputs[0]);
    let output = sort(decl.result);
    let (params, args) = names(&decl.inputs[1..], 1);
    let [a, b] = plan.steps.each_ref().map(term);
    let ns = format!("Reach_{f}_{g}");
    writeln!(out, "namespace {ns}").unwrap();
    for (j, state) in plan.states.iter().enumerate() {
        if let Some(check) = &state.equality {
            guarded::emit(out, &format!("equal_{j}"), check);
        }
    }
    writeln!(out, "inductive Ready : {output} → Prop where").unwrap();
    let mut arms = String::new();
    for (j, state) in plan.states.iter().enumerate() {
        let (bind, fields) = names(&state.parameters, n + 1);
        writeln!(out, "  | s{j}{bind} : Ready {}", term(&state.result)).unwrap();
        let eq = if let Some(check) = &state.equality {
            let mut eq = format!("equal_{j}");
            for (k, _) in &check.slots {
                write!(eq, " x{k}").unwrap();
            }
            eq
        } else {
            "rfl".into()
        };
        let next = (j + 1).min(plan.states.len() - 1);
        let mut value = format!("Ready.s{next}");
        for w in &state.witnesses {
            write!(value, " {}", term(w)).unwrap();
        }
        writeln!(arms, "  | s{j}{fields} => exact ⟨{eq}, {value}⟩").unwrap();
    }
    let general = if args.is_empty() {
        String::new()
    } else {
        format!(" generalizing{args}")
    };
    let tag = plan.cell.tag;
    let end = 1 - tag;
    let fields = if plan.cell.tail == 0 {
        format!("tail x{n}")
    } else {
        format!("x{n} tail")
    };
    writeln!(
        out,
        "theorem step (x0 : {output}){params} (x{n} : BitVec 64) (h : Ready x0) :
    {a} = {b} ∧ Ready {a} := by
  cases h with
{arms}
theorem paired (x0 : {input}){params} :
    f{f} x0{args} = f{g} x0{args} ∧ Ready (f{f} x0{args}) := by
  induction x0{general} with
  | c{end} => exact ⟨rfl, Ready.s0⟩
  | c{tag} {fields} ih =>
    obtain ⟨eq, reachable⟩ := ih{args}
    have advance := step (f{f} tail{args}){args} x{n} reachable
    exact ⟨advance.1.trans (congrArg (fun x0 : {output} => {b}) eq), advance.2⟩
end {ns}"
    )
    .unwrap();
    format!("exact ({ns}.paired x0{args}).1")
}
