//! A caller and a repository session must use the same resolved
//! operation as their source proof. Check the immediate proof terms
//! before folding imports, even when both adapters have the same ABI.
use super::{theorem, BTreeMap, Decl, Value};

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

// A caller cursor locates the receiver, but not the words the method
// reads through it. Compare those positions in source order with the
// imported layout, including scalar and direct methods without a caller.
fn receiver(m: &Value, entry: &Value, text: &mut String) -> Result<(), String> {
    use std::fmt::Write;
    let profile = entry["profile"].as_str();
    if !matches!(
        profile,
        Some("wasm-service" | "wasm-scalar" | "wasm-direct")
    ) && !["storage", "update", "invocation"].iter().any(|k| {
        entry[*k]
            .as_str()
            .is_some_and(|s| s.starts_with("service_"))
    }) {
        return Ok(());
    }
    let id = entry["function"].as_u64().ok_or("missing Wasm method")?;
    let source = m["method_projections"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|row| row["function"] == id)
        .ok_or_else(|| format!("missing projected Wasm method {id}"))?;
    let (owner, method) = source["method"]
        .as_str()
        .and_then(|s| s.rsplit_once("::"))
        .ok_or("invalid Wasm method name")?;
    let name = format!("{owner}.{method}");
    let offsets = entry["offsets"]
        .as_array()
        .ok_or("missing Wasm receiver offsets")?
        .iter()
        .map(|n| n.as_u64().ok_or("invalid Wasm receiver offset"))
        .collect::<Result<Vec<_>, _>>()?;
    if entry["abi"] != "hale-receiver"
        || entry["arity"] != 1
        || entry["symbol"] != name
        || entry["fields"] != source["fields"]
        || source["fields"].as_array().map(Vec::len) != Some(offsets.len())
        || entry["storage"] != format!("service_{id}_history")
        || entry["update"] != format!("service_{id}_answers")
        || entry["invocation"] != format!("service_{id}_invoke")
    {
        return Err(format!("mismatched Wasm receiver {id}"));
    }
    // The original method inventory predates the parameter label.
    // Recover the argument and result convention from the same source
    // projection used by the emitter, and check the label when present.
    let args = source["arguments"]
        .as_array()
        .ok_or("missing Wasm arguments")?;
    let arg = args
        .first()
        .and_then(Value::as_str)
        .ok_or("missing Wasm argument")?;
    let record = arg.contains('.');
    let reply = &source["reply_fields"];
    let parameter = if record { "record" } else { "word" };
    if args.len() != 1
        || (if record {
            !reply.as_array().is_some_and(|r| r.len() == 1)
        } else {
            !reply.is_null()
        })
        || entry.get("parameter").is_some_and(|v| v != parameter)
    {
        return Err(format!("mismatched Wasm method signature {id}"));
    }
    let child = match &entry["child_offset"] {
        Value::Null => 0,
        n => n
            .as_u64()
            .filter(|&x| x > 0)
            .ok_or("invalid Wasm child link")?,
    };
    let reader = match (profile, record, child > 0) {
        (Some("wasm-direct"), false, false) | (Some("wasm-scalar"), false, true) => {
            "Scalar.readMethod"
        }
        (Some("wasm-service"), true, true) => "service",
        _ => return Err(format!("mismatched Wasm method profile {id}")),
    };
    let symbol = name.as_bytes();
    writeln!(
        text,
        "
example : WasmService{id}.locations = ⟨{child},{offsets:?}⟩ := rfl
example : WasmService{id}.serviceTree = HaleWasm.Trace.{reader} artifactBytes {symbol:?} := rfl"
    )
    .unwrap();
    Ok(())
}

pub(super) fn statements(m: &Value, text: &mut String) -> Result<(), String> {
    for entry in m["artifact"]["entries"].as_array().into_iter().flatten() {
        receiver(m, entry, text)?;
        for pair in entry["caller_segments"].as_array().into_iter().flatten() {
            caller_cursor(pair, text)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn method_layout_uses_the_same_projection_with_or_without_argument_labels() {
        let m = json!({"method_projections":[{"function":3,"method":"A::change",
            "fields":["x","y"],"arguments":["value"],"reply_fields":null}]});
        let mut entry = json!({"function":3,"profile":"wasm-direct","abi":"hale-receiver",
            "fields":["x","y"],"arity":1,"symbol":"A.change","offsets":[16,8],"child_offset":null,
            "storage":"service_3_history","update":"service_3_answers","invocation":"service_3_invoke"});
        let render = |v: &Value| {
            let mut text = String::new();
            receiver(&m, v, &mut text).map(|_| text)
        };
        let original = render(&entry).unwrap();
        assert!(original.contains("WasmService3.locations = ⟨0,[16, 8]⟩"));
        assert!(original.contains("Scalar.readMethod artifactBytes [65, 46,"));
        entry["parameter"] = json!("word");
        assert_eq!(render(&entry).unwrap(), original);
        for (key, bad) in [
            ("symbol", json!("A.get")),
            ("fields", json!(["y", "x"])),
            ("offsets", json!([16])),
            ("parameter", json!("record")),
            ("profile", json!("wasm-scalar")),
            ("storage", json!("service_4_history")),
            ("child_offset", json!(4)),
            ("update", json!("service_2_answers")),
        ] {
            let mut changed = entry.clone();
            changed[key] = bad;
            assert!(render(&changed).is_err(), "{key}");
        }
    }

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
