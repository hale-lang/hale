//! Map a resolved one-word request / one-word receipt method through
//! any number of self adapters and one owned child to physical state.
//! Receiver offsets come from lowering order. The returned tuple is in
//! declaration order, as used by Functional.invoke.
use super::*;
use hale_model::{proof::MethodSource, FunctionId};

pub(super) struct Service {
    id: usize,
    symbol: String,
    fields: Vec<String>,
    link: usize,
    offsets: Vec<usize>,
    law: Option<String>,
}

fn project(model: &ApplicationModel, root: FunctionId, repeated: bool) -> Option<Service> {
    let facts = &model.analyses.proof_bodies;
    let function = |id: FunctionId| model.entities.functions.get(id.index());
    let declared = function(root)?;
    let parent = declared.owner?;
    let (name, method) = declared.name.rsplit_once("::")?;
    let owner = model.entities.loci.get(parent.index())?;
    if owner.name != name {
        return None;
    }
    let start = facts.subjects.get(&root)?.as_ref().ok()?;
    let [request] = start.arguments.as_slice() else {
        return None;
    };
    let [reply] = start.reply_fields.as_deref()? else {
        return None;
    };
    let MethodSource::Call(adapter) = &start.program else {
        return None;
    };
    if request.split_once('.').is_none() || adapter.result_field.as_ref()? != reply {
        return None;
    }
    let mut visited = BTreeSet::new();
    let mut current = root;
    let mut slot = None;
    let leaf = loop {
        if !visited.insert(current) {
            return None;
        }
        let m = facts.subjects.get(&current)?.as_ref().ok()?;
        if !m.bounded.is_empty() || !m.rejections.is_empty() {
            return None;
        }
        let MethodSource::Call(a) = &m.program else {
            break m;
        };
        if !a.frame.is_empty() || a.fallback.is_some() {
            return None;
        }
        let here = function(current)?.owner?;
        let next = function(a.target)?.owner?;
        if let Some(child) = &a.child {
            if slot.is_some() || here != parent || a.offset != 0 {
                return None;
            }
            let param = owner.params.iter().find(|f| f.name == *child)?;
            if param.decl != Some(next) {
                return None;
            }
            let mut at = 4usize;
            for (field, size) in facts.layouts.get(name)? {
                if field == child {
                    if size.is_some() {
                        return None;
                    }
                    slot = Some(at.checked_next_multiple_of(4)?);
                    break;
                }
                let width = (*size)? as usize;
                at = at.checked_next_multiple_of(width)?.checked_add(width)?;
            }
            slot?;
        } else if here != next {
            return None;
        }
        current = a.target;
    };
    let child_name = &model
        .entities
        .loci
        .get(function(current)?.owner?.index())?
        .name;
    if leaf.fields.is_empty() || start.fields.len() != leaf.fields.len() {
        return None;
    }
    let offsets = leaf
        .fields
        .iter()
        .map(|field| heap::field_offset(model, child_name, 32, field, 64).ok())
        .collect::<Option<Vec<_>>>()?;
    Some(Service {
        id: root.index(),
        symbol: format!("{name}.{method}"),
        fields: start.fields.clone(),
        link: slot?,
        offsets,
        law: if repeated {
            Some(format!("functional_retry_{}.1", root.index()))
        } else if matches!(
            hale_types::proof::method::repeated(start),
            hale_types::proof::method::Repetition::Proved { .. }
        ) {
            Some(format!("Functional.idempotent_{}", root.index()))
        } else {
            None
        },
    })
}

pub(super) fn select(
    model: &ApplicationModel,
    table: &ClaimIrTable,
    proved: &BTreeSet<FunctionId>,
) -> Vec<Service> {
    // Repetition is a separate observation. An additive update may
    // implement every single-call postcondition and fail idempotency.
    crate::shared::wasm_service::invocations(model, table)
        .into_iter()
        .filter_map(|f| project(model, f, proved.contains(&f)))
        .collect()
}

pub(super) fn emit(services: &[Service], text: &mut String, entries: &mut Vec<serde_json::Value>) {
    if services.is_empty() {
        return;
    }
    session::events(text);
    let record = include_str!("../../../../../../../../lean/Verification/Record.lean");
    if !text.contains(record) {
        text.push_str(record);
    }
    let trace = include_str!("../../../../../../../../lean/Verification/WasmTrace.lean");
    if !text.contains(trace) {
        text.push_str(trace);
    }
    text.push_str(include_str!(
        "../../../../../../../../lean/Verification/WasmService.lean"
    ));
    text.push_str(include_str!(
        "../../../../../../../../lean/Verification/WasmObserve.lean"
    ));
    text.push_str(include_str!(
        "../../../../../../../../lean/Verification/WasmBoundary.lean"
    ));
    text.push_str(include_str!(
        "../../../../../../../../lean/Verification/WasmAnswer.lean"
    ));
    text.push_str(include_str!(
        "../../../../../../../../lean/Verification/WasmHistory.lean"
    ));
    for Service {
        id,
        symbol,
        fields,
        link,
        offsets,
        law,
    } in services
    {
        let args = lean_list(symbol.as_bytes());
        let words = offsets
            .iter()
            .map(|k| format!("m.word (locations.base e m + {k})"))
            .collect::<Vec<_>>()
            .join(",");
        let positions = lean_list(offsets);
        writeln!(
            text,
            "
namespace WasmService{id}
open HaleTrace HaleWasm.Trace
set_option cbv.maxSteps 600000

def locations : HaleWasm.Trace.Layout := ⟨{link},{positions}⟩
def view (e : Env) (m : Mem) := ({words},())
def serviceTree := HaleWasm.Trace.service artifactBytes {args}
def observe (s : {}) (x : HaleTrace.W × Unit) :=
  let out := Functional.method_{id} s x
  (out.1,some out.2.1)

theorem returns (e : Env) : ∃ p, serviceTree.value 128 e 0 (fun _ => 8) = some p :=
  hasReply (by decide +kernel) e

theorem answered : Answers locations view (runtime artifactBytes) serviceTree observe := by",
            "HaleTrace.W × ".repeat(offsets.len()) + "Unit"
        )
        .unwrap();
        text.push_str(
            &include_str!("../../../../../../../../lean/Verification/WasmAnswerProof.lean")
                .replace("PROJECTION", &format!("observe,Functional.method_{id}")),
        );
        writeln!(text,"
theorem depends (e f : Env) (eq : e.reg 0 = f.reg 0) (m : Mem) :
    view e m = view f m := by
  simp [view,Layout.base,Layout.link,eq]

theorem reads : Reads locations view := by
  intro a m n fixed same
  simp [Layout.words,locations] at same
  simp only [view,fixed]
  simp [locations, *]

end WasmService{id}

theorem service_{id}_runs (e : HaleTrace.Env) : ∃ p, WasmService{id}.serviceTree.value 128 e 0 (fun _ => 8) = some p := WasmService{id}.returns e
open WasmService{id} HaleWasm.Trace in
theorem service_{id}_answers : Answers locations view (runtime artifactBytes) serviceTree observe := WasmService{id}.answered

open WasmService{id} HaleWasm.Trace HaleTrace in
theorem service_{id}_invoke (e : Env) (m n : Mem)
    (ok : Live locations (runtime artifactBytes) e m n (serviceTree.run 128 e 0 (fun _ => 8)).1) :
    ∃ p, serviceTree.value 128 e 0 (fun _ => 8) = some p ∧
    Functional.invoke_{id} (view e m) (m.word (e.reg 1),()) = some (view e n, (n.word p,())) := by
  obtain ⟨_,p,ret,_,_,call⟩ := answered e m n ok
  refine ⟨p,ret,?_⟩
  rw [HaleIR.ReturnsStep.at_call method_behavior_{id}.1]
  unfold observe at call
  simp only [Prod.mk.injEq,Option.some.injEq] at call
  exact congrArg some (Prod.ext call.1 (Prod.ext call.2 (Subsingleton.elim _ _)))

").unwrap();
        if let Some(stable) = law {
            writeln!(text,"
open WasmService{id} HaleWasm.Trace HaleTrace in
theorem service_{id}_retry (a b : Env) (m mid n : Mem)
    (receiver : b.reg 0 = a.reg 0) (request : b.reg 1 = a.reg 1)
    (first : Live locations (runtime artifactBytes) a m mid (serviceTree.run 128 a 0 (fun _ => 8)).1)
    (retry : Live locations (runtime artifactBytes) b mid n (serviceTree.run 128 b 0 (fun _ => 8)).1) :
    view b n = view a mid :=
  answered.repeated {stable} depends a b m mid n receiver
    (by rw [request]; exact first.request (answered a m mid first).1) first retry

").unwrap();
        }
        let state = "HaleTrace.W × ".repeat(offsets.len()) + "Unit";
        let action = "attempts locations (runtime artifactBytes) serviceTree a view o";
        let path = format!("HaleCore.Retry.History (HaleCore.Retry.steps ({action}) (inner locations a o)) x s log t");
        let history = if let Some(stable) = law {
            format!(
                "HaleCore.Retry.PrivateService (seen view a) ({action}) (inner locations a o)
      observe (o.events observe) o.stopped ∧
    ∀ x s log t, {path} → s.keeps t ∧ Captured s.receipts log t.receipts :=
  ⟨(answered.simulates depends a o).privateService (quiet reads a o) {stable},
    fun _ _ _ _ path => ⟨held_history reads path,captured reads path⟩⟩"
            )
        } else {
            format!(
                "∀ x s log t, {path} →
      (HaleCore.Retry.History (HaleCore.Retry.allowedWith observe (o.events observe) o.stopped)
        x (seen view a s) (HaleCore.Retry.visible log) (seen view a t) ∧
        (HaleCore.Retry.visible log).flatMap Prod.snd = log.flatMap Prod.snd) ∧ s.keeps t ∧ Captured s.receipts log t.receipts :=
  fun _ _ _ _ path => ⟨(answered.simulates depends a o).explain (quiet reads a o) path,
    held_history reads path,captured reads path⟩"
            )
        };
        writeln!(
            text,
            "
open WasmService{id} HaleWasm.Trace HaleTrace in
theorem service_{id}_history (a : Env) {{Event : Type}} (o : Observer ({state}) Event) :
    {history}
"
        )
        .unwrap();
        let mut meta = json!({"function":id,"symbol":symbol,"abi":"wasm-service","fields":fields,
          "offsets":offsets,"child_offset":link,"invocation":format!("service_{id}_invoke"),
          "update":format!("service_{id}_answers"),"storage":format!("service_{id}_history"),
          "runtime":{"theorem":format!("service_{id}_runs")},
          "evidence":"instruction-semantics",
          "observes":"ordered invocation observations from pre-state, request, post-state and receipt, or stopped observations, with distinct answer, refusal and loss notices",
          "requires":"validated Wasm32 with defined accesses, serialized attempts on one live receiver, truthful caller queries including fallback after clearing the override, fresh successful allocations and subregions, call frames protecting state, request and retained receipts, no additional visible runtime events"});
        if law.is_some() {
            meta["refinement"] = json!(format!("service_{id}_retry"));
        }
        entries.push(meta);
    }
}

/// Project the whole ordinal only when each conjunct has a linked
/// invocation. Extra universally quantified words stay arbitrary.
pub(super) fn claims(
    services: &[Service],
    model: &ApplicationModel,
    table: &ClaimIrTable,
    theorems: &[Theorem],
    text: &mut String,
    bindings: &mut Vec<serde_json::Value>,
) {
    use hale_types::proof::{evaluate, Evidence};
    if services.is_empty() {
        return;
    }
    for t in theorems {
        let n = t.ordinal;
        let Some(row) = table.rows.iter().find(|r| r.ordinal == n) else {
            continue;
        };
        let ClaimIr::Proof(q) = &row.law else {
            continue;
        };
        let Ok(evidence) = evaluate(table, model, q) else {
            continue;
        };
        let Some(rows) = evidence
            .iter()
            .map(|e| {
                let Evidence::Invocation {
                    function,
                    method,
                    inputs,
                    post,
                } = e
                else {
                    return None;
                };
                let entry = services.iter().find(|s| s.id == function.index())?;
                let arity = entry.offsets.len() + 1;
                (method.fields.len() + 1 == arity && method.reply.len() == 1 && *inputs >= arity)
                    .then_some((entry, *inputs, post))
            })
            .collect::<Option<Vec<_>>>()
        else {
            continue;
        };
        for (i, (entry, inputs, post)) in rows.into_iter().enumerate() {
            let id = entry.id;
            let label = format!("c_{n}_service_{id}_bytes");
            let mut law = format!("c_{n}{}", ".2".repeat(i));
            if i + 1 < evidence.len() {
                law.push_str(".1");
            }
            let d = entry.offsets.len();
            let mut args = entry
                .offsets
                .iter()
                .map(|k| format!("(m.word (locations.base e m + {k}))"))
                .collect::<Vec<_>>();
            args.push("(m.word (e.reg 1))".into());
            args.extend((d + 1..inputs).map(|k| format!("x{k}")));
            let binders = args[d + 1..]
                .iter()
                .map(|s| format!(" ({s} : HaleTrace.W)"))
                .collect::<String>();
            let supplied = args.join(" ");
            args.extend(
                entry
                    .offsets
                    .iter()
                    .map(|k| format!("(n.word (locations.base e n + {k}))")),
            );
            args.push("(n.word p)".into());
            let mut lets = String::new();
            for (k, v) in args.iter().enumerate() {
                if k <= d || k >= inputs {
                    writeln!(lets, "    let x{k} := {v}").unwrap();
                }
            }
            let xs = (inputs..inputs + d + 1)
                .map(|k| format!("x{k}"))
                .collect::<Vec<_>>()
                .join(", ");
            let property = replay::condition(post, None);
            let eq = "rfl,".repeat(d);
            writeln!(
                text,
                "
open WasmService{id} HaleWasm.Trace HaleTrace in
theorem {label} (e : Env) (m n : Mem){binders}
    (ok : Live locations (runtime artifactBytes) e m n (serviceTree.run 128 e 0 (fun _ => 8)).1) :
    ∃ p, serviceTree.value 128 e 0 (fun _ => 8) = some p ∧
{lets}    {property} := by
  obtain ⟨p,ret,call⟩ := service_{id}_invoke e m n ok
  obtain ⟨{xs},spec,post⟩ := {law} {supplied}
  refine ⟨p,ret,?_⟩
  unfold view at call
  rw [call] at spec
  simp only [Option.some.injEq,Prod.mk.injEq] at spec
  rcases spec with ⟨⟨{eq}-⟩,rfl,-⟩
  exact post"
            )
            .unwrap();
            bindings.push(
                json!({"ordinal":n,"function":id,"symbol":entry.symbol,"theorem":label,
                "observation":"method-commit-and-receipt"}),
            );
        }
    }
}
