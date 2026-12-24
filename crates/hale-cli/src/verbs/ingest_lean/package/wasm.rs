//! A caller and a repository session must use the same resolved
//! operation as their source proof. Check the immediate proof terms
//! before folding imports, even when both adapters have the same ABI.
use super::{theorem, BTreeMap, Decl, Value};

/// Check for the conditional decoder in the imported declarations.
/// Deleting the same premise in both manifest rows must not hide it.
pub(super) fn check_values(
    m: &Value,
    declarations: &BTreeMap<String, Decl>,
) -> Result<(), String> {
    use crate::verbs::buffer_reports::WASM_VALUE_REQUIRES;
    let artifact = &m["artifact"];
    for (name, def) in declarations {
        let Some(id) = name.strip_prefix("linked_").and_then(|s| s.parse::<u64>().ok()) else {
            continue;
        };
        if !def.proof_uses.contains("HaleWasm.checkedValue") {
            continue;
        }
        let mut entries = super::rows(artifact, "entries")?
            .iter()
            .filter(|e| e["function"] == id);
        let Some(entry) = entries.next() else {
            return Err(format!("missing Wasm value entry for {name}"));
        };
        if entries.next().is_some() || entry["requires"] != WASM_VALUE_REQUIRES {
            return Err(format!("invalid Wasm value premises for {name}"));
        }
        for row in super::rows(artifact, "bindings")? {
            let root = theorem(row, "theorem")?;
            let uses = declarations.get(root).is_some_and(|d| d.type_uses.contains(name));
            let binds = row["function"] == id || row["other_function"] == id;
            if uses != binds || (uses && row["requires"] != WASM_VALUE_REQUIRES) {
                return Err(format!("invalid Wasm value premises for {root} and {name}"));
            }
        }
    }
    Ok(())
}

pub(super) fn dependencies(
    m: &Value,
    entry: &Value,
    declarations: &BTreeMap<String, Decl>,
) -> Result<(), String> {
    let require = |root: &str, name: &str| {
        if declarations
            .get(root)
            .is_some_and(|p| p.proof_uses.contains(name))
        {
            Ok(())
        } else {
            Err(format!("missing Wasm proof dependency {root} -> {name}"))
        }
    };
    // A removed root will also disappear from the folded cone. Read
    // obligations from the matching source transfer before inspecting
    // proof edges, including when the manifest omits the whole frame.
    let method = matches!(
        entry["profile"].as_str(),
        Some("wasm-service" | "wasm-scalar" | "wasm-direct")
    );
    if method || entry.get("method_step").is_some() {
        check_step(m, entry, require)?;
    }
    let transfer = || {
        let id = entry["function"].as_u64()?;
        m["saturation"]["states"]
            .as_array()?
            .iter()
            .filter_map(|s| s["induction"]["transfers"].as_array())
            .flatten()
            .filter(|t| t["function"] == id)
            .find_map(|t| t.get("retry"))
    };
    let session = if let Some(frame) = entry.get("frame_transfer") {
        let id = entry["function"].as_u64().ok_or("missing Wasm method")?;
        let retry =
            transfer().ok_or_else(|| format!("missing source retry for Wasm method {id}"))?;
        let root = theorem(entry, "execution")?;
        let source = theorem(retry, "theorem")?;
        if !method
            || root != format!("service_{id}_session")
            || frame["source"] != source
            || frame["projection"] != retry["projection"]
            || frame["operation"] != retry["session"]["operation"]
        {
            return Err(format!("mismatched Wasm session for method {id}"));
        }
        require(root, source)?;
        require(root, &format!("WasmService{id}.answered"))?;
        let commit = format!("service_{id}_commit");
        if retry["session"].is_object()
            || entry.get("commit").is_some()
            || declarations.contains_key(&commit)
        {
            if theorem(entry, "commit")? != commit
                || !retry["session"].is_object()
                || entry["invocation"] != format!("service_{id}_invoke")
            {
                return Err(format!("mismatched Wasm commit for method {id}"));
            }
            require(&commit, theorem(entry, "invocation")?)?;
            require(&commit, &format!("functional_retry_{id}"))?;
        }
        let routed = format!("service_{id}_routed");
        if retry["session"].is_object()
            || entry.get("routed").is_some()
            || declarations.contains_key(&routed)
        {
            if theorem(entry, "routed")? != routed || theorem(entry, "commit")? != commit {
                return Err(format!("mismatched Wasm provider for method {id}"));
            }
            require(&routed, &commit)?;
            require(&routed, theorem(&retry["session"], "theorem")?)?;
            require(&routed, "HaleWasm.Trace.routedAnswer")?;
        }
        retry.get("session")
    } else if entry.get("routed").is_some()
        || entry.get("commit").is_some()
        // The direct leaf may have no source transfer of its own.
        // A sibling's session is already in the root set, so check
        // the association even if adding it creates no new root.
        || (method && (entry.get("execution").is_some() || transfer().is_some()))
        || entry["execution"].as_str().is_some_and(|s| s.starts_with("service_"))
    {
        return Err("missing Wasm frame transfer".to_owned());
    } else {
        None
    };
    for pair in entry["caller_segments"].as_array().into_iter().flatten() {
        let root = theorem(pair, "theorem")?;
        let store = &pair["store"];
        let checked = format!("{root}_verified");
        let replay = "HaleWasm.Trace.Dispatch.Automatic.replayed";
        // Removing both fields also drops the witness from the exported
        // cone. The segment itself still uses the automatic replay.
        if pair.get("outcome").is_some()
            || pair.get("verified").is_some()
            || declarations.contains_key(&checked)
            || declarations
                .get(root)
                .is_some_and(|p| p.proof_uses.contains(replay))
        {
            if theorem(pair, "verified")? != checked || pair.get("outcome").is_none() {
                return Err(format!("mismatched Wasm execution witness for {root}"));
            }
            require(&checked, root)?;
            require(&checked, "HaleWasm.Trace.Dispatch.verified")?;
            require(&checked, &format!("{root}_available"))?;
        }
        if let Some(reader) = pair.get("outcome") {
            if reader != &format!("{root}_outcome") {
                return Err(format!("mismatched Wasm outcome for {root}"));
            }
            require(root, replay)?;
        } else if store.is_null() {
            // Older conditional intervals have no automatic replay.
            continue;
        } else {
            return Err(format!("missing Wasm outcome for {root}"));
        }
        match session {
            Some(s)
                if store["session"] == s["theorem"]
                    && ["operation", "provider", "agreement"]
                        .iter()
                        .all(|k| store[*k] == s[*k]) =>
            {
                require(root, theorem(s, "agreement")?)?;
                let routed = theorem(store, "routed")?;
                if routed != format!("{root}_routed") {
                    return Err(format!("mismatched Wasm provider for interval {root}"));
                }
                require(routed, &checked)?;
                require(routed, theorem(s, "theorem")?)?;
                require(routed, theorem(&entry["frame_transfer"], "source")?)?;
                require(routed, "HaleWasm.Trace.Dispatch.Verified.map")?;
                require(routed, "HaleWasm.Trace.Dispatch.Completed.routed")?;
            }
            None if store.is_null() => {}
            _ => return Err(format!("mismatched Wasm store for {root}")),
        }
    }
    Ok(())
}

// The caller's owner and journal live outside the method's receiver.
// Recover the cursor from the imported definition for every frame local.
// Only numbers, checked identifiers and fixed syntax enter the Lean file.
fn caller_cursor(pair: &Value, text: &mut String) -> Result<(), String> {
    use std::fmt::Write;
    let root = theorem(pair, "theorem")?;
    for key in ["pairs", "arrival", "registered"] {
        if theorem(pair, key)? != format!("{root}_{key}") {
            return Err(format!("mismatched Wasm {key} for {root}"));
        }
    }
    let offset = |n: &Value| {
        n.as_u64()
            .filter(|&n| n > 0)
            .ok_or_else(|| format!("invalid Wasm caller offset for {root}"))
    };
    let link = offset(&pair["receiver_offset"])?;
    let (slot, path) = match pair.get("journal") {
        Some(Value::Null) => (0, "[]".to_owned()),
        Some(Value::Array(parts)) if parts.len() == 2 => {
            let field = parts[0]
                .as_str()
                .filter(|s| !s.is_empty())
                .ok_or_else(|| format!("invalid Wasm caller field for {root}"))?;
            let codes = field.chars().map(u32::from).collect::<Vec<_>>();
            (
                offset(&parts[1])?,
                format!("[String.ofList ({codes:?}.map Char.ofNat)]"),
            )
        }
        _ => return Err(format!("invalid Wasm journal for {root}")),
    };
    writeln!(
        text,
        "example (k : Nat) : {root}_cursor k = ⟨k,{link},{slot},{path}⟩ := rfl"
    )
    .unwrap();
    Ok(())
}

// A dependency on carries_F alone does not determine a LinkedRun. Check
// its invocation premise and execution relation on the imported entry.
pub(super) fn array_runs(artifact: &Value, text: &mut String) -> Result<(), String> {
    use std::fmt::Write;
    use crate::verbs::lean_evidence::lean_list;
    let mut runs = std::collections::BTreeSet::new();
    for key in ["quantized_transfers", "mapped_weights", "buffer_pipelines"] {
        let stages: &[&str] = if key == "buffer_pipelines" {
            &["stage1", "stage2"]
        } else {
            &["function"]
        };
        for row in artifact[key].as_array().into_iter().flatten() {
            for stage in stages {
                runs.insert(row[*stage].as_u64().ok_or("invalid Wasm array stage")?);
            }
        }
    }
    for id in runs {
        let row = super::rows(artifact, "buffers")?
            .iter()
            .find(|row| row["function"] == id && row["status"] == "linked")
            .ok_or("missing Wasm linked array")?;
        let regs: Vec<u32> = serde_json::from_value(row["registers"].clone())
            .map_err(|_| "invalid Wasm array registers")?;
        let regs = lean_list(&regs);
        let symbol = row["symbol"].as_str().ok_or("missing Wasm array symbol")?;
        let name = lean_list(symbol.as_bytes());
        writeln!(
            text,
            "
example : array_entry_{id} =
    HaleWasm.Trace.arrayEntry artifactBytes {name} shape_{id}.widths := rfl
example (e : HaleTrace.Env) (v : HaleIR.Buffer.View) :
    linked_run_{id}.Ready e v = (HaleTrace.Arrays.Placed {regs} v e.reg ∧
      ∀ a, HaleTrace.Arrays.Declared shape_{id}.widths v a →
        a.toNat < array_entry_{id}.bytes) := rfl
example (e : HaleTrace.Env) (R Wset : HaleTrace.W → Prop)
    (m : HaleTrace.Arrays.Heap) (post : HaleTrace.W → HaleTrace.Arrays.Heap → Prop) :
    linked_run_{id}.Exec e R Wset m post =
      HaleTrace.Quantized.MeetsRW R Wset array_entry_{id}.quiet 128 post
        array_entry_{id}.machine e 0 (fun _ => 8) m := rfl"
        )
        .unwrap();
    }
    Ok(())
}

pub(super) fn statements(m: &Value, text: &mut String) -> Result<(), String> {
    text.push_str(&super::wasm_receiver::statements(m)?);
    let artifact = &m["artifact"];
    if artifact["target"] != "wasm32-unknown-unknown" {
        return Ok(());
    }
    for entry in artifact["entries"].as_array().into_iter().flatten() {
        for pair in entry["caller_segments"].as_array().into_iter().flatten() {
            caller_cursor(pair, text)?;
        }
    }
    for step in artifact["methods"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|row| row["status"] == "linked")
    {
        let id = step["function"]
            .as_u64()
            .ok_or("missing linked Wasm method")?;
        let mut entries = artifact["entries"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|e| e["function"] == id && e.get("method_step").is_some());
        let entry = entries
            .next()
            .ok_or_else(|| format!("missing Wasm method step {id}"))?;
        if entries.next().is_some() {
            return Err(format!("ambiguous Wasm method step {id}"));
        }
        if entry["method_step"] != format!("handles_{id}") {
            return Err(format!("wrong linked Wasm step {id}"));
        }
    }
    Ok(())
}

// A method step is independent of the session theorem. Check its
// positions against the source projection as well as the edges between
// its own proof, the shared program and the actual Wasm reader.
fn check_step(
    m: &Value,
    entry: &Value,
    require: impl Fn(&str, &str) -> Result<(), String>,
) -> Result<(), String> {
    let rows = m["artifact"]["methods"].as_array();
    let id = entry["function"].as_u64().ok_or("missing Wasm function")?;
    let mut matches = rows.into_iter().flatten().filter(|r| r["function"] == id);
    let row = matches.next();
    if matches.next().is_some() {
        return Err(format!("ambiguous Wasm method {id}"));
    }
    let evidence = super::repetition_rows(m)?
        .into_iter()
        .find(|r| r["function"] == id);
    let proved = evidence.is_some_and(|r| r["status"] == "proved");
    let Some(step) = row.filter(|r| r["status"] == "linked") else {
        // A projected method outside the supported ABI has an explicit
        // open row. A missing row is not an explanation for skipping it.
        let open = row.is_some_and(|r| {
            r["status"] == "open" && r["reason"].as_str().is_some_and(|s| !s.is_empty())
        });
        if entry.get("method_step").is_some()
            || entry.get("repetition").is_some()
            || (proved && !open)
        {
            return Err(format!("missing checked Wasm method {id}"));
        }
        return Ok(());
    };
    let source = m["method_projections"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|s| s["function"] == id)
        .ok_or_else(|| format!("missing Wasm source method {id}"))?;
    let handles = format!("handles_{id}");
    let tree = format!("htree_{id}");
    let service = format!("WasmService{id}.serviceTree");
    let run = format!("hrun_{id}");
    let code = format!("hcode_{id}");
    let model = format!("method_{id}");
    let record = match entry["parameter"].as_str() {
        Some("word") => false,
        Some("record") => true,
        _ => {
            return Err(format!(
                "missing Wasm argument representation for method {id}"
            ))
        }
    };
    let args = source["arguments"]
        .as_array()
        .ok_or("missing Wasm arguments")?;
    let returns = &source["reply_fields"];
    let offsets = entry["offsets"]
        .as_array()
        .ok_or("missing Wasm receiver offsets")?;
    let cells = offsets
        .iter()
        .map(|offset| match entry["child_offset"].as_u64() {
            Some(child) => serde_json::json!([child, offset]),
            None => serde_json::json!([offset]),
        })
        .collect::<Vec<_>>();
    if args.len() != 1
        || !args[0]
            .as_str()
            .is_some_and(|name| name.contains('.') == record)
        || (if record {
            !returns.as_array().is_some_and(|xs| xs.len() == 1)
        } else {
            !returns.is_null()
        })
        || entry["method_step"] != handles
        || step["theorem"] != handles
        || step["tree"] != service
        || step["model"] != model
        || step["run"] != run
        || step["method"] != source["method"]
        || step["reply"] != true
        || step["pointer_bytes"] != 4
        || step["cells"] != Value::Array(cells)
        || source["fields"] != entry["fields"]
        || entry["arity"] != 1
        || entry["invocation"] != format!("service_{id}_invoke")
    {
        return Err(format!("mismatched Wasm method step {id}"));
    }
    require(&handles, "HaleTrace.answers_of_program")?;
    require(&handles, &run)?;
    require(&run, &code)?;
    require(&code, "HaleTrace.respond")?;
    require(&code, "HaleTrace.Pointer.four")?;
    require(&code, &tree)?;
    require(&tree, &service)?;
    for name in [format!("hstate_{id}"), format!("hreply_{id}")] {
        require(&run, &name)?;
        require(&name, &model)?;
    }
    // Neither copy of the repetition root can witness its own
    // omission. A linked step owes exactly the law proved for this
    // function in the source inventory, whether explicit or inferred.
    if entry.get("repetition").is_some() != proved || step.get("repetition").is_some() != proved {
        return Err(format!("missing or unexpected Wasm method repetition {id}"));
    }
    if proved {
        let repeats = format!("repeats_{id}");
        let law = format!("hrepeat_{id}");
        if entry["repetition"] != repeats || step["repetition"] != repeats {
            return Err(format!("mismatched Wasm method repetition {id}"));
        }
        require(&repeats, &handles)?;
        require(&repeats, "HaleTrace.Answers.repeats")?;
        require(&repeats, &law)?;
        require(&law, &format!("idempotent_{id}"))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn caller_uses_the_imported_owner_link_and_journal() {
        let mut pair = json!({"theorem":"wasm_x","registered":"wasm_x_registered",
            "arrival":"wasm_x_arrival","pairs":"wasm_x_pairs","outcome":"wasm_x_outcome",
            "receiver_offset":4,"journal":["n",8]});
        let render = |row: &Value| {
            let m = json!({"artifact":{"target":"wasm32-unknown-unknown",
                "entries":[{"caller_segments":[row]}]}});
            let mut out = String::new();
            statements(&m, &mut out).map(|_| out)
        };
        let out = render(&pair).unwrap();
        assert!(out.contains("wasm_x_cursor k = ⟨k,4,8,[String.ofList ([110].map Char.ofNat)]⟩"));
        pair["journal"] = json!(["x] --", 8]);
        assert!(!render(&pair).unwrap().contains("x] --"));
        pair["journal"] = Value::Null;
        assert!(render(&pair).unwrap().contains("⟨k,4,0,[]⟩"));
        for (key, bad) in [
            ("registered", json!("other_registered")),
            ("arrival", json!("other_arrival")),
            ("pairs", json!("other_pairs")),
            ("journal", json!([])),
            ("journal", json!(["n", 0])),
            ("receiver_offset", json!("4")),
            ("receiver_offset", json!(0)),
        ] {
            let mut changed = pair.clone();
            changed[key] = bad;
            assert!(render(&changed).is_err(), "{key}");
        }
        pair.as_object_mut().unwrap().remove("journal");
        assert!(render(&pair).is_err());
    }

    #[test]
    fn imported_step_checks_numeric_layout_and_typed_locals() {
        let mut m = json!({"method_projections":[{"function":8,"method":"A::f","arguments":["x"],
            "reply_fields":null,"fields":["i","j"]}],"artifact":{"target":"wasm32-unknown-unknown",
            "methods":[{"status":"linked","function":8},{"status":"open","function":10}],
            "entries":[{"function":8,"method_step":"handles_8","parameter":"word",
                "symbol":"A.f","offsets":[16,8],"child_offset":null,"fields":["i","j"],
                "abi":"hale-receiver","arity":1,"profile":"wasm-direct","invocation":"service_8_invoke",
                "runtime":{"theorem":"service_8_runs"},"storage":"service_8_history","update":"service_8_answers"}]}});
        let mut out = String::new();
        statements(&m, &mut out).unwrap();
        assert!(out.contains("WasmService8.locations = ⟨0,[16, 8]⟩"));
        assert!(out.contains("[.direct 16, .direct 8] [1] []"));
        assert!(out.contains("Scalar.readMethod artifactBytes [65, 46, 102]"));
        assert!(!out.contains("handles_10"));
        m["artifact"]["entries"][0]["parameter"] = json!("record");
        m["artifact"]["entries"][0]["child_offset"] = json!(4);
        m["artifact"]["entries"][0]["profile"] = json!("wasm-service");
        m["method_projections"][0]["arguments"] = json!(["request.x"]);
        m["method_projections"][0]["reply_fields"] = json!(["value"]);
        out.clear();
        statements(&m, &mut out).unwrap();
        assert!(out.contains("[.behind 4 16, .behind 4 8] [] [(1,0)]"));
        assert!(out.contains("HaleWasm.Trace.service artifactBytes"));
        m["artifact"]["entries"][0]["offsets"][1] = json!("8");
        assert!(statements(&m, &mut out).is_err());
        m["artifact"]["entries"] = json!([]);
        assert!(statements(&m, &mut out).is_err());
    }

    #[test]
    fn wasm_step_requires_the_actual_tree_input_order_and_return_shape() {
        let m = json!({"idempotency":[{"function":7,"status":"proved","theorem":"idempotent_7"}],
            "method_projections":[{"function":7,"method":"A::request",
            "arguments":["request.x"], "fields":["child.x","child.y"], "reply_fields":["prior"]}],
            "artifact":{"methods":[{"function":7,"method":"A::request","status":"linked",
                "theorem":"handles_7","run":"hrun_7","model":"method_7","reply":true,
                "pointer_bytes":4,"tree":"WasmService7.serviceTree","repetition":"repeats_7",
                "cells":[[4,16],[4,8]]}]}});
        let e = json!({"function":7,"parameter":"record","method_step":"handles_7",
            "invocation":"service_7_invoke","offsets":[16,8],"child_offset":4,
            "arity":1,"fields":["child.x","child.y"],"repetition":"repeats_7"});
        let allow = |_: &str, _: &str| Ok(());
        check_step(&m, &e, allow).unwrap();
        let mut inferred = m.clone();
        inferred["inferred_repetition"] = inferred
            .as_object_mut()
            .unwrap()
            .remove("idempotency")
            .unwrap();
        check_step(&inferred, &e, allow).unwrap();
        let discovered = inferred.clone();
        let mut single = e.clone();
        single.as_object_mut().unwrap().remove("repetition");
        inferred["artifact"]["methods"][0]
            .as_object_mut()
            .unwrap()
            .remove("repetition");
        assert!(check_step(&inferred, &single, allow).is_err());
        let mut missing = inferred.clone();
        missing["artifact"]
            .as_object_mut()
            .unwrap()
            .remove("methods");
        let mut erased = single.clone();
        erased.as_object_mut().unwrap().remove("method_step");
        assert!(check_step(&missing, &erased, allow).is_err());
        inferred["inferred_repetition"][0] =
            json!({"function":7,"status":"refuted","theorem":"not_idempotent_7"});
        check_step(&inferred, &single, allow).unwrap();
        inferred["artifact"]["methods"][0]["repetition"] = json!("repeats_7");
        assert!(check_step(&inferred, &e, allow).is_err());
        for (key, value) in [
            ("parameter", json!("word")),
            ("method_step", json!("handles_8")),
            ("repetition", json!("repeats_8")),
            ("child_offset", json!(8)),
            ("offsets", json!([8, 16])),
            ("fields", json!(["child.y", "child.x"])),
        ] {
            let mut edited = e.clone();
            edited[key] = value;
            assert!(check_step(&m, &edited, allow).is_err(), "{key}");
        }
        for (pointer, value) in [
            ("/method_projections/0/reply_fields", Value::Null),
            ("/method_projections/0/arguments", json!(["x"])),
            ("/artifact/methods/0/reply", json!(false)),
            (
                "/artifact/methods/0/tree",
                json!("WasmService8.serviceTree"),
            ),
            ("/artifact/methods/0/pointer_bytes", json!(8)),
        ] {
            let mut edited = m.clone();
            *edited.pointer_mut(pointer).unwrap() = value;
            assert!(check_step(&edited, &e, allow).is_err(), "{pointer}");
        }
        for (root, dep) in [
            ("handles_7", "hrun_7"),
            ("hcode_7", "HaleTrace.Pointer.four"),
            ("htree_7", "WasmService7.serviceTree"),
            ("hreply_7", "method_7"),
            ("repeats_7", "handles_7"),
            ("hrepeat_7", "idempotent_7"),
        ] {
            for source in [&m, &discovered] {
                assert!(
                    check_step(source, &e, |src, dst| if (src, dst) == (root, dep) {
                        Err("missing".into())
                    } else {
                        Ok(())
                    })
                    .is_err(),
                    "{root} -> {dep}"
                );
            }
        }
    }

    #[test]
    fn wasm_store_requires_the_same_frame_and_adapter_in_the_proof() {
        let m = json!({"saturation":{"states":[{"induction":{"transfers":[
            {"function":4,"retry":{"theorem":"frame_retry_4","projection":"frame_projection_4",
                "session":{"operation":6,"provider":"reports_4","agreement":"retry_view_4",
                    "theorem":"frame_session_4"}}}
        ]}}]}});
        let entry = json!({"function":4,"profile":"wasm-service","execution":"service_4_session",
            "routed":"service_4_routed","commit":"service_4_commit","invocation":"service_4_invoke",
            "frame_transfer":{"operation":6,"source":"frame_retry_4","projection":"frame_projection_4"},
            "caller_segments":[{"theorem":"pair","outcome":"pair_outcome","verified":"pair_verified",
                "store":{"operation":6,"provider":"reports_4","agreement":"retry_view_4","routed":"pair_routed",
                "session":"frame_session_4"}}]});
        let decl = |name: &str, uses: &[&str]| -> Decl {
            serde_json::from_value(json!({
                "name":name,"module":"Artifact","kind":"theorem","signature":"P",
                "sorry":false,"unsafe":false,"native_decide":false,
                "type_uses":["retry_view_4","frame_retry_4"],"proof_uses":uses
            }))
            .unwrap()
        };
        let replay = "HaleWasm.Trace.Dispatch.Automatic.replayed";
        let mut proofs = BTreeMap::from([
            (
                "service_4_session".to_owned(),
                decl(
                    "service_4_session",
                    &["frame_retry_4", "WasmService4.answered"],
                ),
            ),
            (
                "service_4_commit".to_owned(),
                decl(
                    "service_4_commit",
                    &["service_4_invoke", "functional_retry_4"],
                ),
            ),
            (
                "service_4_routed".to_owned(),
                decl(
                    "service_4_routed",
                    &[
                        "service_4_commit",
                        "frame_session_4",
                        "HaleWasm.Trace.routedAnswer",
                    ],
                ),
            ),
            ("pair".to_owned(), decl("pair", &[replay, "retry_view_4"])),
            (
                "pair_routed".to_owned(),
                decl(
                    "pair_routed",
                    &[
                        "pair_verified",
                        "frame_session_4",
                        "frame_retry_4",
                        "HaleWasm.Trace.Dispatch.Verified.map",
                        "HaleWasm.Trace.Dispatch.Completed.routed",
                    ],
                ),
            ),
            (
                "pair_verified".to_owned(),
                decl(
                    "pair_verified",
                    &["pair", "HaleWasm.Trace.Dispatch.verified", "pair_available"],
                ),
            ),
        ]);
        dependencies(&m, &entry, &proofs).unwrap();
        let mut leaf = json!({"function":6,"profile":"wasm-direct"});
        dependencies(&m, &leaf, &proofs).unwrap();
        leaf["execution"] = entry["execution"].clone();
        assert!(dependencies(&m, &leaf, &proofs).is_err());
        leaf.as_object_mut().unwrap().remove("profile");
        assert!(dependencies(&m, &leaf, &proofs).is_err());
        // Ordinary record executions have no service frame.
        leaf["execution"] = json!("commit_6");
        dependencies(&m, &leaf, &proofs).unwrap();
        for (path, other) in [
            ("/execution", json!("service_3_session")),
            ("/frame_transfer/operation", json!(7)),
            ("/commit", json!("service_3_commit")),
            ("/routed", json!("service_3_routed")),
            ("/invocation", json!("service_3_invoke")),
            ("/frame_transfer/source", json!("frame_retry_3")),
            ("/caller_segments/0/store/operation", json!(7)),
            ("/caller_segments/0/store/routed", json!("other_routed")),
            ("/caller_segments/0/store/agreement", json!("retry_view_3")),
            ("/caller_segments/0/store/provider", json!("reports_3")),
            ("/caller_segments/0/store/session", json!("frame_session_3")),
            ("/caller_segments/0/outcome", json!("other_outcome")),
            ("/caller_segments/0/verified", json!("other_verified")),
        ] {
            let mut bad = entry.clone();
            *bad.pointer_mut(path).unwrap() = other;
            assert!(dependencies(&m, &bad, &proofs).is_err(), "{path}");
        }
        // Reproduce a real folded import: the removed declarations
        // are absent from both the manifest and the exported closure.
        for field in ["commit", "routed", "frame_transfer"] {
            let mut bad = entry.clone();
            bad.as_object_mut().unwrap().remove(field);
            let dropped = proofs.remove("service_4_routed").unwrap();
            let linked = proofs.remove("service_4_commit").unwrap();
            if field == "frame_transfer" {
                for key in ["routed", "commit", "execution", "caller_segments"] {
                    bad.as_object_mut().unwrap().remove(key);
                }
            }
            assert!(dependencies(&m, &bad, &proofs).is_err(), "{field}");
            proofs.insert("service_4_commit".to_owned(), linked);
            proofs.insert("service_4_routed".to_owned(), dropped);
        }
        let mut missing = entry.clone();
        missing["caller_segments"][0]
            .as_object_mut()
            .unwrap()
            .remove("verified");
        let witness = proofs.remove("pair_verified").unwrap();
        assert!(dependencies(&m, &missing, &proofs).is_err());
        // A standalone caller has no provider metadata, so erasing the
        // entire witness must still be detectable from its proof term.
        let standalone = json!({"caller_segments":[{"theorem":"pair"}]});
        assert!(dependencies(&m, &standalone, &proofs).is_err());
        let automatic = proofs.remove("pair").unwrap();
        proofs.insert("pair".to_owned(), decl("pair", &[]));
        assert!(dependencies(&m, &standalone, &proofs).is_ok());
        proofs.insert("pair".to_owned(), automatic);
        proofs.insert("pair_verified".to_owned(), witness);
        for (root, dep) in [
            ("pair_routed", "pair_verified"),
            ("pair_routed", "frame_session_4"),
            ("pair_routed", "frame_retry_4"),
            ("pair_routed", "HaleWasm.Trace.Dispatch.Verified.map"),
            ("pair_routed", "HaleWasm.Trace.Dispatch.Completed.routed"),
            ("pair_verified", "pair"),
            ("pair_verified", "pair_available"),
            ("pair_verified", "HaleWasm.Trace.Dispatch.verified"),
            ("service_4_commit", "service_4_invoke"),
            ("service_4_commit", "functional_retry_4"),
            ("service_4_routed", "service_4_commit"),
            ("service_4_routed", "frame_session_4"),
            ("service_4_routed", "HaleWasm.Trace.routedAnswer"),
            ("pair", replay),
            ("pair", "retry_view_4"),
            ("service_4_session", "frame_retry_4"),
            ("service_4_session", "WasmService4.answered"),
        ] {
            assert!(proofs.get_mut(root).unwrap().proof_uses.remove(dep));
            assert!(dependencies(&m, &entry, &proofs).is_err(), "{dep}");
            proofs.get_mut(root).unwrap().proof_uses.insert(dep.into());
        }
    }
}
