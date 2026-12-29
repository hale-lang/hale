//! Match each linked reader to the execution in the same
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
        let n = ordinal(parser)?;
        let group = format!("Parser{n}_{}", parser["function"]);
        if let Some(blocks) = parser.get("blocks") {
            let reader = reader.get("tokens").unwrap_or(reader);
            let last = theorem(&reader["unit"]["final"], "parser_execution")?;
            let suffix = blocks["suffix"].as_u64().ok_or_else(fail)?;
            let unit = blocks["unit"].as_u64().ok_or_else(fail)?;
            let mut stops = Vec::new();
            for (i, path) in rows(parser, "prefixes")?.iter().enumerate() {
                if path.get("fold").is_none() {
                    let prefix = theorem(path, "parser_execution")?;
                    stops.push(format!("(`stop{i}, `{prefix})"));
                }
            }
            writeln!(calls, "  checkBlocks `{group}.Blocks `{last} `HaleIR.Equations{n}.f{suffix} `HaleIR.Equations{n}.f{unit} [{}]", stops.join(", ")).unwrap();
        }
        let Some(exec) = frame.pointer("/continuation/execution") else {
            continue;
        };
        let base = theorem(exec, "theorem")?;
        let link = links.next().ok_or_else(fail)?;
        let root = theorem(link, "frame_execution")?;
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
        if let Some(blocks) = parser.get("blocks") {
            let item = links.next().ok_or_else(fail)?;
            let name = format!("{base}_blocks");
            let result = theorem(blocks, "parser_execution")?;
            let decl = ds.get(&name).ok_or_else(fail)?;
            if item != &serde_json::json!({"frame_execution":name,"worker":result})
                || !decl.proof_uses.contains(result)
                || !decl.proof_uses.contains(run)
                || !decl.type_uses.contains(&format!("{group}.Blocks"))
            {
                return Err(fail());
            }
            writeln!(
                calls,
                "  checkBlocksCaller `{base} `{group}.Domain `{group}.Blocks `{name}"
            )
            .unwrap();
            for source in exec["source_bytes"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
            {
                let Some(prefix) = source.strip_suffix("_tokens") else {
                    continue;
                };
                let result = format!("{prefix}_stream");
                let link = links.next().ok_or_else(fail)?;
                let proof = ds.get(&result).ok_or_else(fail)?;
                if link
                    != &serde_json::json!({"frame_execution":result,"caller":name,"source":source})
                    || !proof.proof_uses.contains(source)
                    || !proof.proof_uses.contains(&name)
                {
                    return Err(fail());
                }
                writeln!(calls, "  checkStreamCaller `{source} `{name} `{result}").unwrap();
            }
        }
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
