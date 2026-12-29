//! Return from a final recursive reader through the already checked
//! frame continuation. Both worker inputs are the caller's expansion.
//! The suffix predicate remains an explicit premise, even at zero room.
use super::*;
use replay::structural_term as term;
use serde_json::Value as Json;

pub(super) fn emit(out: &mut String, n: u32, ir: &Program, helpers: &mut Components) {
    for parser in helpers
        .parsers
        .iter()
        .filter(|p| p["ordinal"] == n && p.get("reader").is_some())
    {
        for transfer in &helpers.byte_transfers {
            let frames = transfer["source_calls"]
                .as_array()
                .into_iter()
                .flatten()
                .flat_map(|s| s["prepared"]["frames"].as_array().into_iter().flatten());
            for frame in frames.filter(|f| f["theorem"] == parser["frame"]) {
                let ns = format!("Frame{n}_{}_{}", transfer["ordinal"], transfer["function"]);
                if let Some(link) = specialize(out, ir, &ns, parser, frame) {
                    helpers.frame_readers.push(link);
                }
            }
        }
    }
}

fn specialize(
    out: &mut String,
    ir: &Program,
    ns: &str,
    parser: &Json,
    frame: &Json,
) -> Option<Json> {
    let exec = &frame["continuation"]["execution"];
    let name = format!("{}_final", exec["theorem"].as_str()?);
    let unit = &parser["reader"]["unit"];
    let worker = unit["final"]["parser_execution"].as_str()?;
    let n = parser["ordinal"].as_u64()?;
    let group = format!("Parser{n}_{}", parser["function"]);
    let reference = frame["reference"].as_u64()? as usize;
    let (bind, _) = caller::arguments(&ir.functions[reference].inputs);
    let mut data = Value::Slot(0);
    for stage in frame["parser_call"].as_array()? {
        let mut args = vec![data];
        for w in stage["words"].as_array()? {
            args.push(Value::Lit(w.as_i64()?));
        }
        data = Value::Apply(stage["function"].as_u64()? as usize, args);
    }
    let copy = term(&Value::Apply(
        frame["writer"]["function"].as_u64()? as usize,
        vec![data],
    ));

    // The final worker enters the reader at the start of the fold.
    // The suffix includes every word from that point, even if the
    // projected reader will consume a different number of words.
    let path = parser["prefixes"]
        .as_array()?
        .iter()
        .find(|p| p.get("fold").is_some())?;
    let fold = &path["fold"];
    let width = fold["start"].as_u64()?;
    let k = parser["input"].as_u64()?;
    let tag = parser["cell"].as_u64()?;
    let words = (0..width).map(|i| format!("w{i}")).collect::<Vec<_>>();
    let tape = words
        .iter()
        .rev()
        .fold("tail".to_owned(), |t, w| format!("(D{k}.c{tag} {w} {t})"));
    let mut params = format!("({} : BitVec 64) (tail : D{k})", words.join(" "));
    let mut args = format!("{} tail", words.join(" "));
    for (i, guard) in path["guards"].as_array()?.iter().enumerate() {
        let w = words.get(guard["word"].as_u64()? as usize)?;
        let op = if guard["equal"].as_bool()? {
            "="
        } else {
            "≠"
        };
        let lit = term(&Value::Lit(guard["value"].as_i64()?));
        write!(params, " (h{i} : {w} {op} {lit})").unwrap();
        write!(args, " h{i}").unwrap();
    }
    let count = term(&Value::Lit(unit["initial"].as_i64()?));
    let seed = term(&Value::Lit(fold["seed"].as_i64()?));
    writeln!(
        out,
        "
namespace {ns}.Return
open HaleWasm.Heap.Spine HaleIR.Equations{n}
theorem _root_.{name}{bind} {params}
    (ok : {group}.Accepts tail {count} {seed} w0)
    (matchesTape : {copy} = {tape}) :
    Continuation.Executes artifactBytes site parser (Pair.Input.image x0) x1
      (Output.image (f{reference} x0 x1)) := by
  have reply := {worker} {copy} {args} ok
  rw [← matchesTape] at reply
  exact run x0 x1 parser ⟨rfl, reply⟩
end {ns}.Return"
    )
    .unwrap();
    Some(json!({"frame_execution":name, "worker":worker}))
}
