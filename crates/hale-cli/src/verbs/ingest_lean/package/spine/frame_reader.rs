//! Match each linked reader to the execution in the same
//! projection. Both of their types are checked independently.
use super::*;

const CHECK: &str = include_str!("../../../../../../../lean/Verification/CheckFrameReader.lean");

// Validate the declared links before launching Lake. Each expected link
// also specifies the dependencies we must find in the imported proof.
struct Edge {
    root: String,
    uses: [String; 2],
    domain: Option<String>,
}

fn requirements(a: &Value) -> Result<(Vec<Edge>, String), String> {
    let mut edges = Vec::new();
    let mut links = a["frame_readers"].as_array().into_iter().flatten();
    let mut calls = String::new();
    for parser in a["parser_results"].as_array().into_iter().flatten() {
        let execution = theorem(parser, "parser_execution")?;
        let targets = rows(parser, "targets")?;
        if parser["domain"] != parser::domain(targets.len()) {
            return Err(format!("invalid parser worker for {execution}"));
        }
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
            // A block has three different callees in addition to its outer worker.
            let join = blocks["join"].as_u64().ok_or_else(fail)?;
            let outer = parser["function"].as_u64().ok_or_else(fail)?;
            if [outer, unit, suffix, join]
                .into_iter()
                .collect::<std::collections::BTreeSet<_>>()
                .len()
                != 4
            {
                return Err(format!("invalid block continuation for {execution}"));
            }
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
        if exec["worker"] != execution || exec["domain"] != parser["domain"] {
            return Err(format!(
                "invalid linked frame for {}",
                theorem(frame, "theorem")?
            ));
        }
        let base = theorem(exec, "theorem")?;
        let link = links.next().ok_or_else(fail)?;
        let root = theorem(link, "frame_execution")?;
        let run = frame["continuation"]["theorem"].as_str().ok_or_else(fail)?;
        if link != &serde_json::json!({"frame_execution":format!("{base}_final"), "worker":worker})
        {
            return Err(fail());
        }
        edges.push(Edge {
            root: root.to_owned(),
            uses: [worker.to_owned(), run.to_owned()],
            domain: Some(format!("{group}.Accepts")),
        });
        writeln!(
            calls,
            "  checkFrameReader `{base} `{group}.Domain `{worker} `{root}"
        )
        .unwrap();
        if let Some(blocks) = parser.get("blocks") {
            let item = links.next().ok_or_else(fail)?;
            let name = format!("{base}_blocks");
            let result = theorem(blocks, "parser_execution")?;
            if item != &serde_json::json!({"frame_execution":name,"worker":result}) {
                return Err(fail());
            }
            edges.push(Edge {
                root: name.clone(),
                uses: [result.to_owned(), run.to_owned()],
                domain: Some(format!("{group}.Blocks")),
            });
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
                if link
                    != &serde_json::json!({"frame_execution":result,"caller":name,"source":source})
                {
                    return Err(fail());
                }
                edges.push(Edge {
                    root: result.clone(),
                    uses: [source.to_owned(), name.clone()],
                    domain: None,
                });
                writeln!(calls, "  checkStreamCaller `{source} `{name} `{result}").unwrap();
            }
        }
    }
    if links.next().is_some() {
        return Err("unmatched frame reader".into());
    }
    Ok((edges, calls))
}

pub(in super::super) fn inventory(a: &Value) -> Result<(), String> {
    requirements(a).map(|_| ())
}

pub(super) fn check(
    tests: &mut String,
    a: &Value,
    ds: &BTreeMap<String, Decl>,
) -> Result<(), String> {
    let (edges, calls) = requirements(a)?;
    for edge in edges {
        let fail = || format!("invalid frame reader for {}", edge.root);
        let decl = ds.get(&edge.root).ok_or_else(fail)?;
        if !edge.uses.iter().all(|name| decl.proof_uses.contains(name))
            || edge
                .domain
                .is_some_and(|name| !decl.type_uses.contains(&name))
        {
            return Err(fail());
        }
    }
    if !calls.is_empty() {
        tests.push_str(CHECK);
        tests.push_str("\nrun_cmd Lean.Elab.Command.liftTermElabM do\n");
        tests.push_str(&calls);
    }
    Ok(())
}
