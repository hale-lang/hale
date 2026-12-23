//! Verify a closed, unfolded audit without materializing a whole-file AST.
//! A fresh, source-bound package is always checked, even on replay.
use super::{frontend, lake, packed, EFFECTS};
use crate::verbs::check::lean::{core_semantics_version, HALECORE};
use serde_json::json;
use std::{
    collections::BTreeMap,
    fmt::Write,
    fs::{self, File},
    io::{self, Read},
    path::Path,
    process::Command,
};

const TOWER: &str = include_str!("../../../../../lean/Verification/Tower.lean");
const DATA: &str = include_str!("../../../../../lean/Verification/TowerData.lean");

fn claims(max: usize) -> (String, Vec<String>) {
    let mut code=String::from("import Data\nopen HaleCore\n\ntheorem derivation_checked : derivationOk data.lower data.model = true := data.derived\n");
    let mut names = vec![];
    // Atom zero is main's allocation. The five declared atoms are in
    // lexical order, while claim ordinals follow declaration order.
    for (tag, a) in EFFECTS.iter().zip([4, 1, 3, 5, 2]) {
        let name = format!("no_{tag}");
        writeln!(code,"\ntheorem {name} : (data.exclude {a}).holds data.model := data.quiet {a} (by decide)\ntheorem {name}_runs : data.effectRun {a} [] := data.quiet_runs {a} (by decide)").unwrap();
        names.push(name);
    }
    code.push_str(
        "
theorem theories_are_sealed : (Claim.requireSealed 2).holds data.model := data.sealed

theorem horizon_is_quarantined : data.quarantine.holds data.model := data.isolated
theorem horizon_is_quarantined_runs : data.effectRun 2 (data.model.groupFns 1) := data.isolated_runs
",
    );
    names.push("theories_are_sealed".into());
    names.push("horizon_is_quarantined".into());
    for k in 0..max {
        let name = format!("layer_{k}_no_upward");
        writeln!(code,"\ntheorem {name} : (data.upward {k}).holds data.model := data.layer {k} (by decide)\ntheorem {name}_runs : data.layerRun {k} := data.layer_runs {k} (by decide)").unwrap();
        names.push(name);
    }
    (code, names)
}

fn digest(path: &Path) -> io::Result<String> {
    let mut hash = openssl::sha::Sha256::new();
    let mut f = File::open(path)?;
    let mut buf = [0; 65536];
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hash.update(&buf[..n]);
    }
    Ok(hex(hash.finish()))
}

fn hex(hash: [u8; 32]) -> String {
    hash.iter().map(|b| format!("{b:02x}")).collect()
}

// The embedded HaleCore module list follows dependency order, apart
// from its umbrella import. Compile only in a fresh directory with no
// imports from a user Lake project or an existing proof package.
fn check(dir: &Path) -> Result<(), String> {
    let dir = dir.canonicalize().map_err(ioerr)?;
    let search =
        std::env::join_paths([&dir]).map_err(|e| format!("invalid Lean search path: {e}"))?;
    let lake = lake().ok_or("lake not found")?;
    let lean = lake.with_file_name(format!("lean{}", std::env::consts::EXE_SUFFIX));
    let core = HALECORE
        .iter()
        .map(|&(f, _)| f)
        .filter(|f| f.starts_with("HaleCore/"));
    for file in core.chain([
        "HaleCore.lean",
        "Tower.lean",
        "TowerData.lean",
        "Data.lean",
        "Claims.lean",
    ]) {
        let mut cmd = Command::new(&lean);
        // Match the ordinary build for the exact embedded HaleCore files.
        // New proof modules must additionally elaborate without warnings.
        if !file.starts_with("HaleCore") {
            cmd.arg("-DwarningAsError=true");
        }
        let output = cmd
            .current_dir(&dir)
            .env_remove("ELAN_TOOLCHAIN")
            .env_remove("LEAN_SRC_PATH")
            .env_remove("LEAN_SYSROOT")
            .env("LEAN_PATH", &search)
            .env("LEAN_NUM_THREADS", "1")
            .args(["-j1", "-o"])
            .arg(Path::new(file).with_extension("olean"))
            .arg(file)
            .output()
            .map_err(|e| format!("failed to compile {file}: {e}"))?;
        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);
        if !output.status.success()
            || stdout.contains("uses `sorry`")
            || stderr.contains("uses `sorry`")
        {
            return Err(format!("Lean refused {file}\n{stdout}{stderr}"));
        }
    }
    Ok(())
}

fn ioerr(e: io::Error) -> String {
    e.to_string()
}

fn verify(dir: &Path, app: &Path, root: &str, package: &Path, replay: bool) -> Result<(), String> {
    let graph = frontend::verify(&app.join("declarations.jsonl"), root, &app.join("main.hl"))?;
    let counts = packed::encode(&graph, &dir.join("Data.lean")).map_err(ioerr)?;
    let (code, names) = claims(counts.max);
    let runs: Vec<_> = names
        .iter()
        .filter(|name| name.as_str() != "theories_are_sealed")
        .map(|name| format!("{name}_runs"))
        .collect();
    let mut files = BTreeMap::new();
    fs::create_dir(dir.join("HaleCore")).map_err(ioerr)?;
    for (path, src) in HALECORE.iter().copied().chain([
        ("Tower.lean", TOWER),
        ("TowerData.lean", DATA),
        ("Claims.lean", &code),
    ]) {
        fs::write(dir.join(path), src).map_err(ioerr)?;
        files.insert(path, super::sha(src.as_bytes()));
    }
    files.insert("Data.lean", digest(&dir.join("Data.lean")).map_err(ioerr)?);
    let report = json!({
        "schema":1,"mode":"closed-unfolded-tower","root":root,
        "dump_sha256":hex(graph.dump_digest),"hale_sha256":hex(graph.hale_digest),
        "declarations":graph.nodes.len(),"sites":counts.sites,"methods":counts.methods,
        "statement_edges":counts.edges[0],"proof_edges":counts.edges[1],
        "loci":graph.tower.loci.len(),"layers":counts.max+1,
        "ownership":graph.tower.loci.iter().map(|l|l.callees.len()).sum::<usize>(),
        "claims":names,"execution_theorems":runs,"derivation":"derivation_checked",
        "files":files
    });
    drop(graph);
    let manifest = "MANIFEST.json";
    fs::write(dir.join(manifest), format!("{report:#}\n")).map_err(ioerr)?;
    files.insert(manifest, digest(&dir.join(manifest)).map_err(ioerr)?);
    if replay {
        for (file, hash) in &files {
            if digest(&package.join(file)).map_err(ioerr)? != *hash {
                return Err(format!("architecture replay mismatch in {file}"));
            }
        }
    }
    check(dir)?;
    if !replay {
        fs::create_dir(package).map_err(ioerr)?;
        fs::create_dir(package.join("HaleCore")).map_err(ioerr)?;
        for file in files
            .keys()
            .copied()
            .filter(|&f| f != manifest)
            .chain([manifest])
        {
            fs::copy(dir.join(file), package.join(file)).map_err(ioerr)?;
        }
    }
    println!("Lean checked {} architectural claims, {} execution theorems and the derivation of {} direct call sites",names.len(),runs.len(),counts.sites);
    Ok(())
}

pub(super) fn run(app: &str, root: &str, package: &str, replay: bool) -> Result<(), String> {
    if core_semantics_version() != Some(hale_types::evidence::ANALYSIS_SEMANTICS_VERSION) {
        return Err("embedded HaleCore does not match the compiler's analysis semantics".into());
    }
    let package = Path::new(package);
    if !replay && package.exists() {
        return Err("expected a new proof directory".into());
    }
    let tmp = std::env::temp_dir().join(format!("hale-tower-{}", std::process::id()));
    fs::create_dir(&tmp).map_err(ioerr)?;
    let result = verify(&tmp, Path::new(app), root, package, replay);
    fs::remove_dir_all(tmp).map_err(ioerr)?;
    result
}
