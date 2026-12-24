//! Keep each service history attached to the receiver that produced it.
//! The folded union of declaration roots cannot distinguish a swap.
use super::{BTreeMap, Decl, Value};

fn services(m: &Value) -> impl Iterator<Item = &Value> {
    m["artifact"]["entries"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|entry| {
            matches!(
                entry["profile"].as_str(),
                Some("wasm-service" | "wasm-scalar" | "wasm-direct")
            ) || entry.get("method_step").is_some()
                || ["storage", "update", "invocation"]
                    .iter()
                    .any(|&k| entry[k].as_str().is_some_and(|s| s.starts_with("service_")))
        })
}

pub(super) fn statements(m: &Value) -> Result<String, String> {
    let mut text = String::new();
    for entry in services(m) {
        receiver(m, entry, &mut text)?;
    }
    Ok(text)
}

// A caller cursor locates the receiver, but not the words the method
// reads through it. Compare those positions in source order with the
// imported layout, including scalar and direct methods without a caller.
fn receiver(m: &Value, entry: &Value, text: &mut String) -> Result<(), String> {
    use std::fmt::Write;
    let profile = entry["profile"].as_str();
    let id = entry["function"].as_u64().ok_or("missing Wasm method")?;
    let source = m["method_projections"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|row| row["function"] == id)
        .ok_or_else(|| format!("missing projected Wasm method {id}"))?;
    // Function.display uses the import alias. Only Function.name is a
    // linker identity. For earlier packages the symbol is still checked
    // against the compiled reader below, never guessed from the alias.
    let name = entry["symbol"]
        .as_str()
        .ok_or("missing Wasm receiver name")?;
    if let Some(canonical) = source.get("canonical_method") {
        let (owner, method) = canonical
            .as_str()
            .and_then(|s| s.rsplit_once("::"))
            .ok_or("invalid canonical Wasm method")?;
        if name != format!("{owner}.{method}") {
            return Err(format!("mismatched Wasm receiver symbol {id}"));
        }
    }
    let offsets = entry["offsets"]
        .as_array()
        .ok_or("missing Wasm receiver offsets")?
        .iter()
        .map(|n| n.as_u64().ok_or("invalid Wasm receiver offset"))
        .collect::<Result<Vec<_>, _>>()?;
    if entry["abi"] != "hale-receiver"
        || entry["arity"] != 1
        || entry["fields"] != source["fields"]
        || source["fields"].as_array().map(Vec::len) != Some(offsets.len())
        || entry["storage"] != format!("service_{id}_history")
        || entry["update"] != format!("service_{id}_answers")
        || entry["invocation"] != format!("service_{id}_invoke")
        || entry["runtime"]["theorem"] != format!("service_{id}_runs")
        || entry
            .get("refinement")
            .is_some_and(|r| r != &format!("service_{id}_retry"))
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
    if entry.get("method_step").is_some() {
        let inputs = if record { "[] [(1,0)]" } else { "[1] []" };
        let cells = offsets
            .iter()
            .map(|n| {
                if child == 0 {
                    format!(".direct {n}")
                } else {
                    format!(".behind {child} {n}")
                }
            })
            .collect::<Vec<_>>()
            .join(", ");
        writeln!(
            text,
            "
example : HaleTrace.Answers .four 0 128 (HaleWasm.Trace.allocationTargets artifactBytes)
    [{cells}] {inputs} (HaleWasm.Trace.{reader} artifactBytes {symbol:?})
    hstate_{id} hreply_{id} := @handles_{id}"
        )
        .unwrap();
    }
    Ok(())
}

// A record keeps its new receipt pointers as well as all prior words.
// A scalar history keeps prior allocations and returns its word directly.
pub(super) fn histories(m: &Value, decls: &BTreeMap<String, Decl>) -> Result<(), String> {
    for entry in services(m) {
        let id = entry["function"].as_u64().ok_or("missing Wasm method")?;
        let root = format!("service_{id}_history");
        let history = decls
            .get(&root)
            .ok_or_else(|| format!("missing Wasm history {root}"))?;
        let record = entry["profile"] == "wasm-service";
        let attempts = if record {
            "HaleWasm.Trace.attempts"
        } else {
            "HaleWasm.Trace.Scalar.attempts"
        };
        if !history.type_uses.contains(attempts)
            || history.type_uses.contains("HaleWasm.Trace.Captured") != record
            || !history.type_uses.contains("HaleWasm.Trace.Caller.keeps")
            || !history
                .type_uses
                .contains(&format!("WasmService{id}.serviceTree"))
            || !history
                .type_uses
                .contains(&format!("WasmService{id}.locations"))
            || !history
                .proof_uses
                .contains(&format!("WasmService{id}.answered"))
        {
            return Err(format!("mismatched Wasm history for method {id}"));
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
        let m = json!({"method_projections":[{"function":3,"method":"dial::A::change","canonical_method":"A::change",
            "fields":["x","y"],"arguments":["value"],"reply_fields":null}]});
        let mut entry = json!({"function":3,"profile":"wasm-direct","abi":"hale-receiver",
            "fields":["x","y"],"arity":1,"symbol":"A.change","offsets":[16,8],"child_offset":null,
            "runtime":{"theorem":"service_3_runs"},"storage":"service_3_history","update":"service_3_answers","invocation":"service_3_invoke"});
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
            ("runtime", json!({"theorem":"service_4_runs"})),
            ("refinement", json!("service_4_retry")),
            ("child_offset", json!(4)),
            ("update", json!("service_2_answers")),
        ] {
            let mut changed = entry.clone();
            changed[key] = bad;
            assert!(render(&changed).is_err(), "{key}");
        }
    }
}
