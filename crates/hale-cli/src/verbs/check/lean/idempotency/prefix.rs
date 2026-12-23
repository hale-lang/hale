//! Match an owned child's actual typed frame against the lifted writes
//! used in receiver induction. The method path only suggests row indices.
//! Lean checks equality at each prefix and uses the actual table conjunct.
use super::{
    functional::{self, slot},
    projection, replay, tuple, ty,
};
use hale_model::{
    proof::{Adapter, Method, MethodProgram, MethodSource, StateMachine},
    ApplicationModel,
};
use serde_json::{json, Value};
use std::{collections::BTreeSet, fmt::Write};

struct Plan {
    width: usize,
    steps: String,
    coverage: String,
    rows: Vec<Option<usize>>,
}

fn arguments(name: &str, count: usize) -> Vec<String> {
    (0..count).map(|i| slot(name, i)).collect()
}

/// The arguments of a lifted transition are the child's inputs followed
/// by entry values for earlier stores, ordered by receiver slot. Require
/// the complete set. A simplified identity or an unmodeled boundary may
/// make the correspondence unavailable without affecting induction.
fn plan(
    state: &StateMachine,
    callee: &Method,
    frame: &MethodProgram,
    path: &str,
    offset: usize,
) -> Option<Plan> {
    let mut candidates = state
        .writes
        .iter()
        .enumerate()
        .filter(|(_, w)| w.method == path)
        .peekable();
    candidates.peek()?;
    let mut rows = Vec::new();
    let mut steps = Vec::new();
    let mut coverage = Vec::new();
    let mut old = BTreeSet::new();
    let d = state.fields.len();
    let count = state.initial.len() + state.writes.len();
    for (dest, _) in &frame.writes {
        if *dest >= callee.fields.len() {
            if *dest < callee.fields.len() + callee.arguments.len() {
                return None;
            }
            rows.push(None);
            steps.push("id".to_owned());
            coverage.push("fun _ h => h".to_owned());
            continue;
        }
        let (index, write) = candidates.next()?;
        let mut args = arguments("b", callee.arguments.len());
        args.extend(old.iter().map(|i| slot("s", *i)));
        if args.len() != write.parameters {
            return None;
        }
        let mut inputs = arguments("t", d);
        inputs.extend(args);
        let mut body = "fun t => ".to_string();
        for (i, arg) in inputs.iter().enumerate() {
            write!(body, "let x{i} := {arg}; ").unwrap();
        }
        body.push_str(&tuple(d, |i| replay::expr(&write.after[i], None)));
        steps.push(body);
        let k = state.initial.len() + index;
        let conjunct = format!(
            "c{}{}",
            ".2".repeat(k),
            if k + 1 == count { "" } else { ".1" }
        );
        coverage.push(format!(
            "fun t h P c => {conjunct} {} (h P c)",
            inputs.join(" ")
        ));
        rows.push(Some(index));
        old.insert(offset + dest);
    }
    if candidates.next().is_some() {
        return None;
    }
    Some(Plan {
        width: frame.width,
        rows,
        steps: steps.join(",\n    "),
        coverage: coverage
            .into_iter()
            .rev()
            .fold("True.intro".to_string(), |tail, proof| {
                format!("⟨?_, {proof}, {tail}⟩")
            }),
    })
}

pub(in crate::verbs::check::lean) fn emit(
    out: &mut String,
    model: &ApplicationModel,
    locus: usize,
    state: &StateMachine,
    induction: &mut Value,
    included: &mut bool,
) {
    let methods = &model.analyses.proof_bodies.subjects;
    let mut prefixes = Vec::new();
    for (fid, method) in methods {
        let Ok(caller) = method else { continue };
        if model.entities.functions[fid.index()]
            .owner
            .map(|o| o.index())
            != Some(locus)
            || caller.fields != state.fields
        {
            continue;
        }
        let MethodSource::Call(adapter) = &caller.program else {
            continue;
        };
        let Some(child) = &adapter.child else {
            continue;
        };
        let Some(Ok(callee)) = methods.get(&adapter.target) else {
            continue;
        };
        let MethodSource::Frame(frame) = &callee.program else {
            continue;
        };
        // A list operation can require several puts for one observable
        // update. Its private microsteps are outside this rule.
        if !callee.bounded.is_empty() {
            continue;
        }
        let target = &model.entities.functions[adapter.target.index()];
        let Some(owner) = target.owner else { continue };
        let canonical = format!("{}::", model.entities.loci[owner.index()].name);
        let Some(member) = target.name.strip_prefix(&canonical) else {
            continue;
        };
        let path = format!("{child}.{member}");
        let Some(plan) = plan(state, callee, frame, &path, adapter.offset) else {
            continue;
        };
        if !*included {
            out.push_str(include_str!(
                "../../../../../../../lean/Verification/WritePrefixes.lean"
            ));
            *included = true;
        }
        if prefixes.is_empty() {
            let d = state.fields.len();
            let fields = arguments("s", d);
            let bindings = fields
                .iter()
                .enumerate()
                .map(|(i, v)| format!("let x{i} := {v}; "))
                .collect::<String>();
            writeln!(out,"\ndef frame_reachable_{locus} (s : {}) : Prop :=\n  HaleHistory.reachable {} (fun inv => inv {})\ndef frame_bounds_{locus} (s : {}) : Prop :=\n  {bindings}{}",ty(d),replay::table(state),fields.join(" "),ty(d),replay::basis(state)).unwrap();
        }
        let id = fid.index();
        render(out, locus, id, caller, adapter, callee, &plan);
        prefixes.push(
            json!({"function":id,"callee":adapter.target.index(),"child":child,
            "offset":adapter.offset,"write_rows":plan.rows,
            "correspondence":format!("frame_checked_{id}"),
            "prefix":format!("frame_prefix_{id}"),"theorem":format!("frame_result_{id}")}),
        );
    }
    if !prefixes.is_empty() {
        induction["prefixes"] = json!(prefixes);
    }
}

fn render(
    out: &mut String,
    locus: usize,
    id: usize,
    caller: &Method,
    a: &Adapter,
    callee: &Method,
    plan: &Plan,
) {
    let functional::Frame {
        before, request, ..
    } = functional::frame(id, a, callee.fields.len());
    let target = a.target.index();
    let n = plan.width;
    let s = ty(caller.fields.len());
    let b = ty(callee.arguments.len());
    let args = ty(caller.arguments.len());
    let start = projection::initial(callee, n, &before, "b");
    let after = tuple(caller.fields.len(), |i| {
        if (a.offset..a.offset + callee.fields.len()).contains(&i) {
            format!("t ⟨{}, by decide⟩", i - a.offset)
        } else {
            slot("s", i)
        }
    });
    let (view, guards, resolve) = if a.fallback.is_some() {
        (format!("if Functional.admission_{target} {before} b = none then {after} else s"),
         format!(", Functional.admission_{target}"),
         format!("unfold frame_input_{id}\n    cases accepted : Functional.admission_{target} {before} {request}\n    all_goals simp [HaleRetry.guarded, accepted, adapt_{id}, Functional.execute_{target}, frame_view_{id}]"))
    } else {
        (after, String::new(), "rfl".to_string())
    };
    let steps = &plan.steps;
    let cover = &plan.coverage;
    let holes = "_ ".repeat(caller.fields.len());
    writeln!(out, "
def frame_input_{id} (s : {s}) (b : {b}) : HaleIR.Inputs {n} :=
  {start}
def frame_view_{id} (s : {s}) (b : {b}) (t : HaleIR.Inputs {n}) : {s} :=
  {view}
def frame_steps_{id} (s : {s}) (b : {b}) : List (({s}) → ({s})) :=
  [ {steps} ]

theorem frame_checked_{id} (s : {s}) (b : {b}) :
    HaleIR.Covers frame_reachable_{locus} (frame_view_{id} s b)
      Functional.writes_{target} (frame_input_{id} s b) (frame_steps_{id} s b) := by
  refine {cover}
  all_goals first | rfl | (simp only [frame_view_{id}, frame_input_{id}{guards}, HaleIR.write, HaleIR.eval, ite_true, ite_false, decide_eq_true_eq, Bool.and_eq_true, Bool.or_eq_true, Bool.not_eq_true, decide_eq_false_iff_not] <;> first | rfl | simp <;> grind)

theorem frame_prefix_{id} (s : {s}) (b : {b}) (h : frame_reachable_{locus} s) (i : Nat) :
    frame_reachable_{locus} (frame_view_{id} s b
      (HaleIR.runWrites (Functional.writes_{target}.take i) (frame_input_{id} s b))) := by
  apply (frame_checked_{id} s b).prefix _ i
  simpa [frame_view_{id}, frame_input_{id}] using h

theorem frame_result_{id} (s : {s}) (a : {args}) (h : frame_reachable_{locus} s) :
    (Functional.invoke_{id} s a).map Prod.fst = some (Functional.method_{id} s a).1 ∧
    frame_reachable_{locus} (Functional.method_{id} s a).1 ∧
    frame_bounds_{locus} (Functional.method_{id} s a).1 := by
  have run := HaleIR.ReturnsStep.at_call method_behavior_{id}.1 s a
  have result := frame_prefix_{id} s {request} h Functional.writes_{target}.length
  rw [List.take_length] at result
  have link : (Functional.invoke_{id} s a).map Prod.fst = some (frame_view_{id} s {request}
      (HaleIR.runWrites Functional.writes_{target} (frame_input_{id} s {request}))) := by
    unfold Functional.invoke_{id} Functional.invoke_{target}
    {resolve}
  rw [run] at link
  have same : (Functional.method_{id} s a).1 = _ := Option.some.inj link
  rw [run, same]
  exact ⟨link, result, inferred_state_{locus} {holes}result⟩").unwrap();
}
