//! A closed command is a separate obligation from the all-input model law.
//! Only build calls this, on the private, already linked output.
use super::{replay::structural_term, LeanOptions};
use crate::verbs::{
    ingest_lean,
    lean_evidence::{lean_list, sha},
};
use hale_frontend::snapshot::Snapshot;
use hale_model::proof::structural::{Sort, Value as Term};
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, File},
    io::{self, BufRead, BufReader},
    path::Path,
    process::Command,
};

pub(crate) struct Checked {
    digest: String,
    pub(crate) summary: String,
}

impl Checked {
    /// The record is made by reopening the staged file *after* both replays.
    pub(crate) fn confirm(&self, file: &Path, digest: &str) -> io::Result<()> {
        if self.digest != digest || !fs::symlink_metadata(file)?.is_file() {
            return Err(io::Error::other(
                "verified command artifact changed before publication",
            ));
        }
        Ok(())
    }
}

fn io_error(e: io::Error) -> String {
    e.to_string()
}

fn closed(t: &Term) -> bool {
    match t {
        Term::Construct(_, _, xs) => xs.iter().all(closed),
        Term::Lit(_) => true,
        _ => false,
    }
}

struct Selection {
    check: String,
    required: Vec<String>,
    description: String,
}

// An outcome can be about a member called only in an assertion. Require
// the print itself to be a direct invocation, on a concrete constructor
// tree. Recover the matching transfer from this snapshot's certified row.
fn select(snap: &Snapshot, m: &Value, n: u32) -> Result<Selection, String> {
    let target = snap.demand_target().map_err(|_| "missing build target")?;
    let wasm = target.is_wasm32();
    let a = &m["artifact"];
    let c = &a["command"];
    let outcome = format!("c_{n}_outcome");
    if a["profile"] != "hale-command-v1"
        || a["target"] != target.effective.triple
        || c["ordinal"] != n
        || c["symbol"] != "main"
        || c["evidence"] != "instruction-semantics"
        || c["theorem"] != "command_checked"
        || c["calls"] != "command_calls"
        || c["prints"] != "command_prints"
        || c["reference_outcome"] != outcome
        || c.get("returned_values").is_some()
    {
        return Err(format!("missing linked reference print for claim {n}"));
    }
    let model = snap.demand_model().map_err(|_| "missing checked model")?;
    let ir = &model.analyses.proof_bodies.structural;
    let source = ir.command.as_ref().ok_or("missing closed source command")?;
    let Term::Apply(i, args) = &source.printed else {
        return Err("print must directly invoke the refined member".into());
    };
    let [x @ Term::Construct(family, _, _)] = args.as_slice() else {
        return Err("expected one constructor input".into());
    };
    let p = m["structural_projections"]
        .as_array()
        .and_then(|ps| {
            ps.iter()
                .find(|p| p["ordinal"] == n && p["outcome"] == outcome)
        })
        .ok_or("missing structural outcome")?;
    let transfer = p["word_transfers"]
        .as_array()
        .and_then(|ts| ts.iter().find(|t| t["request"] == *i))
        .ok_or("print is not a member of this claim")?;
    let r = transfer["reference"]
        .as_u64()
        .and_then(|r| usize::try_from(r).ok())
        .ok_or("missing reference function")?;
    let word = |index: usize| {
        ir.functions
            .get(index)
            .filter(|f| f.inputs == [Sort::Data(*family)] && f.result == Sort::Word)
    };
    let member = word(*i).ok_or("missing word member")?;
    let reference = word(r).ok_or("missing word reference")?;
    let name = format!("c_{n}_print_{i}_as_{r}");
    if !closed(x)
        || r == *i
        || transfer["theorem"] != name
        || c["assertions"] != source.equalities.len()
        || (wasm
            && (c["input_frame"] != "command_input" || c["printed"] != *i || c["reference"] != r))
    {
        return Err("closed command does not match the selected transfer".into());
    }

    let mut required = vec![
        format!("c_{n}"),
        format!("c_{n}_projection"),
        format!("c_{n}_command"),
        outcome,
        name,
        "command_checked".into(),
        "command_calls".into(),
        "command_prints".into(),
    ];
    let x = structural_term(x);
    let (run, value, extra) = if wasm {
        required.push("command_input".into());
        let label = lean_list(member.name.as_bytes());
        (
            "WasmCommand.report.map HaleWasm.Report.output",
            format!("f{r} {x}"),
            format!("example : WasmCommand.script.finalCall = ⟨{label}, {x}, f{i} {x}⟩ := rfl"),
        )
    } else {
        (
            "targetCommand",
            "referencePrinted".into(),
            format!(
                "private def expectedReference : BitVec 64 := f{r} {x}
run_cmd Lean.Elab.Command.liftTermElabM do
  sameDefinition ``referencePrinted ``expectedReference
example : sourcePrinted = referencePrinted := command_reference"
            ),
        )
    };
    // Compare bodies and theorem type *before* unfolding the functions:
    // different calls (or trees) can reduce to exactly the same numeral.
    let check = format!(
        "import Main
import Lean
open Lean HaleIR.Equations{n}

private def sameDefinition (actual expected : Name) : MetaM Unit := do
  let .defnInfo a ← getConstInfo actual | throwError \"expected a definition\"
  let .defnInfo b ← getConstInfo expected | throwError \"expected a definition\"
  unless a.value == b.value do throwError \"closed invocation mismatch\"

private def expectedMember : BitVec 64 := f{i} {x}
{extra}
private def expectedPrint : Prop :=
  HaleIR.PrintsWord HaleWasm.stdout HaleWasm.status (fun _ : Unit => True)
    (fun _ => {run}) (fun _ => {value})
run_cmd Lean.Elab.Command.liftTermElabM do
  sameDefinition ``sourcePrinted ``expectedMember
  let .defnInfo expected ← getConstInfo ``expectedPrint | throwError \"missing print specification\"
  let .thmInfo actual ← getConstInfo ``command_prints | throwError \"missing print theorem\"
  unless actual.type == expected.value do throwError \"unexpected command_prints conclusion\"
"
    );
    Ok(Selection {
        check,
        required,
        description: format!(
            "{} as {} on input sha256 {}",
            member.name,
            reference.name,
            sha(x.as_bytes())
        ),
    })
}

fn checked(command: &mut Command, step: &str) -> Result<(), String> {
    let result = command.output().map_err(|e| format!("{step}: {e}"))?;
    let err = String::from_utf8_lossy(&result.stderr);
    let out = String::from_utf8_lossy(&result.stdout);
    if !result.status.success() || err.contains("PANIC") || out.contains("PANIC") {
        return Err(format!("{step} failed: {err}{out}"));
    }
    Ok(())
}

// As in scripts/verification-coverage.py, leanexport can succeed with
// just a header for an unknown name. All manifest roots are top-level.
fn require_bodies(lines: impl BufRead, roots: &BTreeSet<String>) -> Result<(), String> {
    let mut names = BTreeMap::new();
    let mut missing = roots.clone();
    for line in lines.lines() {
        let row: Value =
            serde_json::from_str(&line.map_err(io_error)?).map_err(|e| e.to_string())?;
        if row["str"]["pre"] == 0 {
            if let (Some(id), Some(name)) = (row["in"].as_u64(), row["str"]["str"].as_str()) {
                if roots.contains(name) {
                    names.insert(id, name.to_owned());
                }
            }
        }
        let thm = &row["thm"];
        if !thm["value"].is_null() {
            if let Some(name) = thm["name"].as_u64().and_then(|id| names.get(&id)) {
                missing.remove(name);
            }
        }
    }
    if roots.is_empty() || !missing.is_empty() {
        return Err(format!("incomplete theorem export: {missing:?}"));
    }
    Ok(())
}

pub(crate) fn verify(
    snap: &Snapshot,
    target: &Path,
    artifact: &Path,
    n: u32,
) -> Result<Checked, String> {
    let options = LeanOptions {
        artifact: Some(artifact),
        derive: Some(Some(super::DERIVE_DEFAULT_BUDGET)),
        ..Default::default()
    };
    let em = super::emit(snap, target, options)?;
    let m: Value = serde_json::from_str(&em.files["MANIFEST.json"]).map_err(|e| e.to_string())?;
    let selection = select(snap, &m, n)?;
    let digest = m["artifact"]["sha256"]
        .as_str()
        .ok_or("missing artifact digest")?;
    let dir = artifact
        .parent()
        .ok_or("missing private directory")?
        .canonicalize()
        .map_err(io_error)?;
    let work = dir.join("command-proof");
    fs::create_dir(&work).map_err(io_error)?;
    let pkg = work.join("pkg");
    let audit = work.join("audit");
    let spec = work.join("Invocation.lean");
    let export = work.join("terms.jsonl");
    super::write(&em, &pkg)?;
    if super::check_lean(&pkg, &em, target) != 0 {
        return Err("linked command did not check in Lean".into());
    }
    let lake = super::lake().ok_or("lake not found")?;
    let env = || {
        let mut cmd = Command::new(&lake);
        cmd.current_dir(&pkg).arg("env");
        cmd
    };
    fs::write(&spec, selection.check).map_err(io_error)?;
    checked(env().arg("lean").arg(&spec), "command correspondence")?;
    let path = |p: &Path| p.to_str().map(str::to_owned).ok_or("invalid package path");
    ingest_lean::ingest(&[
        "--fold-imports".into(),
        "--package".into(),
        path(&pkg)?,
        "--artifact".into(),
        path(artifact)?,
        "-o".into(),
        path(&audit)?,
    ])?;
    let report: Value =
        serde_json::from_slice(&fs::read(audit.join("coverage.json")).map_err(io_error)?)
            .map_err(|e| e.to_string())?;
    let empty = |key: &str| report[key].as_array().is_some_and(Vec::is_empty);
    let summary = &report["package"];
    if !empty("holes")
        || !empty("flagged")
        || summary["artifact_digest_checked"] != true
        || summary["artifact_sha256"] != digest
        || summary["command"] != m["artifact"]["command"]
    {
        return Err("command package failed dependency audit".into());
    }
    let roots: BTreeSet<String> =
        serde_json::from_value(report["roots"].clone()).map_err(|e| e.to_string())?;
    if !selection.required.iter().all(|r| roots.contains(r)) {
        return Err("missing audited command roots".into());
    }
    // A separate invocation keeps all build flags out of the graph check.
    checked(
        Command::new(std::env::current_exe().map_err(io_error)?)
            .arg("verify")
            .arg(audit.join("main.hl")),
        "dependency policies",
    )?;
    checked(
        env()
            .args(["leanexport", "Main", "--"])
            .args(&roots)
            .stdout(File::create(&export).map_err(io_error)?),
        "term export",
    )?;
    require_bodies(
        BufReader::new(File::open(&export).map_err(io_error)?),
        &roots,
    )?;
    for (checker, flag) in [("leanchecker", "--from-export"), ("lean4lean", "--import")] {
        checked(env().args([checker, flag]).arg(&export), checker)?;
    }
    super::check_emission(&em, &pkg).map_err(|e| e.join("\n"))?;
    let c = &m["artifact"]["command"];
    Ok(Checked {digest:digest.into(), summary:format!(
        "verified command {n}: {} (command_prints, {} audited roots, leanchecker + lean4lean, artifact sha256 {digest})\nrequires {} and {}",
        selection.description,roots.len(),c["requires"].as_str().ok_or("missing runtime contract")?,c["host"].as_str().ok_or("missing host contract")?)})
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replay_needs_bodies_for_every_root_in_the_correct_namespace() {
        let roots = BTreeSet::from(["command_prints".to_string(), "c_2_outcome".to_string()]);
        let partial = r#"{"version":1}
{"in":1,"str":{"pre":0,"str":"command_prints"}}
{"thm":{"name":1,"value":27}}
{"in":2,"str":{"pre":1,"str":"c_2_outcome"}}
{"thm":{"name":2,"value":82}}
{"in":3,"str":{"pre":0,"str":"c_2_outcome"}}
{"thm":{"name":3,"value":null}}
"#;
        assert!(require_bodies(&b""[..], &roots).is_err());
        assert!(require_bodies(partial.as_bytes(), &roots).is_err());
        let full = partial.to_owned() + r#"{"thm":{"name":3,"value":93}}"#;
        require_bodies(full.as_bytes(), &roots).unwrap();
    }
}
