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
                    let mut proof = String::new();
                    if let Some(result) = specialize(&mut proof, ir, &ns, n, parser, frame) {
                        out.push_str(&proof);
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
    let result = format!(
        "Continuation.Executes artifactBytes site parser (Pair.Input.image x0) x1
      (Output.image (f{reference} x0 x1))"
    );
    writeln!(
        out,
        "
namespace {ns}.Return
open HaleWasm.Heap.Spine HaleIR.Equations{n}
def parser : Continuation.Parser := fun b e x y z =>
  e = {group}.group.root.entry ∧ ParserResult.Runs b {group}.group x y z

theorem _root_.{root}{bind}{domain} :
    {result} :=
  run x0 x1 parser ⟨rfl, {worker} {copy} {copy}{proof}⟩"
    )
    .unwrap();
    let mut row = json!({"theorem":root,"worker":worker,"domain":parser["domain"]});
    let mut prefixes = Vec::new();
    for (i, path) in parser["prefixes"]
        .as_array()
        .into_iter()
        .flatten()
        .enumerate()
    {
        // A closed parser tape may be shorter than a single expansion.
        // Keep only guarded lookahead with an arbitrary remaining tail.
        if path["closed"] != false || path["guards"].as_array()?.is_empty() {
            continue;
        }
        let name = format!("{root}_prefix{i}");
        let prefix = path["parser_execution"].as_str()?;
        let (params, tape, args) = arguments(parser, path)?;
        writeln!(
            out,
            "
theorem _root_.{name}{bind} {params}
    (matchesTape : {copy} = {tape}) :
    {result} := by
  have reply := {prefix} {copy} {args}
  rw [← matchesTape] at reply
  exact run x0 x1 parser ⟨rfl, reply⟩"
        )
        .unwrap();
        prefixes.push(json!({"theorem":name,"worker":prefix}));
    }
    if !prefixes.is_empty() {
        row["prefixes"] = json!(prefixes);
    }
    if let Some(paths) = bytes::emit(out, ir, parser, frame, &root) {
        row["source_bytes"] = paths;
    }
    writeln!(out, "end {ns}.Return").unwrap();
    Some(row)
}

// Propose the worker arguments in declaration order. Ingestion derives
// the required binders independently from the checked worker type.
fn arguments(parser: &Json, path: &Json) -> Option<(String, String, String)> {
    let k = parser["input"].as_u64()?;
    let tag = parser["cell"].as_u64()?;
    let count = path["cells"].as_u64()? as usize;
    let words = (0..count).map(|i| format!("w{i}")).collect::<Vec<_>>();
    let tape = words
        .iter()
        .rev()
        .fold("tail".to_owned(), |t, w| format!("(D{k}.c{tag} {w} {t})"));
    let mut params = format!("({} : BitVec 64) (tail : D{k})", words.join(" "));
    let mut args = format!("{} tail", words.join(" "));
    let lit = |x: &Json| x.as_i64().map(|v| term(&Value::Lit(v)));
    for (i, guard) in path["guards"].as_array()?.iter().enumerate() {
        let w = words.get(guard["word"].as_u64()? as usize)?;
        let op = if guard["equal"].as_bool()? {
            "="
        } else {
            "≠"
        };
        write!(params, " (h{i} : {w} {op} {})", lit(&guard["value"])?).unwrap();
        write!(args, " h{i}").unwrap();
    }
    if let Some(fold) = path.get("fold") {
        let mut acc = lit(&fold["seed"])?;
        let scale = lit(&fold["scale"])?;
        for w in words.get(fold["start"].as_u64()? as usize..)? {
            acc = format!("(({acc} * {scale}) + {w})");
        }
        write!(params, " (selected : {acc} = {})", lit(&fold["value"])?).unwrap();
        args.push_str(" selected");
    }
    Some((params, tape, args))
}
