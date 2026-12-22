//! A structural projection independent of both executable lowering and
//! mathematical discovery. Only selected declarations are unfolded.
mod form;
pub(super) mod prove;
mod scope;
pub(super) mod survey;

use super::{
    sha,
    tower::{Tower, Vertex},
    translate::symbol,
};
use hale_frontend::{
    frontend::LoadMode,
    snapshot::{Config, Snapshot},
    source::Overlay,
};
use hale_syntax::ast::{LocusMember, Stmt, TopDecl};
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, BTreeSet},
    fmt::Write,
    fs,
    path::{Path, PathBuf},
};

type Result<T> = std::result::Result<T, String>;

fn text<'a>(row: &'a Value, k: &str) -> Result<&'a str> {
    row[k]
        .as_str()
        .ok_or_else(|| format!("missing kernel field {k}"))
}

fn read(dump: &str, roots: &[String]) -> Result<Vec<Value>> {
    let mut rows = BTreeMap::new();
    for line in dump.lines() {
        let row: Value = serde_json::from_str(line).map_err(|e| e.to_string())?;
        let name = text(&row, "name")?.to_string();
        if row["schema"] != 1 || row["root"] != true || rows.contains_key(&name) {
            return Err(format!("unexpected kernel row for {name}"));
        }
        scope::validate(&row).map_err(|e| format!("{name}: {e}"))?;
        rows.insert(name, row);
    }
    if roots.len() != rows.len() || !rows.keys().eq(roots.iter().collect::<BTreeSet<_>>()) {
        return Err("compiled kernel selection mismatch".into());
    }
    Ok(rows.into_values().collect())
}

fn ownership(rows: &[Value]) -> Result<(Tower, Vec<Value>)> {
    // Structured Name components are the link key. A numeric component
    // is distinct from its spelling as a string. An unselected constant
    // is a reference at the horizon, never an axiom or a receiver call.
    let selected: BTreeMap<_, _> = rows
        .iter()
        .enumerate()
        .map(|(i, r)| (r["components"].to_string(), i))
        .collect();
    let mut vertices = vec![];
    let mut references = vec![];
    for r in rows {
        let mut v = Vertex::new(
            text(r, "module")?,
            text(r, "name")?,
            r["kind"] == "theorem",
            true,
            false,
        );
        let mut links = vec![];
        let syntax = r["syntax_nodes"].as_u64().ok_or("missing syntax prefix")? as usize;
        for (i, n) in r["nodes"]
            .as_array()
            .ok_or("missing node list")?
            .iter()
            .enumerate()
        {
            if n["op"] != "const" && n["op"] != "proj" {
                continue;
            }
            let target = selected.get(&n["components"].to_string()).copied();
            if i < syntax {
                if let Some(t) = target {
                    v.edges.insert(t);
                }
            }
            links.push(
                json!({"node":i,"name":n["name"],"components":n["components"],
                "annotation":i>=syntax,"declaration":target,"external":target.is_none()}),
            );
        }
        references.push(json!(links));
        vertices.push(v);
    }
    Ok((Tower::new(&vertices), references))
}

fn source(rows: &[Value], tower: &Tower, methods: &[String]) -> Result<String> {
    let mut types = BTreeMap::new();
    let mut bodies = vec![];
    let mut graph_types = vec![];
    for (i, row) in rows.iter().enumerate() {
        let label = format!("KernelGraph_{i}");
        let data = form::render(row, &label, &mut types)?;
        graph_types.push(types.remove(&label).ok_or("missing kernel record")?);
        bodies.push(format!(
            "fn {}() -> {label} {{ return {data}; }}\n",
            methods[i]
        ));
    }
    let mut src = String::from(
        "// Structural Lean expressions. Indices refer to data within one declaration.\n",
    );
    src.push_str(form::IDS);
    for ty in types.values().chain(&graph_types) {
        src.push_str(ty);
    }
    let mut roots = (0..tower.loci.len()).collect::<BTreeSet<_>>();
    for (i, locus) in tower.loci.iter().enumerate() {
        writeln!(src, "@sealed locus {} {{", locus.symbol).unwrap();
        tower.params(i, &mut src);
        for child in &locus.callees {
            roots.remove(child);
        }
        for &m in &locus.members {
            src.push_str(&bodies[m]);
        }
        src.push_str("}\n");
    }
    tower.law(&mut src, false);
    src.push_str("main locus LeanKernel {\nparams {\n");
    for &i in &roots {
        let name = &tower.loci[i].symbol;
        writeln!(src, "root_theory_{i}: {name} = {name} {{ }};").unwrap();
    }
    src.push_str("}\nclaims { adopt ProofLaw; }\n}\nfn main() {\n");
    tower.assemble(&mut src, "LeanKernel", &roots);
    src.push_str("let _ = tower;\n}\n");
    hale_syntax::fmt::format_source(&src).map_err(|e| format!("cannot format kernel data: {e:?}"))
}

fn recover(src: &str, rows: &[Value], tower: &Tower, methods: &[String]) -> Result<Vec<Value>> {
    let entry = PathBuf::from("/hale-kernel/main.hl");
    let buffers = BTreeMap::from([(entry.clone(), src.to_string())]);
    let snapshot = Snapshot::load(
        &entry,
        LoadMode::WholeSeed,
        &Overlay::new(&buffers),
        Config::check(true, false),
    )
    .map_err(|_| "cannot load kernel graph")?
    .settled();
    snapshot
        .demand_model()
        .map_err(|e| format!("invalid kernel application: {e:?}"))?;
    let mut members = BTreeMap::new();
    for item in &snapshot.program().ok_or("missing kernel program")?.items {
        if let TopDecl::Locus(l) = item {
            for member in &l.members {
                if let LocusMember::Fn(f) = member {
                    members.insert((&l.name.name, &f.name.name), f);
                }
            }
        }
    }
    let mut recovered = vec![];
    for (i, row) in rows.iter().enumerate() {
        let owner = &tower.loci[tower.owners[i]].symbol;
        let method = &methods[i];
        let f = members
            .remove(&(owner, method))
            .ok_or_else(|| format!("missing {owner}::{method}"))?;
        let [Stmt::Return(Some(value), _)] = f.body.stmts.as_slice() else {
            return Err(format!("expected a record in {method}"));
        };
        let read = form::recover(value, &format!("KernelGraph_{i}"))?;
        if read != *row || !f.params.is_empty() || f.body.tail.is_some() {
            return Err(format!("kernel projection mismatch in {method}"));
        }
        recovered.push(read);
    }
    if !members.is_empty() {
        return Err("unexpected kernel member".into());
    }
    Ok(recovered)
}

pub(super) fn project(
    module: &str,
    roots: &[String],
    dir: &Path,
    dump: &str,
    prove: bool,
) -> Result<()> {
    let rows = read(dump, roots)?;
    let (tower, links) = ownership(&rows)?;
    let methods = rows
        .iter()
        .map(|r| text(r, "name").map(symbol))
        .collect::<Result<Vec<_>>>()?;
    let src = source(&rows, &tower, &methods)?;
    let recovered = recover(&src, &rows, &tower, &methods)?;
    let mut declarations = vec![];
    let mut typed = 0;
    for (i, row) in recovered.iter().enumerate() {
        let owner = &tower.loci[tower.owners[i]];
        let has_types = row.get("kernel_error").is_none();
        typed += usize::from(has_types);
        let mut record = json!({
            "name":row["name"],"components":row["components"],"module":row["module"],
            "kind":row["kind"],"root":true,"method":methods[i],"symbol":methods[i],
            "record":format!("KernelGraph_{i}"),"locus":owner.symbol,"layer":owner.layer,
            "references":links[i],"syntax_nodes":row["syntax_nodes"],
            "occurrences":row["occurrences"].as_array().map(Vec::len),
            "status":if has_types {"typed"} else {"syntax"}
        });
        if !has_types {
            record["kernel_error"] = row["kernel_error"].clone();
        }
        declarations.push(record);
    }
    let mut report = json!({
        "schema":1,"mode":"kernel","module":module,"roots":roots.len(),"typed_roots":typed,
        "proof_reconstructed":false,"structural_roundtrip":true,"expressions_sha256":sha(dump.as_bytes()),
        "hale_sha256":sha(src.as_bytes()),"loci":tower.coverage(&methods),"declarations":declarations
    });
    fs::write(dir.join("main.hl"), src).map_err(|e| e.to_string())?;
    let coverage = dir.join("coverage.json");
    if prove {
        // Keep the checked structural result even if the separate candidate
        // compiler or source comparison is unavailable. Never publish partial
        // proof results as a successful run.
        report["index_proofs"] = json!({"status":"incomplete"});
        fs::write(&coverage, format!("{report:#}\n")).map_err(|e| e.to_string())?;
        prove::run(module, dir, &recovered, &mut report)?;
    }
    fs::write(coverage, format!("{report:#}\n")).map_err(|e| e.to_string())?;
    println!(
        "{}/{} kernel graphs typed, {} preserved as syntax",
        typed,
        roots.len(),
        roots.len() - typed
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frontend_readback_rejects_well_typed_but_different_indices() {
        // A declaration with closed syntax and its next universe.
        let rows = vec![json!({
            "name":"Nat","module":"Init.Prelude","kind":"inductive","components":["Nat"],
            "type":0,"value":null,"syntax_nodes":1,"type_occurrence":0,"value_occurrence":null,
            "nodes":[{"op":"sort","level":{"op":"succ","arg":{"op":"zero"}}},
                {"op":"sort","level":{"op":"succ","arg":{"op":"succ","arg":{"op":"zero"}}}}],
            "contexts":[],"occurrences":[{"expr":0,"context":0,"type":1,"children":[]}],
            "rule_roots":[],"rule_occurrences":[]
        })];
        let methods = vec![symbol("Nat")];
        let (tower, _) = ownership(&rows).unwrap();
        let src = source(&rows, &tower, &methods).unwrap();
        assert_eq!(recover(&src, &rows, &tower, &methods).unwrap(), rows);
        let tampered = src.replacen("inferred: ExprId(1)", "inferred: ExprId(0)", 1);
        assert_ne!(tampered, src);
        let err = recover(&tampered, &rows, &tower, &methods).unwrap_err();
        assert!(err.contains("kernel projection mismatch"), "{err}");
    }
}
