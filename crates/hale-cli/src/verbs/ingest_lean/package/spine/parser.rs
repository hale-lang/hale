//! A worker result is useful independently of whether the surrounding
//! frame has been linked. Recheck its exact domain and ordered targets
//! against the projected family and the checked invocation, not the CLI.
use super::*;
use serde_json::json;
use std::collections::BTreeSet;

pub(super) fn checks(m: &Value, ds: &BTreeMap<String, Decl>) -> Result<String, String> {
    let a = &m["artifact"];
    let mut tests = String::new();
    let mut seen = BTreeSet::new();
    for row in a["parser_results"].as_array().into_iter().flatten() {
        let n = ordinal(row)?;
        let root = theorem(row, "parser_execution")?;
        let fail = || format!("invalid parser worker for {root}");
        let index = |key: &str| row[key].as_u64().ok_or_else(fail);
        let (i, k, j, cell) = (
            index("function")?,
            index("input")?,
            index("output")?,
            index("cell")?,
        );
        let functions = rows(
            rows(m, "structural_projections")?
                .iter()
                .find(|p| p["ordinal"] == n)
                .ok_or_else(fail)?,
            "functions",
        )?;
        let mut frame = None;
        for t in rows(a, "byte_transfers")? {
            for site in t["source_calls"].as_array().into_iter().flatten() {
                for f in site["prepared"]["frames"].as_array().into_iter().flatten() {
                    if f["theorem"] == row["frame"]
                        && f["ordinal"] == n
                        && f.get("parser_call").is_some()
                        && f["writer"]["consumer"] == i
                    {
                        let owner = ordinal(t)?;
                        let member = t["function"].as_u64().ok_or_else(fail)?;
                        frame = Some(format!("Frame{n}_{owner}_{member}"));
                    }
                }
            }
        }
        let frame = frame.ok_or_else(fail)?;
        let eq = format!("HaleIR.Equations{n}");
        let ns = format!("Parser{n}_{i}");
        let proof = ds.get(root).ok_or_else(fail)?;
        let mut symbols = vec![];
        let mut unique = BTreeSet::new();
        let targets = rows(row, "targets")?;
        for target in targets {
            let f = target["function"].as_u64().ok_or_else(fail)?;
            let name = theorem(target, "symbol")?;
            if !unique.insert(f)
                || target != &json!({"function":f,"symbol":name})
                || !functions
                    .iter()
                    .any(|p| p["index"] == f && p["name"] == name)
            {
                return Err(fail());
            }
            symbols.push(lean_list(name.as_bytes()));
        }
        let domain = if targets.len() == 1 {
            "all"
        } else {
            "empty_first_or_short_second"
        };
        if root != format!("structural_parser_{n}_{i}")
            || !seen.insert((n, i))
            || !a["target"]
                .as_str()
                .is_some_and(|t| t.starts_with("wasm32"))
            || targets.first().is_none_or(|r| r["function"] != i)
            || cell > 1
            || k == j
            || row
                != &json!({"ordinal":n,"parser_execution":root,"frame":row["frame"],"function":i,
                "targets":targets,"domain":domain,"scope":"worker","input":k,"output":j,"cell":cell})
            || !proof
                .type_uses
                .contains("HaleWasm.Heap.Spine.ParserResult.Runs")
            || !proof.type_uses.contains(&format!("{eq}.f{i}"))
            || !proof
                .proof_uses
                .contains("HaleWasm.Heap.Spine.ParserResult.execute")
            || !proof.proof_uses.contains(&format!("{ns}.path0"))
        {
            return Err(fail());
        }
        let premise = if domain == "all" {
            String::new()
        } else {
            writeln!(
                tests,
                "
example : {ns}.Domain = fun (fuel tape : {eq}.D{k}) =>
  match tape with
  | .c{cell} _ (.c{cell} ..) => match fuel with
    | .c{cell} .. => False
    | _ => True
  | _ => True := rfl"
            )
            .unwrap();
            format!("{ns}.Domain fuel tape → ")
        };
        writeln!(tests,"
run_cmd Lean.Elab.Command.liftTermElabM do
  checkImage `{frame}.Input.image `{ns}.entry `HaleWasm.Heap.Spine.Entry.output [`{frame}.Pair.Output.image]
example : {ns}.Output.image = ({frame}.Input.image : {eq}.D{j} → HaleWasm.Heap.Image) := rfl
example : {ns}.group.root.entry = {ns}.entry := rfl
example : {ns}.entry.forwarded = 0 := rfl
example : {ns}.entry.input[{cell}]? = some [false,true] := rfl
example : {ns}.group.root.entry.name = {frame}.Invocation.site.parser := rfl
example : {ns}.group.root.entry.input = {frame}.Pair.entry.output := rfl
example : {ns}.group.root.second = some {frame}.Pair.entry.output := rfl
example : {ns}.group.targets.map (fun t => t.entry.name) = {} := rfl
example : ∀ fuel tape : {eq}.D{k}, {premise}HaleWasm.Heap.Spine.ParserResult.Runs
    artifactBytes {ns}.group ({frame}.Pair.Output.image fuel) ({frame}.Pair.Output.image tape)
    ({frame}.Input.image ({eq}.f{i} fuel tape)) := @{root}",lean_list(&symbols)).unwrap();
    }
    Ok(tests)
}
