//! Bounded structural readback and discovery over a stream of extracted
//! roots. Input rows are data. They can never establish a proof verdict.
use super::{form, prove, scope, sha, text, Result};
use hale_syntax::ast::{LocusMember, Stmt, TopDecl};
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::File,
    io::{BufRead, BufReader, BufWriter, Write},
    path::Path,
};

const TABLES: [&str; 3] = ["nodes", "contexts", "occurrences"];

// Each page is an ordinary Hale record. A handle always refers to the
// declaration table, never to a page. Validate the complete graph first.
fn read_back(row: &Value, limit: usize) -> Result<Value> {
    let mut header = row
        .as_object()
        .ok_or("expected an object")?
        .iter()
        .filter(|(k, _)| !TABLES.contains(&k.as_str()))
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect::<serde_json::Map<_, _>>();
    let mut tables = [Vec::new(), Vec::new(), Vec::new()];
    let mut index = 0;
    let mut result = None;
    loop {
        let mut more = false;
        for key in TABLES {
            let all = row[key].as_array().ok_or("missing kernel table")?;
            let end = all.len().min(index + limit);
            let slice = &all[index.min(end)..end];
            more |= end < all.len();
            header.insert(key.into(), Value::Array(slice.to_vec()));
        }
        let mut page = Value::Object(header);
        let mut defs = BTreeMap::new();
        let label = "KernelGraph_0";
        let data = form::render(&page, label, &mut defs)?;
        let mut src = String::from(form::IDS);
        for def in defs.values() {
            src.push_str(def);
        }
        src.push_str(&format!(
            "@sealed locus Theory_0 {{ fn graph() -> {label} {{ return {data}; }} }}\n"
        ));
        let program = hale_syntax::parse_source(&src)
            .map_err(|e| format!("kernel record parse failed: {e:?}"))?;
        let Some(TopDecl::Locus(l)) = program.items.last() else {
            return Err("missing record locus".into());
        };
        let [LocusMember::Fn(f)] = l.members.as_slice() else {
            return Err("missing record method".into());
        };
        let [Stmt::Return(Some(expr), _)] = f.body.stmts.as_slice() else {
            return Err("missing record value".into());
        };
        let mut decoded = form::recover(expr, label)?;
        if decoded != page {
            return Err("kernel record mismatch".into());
        }
        for (i, key) in TABLES.iter().enumerate() {
            let Value::Array(mut a) = decoded[*key].take() else {
                return Err("invalid record table".into());
            };
            tables[i].append(&mut a);
        }
        if result.is_none() {
            result = Some(decoded);
        }
        if !more {
            break;
        }
        index += limit;
        header = page
            .as_object_mut()
            .map(std::mem::take)
            .ok_or("expected record object")?;
    }
    let mut result = result.ok_or("missing graph")?;
    for (key, values) in TABLES.into_iter().zip(tables) {
        result[key] = Value::Array(values);
    }
    if &result != row {
        return Err("kernel table assembly mismatch".into());
    }
    Ok(result)
}

fn inspect(line: &str, names: &mut BTreeSet<String>) -> Result<Value> {
    let row: Value = serde_json::from_str(line).map_err(|e| e.to_string())?;
    let name = text(&row, "name")?;
    if row["schema"] != 1 || row["root"] != true || name.is_empty() || !names.insert(name.into()) {
        return Err("invalid or duplicate kernel root".into());
    }
    scope::validate(&row)?;
    let graph = read_back(&row, 4096)?;
    let mut record = json!({"name":name,"module":text(&row,"module")?,"kind":text(&row,"kind")?,
        "expression_sha256":sha(line.as_bytes()),"structural_roundtrip":true,
        "syntax_nodes":graph["syntax_nodes"],"occurrences":graph["occurrences"].as_array().map(Vec::len),
        "correspondence":"unchecked"});
    if let Some(e) = graph.get("kernel_error") {
        record["failure_stage"] = json!("annotation");
        record["reason"] = e.clone();
        record["representation"] = json!("syntax");
    } else {
        record["representation"] = json!("typed");
        if graph["kind"] == "theorem" {
            prove::survey(&graph, &mut record);
        }
    }
    Ok(record)
}

pub(in crate::verbs::ingest_lean) fn run(input: &Path, output: &Path) -> Result<()> {
    let io = |e: std::io::Error| e.to_string();
    let mut names = BTreeSet::new();
    let rows = BufReader::new(File::open(input).map_err(io)?);
    let mut writer = BufWriter::new(File::create_new(output).map_err(io)?);
    for (i, line) in rows.lines().enumerate() {
        let result = inspect(&line.map_err(io)?, &mut names)
            .map_err(|e| format!("kernel row {}: {e}", i + 1))?;
        writeln!(writer, "{result}").map_err(io)?;
    }
    if names.is_empty() {
        return Err("empty kernel input".into());
    }
    writer.flush().map_err(io)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn handles_survive_one_row_pages_and_errors_do_not_become_proofs() {
        let mut graph = json!({"schema":1,"root":true,"name":"t","module":"T","kind":"theorem",
            "type":1,"value":null,"syntax_nodes":2,"value_occurrence":null,"type_occurrence":null,
            "contexts":[],"occurrences":[],"rule_roots":[],"rule_occurrences":[],
            "kernel_error":"unknown domain",
            "nodes":[{"op":"const","name":"X","components":["X"],"levels":[]},{"op":"app","fn":0,"arg":0}]});
        assert_eq!(read_back(&graph, 1).unwrap(), graph);
        let mut names = BTreeSet::new();
        let r = inspect(&graph.to_string(), &mut names).unwrap();
        assert_eq!(r["representation"], "syntax");
        assert_eq!(r["failure_stage"], "annotation");
        assert_eq!(r["correspondence"], "unchecked");
        assert!(r.get("independent_proof").is_none());
        assert!(inspect(&graph.to_string(), &mut names).is_err());
        graph["nodes"][1]["arg"] = json!(2);
        assert!(inspect(&graph.to_string(), &mut BTreeSet::new()).is_err());
    }
}
