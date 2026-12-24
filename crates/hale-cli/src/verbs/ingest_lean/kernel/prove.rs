//! Ask the shared verifier about statements recovered from ordinary Hale
//! records. Nothing from the source proof or its dependency graph is input
//! to discovery. Candidate checking and type correspondence are separate.
mod project;
use super::Result;
use crate::verbs::check::lean::lake;
use hale_types::proof::index::{self, Error};
use serde_json::{json, Value};
use std::{fmt::Write, fs, path::Path, process::Command};

const REPLAY: &str = include_str!("../../../../../../lean/Verification/KernelReplay.lean");
const MODULE: &str = "HaleKernelProofs";
pub(in crate::verbs::ingest_lean) const FILES: &[&str] = &[
    "HaleKernelProofs.lean",
    "KernelReplay.lean",
    "correspondence.json",
];

fn io(e: std::io::Error) -> String {
    e.to_string()
}

// Resolve the same toolchain as the source, but give the compiler only
// its sysroot. No Lake search roots, project imports or source names.
fn replay(dir: &Path, module: &str, names: &[String]) -> Result<Vec<Value>> {
    let build = dir.join(".proof");
    fs::create_dir(&build).map_err(io)?;
    let result = (|| {
        let lake = lake().ok_or("lake not found")?;
        let prefix = Command::new(&lake)
            .args(["env", "lean", "--print-prefix"])
            .output()
            .map_err(io)?;
        if !prefix.status.success() {
            return Err("cannot locate the project Lean toolchain".into());
        }
        let root = String::from_utf8(prefix.stdout).map_err(|e| e.to_string())?;
        let lean = Path::new(root.trim())
            .join("bin")
            .join(format!("lean{}", std::env::consts::EXE_SUFFIX));
        let compiler = Command::new(&lean)
            .current_dir(&build)
            .env_remove("LEAN_PATH")
            .env_remove("LEAN_SRC_PATH")
            .arg("-DwarningAsError=true")
            .arg("-R")
            .arg(dir)
            .arg("-o")
            .arg(build.join("HaleKernelProofs.olean"))
            .arg(dir.join("HaleKernelProofs.lean"))
            .status()
            .map_err(io)?;
        if !compiler.success() {
            return Err("isolated Lean verification of generated proof failed".into());
        }
        let output = dir.join("correspondence.json");
        let status = Command::new(lake)
            .args(["env", "lean", "--run"])
            .arg(dir.join("KernelReplay.lean"))
            .arg(&build)
            .arg(&output)
            .arg(module)
            .args(names)
            .status()
            .map_err(io)?;
        if !status.success() {
            return Err("failed to check the generated statements against the project".into());
        }
        serde_json::from_slice(&fs::read(output).map_err(io)?).map_err(|e| e.to_string())
    })();
    fs::remove_dir_all(&build).map_err(io)?;
    result
}

fn open(reason: Error) -> Value {
    let diagnostic = match reason {
        Error::Limit {
            configured,
            consumed,
        } => json!({"kind":"exhausted","configured":configured,"consumed":consumed}),
        Error::Invalid(why) => json!({"kind":"unsupported","reason":why}),
        Error::Coefficient => json!({"kind":"unsupported","reason":"coefficient overflow"}),
        Error::Open => json!({"kind":"unresolved"}),
    };
    json!({"verdict":"uncertified","diagnostic":diagnostic})
}

pub(super) fn survey(row: &Value, record: &mut Value) {
    match project::project(row) {
        Err(why) => {
            record["failure_stage"] = json!("projection");
            record["reason"] = json!(why);
        }
        Ok(statement) => {
            record["projected"] = json!(true);
            match index::discover(&statement) {
                Ok(_) => record["candidate"] = json!(true),
                Err(e) => record["independent_proof"] = open(e),
            }
        }
    }
}

pub(super) fn run(module: &str, dir: &Path, rows: &[Value], report: &mut Value) -> Result<()> {
    let mut src = format!("import Lean\nnamespace {MODULE}\n");
    let mut names = vec![];
    let mut indices = vec![];
    let mut projected = 0;
    for (i, row) in rows.iter().enumerate() {
        if row["kind"] != "theorem" {
            continue;
        }
        let record = &mut report["declarations"][i];
        if row.get("kernel_error").is_some() {
            record["failure_stage"] = json!("annotation");
            continue;
        }
        let statement = match project::project(row) {
            Ok(s) => s,
            Err(why) => {
                record["failure_stage"] = json!("projection");
                record["reason"] = json!(why);
                continue;
            }
        };
        projected += 1;
        let candidate = match index::discover(&statement) {
            Ok(c) => c,
            Err(e) => {
                record["independent_proof"] = open(e);
                continue;
            }
        };
        let n = names.len();
        writeln!(
            src,
            "theorem proof_{n} : {} := {}",
            candidate.proposition, candidate.proof
        )
        .unwrap();
        names.push(super::text(row, "name")?.to_string());
        indices.push(i);
    }
    writeln!(src, "end {MODULE}").unwrap();
    fs::write(dir.join("HaleKernelProofs.lean"), &src).map_err(io)?;
    fs::write(dir.join("KernelReplay.lean"), REPLAY).map_err(io)?;
    let checks = if names.is_empty() {
        fs::write(dir.join("correspondence.json"), "[]").map_err(io)?;
        vec![]
    } else {
        replay(dir, module, &names)?
    };
    if checks.len() != names.len() {
        return Err("candidate check count mismatch".into());
    }
    let mut proved = 0;
    for (n, (&i, check)) in indices.iter().zip(&checks).enumerate() {
        let label = format!("{MODULE}.proof_{n}");
        if check["name"] != names[n] || check["candidate"] != label || !check["axioms"].is_array() {
            return Err(format!("candidate identity mismatch at {n}"));
        }
        let record = &mut report["declarations"][i];
        let matches = check["corresponds"]
            .as_bool()
            .ok_or("missing kernel comparison")?;
        record["correspondence"] = check.clone();
        if matches {
            record["independent_proof"] = json!({"verdict":"holds","theorem":label});
            proved += 1;
        } else {
            record["failure_stage"] = json!("correspondence");
        }
    }
    report["index_proofs"] = json!({"status":"complete","projected":projected,"candidates":names.len(),"proved":proved,
        "proofs_sha256":super::sha(src.as_bytes()),
        "correspondence_sha256":super::sha(&fs::read(dir.join("correspondence.json")).map_err(io)?)});
    println!("{proved} independent index proofs matched the original statements");
    Ok(())
}
