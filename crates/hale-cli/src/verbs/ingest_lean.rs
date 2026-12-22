//! Translate compiled declarations or audit a theorem's dependency cone. Keep
//! statement and proof edges separate and expose unresolved references
//! to the same reachability checker as every other effect.
mod lower;
mod package;
mod roundtrip;
mod translate;
use super::check::lean::lake;
use serde::Deserialize;
use serde_json::json;
use std::{
    collections::{BTreeMap, BTreeSet},
    fmt::Write,
    fs, io,
    path::Path,
    process::{Command, ExitCode},
};

pub(crate) const USAGE: &str =
    "hale ingest-lean [--fold-imports] (--module MODULE | FILE.jsonl) THEOREM -o NEW_DIRECTORY
hale ingest-lean [--fold-imports] --package DIR [--artifact FILE] -o NEW_DIRECTORY
hale ingest-lean --translate --module MODULE ROOT [ROOT ...] -o NEW_DIRECTORY
hale ingest-lean --check-translation DIR --module MODULE ROOT [ROOT ...]
  --translate checks word functions and claims against a trusted compiled module.
  --check-translation regenerates the selection and compares all six files.
  --package builds a trusted emitted Lake package and follows every manifest theorem.
  --artifact also checks the linked file digest against that package.
  --fold-imports groups foreign declarations by top-level module and unions all edges and effects.
  --module reads a built, trusted Lake project in the current directory.
  FILE.jsonl reads Lean declarations without executing Lean.
  Audit modes emit main.hl, the input dump and coverage.json. Run hale verify on
  main.hl to check dependency claims. A dump does not certify a theorem.\n";

const DUMP: &str = include_str!("../../../../lean/Verification/Dump.lean");
const EFFECTS: [&str; 5] = ["sorry", "custom_axiom", "native_decide", "unsafe", "hole"];

#[derive(Deserialize)]
struct Decl {
    name: String,
    module: String,
    kind: String,
    signature: String,
    body_bytes: Option<usize>,
    body_present: Option<bool>,
    sorry: bool,
    #[serde(rename = "unsafe")]
    is_unsafe: bool,
    native_decide: bool,
    type_uses: BTreeSet<String>,
    proof_uses: BTreeSet<String>,
    extraction: Option<String>,
}

fn flags(name: &str, d: Option<&Decl>) -> Vec<&'static str> {
    let mut tags = vec![];
    if name == "sorryAx" || d.is_some_and(|r| r.sorry) {
        tags.push("sorry");
    }
    // Current Lean creates an axiom for each native evaluation. Older
    // versions refer to the named reduction primitives directly.
    let native_name = matches!(
        name,
        "Lean.ofReduceBool" | "Lean.ofReduceNat" | "ofReduceBool" | "ofReduceNat"
    ) || (name.split('.').any(|part| part == "_native")
        && name
            .rsplit('.')
            .next()
            .is_some_and(|last| last.starts_with("ax_")));
    if d.is_some_and(|r| r.native_decide || (r.kind == "axiom" && native_name)) {
        tags.push("native_decide");
    }
    let Some(d) = d else {
        tags.push("hole");
        return tags;
    };
    if d.is_unsafe {
        tags.push("unsafe");
    }
    if d.kind == "axiom"
        && !matches!(
            name,
            "propext" | "Classical.choice" | "Quot.sound" | "sorryAx"
        )
    {
        tags.push("custom_axiom");
    }
    // Older dumpers read ConstantInfo.value? without allowOpaque.
    // In particular an empty theorem body is not evidence of purity.
    if matches!(d.kind.as_str(), "theorem" | "lemma" | "opaque" | "def")
        && (d.body_bytes == Some(0)
            || d.body_present == Some(false)
            || (d.body_bytes.is_none() && d.body_present.is_none()))
        || !matches!(
            d.kind.as_str(),
            "theorem"
                | "lemma"
                | "def"
                | "axiom"
                | "opaque"
                | "inductive"
                | "constructor"
                | "recursor"
                | "quotient"
        )
    {
        tags.push("hole");
    }
    tags
}

fn sha(data: &[u8]) -> String {
    openssl::sha::sha256(data)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn declarations(input: &str) -> Result<BTreeMap<String, Decl>, String> {
    let mut rows = BTreeMap::new();
    for (line, raw) in input.lines().enumerate() {
        if raw.trim().is_empty() {
            continue;
        }
        let d: Decl = serde_json::from_str(raw).map_err(|e| format!("row {}: {e}", line + 1))?;
        if d.name.is_empty()
            || d.module.is_empty()
            || d.type_uses.contains("")
            || d.proof_uses.contains("")
        {
            return Err(format!("empty name at row {}", line + 1));
        }
        if rows.insert(d.name.clone(), d).is_some() {
            return Err(format!("duplicate declaration at row {}", line + 1));
        }
    }
    Ok(rows)
}

fn project(
    input: &str,
    rows: &BTreeMap<String, Decl>,
    roots: &[&str],
    mode: &str,
    fold: bool,
) -> Result<(String, serde_json::Value), String> {
    let root = *roots.first().ok_or("empty proof selection")?;
    for &root in roots {
        let start = rows
            .get(root)
            .ok_or_else(|| format!("missing theorem `{root}`"))?;
        if !matches!(start.kind.as_str(), "theorem" | "lemma") {
            return Err("the root must be a theorem or lemma".into());
        }
    }
    let mut closure = BTreeSet::new();
    let mut work = roots.to_vec();
    while let Some(n) = work.pop() {
        if !closure.insert(n) {
            continue;
        }
        if let Some(d) = rows.get(n) {
            work.extend(d.type_uses.iter().chain(&d.proof_uses).map(String::as_str));
        }
    }
    // A quotient can add paths but cannot remove a path or a flag.
    // A package imports its roots from Main. Keep each selected root
    // distinct even if many of them come from one imported module.
    let home = if mode == "package" {
        "Main"
    } else {
        &rows[root].module
    };
    let selected: BTreeSet<_> = roots.iter().copied().collect();
    let mut slots = BTreeMap::new();
    let mut ids = BTreeMap::new();
    for n in closure {
        let external = rows
            .get(n)
            .filter(|d| fold && d.module != home && !selected.contains(n));
        let key = match external {
            Some(d) => (true, d.module.split('.').next().unwrap()),
            None => (false, n),
        };
        let next = slots.len();
        ids.insert(n, *slots.entry(key).or_insert(next));
    }
    #[derive(Clone, Default)]
    struct Node {
        tags: BTreeSet<&'static str>,
        edges: [BTreeSet<usize>; 2],
    }
    let mut nodes = vec![Node::default(); slots.len()];
    let mut src = String::from(
        "// Generated proof dependency graph. Names and edge kinds are in coverage.json.\n",
    );
    for tag in EFFECTS {
        writeln!(src, "effect lean_{tag};").unwrap();
    }
    let mut counts = [0usize; 2];
    let mut details = vec![];
    let mut holes = vec![];
    let mut blockers = vec![];
    for (&name, &id) in &ids {
        let decl = rows.get(name);
        let tags = flags(name, decl);
        if tags.contains(&"hole") {
            holes.push(name);
        }
        if !tags.is_empty() {
            blockers.push(name);
        }
        nodes[id].tags.extend(tags.iter().copied());
        if let Some(d) = decl {
            for (i, edges) in [&d.type_uses, &d.proof_uses].into_iter().enumerate() {
                counts[i] += edges.len();
                nodes[id].edges[i].extend(edges.iter().map(|t| ids[t.as_str()]));
            }
        }
        details.push(json!({"name":name,"symbol":format!("decl_{id}"),"effects":tags,
            "module":decl.map(|d|&d.module),"kind":decl.map(|d|&d.kind),
            "signature":decl.map(|d|&d.signature),"extraction":decl.and_then(|d|d.extraction.as_ref()),
            "type_uses":decl.map(|d|&d.type_uses),"proof_uses":decl.map(|d|&d.proof_uses)}));
    }

    for (id, node) in nodes.iter().enumerate() {
        let effects = node
            .tags
            .iter()
            .map(|tag| format!("lean_{tag}"))
            .collect::<Vec<_>>()
            .join(", ");
        if !effects.is_empty() {
            writeln!(src, "@effects(is: {{ {effects} }})").unwrap();
        }
        writeln!(src, "fn decl_{id}(depth: Int) {{").unwrap();
        for (label, edges) in ["statement", "proof"].into_iter().zip(&node.edges) {
            if !edges.is_empty() {
                writeln!(src, "    {label}_{id}(depth);").unwrap();
            }
        }
        src.push_str("}\n");
        for (label, edges) in ["statement", "proof"].into_iter().zip(&node.edges) {
            if edges.is_empty() {
                continue;
            }
            writeln!(
                src,
                "fn {label}_{id}(depth: Int) {{\n    if depth <= 0 {{ return; }}"
            )
            .unwrap();
            for target in edges {
                writeln!(src, "    decl_{target}(depth - 1);").unwrap();
            }
            src.push_str("}\n");
        }
    }
    // Only the root list and main grow with the number of theorems.
    // Wrap those before hashing without tokenizing the full imported graph.
    let start = src.len();
    let names = roots
        .iter()
        .map(|r| format!("decl_{}", ids[*r]))
        .collect::<Vec<_>>();
    let group = names.join(", ");
    let calls = names
        .iter()
        .map(|n| format!("{n}(1);"))
        .collect::<Vec<_>>()
        .join(" ");
    writeln!(
        src,
        "group headline = {{ {group} }};\nmain locus ProofArchitecture {{\n    claims {{"
    )
    .unwrap();
    for tag in EFFECTS {
        writeln!(
            src,
            "        no_{tag}: forbid reaches(headline, effects(lean_{tag}));"
        )
        .unwrap();
    }
    writeln!(
        src,
        "    }}\n}}\nfn main() {{ ProofArchitecture {{ }}; {calls} }}"
    )
    .unwrap();
    let tail = hale_syntax::fmt::format_source(&src[start..])
        .map_err(|e| format!("cannot format generated root declarations: {e:?}"))?;
    src.truncate(start);
    src.push_str(&tail);
    let coverage = json!({
        "schema": 1, "mode": mode, "proof_reconstructed": false,
        "root": (roots.len()==1).then_some(root), "roots": roots,
        "dump_sha256": sha(input.as_bytes()), "hale_sha256": sha(src.as_bytes()),
        "input_declarations": rows.len(), "reachable_symbols": ids.len(),
        "fold_imports": fold, "projected_nodes": nodes.len(),
        "type_edges": counts[0], "proof_edges": counts[1],
        "holes": holes, "flagged": blockers, "closed_over_dump": holes.is_empty(),
        "declarations": details
    });
    Ok((src, coverage))
}

fn ingest(args: &[String]) -> Result<(), String> {
    if matches!(
        args.first().map(String::as_str),
        Some("--translate" | "--check-translation")
    ) {
        return translate::run(args);
    }
    let fold = args.first().is_some_and(|s| s == "--fold-imports");
    let args = &args[usize::from(fold)..];
    if args.first().is_some_and(|s| s == "--package") {
        return package::ingest(&args[1..], fold);
    }
    let (module, input, root, dir) = match args {
        [flag, name, root, out, dir] if flag == "--module" && out == "-o" => {
            (true, name, root, dir)
        }
        [path, root, out, dir] if out == "-o" => (false, path, root, dir),
        _ => return Err(USAGE.to_string()),
    };
    let path = Path::new(dir);
    let ioerr = |e: io::Error| e.to_string();
    let mode = if module {
        "compiled-module"
    } else {
        "supplied-jsonl"
    };
    let (dump, src, coverage) = if module {
        fs::create_dir(path).map_err(ioerr)?;
        let helper = path.join("Dump.lean");
        let dest = path.join("declarations.jsonl");
        fs::write(&helper, DUMP).map_err(ioerr)?;
        let status = Command::new(lake().ok_or("lake not found")?)
            .args(["env", "lean", "--run"])
            .arg(helper.canonicalize().map_err(ioerr)?)
            .arg(input)
            .arg(root)
            .arg(&dest)
            .status()
            .map_err(ioerr)?;
        if !status.success() {
            return Err("failed to read the compiled Lean environment".into());
        }
        let dump = fs::read_to_string(dest).map_err(ioerr)?;
        let (src, coverage) = project(&dump, &declarations(&dump)?, &[root], mode, fold)?;
        (None, src, coverage)
    } else {
        let dump = fs::read_to_string(input).map_err(ioerr)?;
        let (src, coverage) = project(&dump, &declarations(&dump)?, &[root], mode, fold)?;
        fs::create_dir(path).map_err(ioerr)?;
        (Some(dump), src, coverage)
    };
    if let Some(dump) = dump {
        fs::write(path.join("declarations.jsonl"), dump).map_err(ioerr)?;
    }
    fs::write(path.join("coverage.json"), format!("{coverage:#}\n")).map_err(ioerr)?;
    fs::write(path.join("main.hl"), src).map_err(ioerr)?;
    println!("wrote {dir}/main.hl and {dir}/coverage.json for {root}");
    Ok(())
}

pub(crate) fn run(args: &[String]) -> ExitCode {
    match ingest(args) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("ingest-lean: {e}");
            ExitCode::FAILURE
        }
    }
}
