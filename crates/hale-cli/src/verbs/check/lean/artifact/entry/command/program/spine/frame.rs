//! Compose a checked reader with an enclosing refinement in its own
//! projection. A retained caller can also resume with a typed parser
//! reply, conditional on correspondence at the paired call.
//! This adds evidence to a strict use, never an artifact binding.
mod bytes;
pub(super) use bytes::stream;
mod continuation;
mod dispatch;
pub(super) mod execute;
mod invocation;
mod preparation;
mod selector;
mod transport;
mod unroll;
use super::*;
use hale_model::proof::structural::Equations;
use replay::structural_term as term;
use serde_json::Value as Json;

pub(super) fn eligible(p: &Proof<'_>) -> bool {
    p.entries.len() == 1
        && p.capacity.as_ref().is_some_and(|c| c.budget == 1)
        && p.bytes.as_ref().is_some_and(|b| b.unconditional())
        && matches!(
            p.program.functions[p.spec.1].inputs.as_slice(),
            [Sort::Data(_), Sort::Word]
        )
}

pub(super) fn emit(
    out: &mut String,
    bytes: &[u8],
    n: u32,
    p: &Proof<'_>,
    bindings: &[Json],
    transfers: &mut [Json],
) {
    let caller = p.entries[0].1;
    for transfer in transfers {
        let Some(row) = bindings.iter().find(|r| {
            r["theorem"] == transfer["binding"]
                && r["observation"] == "stateful-recursive-image"
                // A worker taking a caller-supplied history has a
                // different ABI. Never synthesize an empty one.
                && r["state"]["empty"].is_u64()
                && r["ordinal"] != n
        }) else {
            continue;
        };
        let Some(member) = row["structural_member"].as_u64() else {
            continue;
        };
        let member = member as usize;
        if !p.order.contains(&member) {
            continue;
        }
        let Some(sites) = transfer
            .get_mut("source_calls")
            .and_then(Json::as_array_mut)
        else {
            continue;
        };
        let uses = spine::reader_uses(p, member, &p.order);
        for use_row in sites {
            if use_row["path"][0] != caller || use_row["prepared"]["delivery"].is_null() {
                continue;
            }
            let Some(site) = uses
                .iter()
                .find(|s| s.path[0] == caller && json!(s.path) == use_row["path"])
            else {
                continue;
            };
            let mut proof = String::new();
            if let Some(frame) = compose(&mut proof, bytes, n, p, row, site, &use_row["prepared"]) {
                unroll::library(out);
                if frame.get("delivery_worker").is_some() && !out.contains(dispatch::LIBRARY) {
                    out.push_str(dispatch::LIBRARY);
                }
                if frame.get("parser_call").is_some() && !out.contains(invocation::LIBRARY) {
                    out.push_str(invocation::LIBRARY);
                }
                if (frame.get("initial_step").is_some() || frame.get("continuation").is_some())
                    && !out.contains(preparation::LIBRARY)
                {
                    out.push_str(preparation::PAYLOAD);
                    out.push_str(preparation::LIBRARY);
                }
                if frame.get("continuation").is_some() && !out.contains(continuation::LIBRARY) {
                    out.push_str(continuation::LIBRARY);
                }
                out.push_str(&proof);
                let slot = &mut use_row["prepared"]["frames"];
                if slot.is_null() {
                    *slot = json!([]);
                }
                slot.as_array_mut().unwrap().push(frame);
            }
        }
    }
}

fn compose(
    out: &mut String,
    bytes: &[u8],
    n: u32,
    p: &Proof<'_>,
    row: &Json,
    site: &spine::ReaderUse,
    prepared: &Json,
) -> Option<Json> {
    let ir = p.program;
    let caller = site.path[0];
    let reference = p.spec.1;
    let member = row["structural_member"].as_u64()? as usize;
    let Sort::Data(input) = ir.functions[member].inputs[0] else {
        return None;
    };
    let output = p.capacity.as_ref()?.result;
    let Value::Apply(producer, payload) = &site.arguments[0] else {
        return None;
    };
    let [data] = payload.as_slice() else {
        return None;
    };
    if prepared["producer"] != *producer || site.arguments.get(1) != Some(&Value::Slot(1)) {
        return None;
    }
    let path = spine::payload_prefix(p, site)?;
    let mut cone = vec![member];
    let mut after = None;
    let mut actual = Value::Apply(member, site.arguments.clone());
    let outer = match path.as_slice() {
        [delivery] if prepared.get("stage").is_none() => delivery,
        [delivery, step] if prepared["stage"]["worker"] == step.function && step.input == 0 => {
            cone.push(step.function);
            let mut args = step.args.to_vec();
            args[0] = actual;
            after = Some((
                step.function,
                args.iter().map(term).collect::<Vec<_>>().join(" "),
            ));
            actual = Value::Apply(step.function, args);
            delivery
        }
        _ => return None,
    };
    let mut operands = outer.args.to_vec();
    operands[outer.input] = actual;
    let delivered = term(&Value::Apply(outer.function, operands.clone()));
    let owner = row["ordinal"].as_u64()?;
    let f = row["function"].as_u64()?;
    let reader = format!("LinkedMap{owner}_{f}");
    let label = format!("c_{owner}_f{f}");
    let ns = format!("Frame{n}_{owner}_{f}");
    let root = format!("{label}_via_{caller}_frame_{n}");
    writeln!(
        out,
        "
namespace {ns}
open HaleWasm HaleWasm.Heap.Spine HaleIR.Equations{n}
set_option maxRecDepth 32768
set_option linter.unusedSimpArgs false
set_option linter.unusedVariables false"
    )
    .unwrap();
    let pair = unroll::emit(out, ir, bytes, *producer, &root)?;
    transport::emit(out, p, owner, cone)?;
    let mut nested = String::new();
    for child in row["state"]["nested"].as_array()? {
        let k = child.as_u64()? as usize;
        writeln!(out, "namespace Family{k}").unwrap();
        wasm::family_image(out, ir, k);
        writeln!(
            out,
            "end Family{k}
theorem sameFamily{k} (x : D{k}) : {reader}.Family{k}.image (lift{k} x) = Family{k}.image x := by
  induction x <;> simp only [lift{k}, {reader}.Family{k}.image, Family{k}.image, *]"
        )
        .unwrap();
        write!(nested, ", sameFamily{k}").unwrap();
    }
    images(out, ir, input, output, false);
    for (role, k) in [("Input", input), ("Output", output)] {
        writeln!(out,"theorem same{role} (x : D{k}) : {reader}.{role}.image (lift{k} x) = {role}.image x := by
  induction x <;> simp only [lift{k}, {reader}.{role}.image, {role}.image{nested}, *]").unwrap();
    }
    let (bind, vars) = caller::arguments(&ir.functions[member].inputs);
    let regs = machine::params(ir.functions[member].inputs.len() - 1);
    let mut words = regs.clone();
    for w in row["initial_words"].as_array()? {
        words.push(term(&Value::Lit(w.as_i64()?)));
    }
    let state = &row["state"];
    let args = regs.join(" ");
    writeln!(
        out,
        "theorem read{bind} :
    Streams artifactBytes {reader}.frame (Input.image x0) (.node {} []) {}
      (Output.image (f{member}{vars})) := by
  have h := {label}_map (lift{input} x0) {args}
  rw [← commute{member}, sameInput, sameOutput] at h
  exact h",
        state["empty"],
        lean_list(&words)
    )
    .unwrap();
    let mut pass = String::new();
    let mut inspected = String::new();
    if let Some((i, values)) = after {
        let (bind, vars) = caller::arguments(&ir.functions[i].inputs);
        let regs = machine::params(ir.functions[i].inputs.len() - 1);
        writeln!(out, "theorem inspect{bind} :
    Processes artifactBytes {reader}.After{i}.entry {} (Output.image x0) (Output.image (f{i}{vars})) := by
  have h := {label}_after_{i}_map (lift{output} x0) {}
  simp only [{reader}.After{i}.Input.image, {reader}.After{i}.Output.image, ← commute{i}, sameOutput] at h
  exact h",lean_list(&regs),regs.join(" ")).unwrap();
        pass = format!("(type_of% (inspect {values})) ∧\n    ");
        inspected = format!("inspect {values}, ");
    }
    let delivery = dispatch::emit(out, ir, bytes, outer, &label, &reader);
    if delivery.is_some() {
        let args = operands.iter().map(term).collect::<Vec<_>>().join(" ");
        write!(pass, "(type_of% (Delivery.run {args})) ∧\n    ").unwrap();
        write!(inspected, "Delivery.run {args}, ").unwrap();
    }
    let (bind, vars) = caller::arguments(&ir.functions[caller].inputs);
    let values = site
        .arguments
        .iter()
        .map(term)
        .collect::<Vec<_>>()
        .join(" ");
    let reaches = replay::reaches(&site.steps);
    let ready = format!("{}_bytes", hale_lean::capacity::theorem(p.capacity.as_ref()?, n));
    let invocation = invocation::emit(out, ir, bytes, caller, &pair, data);
    let (request, call) = if invocation.is_some() {
        ("(type_of% Invocation.run) ∧\n    ", "Invocation.run, ")
    } else {
        ("", "")
    };
    let selector = if invocation.is_some() && delivery.is_some() {
        selector::emit(out, ir, bytes, data, outer, &root)
    } else {
        None
    };
    let (selection, selected) = if selector.is_some() {
        let run = format!("Selector.run {}", term(&operands[0]));
        (format!("(type_of% ({run})) ∧\n    "), format!("{run}, "))
    } else {
        (String::new(), String::new())
    };
    let first = selector
        .as_ref()
        .and_then(|_| preparation::emit(out, ir, bytes, &operands[0], &pair, &root));
    let mut step = String::new();
    let mut start = String::new();
    if let Some(evidence) = &first {
        for (name, enabled) in [
            ("run", true),
            ("onEnd", evidence.terminal),
            ("checked", evidence.deferred.is_some()),
            ("complete", evidence.complete),
        ] {
            if enabled {
                write!(step, "(type_of% (Initial.{name} x0)) ∧\n    ").unwrap();
                write!(start, "Initial.{name} x0, ").unwrap();
            }
        }
    }
    let mut suffix = String::new();
    let continuation = if invocation.is_some() && delivery.is_some() {
        continuation::emit(
            &mut suffix,
            ir,
            bytes,
            row,
            &pair,
            site,
            &path,
            first.as_ref().is_some_and(|e| e.complete),
            &reader,
            &root,
            &ns,
            reference,
        )
    } else {
        None
    };
    if continuation.is_some() {
        out.push_str(&suffix);
        write!(pass, "(type_of% (Return.run{vars})) ∧\n    ").unwrap();
        write!(inspected, "Return.run{vars}, ").unwrap();
    }
    let data = term(data);
    let mut initialized = String::new();
    let mut witness = String::new();
    if p.remainders.iter().any(|r| r.member == caller) {
        let init = format!("Initialized_{caller}.reached{vars}");
        initialized = format!("(type_of% ({init})) ∧\n    ");
        witness = format!("{init}, ");
    }
    writeln!(
        out,
        "open HaleIR.Structural HaleIR.Structural.Output in
theorem _root_.{root}{bind} :
    {initialized}Makes source (.call (.r{caller}{vars})) ⟨_, Request.r{member} {values}⟩ ∧
    {request}{step}{selection}(type_of% (Pair.run {data})) ∧
    (type_of% (read {values})) ∧
    {pass}{delivered} = f{reference}{vars} ∧
    (∀ m b off, HaleIR.Structural.Output.Fits 32 b off x1.toNat →
      ∃ after, publish stream {delivered} m 32 b off x1.toNat =
        some (after, span (f{reference}{vars}), terminal (f{reference}{vars})) ∧
        Written stream (f{reference}{vars}) m after 32 b off x1.toNat) :=
  ⟨{witness}{reaches}, {call}{start}{selected}Pair.run {data}, read {values}, {inspected}returns_{caller} (x0, x1) trivial,
    fun m _ _ fit => ({ready}.1{vars}).write (run_{caller}{vars}) m fit⟩
end {ns}"
    )
    .unwrap();
    let mut frame = json!({"ordinal":n,"function":p.entries[0].0.index(),"reference":reference,"theorem":root,"writer":pair,"initialized":!initialized.is_empty(),
        "scope":"linked_stages","open":["input_mapping","outer_caller","parser","delivery","output_stores"]});
    if let Some(worker) = delivery {
        frame["delivery_worker"] = worker;
        frame["open"] = json!(["input_mapping", "outer_caller", "parser", "output_stores"]);
    }
    if let Some(run) = continuation {
        frame["continuation"] = run;
        frame["open"] = json!(["input_mapping", "parser", "output_stores"]);
    }
    if let Some(path) = invocation {
        frame["parser_call"] = path;
    }
    if let Some(worker) = selector {
        frame["selector"] = worker;
    }
    if let Some(evidence) = first {
        frame["initial_step"] = json!(evidence.worker);
        if let Some((i, linked)) = evidence.deferred {
            frame["guarded_return"] =
                json!({"theorem":format!("{ns}.Initial.checked"),"deferred":i});
            if linked {
                frame["guarded_return"]["request"] = json!(format!("{ns}.Initial.send"));
                if evidence.complete {
                    frame["guarded_return"]["complete"] = json!(format!("{ns}.Initial.complete"));
                }
            }
        }
        if evidence.terminal {
            frame["terminal_return"] = json!(format!("{ns}.Initial.onEnd"));
        }
    }
    Some(frame)
}
