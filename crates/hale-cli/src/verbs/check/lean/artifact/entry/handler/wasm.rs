//! Instantiation of the method obligation on the very same tree as
//! the Wasm service proof. The second local is either the argument
//! itself or the address of its first (and only) word.
use super::*;

pub(super) fn emit(
    handlers: &[Handler],
    model: &ApplicationModel,
    text: &mut String,
    entries: &mut [serde_json::Value],
) -> Vec<serde_json::Value> {
    let mut rows = Vec::new();
    for h in handlers {
        let id = h.id;
        let f = &model.entities.functions[id];
        let open =
            |why: &str| json!({"function":id,"method":f.display,"status":"open","reason":why});
        let p = match &h.plan {
            Ok(p) => p,
            Err(why) => {
                rows.push(open(why));
                continue;
            }
        };
        let Some(entry) = entries
            .iter_mut()
            .find(|e| e["function"] == id && e["invocation"] == format!("service_{id}_invoke"))
        else {
            rows.push(open("no linked Wasm service entry"));
            continue;
        };
        if !matches!(
            (entry["parameter"].as_str(), p.inputs.as_slice(), p.out),
            (Some("word"), [Input::Register(0)], Out::Word)
                | (Some("record"), [Input::Given(0, 0)], Out::Record)
        ) {
            rows.push(open(
                "the service and method require different request or reply layouts",
            ));
            continue;
        }
        if !text.contains(REPLY) {
            text.push_str(REPLY);
            text.push_str(
                "
def wasmMethodCalls : List Int :=
  let rt := HaleWasm.Trace.runtime artifactBytes
  [rt.query, rt.set, rt.create, rt.release, rt.contains]
",
            );
        }
        let symbol = f.name.replace("::", ".");
        prove(
            text,
            id,
            &symbol,
            p,
            Decoded {
                tree: format!("def htree_{id} : HaleTrace.Tree := WasmService{id}.serviceTree"),
                width: ".four",
                receiver: 0,
                stack: 128,
                registers: &[1],
                calls_l: "wasmMethodCalls".into(),
                allocs_l: "(HaleWasm.Trace.allocationTargets artifactBytes)".into(),
            },
        );
        let mut row = json!({"function":id,"method":f.display,"status":"linked",
            "theorem":format!("handles_{id}"),"reply":true,
            "model":format!("method_{id}"),"run":format!("hrun_{id}"),
            "cells":p.cells.iter().map(|c| c.json()).collect::<Vec<_>>(),
            "pointer_bytes":4,"tree": format!("WasmService{id}.serviceTree"),
            "requires":"HaleTrace.Sep and Apart for the receiver and supplied words, Lives for framed runtime effects and fresh allocations"});
        entry["method_step"] = row["theorem"].clone();
        if p.law.is_some() {
            entry["repetition"] = json!(format!("repeats_{id}"));
            row["repetition"] = entry["repetition"].clone();
        }
        rows.push(row);
    }
    rows
}
