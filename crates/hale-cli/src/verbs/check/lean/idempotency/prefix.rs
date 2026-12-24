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
use std::{
    collections::{BTreeSet, VecDeque},
    fmt::Write,
};

mod transfer;

struct Plan {
    width: usize,
    steps: String,
    coverage: String,
    indices: String,
    selected: String,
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
    let mut indices = Vec::new();
    let mut selected = Vec::new();
    let mut old = BTreeSet::new();
    let d = state.fields.len();
    let count = state.initial.len() + state.writes.len();
    let batched = !callee.bounded.is_empty();
    let mut groups = frame.list_writes.iter().copied().peekable();
    let mut at = 0;
    while at < frame.writes.len() {
        // Each list operation has one table transition. All intermediate
        // saves and installs are private until that transition commits.
        let start = at;
        at = match groups.peek().copied() {
            Some((first, _)) if first < at => return None,
            Some((first, end)) if first == at => {
                groups.next();
                if !batched || end <= first || end > frame.writes.len() {
                    return None;
                }
                end
            }
            _ => at + 1,
        };
        let len = at - start;
        let step = |s: &str| {
            if batched {
                format!("({len}, {s})")
            } else {
                s.to_owned()
            }
        };
        let block = &frame.writes[start..at];
        let mut changed = BTreeSet::new();
        for (dest, _) in block {
            if *dest < callee.fields.len() {
                changed.insert(offset + dest);
            } else if *dest < callee.fields.len() + callee.arguments.len() {
                return None;
            }
        }
        if changed.is_empty() {
            if len != 1 {
                return None;
            }
            rows.push(None);
            indices.push("none".to_owned());
            selected.push("rfl".to_owned());
            steps.push(step("id"));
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
        steps.push(step(&body));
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
        rows.resize(at - 1, None);
        rows.push(Some(index));
        // Unlike the reachability proof this has no access to any
        // other conjunct, including an identical update elsewhere.
        indices.push(format!("some {index}"));
        selected.push(format!(
            "⟨_, rfl, fun t _ rule h => rule {} h⟩",
            inputs.join(" ")
        ));
        old.extend(changed);
    }
    if groups.next().is_some() || candidates.next().is_some() {
        return None;
    }
    Some(Plan {
        width: frame.width,
        rows,
        steps: steps.join(",\n    "),
        indices: indices.join(", "),
        selected: selected
            .into_iter()
            .rev()
            .fold("True.intro".to_string(), |tail, proof| {
                format!("⟨{proof}, {tail}⟩")
            }),
        coverage: coverage.into_iter().rev().fold(
            if batched { "rfl" } else { "True.intro" }.to_string(),
            |tail, proof| {
                if batched {
                    format!("⟨rfl, rfl, ?_, {proof}, {tail}⟩")
                } else {
                    format!("⟨?_, {proof}, {tail}⟩")
                }
            },
        ),
    })
}

pub(in crate::verbs::check::lean) fn emit(
    out: &mut String,
    model: &ApplicationModel,
    locus: usize,
    state: &StateMachine,
    induction: &mut Value,
    included: &mut bool,
    lower: Option<&[(usize, usize)]>,
) {
    let methods = &model.analyses.proof_bodies.subjects;
    let mut prefixes = Vec::new();
    let mut seeds = VecDeque::new();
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
            let pred = "BitVec 64 → ".repeat(d);
            writeln!(
                out,
                "
{}
def frame_holds_{locus} (s : {}) (inv : {pred}Prop) : Prop :=
  inv {}
def frame_reachable_{locus} (s : {}) : Prop :=
  HaleHistory.reachable frame_closed_{locus} (frame_holds_{locus} s)
def frame_bounds_{locus} (s : {}) : Prop :=
  {bindings}{}",
                replay::frame_rules(state, locus),
                ty(d),
                fields.join(" "),
                ty(d),
                ty(d),
                replay::basis(state)
            )
            .unwrap();
        }
        let id = fid.index();
        render(out, locus, id, caller, adapter, callee, &plan);
        let mut link = json!({"function":id,"callee":adapter.target.index(),"child":child,
            "offset":adapter.offset,"write_rows":plan.rows,
            "correspondence":format!("frame_checked_{id}"),
            "prefix":format!("frame_prefix_{id}"),"theorem":format!("frame_result_{id}")});
        if !callee.bounded.is_empty() {
            link["list_writes"] = json!(frame.list_writes);
        }
        prefixes.push(link);
        seeds.push_back(*fid);
    }
    if !prefixes.is_empty() {
        induction["prefixes"] = json!(prefixes);
        transfer::emit(out, model, locus, lower, induction, seeds);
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
    let indices = &plan.indices;
    let selected = &plan.selected;
    let mut actions = format!("(frame_steps_{id} s b)");
    let transform = format!("({s}) → ({s})");
    let mut kind = "Covers";
    let mut step_type = transform.clone();
    let mut layout = String::new();
    let mut cut = "i".to_owned();
    let mut complete = String::new();
    let mut unchanged = String::new();
    let mut witness = String::new();
    let mut result = format!("frame_prefix_{id} s {request} h Functional.writes_{target}.length");
    let mut reduce = String::new();
    let mut proof_options = "";
    let mut fast = "first | rfl | ";
    if !callee.bounded.is_empty() {
        kind = "Batches";
        actions = format!("({actions}.map Prod.snd)");
        // Several typed inputs feed one operation. Expose the evaluated
        // guards before asking for equality of their selected words.
        fast = "";
        proof_options = "set_option maxHeartbeats 1600000 in\n";
        step_type = format!("Nat × ({transform})");
        let locals = callee.fields.len() + callee.arguments.len();
        let lists = callee
            .bounded
            .values()
            .map(|(base, cap)| format!("({base}, {cap})"))
            .collect::<Vec<_>>()
            .join(", ");
        layout = format!(" {locals} [{lists}]");
        cut = format!("(HaleIR.committed (frame_steps_{id} s b) i)");
        complete = format!("(frame_checked_{id} s {request}).covered.complete, ");
        unchanged = format!(
            " ∧
    HaleIR.PrivateChange{layout}
      (HaleIR.runWrites (Functional.writes_{target}.take i) (frame_input_{id} s b))
      (HaleIR.runWrites (Functional.writes_{target}.take {cut}) (frame_input_{id} s b))"
        );
        witness = format!("refine ⟨?_, (frame_checked_{id} s b).covered.privateChange i⟩\n  ");
        result = format!("({result}).1");
        reduce = format!(", HaleIR.runWrites, Functional.writes_{target}, List.take, List.drop");
    }
    let holes = "_ ".repeat(caller.fields.len());
    writeln!(out, "
def frame_input_{id} (s : {s}) (b : {b}) : HaleIR.Inputs {n} :=
  {start}
def frame_view_{id} (s : {s}) (b : {b}) (t : HaleIR.Inputs {n}) : {s} :=
  {view}
def frame_steps_{id} (s : {s}) (b : {b}) : List ({step_type}) :=
  [ {steps} ]

{proof_options}theorem frame_checked_{id} (s : {s}) (b : {b}) :
    HaleIR.IndexedFrame frame_rules_{locus} frame_holds_{locus} [{indices}] {actions}
      (HaleIR.{kind} frame_reachable_{locus} (frame_view_{id} s b){layout}
        Functional.writes_{target} (frame_input_{id} s b) (frame_steps_{id} s b)) := by
  refine ⟨{cover}, {selected}⟩
  all_goals {fast}(simp only [frame_view_{id}, frame_input_{id}{guards}{reduce}, HaleIR.write, HaleIR.eval, ite_true, ite_false, decide_eq_true_eq, Bool.and_eq_true, Bool.or_eq_true, Bool.not_eq_true, decide_eq_false_iff_not] <;> first | rfl | simp <;> grind)

theorem frame_prefix_{id} (s : {s}) (b : {b}) (h : frame_reachable_{locus} s) (i : Nat) :
    frame_reachable_{locus} (frame_view_{id} s b
      (HaleIR.runWrites (Functional.writes_{target}.take {cut}) (frame_input_{id} s b))){unchanged} := by
  {witness}apply (frame_checked_{id} s b).covered.prefix _ i
  first | exact h | (unfold frame_view_{id}; split <;> exact h)

theorem frame_result_{id} (s : {s}) (a : {args}) (h : frame_reachable_{locus} s) :
    (Functional.invoke_{id} s a).map Prod.fst = some (Functional.method_{id} s a).1 ∧
    frame_reachable_{locus} (Functional.method_{id} s a).1 ∧
    frame_bounds_{locus} (Functional.method_{id} s a).1 := by
  have run := HaleIR.ReturnsStep.at_call method_behavior_{id}.1 s a
  have result := {result}
  rw [{complete}List.take_length] at result
  have link : (Functional.invoke_{id} s a).map Prod.fst = some (frame_view_{id} s {request}
      (HaleIR.runWrites Functional.writes_{target} (frame_input_{id} s {request}))) := by
    unfold Functional.invoke_{id} Functional.invoke_{target}
    {resolve}
  rw [run] at link
  have same : (Functional.method_{id} s a).1 = _ := Option.some.inj link
  rw [run, same]
  exact ⟨link, result, inferred_state_{locus} {holes}result⟩").unwrap();
}
