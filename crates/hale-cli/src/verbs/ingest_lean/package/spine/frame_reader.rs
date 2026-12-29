//! Match each linked literal reader to the execution in the same
//! projection. Both of their types are checked independently.
use super::*;

const CHECK: &str = include_str!("../../../../../../../lean/Verification/CheckFrameReader.lean");

pub(super) fn check(
    tests: &mut String,
    a: &Value,
    ds: &BTreeMap<String, Decl>,
) -> Result<(), String> {
    let mut links = a["frame_readers"].as_array().into_iter().flatten();
    let mut calls = String::new();
    for parser in a["parser_results"].as_array().into_iter().flatten() {
        let Some(reader) = parser.get("reader") else {
            continue;
        };
        let worker = theorem(&reader["unit"]["final"], "parser_execution")?;
        let fail = || format!("invalid frame reader for {worker}");
        let frame = rows(a, "byte_transfers")?
            .iter()
            .flat_map(|t| t["source_calls"].as_array().into_iter().flatten())
            .flat_map(|s| s["prepared"]["frames"].as_array().into_iter().flatten())
            .find(|f| f["theorem"] == parser["frame"])
            .ok_or_else(fail)?;
        let Some(exec) = frame.pointer("/continuation/execution") else {
            continue;
        };
        let base = theorem(exec, "theorem")?;
        let link = links.next().ok_or_else(fail)?;
        let root = theorem(link, "frame_execution")?;
        let n = ordinal(parser)?;
        let group = format!("Parser{n}_{}", parser["function"]);
        let decl = ds.get(root).ok_or_else(fail)?;
        let run = frame["continuation"]["theorem"].as_str().ok_or_else(fail)?;
        if link != &serde_json::json!({"frame_execution":format!("{base}_final"), "worker":worker})
            || !decl.proof_uses.contains(worker)
            || !decl.proof_uses.contains(run)
            || !decl.type_uses.contains(&format!("{group}.Accepts"))
        {
            return Err(fail());
        }
        writeln!(
            calls,
            "  checkFrameReader `{base} `{group}.Domain `{worker} `{root}"
        )
        .unwrap();
    }
    if links.next().is_some() {
        return Err("unmatched frame reader".into());
    }
    if !calls.is_empty() {
        tests.push_str(CHECK);
        tests.push_str("\nrun_cmd Lean.Elab.Command.liftTermElabM do\n");
        tests.push_str(&calls);
    }
    Ok(())
}
