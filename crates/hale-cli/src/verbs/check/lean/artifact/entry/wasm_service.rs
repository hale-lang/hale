//! Map a resolved one-word request / one-word receipt method through
//! the receiver itself, or self adapters and one owned child to physical state.
//! Receiver offsets come from lowering order. The returned tuple is in
//! declaration order, as used by Functional.invoke.
mod lifecycle;
use super::*;
use hale_model::{proof::MethodSource, FunctionId};

pub(super) struct Service {
    id: usize,
    symbol: String,
    locus: usize,
    scalar: bool,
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
    let direct = matches!(start.program, MethodSource::Frame(_));
    let result = match &start.program {
        MethodSource::Call(adapter) => adapter.result_field.as_ref(),
        MethodSource::Frame(_) => None,
    };
    let scalar = match (start.reply_fields.as_deref(), result) {
        (None, None) if !request.contains('.') => true,
        (Some([reply]), Some(field)) if reply == field && request.contains('.') => false,
        _ => return None,
    };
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
        locus: parent.index(),
        scalar,
        symbol: format!("{name}.{method}"),
        fields: start.fields.clone(),
        link: if direct && scalar { 0 } else { slot? },
        offsets,
        law: if repeated {
            Some(format!("functional_retry_{}.1", root.index()))
        } else if !direct
            && matches!(
                hale_types::proof::method::repeated(start),
                hale_types::proof::method::Repetition::Proved { .. }
            )
        {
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

// The single invocation and the checked caller interval quantify
// over exactly the same store, event and queue contracts.
fn provider_parameters(id: usize, leaf: u64) -> String {
    format!("{{Store Event World Key : Type}} [DecidableEq Key]
    (b : Backend Store execute_{leaf}) (h : Implements b {leaf} execute_{leaf})
    (run : Attempt Store Event execute_{leaf}) (events stopped : Emission Event execute_{leaf})
    (info : ReportsWith b {leaf} run execute_{leaf} events stopped (fun _ _ => False))
    (read : Cells (action_{id} run) World Key)
    (traffic : Traffic (action_{id} run) World Key)
    (inner : Internal World Unit Event)
    (routing : Routes (unpack_{id} ∘ (boundary_{id} b).observe) read traffic inner (action_{id} run))")
}

pub(super) fn emit(
    services: &[Service],
    model: &ApplicationModel,
    lifecycle: &[serde_json::Value],
    states: &[serde_json::Value],
    text: &mut String,
    entries: &mut Vec<serde_json::Value>,
) {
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
    if services.iter().any(|s| !s.scalar) {
        let names = command::wasm_heap(text);
        text.push_str(include_str!(
            "../../../../../../../../lean/Verification/WasmDispatch.lean"
        ));
        text.push_str(include_str!(
            "../../../../../../../../lean/Verification/WasmReach.lean"
        ));
        writeln!(
            text,
            "\ndef wasmServiceCalls : List (List Nat × HaleCommand.Service) := {names}"
        )
        .unwrap();
    }
    if services.iter().any(|s| s.scalar) {
        text.push_str(include_str!(
            "../../../../../../../../lean/Verification/WasmScalar.lean"
        ));
    }
    for service @ Service {
        locus,
        scalar,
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
        let state = "HaleTrace.W × ".repeat(offsets.len()) + "Unit";
        let (reader, observe, answers, live, proof) = if *scalar {
            (
                "Scalar.readMethod",
                format!("Functional.method_{id} s x"),
                "Scalar.Answers",
                "Scalar.Ready",
                include_str!("../../../../../../../../lean/Verification/WasmScalarProof.lean"),
            )
        } else {
            (
                "HaleWasm.Trace.service",
                format!("let out := Functional.method_{id} s x\n  (out.1,some out.2.1)"),
                "Answers",
                "Live",
                include_str!("../../../../../../../../lean/Verification/WasmAnswerProof.lean"),
            )
        };
        writeln!(
            text,
            "
namespace WasmService{id}
open HaleTrace HaleWasm.Trace
set_option cbv.maxSteps 600000

def locations : HaleWasm.Trace.Layout := ⟨{link},{positions}⟩
def view (e : Env) (m : Mem) := ({words},())
def serviceTree := {reader} artifactBytes {args}
def observe (s : {state}) (x : HaleTrace.W × Unit) :=
  {observe}

theorem returns (e : Env) : ∃ p, serviceTree.value 128 e 0 (fun _ => 8) = some p :=
  hasReply (by decide +kernel) e

theorem answered : {answers} locations view (runtime artifactBytes) serviceTree observe := by"
        )
        .unwrap();
        text.push_str(&proof.replace("PROJECTION", &format!("observe,Functional.method_{id}")));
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
theorem service_{id}_answers : {answers} locations view (runtime artifactBytes) serviceTree observe := WasmService{id}.answered

").unwrap();
        let method = if *link == 0 {
            format!("method_behavior_{id}")
        } else {
            format!("method_behavior_{id}.1")
        };
        let invocation = if *scalar {
            format!(
                "Functional.invoke_{id} (view e m) (e.reg 1,()) = some (view e n, some p) := by
  obtain ⟨_,p,ret,_,call⟩ := answered e m n ok
  refine ⟨p,ret,?_⟩
  rw [HaleIR.ReturnsStep.at_call {method}]
  exact congrArg some call"
            )
        } else {
            format!("Functional.invoke_{id} (view e m) (m.word (e.reg 1),()) = some (view e n, (n.word p,())) := by
  obtain ⟨_,p,ret,_,_,call⟩ := answered e m n ok
  refine ⟨p,ret,?_⟩
  rw [HaleIR.ReturnsStep.at_call {method}]
  unfold observe at call
  simp only [Prod.mk.injEq,Option.some.injEq] at call
  exact congrArg some (Prod.ext call.1 (Prod.ext call.2 (Subsingleton.elim _ _)))")
        };
        writeln!(
            text,
            "
open WasmService{id} HaleWasm.Trace HaleTrace in
theorem service_{id}_invoke (e : Env) (m n : Mem)
    (ok : {live} locations (runtime artifactBytes) e m n (serviceTree.run 128 e 0 (fun _ => 8)).1) :
    ∃ p, serviceTree.value 128 e 0 (fun _ => 8) = some p ∧
    {invocation}
"
        )
        .unwrap();
        if let Some(stable) = law {
            let same = if *scalar {
                "request"
            } else {
                "(by rw [request]; exact first.request (answered a m mid first).1)"
            };
            writeln!(text,"
open WasmService{id} HaleWasm.Trace HaleTrace in
theorem service_{id}_retry (a b : Env) (m mid n : Mem)
    (receiver : b.reg 0 = a.reg 0) (request : b.reg 1 = a.reg 1)
    (first : {live} locations (runtime artifactBytes) a m mid (serviceTree.run 128 a 0 (fun _ => 8)).1)
    (retry : {live} locations (runtime artifactBytes) b mid n (serviceTree.run 128 b 0 (fun _ => 8)).1) :
    view b n = view a mid :=
  answered.repeated {stable} depends a b m mid n receiver {same} first retry

").unwrap();
        }
        let (profile, attempts, retained, preserve) = if *scalar {
            (
                "wasm-scalar",
                "Scalar.attempts",
                "s.keeps t",
                "Scalar.held_history reads path",
            )
        } else {
            (
                "wasm-service",
                "attempts",
                "s.keeps t ∧ Captured s.receipts log t.receipts",
                "⟨held_history reads path,captured reads path⟩",
            )
        };
        let action = format!("{attempts} locations (runtime artifactBytes) serviceTree a view o");
        let path = format!("HaleCore.Retry.History (HaleCore.Retry.steps ({action}) (inner locations a o)) x s log t");
        let history = if let Some(stable) = law {
            format!(
                "HaleCore.Retry.PrivateService (seen view a) ({action}) (inner locations a o)
      observe (o.events observe) o.stopped ∧
    ∀ x s log t, {path} → {retained} :=
  ⟨(answered.simulates depends a o).privateService (quiet reads a o) {stable},
    fun _ _ _ _ path => {preserve}⟩"
            )
        } else {
            format!(
                "∀ x s log t, {path} →
      (HaleCore.Retry.History (HaleCore.Retry.allowedWith observe (o.events observe) o.stopped)
        x (seen view a s) (HaleCore.Retry.visible log) (seen view a t) ∧
        (HaleCore.Retry.visible log).flatMap Prod.snd = log.flatMap Prod.snd) ∧ {retained} :=
  fun _ _ _ _ path => ⟨(answered.simulates depends a o).explain (quiet reads a o) path,
    {preserve}⟩"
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
        let mut meta = json!({"function":id,"symbol":symbol,"abi":"hale-receiver","profile":profile,"parameter":if *scalar {"word"} else {"record"},"locus":locus,"arity":1,"fields":fields,
          "offsets":offsets,"child_offset":link,"invocation":format!("service_{id}_invoke"),
          "update":format!("service_{id}_answers"),"storage":format!("service_{id}_history"),
          "runtime":{"theorem":format!("service_{id}_runs")},
          "evidence":"instruction-semantics",
          "observes":"ordered invocation observations from pre-state, request, post-state and receipt, or stopped observations, with distinct answer, refusal and loss notices",
          "requires":"validated Wasm32 with defined accesses, serialized attempts on one live receiver, truthful caller queries including fallback after clearing the override, fresh successful allocations and subregions, call frames protecting state, request and retained receipts, no additional visible runtime events"});
        let retry = states
            .iter()
            .filter_map(|s| s["induction"]["transfers"].as_array())
            .flatten()
            .filter(|hop| hop["function"] == *id)
            .find_map(|hop| hop.get("retry"));
        if !*scalar {
            writeln!(
                text,
                "
open HaleWasm.Trace in
def service_{id}_intervals := Dispatch.linked artifactBytes {args}

open HaleWasm.Trace in
def service_{id}_entry := service_{id}_intervals.bind (Dispatch.enter artifactBytes wasmServiceCalls)

open WasmService{id} HaleWasm.Trace in
theorem service_{id}_dispatch (xs : List Interval) (found : service_{id}_intervals = some xs) :
    xs ≠ [] ∧ Dispatch.Refines locations (runtime artifactBytes) serviceTree view observe xs ∧
    Dispatch.FromEntry locations artifactBytes wasmServiceCalls serviceTree view observe xs := by
  obtain ⟨ne,h⟩ := Dispatch.certify (name := {args}) answered depends reads xs found
  exact ⟨ne,h,Dispatch.connect _ h⟩
"
            )
            .unwrap();
            meta["dispatch"] = json!(format!("service_{id}_dispatch"));
            meta["dispatch_scope"] = json!({
                "intervals":format!("service_{id}_intervals"),
                "entry":format!("service_{id}_entry"),
                "prefix":"entry selects the first pair. Each lifecycle arrival selects its own pair. Both require successful replay from fresh main(0,0) with sufficient growth, aligned monotone allocation, opaque fresh handles, a quiescent installed queue, silent setup and normal teardown registration. Earlier calls to this method require initialized reads, correctly reported arena membership, fresh allocations, balanced releases and restored caller. Test state begins clear. Successful assertion calls record their actual pass notifications in order. Known memory and the active caller arena must agree at the join. Runtime-private TLS and metadata are disjoint from application memory and the recorded static startup slots for the root, queue and stack pointer. Intervening setter operands are checked against the entry owner",
                "requires":"a nonempty decoded interval list, control reaches the interval, both calls return on the same live receiver, the supplied caller arena remains live and setters affect only TLS, intervening stores are disjoint from observed state and held receipts",
                "observes":"ordered calls, projected post-states, actual receipts and private steps, with independent record projections between calls. The same request word enables retry history. Transport selects loss or delivery. No source call site or enclosing command coverage"
            });
        }
        if *scalar {
            meta["requires"] = json!("validated Wasm32 with defined accesses, serialized attempts on one live receiver, truthful caller queries, fresh successful subregions, call frames protecting state and retained receipts, no additional visible runtime events");
        }
        if *link == 0 {
            meta["child_offset"] = serde_json::Value::Null;
            meta["profile"] = json!("wasm-direct");
        }
        if law.is_some() {
            meta["refinement"] = json!(format!("service_{id}_retry"));
        }
        // Only an emitted induction transfer can supply this frame.
        // Ordinary invocation and repetition remain independent.
        if let Some(retry) = retry {
            const PARTITION: &str =
                include_str!("../../../../../../../../lean/Verification/WasmPartition.lean");
            if !text.contains(PARTITION) {
                text.push_str(PARTITION);
            }
            let projection = retry["projection"]
                .as_str()
                .expect("emitted frame projection");
            let checked = retry["theorem"].as_str().expect("emitted retry proof");
            let (encode, faithful) = if *scalar {
                ("id", "fun _ _ h => h")
            } else {
                (
                    "(fun (r : BitVec 64 × Unit) => some r.1)",
                    "fun _ _ h => Prod.ext (Option.some.inj h) rfl",
                )
            };
            writeln!(text, "
open WasmService{id} HaleWasm.Trace HaleTrace in
theorem service_{id}_session (a : Env) {{Event : Type}} (o : Observer ({state}) Event) :
    HaleCore.Retry.Partition.Session {projection} {encode} (o.events observe) o.stopped
      (fun t _ => seen view a t) (serial ({action})) (HaleWasm.Trace.internal (inner locations a o)) :=
  serviceSession (project := seen view a) {checked}.1 (answered.simulates depends a o)
    ({faithful}) (quiet reads a o)
").unwrap();
            if retry["session"].is_object() {
                // Keep the value returned by this invocation and the
                // adapter's commit together, including scalar seams.
                let (request, reply, word) = if *scalar {
                    ("e.reg 1", "some p", "p")
                } else {
                    ("m.word (e.reg 1)", "(n.word p,())", "(n.word p)")
                };
                writeln!(
                    text,
                    "
open WasmService{id} HaleWasm.Trace HaleTrace in
theorem service_{id}_commit (e : Env) (m n : Mem)
    (ok : {live} locations (runtime artifactBytes) e m n (serviceTree.run 128 e 0 (fun _ => 8)).1) :
    ∃ p, serviceTree.value 128 e 0 (fun _ => 8) = some p ∧
      Functional.invoke_{id} (view e m) ({request},()) = some (view e n,{reply}) ∧
      method_{id} (pack_{id} (view e m)) ({request},()) =
        (pack_{id} (view e n),some {word}) := by
  obtain ⟨p,ret,call⟩ := service_{id}_invoke e m n ok
  refine ⟨p,ret,call,?_⟩
  have link := functional_retry_{id}.2 (view e m) ({request},())
  rw [call] at link
  exact (Option.some.inj link).symm
"
                )
                .unwrap();
                meta["commit"] = json!(format!("service_{id}_commit"));
                // The reader excludes guarded leaves. The provider contract
                // therefore has no application rejection case. A queue can
                // still refuse the operation or lose its acknowledgement.
                const PROVIDER: &str =
                    include_str!("../../../../../../../../lean/Verification/WasmProvider.lean");
                if !text.contains(PROVIDER) {
                    text.push_str(PROVIDER);
                }
                let leaf = retry["session"]["operation"]
                    .as_u64()
                    .expect("emitted storage operation");
                let session = retry["session"]["theorem"]
                    .as_str()
                    .expect("emitted session");
                let premises = provider_parameters(*id, leaf);
                writeln!(
                    text,
                    "
open WasmService{id} HaleWasm.Trace HaleCore.Retry HaleCore.Retry.Partition in
theorem service_{id}_routed {premises}
    (e : HaleTrace.Env) (m n : HaleTrace.Mem)
    (ok : {live} locations (runtime artifactBytes) e m n (serviceTree.run 128 e 0 (fun _ => 8)).1)
    (a z : World) (k : Key) (notice : Notice (Option (BitVec 64))) (es : List Event)
    (before : unpack_{id} ((boundary_{id} b).observe (read a k)) = view e m)
    (sent : traffic a () z ⟨k,({request},()),notice⟩ es) :
    let project := fun w j => unpack_{id} ((boundary_{id} b).observe (read w j))
    ∃ p, serviceTree.value 128 e 0 (fun _ => 8) = some p ∧
      method_{id} (pack_{id} (view e m)) ({request},()) = (pack_{id} (view e n),some {word}) ∧
      (∀ j, j ≠ k → project z j = project a j) ∧
      ((project z k = view e n ∧ (notice = .answer (some {word}) ∨ notice = .lost) ∧
        es = events_{id} events (pack_{id} (view e m)) ({request},())) ∨
       (project z k = view e m ∧ (notice = .refused ∨ notice = .lost) ∧
        es = events_{id} stopped (pack_{id} (view e m)) ({request},()))) := by
  obtain ⟨p,ret,call,commit⟩ := service_{id}_commit e m n ok
  have session := {session} b h run events stopped info read traffic inner routing
  exact ⟨p,ret,commit,routedAnswer session before call sent⟩
"
                )
                .unwrap();
                meta["routed"] = json!(format!("service_{id}_routed"));
            }
            meta["execution"] = json!(format!("service_{id}_session"));
            meta["frame_transfer"] = json!({
                "projection": projection, "source": checked,
                "operation": retry["session"]["operation"],
                "scope":"one serialized live receiver, reachable entry for bounds, faithful delivery notices and ordered observations. Retry classification requires a repeated input. No durable storage or independent receiver routing is inferred."
            });
        }
        if !*scalar {
            lifecycle::emit(model, service, lifecycle, retry, text, &mut meta);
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
        let projection = |i: usize| {
            let mut law = format!("c_{n}{}", ".2".repeat(i));
            if i + 1 < evidence.len() {
                law.push_str(".1");
            }
            law
        };
        let mut rows = Vec::new();
        let mut group = None;
        let mut complete = true;
        for (i, e) in evidence.iter().enumerate() {
            match e {
                Evidence::Invocation {
                    function,
                    method,
                    inputs,
                    post,
                } => {
                    let Some(entry) = services.iter().find(|s| s.id == function.index()) else {
                        complete = false;
                        break;
                    };
                    let arity = entry.offsets.len() + 1;
                    if method.fields.len() + 1 != arity
                        || method.reply.len() != 1
                        || *inputs < arity
                    {
                        complete = false;
                        break;
                    }
                    rows.push((entry, *inputs, post, projection(i)));
                }
                Evidence::Projection(_) => {}
                Evidence::Refinement {
                    inputs,
                    reference,
                    entries,
                    ..
                } if group.is_none() => {
                    group = Some((*inputs, reference, entries, projection(i)));
                }
                _ => {
                    complete = false;
                    break;
                }
            }
        }
        if !complete || rows.is_empty() {
            continue;
        }
        if let Some((arity, _, members, _)) = &group {
            // Every method must be present, even when selection rejects
            // one adapter. A projection is not itself an invocation.
            if rows.len() != members.len()
                || members.iter().any(|(f, _, _)| {
                    !rows.iter().any(|(s, inputs, _, _)| {
                        s.scalar
                            && s.id == f.index()
                            && inputs == arity
                            && *inputs == s.offsets.len() + 1
                    })
                })
            {
                continue;
            }
            if !text.contains(REFERENCE) {
                text.push_str(REFERENCE);
            }
        }
        for (entry, inputs, post, law) in rows {
            let id = entry.id;
            let label = format!("c_{n}_service_{id}_bytes");
            let (live, request, reply, match_reply, observation) = if entry.scalar {
                (
                    "Scalar.Ready",
                    "(e.reg 1)",
                    "p",
                    "rfl",
                    "method-commit-and-word",
                )
            } else {
                (
                    "Live",
                    "(m.word (e.reg 1))",
                    "(n.word p)",
                    "rfl,-",
                    "method-commit-and-receipt",
                )
            };
            let d = entry.offsets.len();
            let mut args = entry
                .offsets
                .iter()
                .map(|k| format!("(m.word (locations.base e m + {k}))"))
                .collect::<Vec<_>>();
            args.push(request.into());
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
            args.push(reply.into());
            let mut conclusion = String::new();
            for (k, v) in args.iter().enumerate() {
                if k <= d || k >= inputs {
                    writeln!(conclusion, "    let x{k} := {v}").unwrap();
                }
            }
            let xs = (inputs..inputs + d + 1)
                .map(|k| format!("x{k}"))
                .collect::<Vec<_>>()
                .join(", ");
            let (reference_goal, reference_proof) = if let Some((_, reference, members, claim)) =
                &group
            {
                let index = members
                    .iter()
                    .position(|(f, _, _)| f.index() == id)
                    .unwrap();
                let method = if entry.link == 0 {
                    format!("method_behavior_{id}")
                } else {
                    format!("method_behavior_{id}.1")
                };
                let code = replay::refinement::word(members[index].1);
                let spec = replay::refinement::word(reference.1);
                let source = args[..inputs].join(", ");
                let rho = format!("(fun i : Fin {inputs} => [{source}].getD i.val 0)");
                (format!(" ∧ p = HaleIR.eval {rho} ({spec} : HaleIR.Expr {inputs} .word)"),
                 format!("  constructor\n  · exact post\n  have agree : HaleIR.eval {rho} ({code} : HaleIR.Expr {inputs} .word) = _ :=
    HaleReference.member {claim} {index} (by decide) (by decide +kernel) (by decide) {rho}
  rw [← agree]
  rw [HaleIR.ReturnsStep.at_call {method}] at call
  exact (Option.some.inj (congrArg Prod.snd (Option.some.inj call))).symm"))
            } else {
                (String::new(), "  exact post".to_owned())
            };
            let property = replay::condition(post, None);
            write!(conclusion, "    ({property}){reference_goal}").unwrap();
            let eq = "rfl,".repeat(d);
            writeln!(
                text,
                "
open WasmService{id} HaleWasm.Trace HaleTrace in
theorem {label} (e : Env) (m n : Mem){binders}
    (ok : {live} locations (runtime artifactBytes) e m n (serviceTree.run 128 e 0 (fun _ => 8)).1) :
    ∃ p, serviceTree.value 128 e 0 (fun _ => 8) = some p ∧
{conclusion} := by
  obtain ⟨p,ret,call⟩ := service_{id}_invoke e m n ok
  obtain ⟨{xs},spec,post⟩ := {law} {supplied}
  refine ⟨p,ret,?_⟩
  unfold view at call
  rw [call] at spec
  simp only [Option.some.injEq,Prod.mk.injEq] at spec
  rcases spec with ⟨⟨{eq}-⟩,{match_reply}⟩
{reference_proof}"
            )
            .unwrap();
            bindings.push(
                json!({"ordinal":n,"function":id,"symbol":entry.symbol,"theorem":label,
                "observation":observation}),
            );
        }
    }
}
