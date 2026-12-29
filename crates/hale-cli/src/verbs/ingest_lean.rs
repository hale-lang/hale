//! Translate compiled declarations or audit a theorem's dependency cone. Keep
//! statement and proof edges separate and expose unresolved references
//! to the same reachability checker as every other effect.
// Closed, unfolded architecture verification.
mod frontend;
mod packed;
mod verify_tower;

mod audit;
mod kernel;
mod lower;
mod package;
mod roundtrip;
mod tower;
mod translate;
use super::{check::lean::lake, lean_evidence::sha};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs, io,
    path::Path,
    process::{Command, ExitCode},
};

pub(crate) const USAGE: &str =
    "hale ingest-lean [--fold-imports] (--module MODULE | FILE.jsonl) THEOREM -o NEW_DIRECTORY
hale ingest-lean [--fold-imports] --package DIR [--artifact FILE] -o NEW_DIRECTORY
hale ingest-lean --verify-architecture APP ROOT -o NEW_PROOF_DIR
hale ingest-lean --check-architecture PROOF_DIR APP ROOT
hale ingest-lean --translate --module MODULE ROOT [ROOT ...] -o NEW_DIRECTORY
hale ingest-lean --check-translation DIR --module MODULE ROOT [ROOT ...]
hale ingest-lean --kernel [--prove] --module MODULE ROOT [ROOT ...] -o NEW_DIRECTORY
hale ingest-lean --check-kernel DIR [--prove] --module MODULE ROOT [ROOT ...]
hale ingest-lean --survey-kernel EXPRESSIONS.jsonl -o NEW_FILE
hale ingest-lean --plan-structural EXPRESSIONS.jsonl [...] -o NEW_FILE
  --plan-structural proposes proof terms over the original dependent telescope.
  --survey-kernel checks record roundtrips and reports discovery candidates only.
  --kernel projects scoped expression graphs as ordinary Hale data.
  --prove asks the shared verifier about exact index obligations.
  --check-kernel re-extracts and compares the graph, source and inventory.
  --translate checks word functions and claims against a trusted compiled module.
  --check-translation regenerates the selection and compares all six files.
  --verify-architecture checks the complete canonical closed single-root audit.
  --check-architecture regenerates the proof inputs and checks them with Lean.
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
    #[serde(default)]
    signature_omitted: bool,
    #[serde(default)]
    hypotheses: Option<Vec<Hypothesis>>,
    #[serde(default)]
    hypotheses_incomplete: bool,
    #[serde(default)]
    bindings: BTreeSet<Binding>,
}

#[derive(Deserialize, Serialize)]
struct Hypothesis {
    index: usize,
    name: String,
    preview: Option<String>,
    truncated: bool,
}

#[derive(Deserialize, Serialize, PartialEq, Eq, PartialOrd, Ord)]
struct Binding {
    consumer: String,
    index: usize,
    provider: String,
}

impl Decl {
    // Package dumps record presence without printing the proof term.
    // Older dumpers recorded a size instead. Respect either negative.
    fn has_body(&self) -> bool {
        self.body_bytes != Some(0)
            && self.body_present != Some(false)
            && (self.body_bytes.is_some() || self.body_present.is_some())
    }

    fn theorem(&self) -> bool {
        matches!(self.kind.as_str(), "theorem" | "lemma")
    }

    // These witnesses refine existing proof edges only. A supplied dump
    // is untrusted even when its references and positions are consistent.
    fn validate_bindings(&self, rows: &BTreeMap<String, Decl>) -> Result<(), String> {
        if let Some(slots) = &self.hypotheses {
            if !self.theorem() || slots.windows(2).any(|p| p[0].index >= p[1].index) {
                return Err(format!("invalid hypothesis slots for {}", self.name));
            }
        }
        for b in &self.bindings {
            let valid = self.theorem()
                && self.proof_uses.contains(&b.provider)
                && self.proof_uses.contains(&b.consumer)
                && rows.get(&b.provider).is_some_and(Decl::theorem)
                && rows
                    .get(&b.consumer)
                    .and_then(|d| d.hypotheses.as_ref())
                    .is_some_and(|slots| slots.iter().any(|h| h.index == b.index));
            if !valid {
                return Err(format!("invalid proof binding for {}", self.name));
            }
        }
        Ok(())
    }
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
    if matches!(d.kind.as_str(), "theorem" | "lemma" | "opaque" | "def") && !d.has_body()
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
    let mut nodes: Vec<_> = (0..slots.len()).map(|_| audit::Node::default()).collect();
    let mut vertices: Vec<_> = (0..slots.len()).map(|_| tower::Vertex::default()).collect();
    let mut counts = [0usize; 2];
    let mut holes = vec![];
    let mut blockers = vec![];
    let mut consumers: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    for (&name, &id) in &ids {
        let decl = rows.get(name);
        let tags = flags(name, decl);
        let horizon = tags.contains(&"hole");
        if horizon {
            holes.push(name);
        }
        if !tags.is_empty() {
            blockers.push(name);
        }
        nodes[id].tags.extend(tags);
        let v = &mut vertices[id];
        if v.modules.is_empty() {
            let module = decl.map_or("", |d| d.module.as_str());
            *v = tower::Vertex::new(
                module,
                name,
                decl.is_some_and(Decl::theorem),
                selected.contains(name),
                horizon,
            );
            v.folded = decl.is_some() && fold && module != home && !selected.contains(name);
        }
        v.horizon |= horizon;
        if let Some(d) = decl {
            v.modules.insert(d.module.clone());
            for (i, edges) in [&d.type_uses, &d.proof_uses].into_iter().enumerate() {
                counts[i] += edges.len();
                nodes[id].edges[i].extend(edges.iter().map(|t| ids[t.as_str()]));
            }
            for dep in &d.proof_uses {
                if dep != name && rows.get(dep).is_some_and(Decl::theorem) {
                    consumers.entry(dep).or_default().push(name);
                }
            }
            d.validate_bindings(&rows)?;
        }
    }
    for (v, n) in vertices.iter_mut().zip(&nodes) {
        v.edges.extend(n.edges.iter().flatten().copied());
    }
    let tower = tower::Tower::new(&vertices);
    drop(vertices);
    let root_ids: Vec<_> = roots.iter().map(|r| ids[r]).collect();
    let src = audit::emit(&nodes, &root_ids, &tower)?;
    let symbols: Vec<_> = (0..nodes.len()).map(|n| format!("decl_{n}")).collect();
    let details = ids.iter().map(|(&name, &id)| {
        let decl = rows.get(name);
        let locus = &tower.loci[tower.owners[id]];
        let mut row = json!({"name":name,"symbol":symbols[id],"effects":flags(name, decl),
            "locus":locus.symbol,"layer":locus.layer,
            "module":decl.map(|d|&d.module),"kind":decl.map(|d|&d.kind),
            "signature":decl.map(|d|&d.signature),"extraction":decl.and_then(|d|d.extraction.as_ref()),
            "type_uses":decl.map(|d|&d.type_uses),"proof_uses":decl.map(|d|&d.proof_uses)});
        if let Some(d) = decl {
            if d.signature_omitted {
                row["signature_omitted"] = json!(true);
            }
            if let Some(slots) = &d.hypotheses {
                row["hypotheses"] = json!(slots);
                row["hypotheses_incomplete"] = json!(d.hypotheses_incomplete);
            }
            if !d.bindings.is_empty() { row["bindings"] = json!(d.bindings); }
        }
        if let Some(users) = consumers.get(name).filter(|v| v.len() > 1) {
            row["shared_result_consumers"] = json!(users);
        }
        row
    }).collect();
    let mut coverage = json!({
        "schema": 1, "mode": mode, "proof_reconstructed": false,
        "root": (roots.len()==1).then_some(root), "roots": roots,
        "dump_sha256": sha(input.as_bytes()), "hale_sha256": sha(src.as_bytes()),
        "input_declarations": rows.len(), "reachable_symbols": ids.len(),
        "fold_imports": fold, "projected_nodes": nodes.len(),
        "type_edges": counts[0], "proof_edges": counts[1],
        "holes": holes, "flagged": blockers, "closed_over_dump": holes.is_empty(),
    });
    coverage["loci"] = tower.coverage(&symbols);
    coverage["declarations"] = serde_json::Value::Array(details);
    Ok((src, coverage))
}

pub(super) fn ingest(args: &[String]) -> Result<(), String> {
    if let [mode, inputs @ .., out, output] = args {
        if mode == "--plan-structural" && out == "-o" {
            return kernel::structure::run(inputs, Path::new(output));
        }
    }
    if let [mode, input, out, output] = args {
        if mode == "--survey-kernel" && out == "-o" {
            return kernel::survey::run(Path::new(input), Path::new(output));
        }
    }
    if matches!(
        args.first().map(String::as_str),
        Some("--translate" | "--check-translation" | "--kernel" | "--check-kernel")
    ) {
        return translate::run(args);
    }
    match args {
        [flag, app, root, out, dir] if flag == "--verify-architecture" && out == "-o" => {
            return verify_tower::run(app, root, dir, false)
        }
        [flag, dir, app, root] if flag == "--check-architecture" => {
            return verify_tower::run(app, root, dir, true)
        }
        _ => (),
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
