//! A worker result is useful independently of whether the surrounding
//! frame has been linked. Recheck its exact domain and ordered targets
//! against the projected family and the checked invocation, not the CLI.
mod blocks;
mod reader;
use super::*;
use serde_json::json;
use std::collections::BTreeSet;

pub(super) fn domain(targets: usize) -> &'static str {
    if targets == 1 {
        "all"
    } else {
        "empty_first_or_short_second"
    }
}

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
        let domain = domain(targets.len());
        let mut expected = json!({"ordinal":n,"parser_execution":root,"frame":row["frame"],"function":i,
                "targets":targets,"domain":domain,"scope":"worker","input":k,"output":j,"cell":cell});
        if row.get("prefixes").is_some() {
            let routes = rows(row, "prefixes")?;
            if domain == "all" || routes.is_empty() || cell > 1 {
                return Err(fail());
            }
            for (num, path) in routes.iter().enumerate() {
                let name = theorem(path, "parser_execution")?;
                let decl = ds.get(name).ok_or_else(fail)?;
                if name != format!("{root}_prefix{num}")
                    || !decl
                        .type_uses
                        .contains("HaleWasm.Heap.Spine.ParserResult.Runs")
                    || !decl.type_uses.contains(&format!("{eq}.f{i}"))
                    || !decl
                        .proof_uses
                        .contains("HaleWasm.Heap.Spine.ParserResult.executePrefix")
                    || !decl.proof_uses.contains(root)
                {
                    return Err(fail());
                }
                if path.get("fold").is_some()
                    && ["advance", "suffixRun"]
                        .iter()
                        .any(|part| !decl.proof_uses.contains(&format!("{ns}.{part}")))
                {
                    return Err(fail());
                }
                let (bind, tape) = prefix_domain(path, name, &eq, k, cell)?;
                writeln!(
                    tests,
                    "
example : ∀ (fuel : {eq}.D{k}) {bind}, HaleWasm.Heap.Spine.ParserResult.Runs
    artifactBytes {ns}.group ({frame}.Pair.Output.image fuel) ({frame}.Pair.Output.image {tape})
    ({frame}.Input.image ({eq}.f{i} fuel {tape})) := @{name}"
                )
                .unwrap();
            }
            expected["prefixes"] = json!(routes);
        }
        if let Some(detail) = row.get("reader") {
            reader::check(row, &frame, ds, &mut tests)?;
            expected["reader"] = detail.clone();
            if let Some(blocks) = row.get("blocks") {
                blocks::check(row, &frame, ds, &mut tests)?;
                expected["blocks"] = blocks.clone();
            }
        }
        if root != format!("structural_parser_{n}_{i}")
            || !seen.insert((n, i))
            || !a["target"]
                .as_str()
                .is_some_and(|t| t.starts_with("wasm32"))
            || targets.first().is_none_or(|r| r["function"] != i)
            || cell > 1
            || k == j
            || row != &expected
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

// Rebuild the quantified input from the manifest. The imported theorem
// must have precisely this spine, these guards and this word recurrence.
fn prefix_domain(
    path: &Value,
    name: &str,
    eq: &str,
    k: u64,
    cell: u64,
) -> Result<(String, String), String> {
    let fail = || format!("invalid parser prefix for {name}");
    let count = path["cells"]
        .as_u64()
        .filter(|v| (2..=16).contains(v))
        .ok_or_else(fail)?;
    let closed = path["closed"].as_bool().ok_or_else(fail)?;
    let guards = rows(path, "guards")?;
    if guards.len() > count as usize {
        return Err(fail());
    }
    let mut descriptor = json!({"parser_execution":name,"scope":"worker","cells":count,
                    "closed":closed,"guards":guards});
    let words = (0..count)
        .map(|v| format!("w{v}"))
        .collect::<Vec<_>>()
        .join(" ");
    let mut bind = format!("({words} : BitVec 64)");
    let mut tape = if closed {
        format!("{eq}.D{k}.c{}", 1 - cell)
    } else {
        write!(bind, " (tail : {eq}.D{k})").unwrap();
        "tail".to_owned()
    };
    for j in (0..count).rev() {
        tape = format!("({eq}.D{k}.c{cell} w{j} {tape})");
    }
    for g in guards {
        let w = g["word"].as_u64().filter(|v| *v < count).ok_or_else(fail)?;
        let equal = g["equal"].as_bool().ok_or_else(fail)?;
        let value = g["value"].as_i64().ok_or_else(fail)?;
        if g != &json!({"word":w,"equal":equal,"value":value}) {
            return Err(fail());
        }
        let op = if equal { "=" } else { "≠" };
        write!(bind, " (_ : w{w} {op} {}#64)", value as u64).unwrap();
    }
    if let Some(fold) = path.get("fold") {
        let start = fold["start"]
            .as_u64()
            .filter(|&s| s >= 2 && s < count)
            .ok_or_else(fail)?;
        let seed = fold["seed"].as_i64().ok_or_else(fail)?;
        let scale = fold["scale"].as_i64().ok_or_else(fail)?;
        let value = fold["value"].as_i64().ok_or_else(fail)?;
        if closed {
            return Err(fail());
        }
        let mut accumulator = format!("{}#64", seed as u64);
        for i in start..count {
            accumulator = format!("(({accumulator} * {}#64) + w{i})", scale as u64);
        }
        write!(bind, " (_ : {accumulator} = {}#64)", value as u64).unwrap();
        descriptor["fold"] = json!({"start":start,"scale":scale,"seed":seed,"value":value});
    }
    if &descriptor != path {
        return Err(fail());
    }
    Ok((bind, tape))
}
