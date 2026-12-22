//! Compiler proof requests over the typed graph, without word or index projection.
//! The request describes a term to try. Only replay may assign a verdict.
mod local;
use super::{scope, sha, text, Result};
use serde_json::{json, Value};
use std::{
    collections::BTreeSet,
    fs::File,
    io::{self, BufRead, BufReader, BufWriter, Write},
    path::Path,
};

fn io(e: io::Error) -> String {
    e.to_string()
}
fn id(v: &Value) -> Result<usize> {
    v.as_u64()
        .and_then(|n| n.try_into().ok())
        .ok_or("expected graph index".into())
}

fn plan(row: &Value) -> Result<Value> {
    let nodes = &row["nodes"];
    let uses = &row["occurrences"];
    let mut pos = id(&row["type_occurrence"])?;
    let mut telescope = vec![];
    let mut slots = vec![];
    loop {
        let step = &uses[pos];
        let node = &nodes[id(&step["expr"])?];
        let child = match text(node, "op")? {
            "forall" => {
                telescope.push(if step["proof_binder"] == true {
                    "hyp"
                } else {
                    "arg"
                });
                1
            }
            "let" => {
                telescope.push("let");
                2
            }
            _ => break,
        };
        slots.push(if step["proof_binder"] == true {
            Some(id(&step["children"][0])?)
        } else {
            None
        });
        pos = id(&step["children"][child])?;
    }
    // Retain the full application. In particular the type and universe of
    // the equality are arguments of the proof constructor, never erased.
    let conclusion = id(&uses[pos]["expr"])?;
    let mut head = conclusion;
    let mut args = vec![];
    while nodes[head]["op"] == "app" {
        args.push(id(&nodes[head]["arg"])?);
        head = id(&nodes[head]["fn"])?;
    }
    let h = &nodes[head];
    let equality = h["op"] == "const" && h["components"] == json!(["Eq"]) && args.len() == 3;
    let mut attempts = vec![];
    if equality {
        attempts.push(json!({"op":"refl"}));
    }
    let local = local::propose(row, &slots, pos)?;
    if let Ok(Some(step)) = &local {
        let proposal = local::encode(step);
        if !attempts.contains(&proposal) {
            attempts.push(proposal)
        }
    }
    Ok(
        json!({"telescope":telescope,"conclusion":conclusion,"local_exhausted":local.is_err(),
        "head":h.get("name").unwrap_or(&h["op"]),"equality":equality,"attempts":attempts}),
    )
}

fn request(mut row: Value, line: &str) -> Result<Value> {
    if row["schema"] != 1
        || row["root"] != true
        || !row["value"].is_null()
        || !row["value_occurrence"].is_null()
        || row["kind"] != "theorem"
    {
        return Err("expected a theorem statement without a value".into());
    }
    scope::validate(&row)?;
    let mut out = json!({"expression_sha256":sha(line.as_bytes())});
    if row.get("kernel_error").is_some() {
        out["refusal"] = json!("annotation");
    } else if row["unsafe"] != false || row["partial"] != false {
        out["refusal"] = json!("unsafe or partial");
    } else {
        out["plan"] = plan(&row)?;
    }
    // Inferred annotations guided the plan. Only the original statement
    // DAG, including symbolic levels, is needed to check the proposed term.
    let n = id(&row["syntax_nodes"])?;
    row["nodes"]
        .as_array_mut()
        .ok_or("expected kernel nodes")?
        .truncate(n);
    for key in [
        "name",
        "components",
        "module",
        "module_components",
        "level_params",
        "level_components",
        "nodes",
        "type",
        "lean_version",
        "lean_revision",
    ] {
        out[key] = row
            .get_mut(key)
            .ok_or_else(|| format!("missing {key}"))?
            .take();
    }
    Ok(out)
}

pub(in crate::verbs::ingest_lean) fn run(inputs: &[String], output: &Path) -> Result<()> {
    if inputs.is_empty() {
        return Err("expected kernel expression files".into());
    }
    let mut names = BTreeSet::new();
    let mut writer = BufWriter::new(File::create_new(output).map_err(io)?);
    let mut count = 0;
    for path in inputs {
        for (i, line) in BufReader::new(File::open(path).map_err(io)?)
            .lines()
            .enumerate()
        {
            let line = line.map_err(io)?;
            let row: Value = serde_json::from_str(&line).map_err(|e| e.to_string())?;
            let name = text(&row, "name")?;
            if name.is_empty() || !names.insert(name.to_string()) {
                return Err(format!("invalid or duplicate declaration {name}"));
            }
            if text(&row, "kind")? != "theorem" {
                continue;
            }
            let out = request(row, &line).map_err(|e| format!("{path} row {}: {e}", i + 1))?;
            writeln!(writer, "{out}").map_err(io)?;
            count += 1;
        }
    }
    if count == 0 {
        return Err("no theorem statements".into());
    }
    writer.flush().map_err(io)?;
    println!("planned {count} theorem statements");
    Ok(())
}
