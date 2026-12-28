//! Discharge the exact paired-parser premise where a checked worker
//! exists. A restricted worker leaves the same restriction on the caller.
use super::*;

pub(in super::super) fn emit(out: &mut String, n: u32, ir: &Program, helpers: &mut Components) {
    for parser in helpers.parsers.iter().filter(|p| p["ordinal"] == n) {
        for transfer in &mut helpers.byte_transfers {
            let owner = &transfer["ordinal"];
            let member = &transfer["function"];
            let ns = format!("Frame{n}_{owner}_{member}");
            let Some(sites) = transfer
                .get_mut("source_calls")
                .and_then(Json::as_array_mut)
            else {
                continue;
            };
            for site in sites {
                let Some(frames) = site
                    .pointer_mut("/prepared/frames")
                    .and_then(Json::as_array_mut)
                else {
                    continue;
                };
                for frame in frames {
                    if frame["theorem"] != parser["frame"] || frame.get("continuation").is_none() {
                        continue;
                    }
                    if let Some(result) = specialize(out, ir, &ns, n, parser, frame) {
                        frame["continuation"]["execution"] = result;
                        if parser["domain"] == "all" {
                            frame["open"] = json!(["input_mapping", "output_stores"]);
                        }
                    }
                }
            }
        }
    }
}

fn specialize(
    out: &mut String,
    ir: &Program,
    ns: &str,
    n: u32,
    parser: &Json,
    frame: &Json,
) -> Option<Json> {
    let reference = frame["reference"].as_u64()? as usize;
    let (bind, _) = caller::arguments(&ir.functions[reference].inputs);
    let worker = parser["parser_execution"].as_str()?;
    let group = format!("Parser{n}_{}", parser["function"]);
    let root = format!("{}_executed", frame["theorem"].as_str()?);
    // Reapply each strict preparation to the caller input. Both the
    // caller theorem and the importer check this proposed argument.
    let mut data = Value::Slot(0);
    for stage in frame["parser_call"].as_array()? {
        let mut args = vec![data];
        for word in stage["words"].as_array()? {
            args.push(Value::Lit(word.as_i64()?));
        }
        data = Value::Apply(stage["function"].as_u64()? as usize, args);
    }
    let copy = term(&Value::Apply(
        frame["writer"]["function"].as_u64()? as usize,
        vec![data],
    ));
    let (domain, proof) = match parser["domain"].as_str()? {
        "all" => (String::new(), ""),
        "empty_first_or_short_second" => {
            (format!("\n    (ok : {group}.Domain {copy} {copy})"), " ok")
        }
        _ => return None,
    };
    writeln!(
        out,
        "
namespace {ns}.Return
open HaleWasm.Heap.Spine HaleIR.Equations{n}
def parser : Continuation.Parser := fun b e x y z =>
  e = {group}.group.root.entry ∧ ParserResult.Runs b {group}.group x y z

theorem _root_.{root}{bind}{domain} :
    Continuation.Executes artifactBytes site parser (Pair.Input.image x0) x1
      (Output.image (f{reference} x0 x1)) :=
  run x0 x1 parser ⟨rfl, {worker} {copy} {copy}{proof}⟩
end {ns}.Return"
    )
    .unwrap();
    Some(json!({"theorem":root,"worker":worker,"domain":parser["domain"]}))
}
