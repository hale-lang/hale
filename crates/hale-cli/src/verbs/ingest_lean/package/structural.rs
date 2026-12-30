//! A structural claim, its command, and the print adapter share an
//! equation namespace. Inspect direct dependencies before imports are
//! folded. A helper reachable through another proof is not an invocation.
use super::{ordinal, rows, theorem, BTreeMap, BTreeSet, Command, Decl, Path, Value};
use std::fmt::Write;

// A package may omit a structural projection or just its optional
// outcome. The declaration is still a model root in Proofs.lean.
// Check ownership before counting a linked claim or command, even
// when that name has not been selected as a model root elsewhere.
pub(super) fn artifact_root<'a>(row: &'a Value, key: &str) -> Result<&'a str, String> {
    let name = theorem(row, key)?;
    if name.starts_with("structural_parser_")
        && (key != "parser_execution" || row["scope"] != "worker")
    {
        return Err(format!("parser worker {name} cannot certify a caller"));
    }
    if name.starts_with("structural_update_")
        && (key != "update_execution" || row["profile"] != "structural-update")
    {
        return Err(format!("state update {name} cannot certify a caller"));
    }
    if name.starts_with("structural_words_")
        && (key != "word_execution" || row["profile"] != "structural-word")
    {
        return Err(format!("word helper {name} cannot certify a caller"));
    }
    let Some(claim) = name.strip_prefix("c_") else {
        return Ok(name);
    };
    let (owner, role) = claim.split_once('_').unwrap_or((claim, ""));
    let Ok(id) = owner.parse::<u64>() else {
        return Ok(name);
    };
    let print = role
        .strip_prefix("print_")
        .and_then(|s| s.split_once("_as_"))
        .is_some_and(|(i, r)| i.parse::<u64>().is_ok() && r.parse::<u64>().is_ok());
    // Bytes and capacity describe the model even when the optional
    // projection inventory has been removed.
    if role.strip_prefix('f').and_then(|s| s.split_once("_via_"))
        .is_some_and(|(f, c)| f.parse::<u64>().is_ok() && c.parse::<u64>().is_ok())
    {
        return Err(format!("source reader use {name} cannot certify another role"));
    }
    if role.contains("_via_") && role.contains("_frame_") {
        // Only the conditional frame inventory reads this key. The
        // caller must never fill a binding, command or worker slot.
        let stream = role
            .strip_suffix("_stream")
            .and_then(|name| name.rsplit_once("_executed_prefix"))
            .is_some_and(|(_, index)| index.parse::<usize>().is_ok());
        if key == "frame_execution"
            && (role.ends_with("_executed_final") || role.ends_with("_executed_blocks") || stream)
        {
            return Ok(name);
        }
        return Err(format!("frame stages {name} cannot certify another role"));
    }
    if role.ends_with("_publish") || role.ends_with("_prepared") || role.ends_with("_delivered") {
        return Err(format!("publication {name} cannot certify another role"));
    }
    if role
        .strip_prefix('f')
        .and_then(|s| s.split_once("_write_"))
        .is_some_and(|(f, w)| f.parse::<u64>().is_ok() && w.parse::<u64>().is_ok())
    {
        return Err(format!(
            "output writer publication {name} cannot certify another role"
        ));
    }
    if role
        .strip_prefix('f')
        .and_then(|s| s.split_once("_produce_write_"))
        .is_some_and(|(f, w)| f.parse::<u64>().is_ok() && w.parse::<u64>().is_ok())
    {
        return Err(format!(
            "producer-to-writer publication {name} cannot certify another role"
        ));
    }
    if role.ends_with("_observed") {
        return Err(format!(
            "reader comparison {name} cannot certify another role"
        ));
    }
    if role.ends_with("_member_bytes") {
        return Err(format!(
            "partial group proof {name} cannot certify another role"
        ));
    }
    if role == "size" || role.starts_with("capacity") {
        return Err(format!("model proof {name} is not an artifact binding"));
    }
    if matches!(role, "" | "projection" | "command" | "outcome") || print {
        return Err(format!("model proof {name} cannot certify an artifact"));
    }
    if row.get("ordinal").is_some() && ordinal(row)? != id {
        return Err(format!("artifact proof {name} belongs to claim {id}"));
    }
    Ok(name)
}

pub(super) fn check(row: &Value, declarations: &BTreeMap<String, Decl>) -> Result<(), String> {
    let id = ordinal(row)?;
    let ns = format!("HaleIR.Equations{id}.");
    let get = |name: &str| {
        declarations
            .get(name)
            .ok_or_else(|| format!("missing structural dependency `{name}`"))
    };
    let indices = |uses: &BTreeSet<String>, field: &str| -> Result<BTreeSet<u64>, String> {
        uses.iter()
            .filter_map(|dep| {
                let (_, part) = dep.strip_prefix("HaleIR.Equations")?.split_once('.')?;
                let index = part.strip_prefix(field)?.parse::<u64>().ok()?;
                Some(if dep == &format!("{ns}{field}{index}") {
                    Ok(index)
                } else {
                    Err(format!(
                        "foreign structural dependency `{dep}` for claim {id}"
                    ))
                })
            })
            .collect()
    };

    let projected = rows(row, "functions")?
        .iter()
        .map(|f| f["index"].as_u64().ok_or("missing projection index"))
        .collect::<Result<BTreeSet<_>, _>>()?;
    let projection = get(theorem(row, "theorem")?)?;
    if indices(&projection.type_uses, "Request.r")? != projected
        || indices(&projection.proof_uses, "run_")? != projected
    {
        return Err(format!(
            "structural function dependency mismatch for claim {id}"
        ));
    }

    let members = indices(&get(&format!("c_{id}"))?.proof_uses, "returns_")?;
    for transfer in row["word_transfers"].as_array().into_iter().flatten() {
        let name = theorem(transfer, "theorem")?;
        let proof = get(name)?;
        let i = transfer["request"]
            .as_u64()
            .ok_or("missing transfer request")?;
        let r = transfer["reference"]
            .as_u64()
            .ok_or("missing transfer reference")?;
        let request = BTreeSet::from([i]);
        if !members.contains(&i)
            || indices(&proof.type_uses, "Request.r")? != request
            || indices(&proof.type_uses, "f")? != BTreeSet::from([r])
            || indices(&proof.proof_uses, "run_")? != request
            || indices(&proof.proof_uses, "returns_")? != request
        {
            return Err(format!("structural print dependency mismatch for {name}"));
        }
    }

    let Some(command) = row["command"].as_str() else {
        return Ok(());
    };
    let projects = |name: &str, result: &str| {
        let proof = get(name)?;
        if !proof
            .type_uses
            .contains("HaleIR.Structural.Command.Projects")
            || !["source", "command", result]
                .iter()
                .all(|x| proof.type_uses.contains(&format!("{ns}{x}")))
        {
            return Err(format!("structural command type mismatch for {name}"));
        }
        Ok(proof)
    };
    // The entry may use only a subset of the projected requests, or
    // none after substitution of a pure, unused local initializer.
    let checked = projects(command, "commandResult")?;
    let calls = indices(&get(&format!("{ns}command"))?.proof_uses, "Request.r")?;
    if !calls.is_subset(&projected)
        || indices(&checked.proof_uses, "run_")? != calls
        || indices(&get(&format!("{ns}commandResult"))?.proof_uses, "f")? != calls
    {
        return Err(format!(
            "structural command dependency mismatch for {command}"
        ));
    }
    if let Some(outcome) = row["outcome"].as_str() {
        let proof = projects(outcome, "specifiedResult")?;
        let mut replaced = BTreeSet::new();
        // The reference itself can also be a group member. A reflexive
        // member equation supplies no replacement in the observation.
        for i in members.intersection(&calls) {
            let agreement = get(&format!("{ns}returns_{i}"))?;
            // Unary agreements compare curried functions directly. For
            // product inputs the theorem compares two entry wrappers.
            // Never erase the distinction by following arbitrary helpers.
            let direct = indices(&agreement.type_uses, "f")?;
            let entries = indices(&agreement.type_uses, "entry")?;
            let targets = match (direct.is_empty(), entries.is_empty()) {
                (false, true) => direct,
                (true, false) => {
                    for j in &entries {
                        let wrapper = get(&format!("{ns}entry{j}"))?;
                        if indices(&wrapper.proof_uses, "f")? != BTreeSet::from([*j]) {
                            return Err(format!("structural wrapper mismatch for entry{j}"));
                        }
                    }
                    entries
                }
                _ => return Err(format!("structural member type mismatch for returns_{i}")),
            };
            if !targets.contains(i) || targets.len() > 2 || !targets.is_subset(&projected) {
                return Err(format!(
                    "structural member dependency mismatch for returns_{i}"
                ));
            }
            if targets.len() == 2 {
                replaced.insert(*i);
            }
        }
        if !proof.proof_uses.contains(command)
            || replaced.is_empty()
            || indices(&proof.proof_uses, "returns_")? != replaced
        {
            return Err(format!(
                "structural outcome dependency mismatch for {outcome}"
            ));
        }
    }
    Ok(())
}

/// A command that lists its source calls claims three things about one
/// linked run: what it printed, that the printed word is the claim's
/// own outcome, and that the source makes the listed calls. Each has to
/// be about this run and this source, so follow the direct uses.
pub(super) fn linked(
    artifact: &Value,
    declarations: &BTreeMap<String, Decl>,
) -> Result<(), String> {
    let command = &artifact["command"];
    let wasm = artifact["target"]
        .as_str()
        .is_some_and(|t| t.starts_with("wasm32"));
    let returned = wasm
        && declarations
            .get("WasmCommand.report")
            .is_some_and(|d| d.proof_uses.contains("HaleWasm.inspectedProgram"));
    if wasm
        && (command.get("returned_values").is_some() != returned
            || (returned && command["returned_values"] != true))
    {
        return Err("Wasm returned value evidence mismatch".into());
    }
    let structural_wasm = wasm
        && (returned
            || artifact["profile"] == "hale-command-v1"
            || command.get("input_frame").is_some()
            || command.get("reference_outcome").is_some());
    if !structural_wasm && command.get("calls").is_none() {
        return Ok(());
    }
    let id = ordinal(command)?;
    let ns = format!("HaleIR.Equations{id}.");
    let uses = |name: &str, statement: &[&str], proof: &[&str]| {
        let d = declarations
            .get(name)
            .ok_or_else(|| format!("missing command dependency `{name}`"))?;
        let stated = statement.iter().all(|x| d.type_uses.contains(*x));
        let proved = proof.iter().all(|x| d.proof_uses.contains(*x));
        if stated && proved {
            Ok(())
        } else {
            Err(format!("linked command dependency mismatch for {name}"))
        }
    };
    let run = theorem(command, "theorem")?;
    let prints = theorem(command, "prints")?;
    let calls = theorem(command, "calls")?;
    let name = |x: &str| format!("{ns}{x}");
    let [source, program, list, word] =
        ["source", "command", "commandCalls", "sourcePrinted"].map(name);
    uses(
        calls,
        &[
            "HaleIR.Structural.Command.Traced",
            &source,
            &program,
            &list,
            &word,
        ],
        &[],
    )?;
    if returned {
        let input = theorem(command, "input_frame")?;
        let outcome = theorem(command, "reference_outcome")?;
        if (run, calls, prints, input)
            != (
                "command_checked",
                "command_calls",
                "command_prints",
                "command_input",
            )
            || command["assertions"] != 0
            || outcome != format!("c_{id}_outcome")
        {
            return Err("invalid Wasm returned value roots".into());
        }
        uses(
            "WasmCommand.report",
            &[],
            &[
                "artifactBytes",
                "HaleWasm.inspectedProgram",
                "WasmCommand.fromSource",
            ],
        )?;
        uses(
            "WasmCommand.fromSource",
            &[],
            &[
                &list,
                "artifactBytes",
                "HaleWasm.Heap.indices",
                "WasmCommand.answers",
            ],
        )?;
        uses(
            "WasmCommand.answers",
            &[],
            &["HaleWasm.Heap.answers", "artifactBytes"],
        )?;
        uses(
            input,
            &["HaleWasm.Heap.located", "HaleWasm.Heap.Stored"],
            &["HaleWasm.Heap.located_stored"],
        )?;
        let label = crate::verbs::lean_evidence::label("wasm_return", command);
        let mut evidence = vec!["HaleWasm.Heap.indices", "artifactBytes"];
        if command.get("consumer_if_inlined").is_some() {
            evidence.push(&list);
        }
        uses(&label, &[], &evidence)?;
        uses(
            "targetCommand",
            &[],
            &["HaleWasm.Heap.returned", &label, "WasmCommand.report"],
        )?;
    } else if wasm {
        let input = theorem(command, "input_frame")?;
        let outcome = theorem(command, "reference_outcome")?;
        let i = command["printed"]
            .as_u64()
            .ok_or("missing printed request")?;
        let r = command["reference"]
            .as_u64()
            .ok_or("missing print reference")?;
        if (run, calls, prints, input)
            != (
                "command_checked",
                "command_calls",
                "command_prints",
                "command_input",
            )
            || outcome != format!("c_{id}_outcome")
        {
            return Err("invalid Wasm structural command roots".into());
        }
        // Follow the linked bytes, ordered calls, decoder and print
        // transfer independently. A model theorem cannot fill any slot.
        uses(
            "WasmCommand.report",
            &[],
            &["artifactBytes", "HaleWasm.program"],
        )?;
        uses(
            "WasmCommand.expand",
            &[],
            &[&name(&format!("Request.r{i}")), &name(&format!("calls{i}"))],
        )?;
        uses(
            input,
            &[
                "HaleWasm.actual",
                "WasmCommand.decode",
                "HaleWasm.Heap.Stored",
                "WasmCommand.image",
            ],
            &["WasmCommand.represent", "WasmCommand.readback"],
        )?;
        uses(
            run,
            &[
                "artifactBytes",
                "HaleWasm.Observed",
                "WasmCommand.script",
                "WasmCommand.report",
                "WasmCommand.decode",
                "HaleWasm.Script.requests",
                "WasmCommand.expand",
                "HaleIR.Structural.Command.Traced",
                &source,
                &program,
                &list,
                &name("specifiedResult"),
            ],
            &["HaleWasm.observed", calls, outcome],
        )?;
        return uses(
            prints,
            &[
                "HaleIR.PrintsWord",
                "HaleWasm.stdout",
                "HaleWasm.status",
                "WasmCommand.report",
                &name(&format!("f{r}")),
            ],
            &[
                run,
                &format!("c_{id}_print_{i}_as_{r}"),
                &name(&format!("run_{i}")),
            ],
        );
    }
    uses(run, &["targetCommand", "sourceCommand"], &[])?;
    uses("sourceCommand", &[], &[&word])?;
    // The linked calls are compared with the list the source is proved
    // to make, inside the run itself.
    if !returned {
        uses("targetCommand", &[], &["commandProgram", "commandImage"])?;
        uses("commandProgram", &[], &[&name("fromSource")])?;
        uses(&name("fromSource"), &[], &[&list])?;
    }
    uses(prints, &["HaleIR.PrintsWord", "targetCommand"], &[run])?;
    if command.get("reference_outcome").is_some() {
        let outcome = theorem(command, "reference_outcome")?;
        if outcome != format!("c_{id}_outcome") {
            return Err(format!("linked command cites a foreign outcome {outcome}"));
        }
        uses(prints, &["referencePrinted"], &["command_reference"])?;
        uses(
            "command_reference",
            &["referencePrinted", &word],
            &[outcome, calls],
        )?;
    }
    Ok(())
}

/// Verify the exact observations of each selected structural entry.
/// Inventory has checked the canonical names. Use only numbers from
/// these rows to construct the imported constants.
pub(super) fn observations(
    m: &Value,
    declarations: &BTreeMap<String, Decl>,
    lake: &Path,
    dir: &Path,
    out: &Path,
) -> Result<(), String> {
    let mut checks = String::new();
    for row in m["structural_projections"].as_array().into_iter().flatten() {
        let id = ordinal(row)?;
        let ns = format!("HaleIR.Equations{id}");
        for (role, result) in [("command", "commandResult"), ("outcome", "specifiedResult")] {
            if row.get(role).is_some() {
                writeln!(checks,
                    "example : HaleIR.Structural.Command.Projects {ns}.source {ns}.command {ns}.{result} := @c_{id}_{role}"
                ).unwrap();
            }
        }
        for t in row["word_transfers"].as_array().into_iter().flatten() {
            let i = t["request"].as_u64().ok_or("missing transfer request")?;
            let r = t["reference"]
                .as_u64()
                .ok_or("missing transfer reference")?;
            writeln!(
                checks,
                "run_cmd Lean.Elab.Command.liftTermElabM do
  checkPrint `c_{id}_print_{i}_as_{r} `{ns}.source `{ns}.Request.r{i} `{ns}.f{r}"
            )
            .unwrap();
        }
    }
    let command = &m["artifact"]["command"];
    if command["returned_values"] == true {
        use crate::verbs::lean_evidence::{label, lean_list, wasm_services};

        let id = ordinal(command)?;
        let names = rows(command, "dependencies")?
            .iter()
            .map(|index| {
                let i = index.as_u64().ok_or("missing Wasm command dependency")?;
                Ok(format!("WasmCommand.sourceName{i}"))
            })
            .collect::<Result<Vec<_>, String>>()?;
        let symbols = lean_list(&names);
        let services = wasm_services();
        let boundary = label("wasm_return", command);
        writeln!(
            checks,
            "
private def expectedInspector (c : HaleWasm.Trace.Invocation) : Bool :=
  !(HaleWasm.Heap.indices artifactBytes {symbols}).contains c.index ||
    HaleIR.Equations{id}.commandCalls.any (WasmCommand.answers c)
private def expectedReport :=
  HaleWasm.inspectedProgram artifactBytes {services} (some WasmCommand.fromSource)
private def expectedTarget := HaleWasm.Heap.returned {boundary} WasmCommand.report

run_cmd Lean.Elab.Command.liftTermElabM do
  checkWasmInspector `WasmCommand.fromSource ``expectedInspector
  checkWasmInspector `WasmCommand.report ``expectedReport
  checkWasmInspector `targetCommand ``expectedTarget

example : HaleCommand.agrees sourceCommand targetCommand := command_checked
example : HaleIR.Equations{id}.sourcePrinted = referencePrinted := command_reference
example : HaleIR.PrintsWord HaleWasm.stdout HaleWasm.status (fun _ : Unit => True)
    (fun _ => targetCommand) (fun _ => referencePrinted) := command_prints"
        )
        .unwrap();
    } else if command.get("input_frame").is_some()
        && m["artifact"]["target"]
            .as_str()
            .is_some_and(|t| t.starts_with("wasm32"))
    {
        let id = ordinal(command)?;
        let ns = format!("HaleIR.Equations{id}");
        let r = command["reference"]
            .as_u64()
            .ok_or("missing print reference")?;
        let count = command["assertions"]
            .as_u64()
            .ok_or("missing assertion count")?;
        writeln!(
            checks,
            "
example : WasmCommand.script.assertions.length = {count} := rfl
example : HaleIR.PrintsWord HaleWasm.stdout HaleWasm.status (fun _ : Unit => True)
    (fun _ => WasmCommand.report.map HaleWasm.Report.output)
    (fun _ => {ns}.f{r} WasmCommand.script.finalCall.input) := command_prints"
        )
        .unwrap();
    }
    let mut references = super::origin::references(m, declarations)?;
    super::spine::check_output_theories(m, dir)?;
    super::native_output::check_theories(m, dir)?;
    // Native recursive maps have checks of their own (`native_spine`).
    references.push_str(&if super::native_spine::native(m) {
        super::native_spine::checks(m, declarations)?
    } else {
        super::spine::checks(m, declarations)?
    });
    // The straight-line native callers of the same claims.
    references.push_str(&super::native_frame::checks(m, declarations)?);
    references.push_str(&super::native_output::checks(m, declarations)?);
    if checks.is_empty() && references.is_empty() {
        return Ok(());
    }
    let helper = out.join("CheckStructural.lean");
    // A scalar-only package need not define the structural command vocabulary.
    let header = if checks.is_empty() {
        "import Main\nimport Lean"
    } else {
        include_str!("../../../../../../lean/Verification/CheckStructural.lean")
    };
    if !references.is_empty() {
        checks.push_str(include_str!(
            "../../../../../../lean/Verification/CheckReference.lean"
        ));
        checks.push_str(&references);
    }
    std::fs::write(&helper, format!("{header}\n{checks}")).map_err(|e| e.to_string())?;
    let mem_limit = std::env::var("HALE_INGEST_LEAN_MAX_MEMORY_MB")
        .ok()
        .filter(|s| !s.is_empty() && s.chars().all(|c| c.is_ascii_digit()))
        .unwrap_or_else(|| "8192".into());
    let output = Command::new(lake)
        .current_dir(dir)
        .args(["env", "lean", "-M", &mem_limit])
        .arg(&helper)
        .output()
        .map_err(|e| e.to_string())?;
    check_structural_lean_status(
        output.status.code(),
        &String::from_utf8_lossy(&output.stdout),
        &String::from_utf8_lossy(&output.stderr),
        !references.is_empty(),
    )
}

fn lean_error_summary(combined: &str) -> String {
    let mut errors = Vec::new();
    for raw in combined.lines() {
        let line = raw.trim();
        let msg = if let Some((_, rest)) = line.split_once(": error: ") {
            Some(rest)
        } else {
            line.strip_prefix("error: ")
        };
        if let Some(m) = msg {
            let clean = m.split_whitespace().collect::<Vec<_>>().join(" ");
            if !clean.is_empty() && !errors.contains(&clean) {
                errors.push(clean);
            }
        }
    }
    if errors.is_empty() {
        combined
            .lines()
            .map(str::trim)
            .find(|l| !l.is_empty())
            .map(|l| l.split_whitespace().collect::<Vec<_>>().join(" "))
            .unwrap_or_default()
    } else {
        errors.join("; ")
    }
}

fn check_structural_lean_status(
    status_code: Option<i32>,
    stdout: &str,
    stderr: &str,
    with_references: bool,
) -> Result<(), String> {
    let combined = format!("{stdout}\n{stderr}");
    let resource_or_abnormal = status_code.is_none()
        || matches!(status_code, Some(124 | 134 | 137 | 139))
        || combined.contains("PANIC")
        || crate::verbs::check::lean::is_resource_limit(&combined);
    if status_code == Some(0) && !resource_or_abnormal {
        return Ok(());
    }
    let detail = lean_error_summary(&combined);
    if resource_or_abnormal {
        let why = if detail.is_empty() {
            format!("terminated abnormally (status {status_code:?})")
        } else {
            detail
        };
        return Err(format!(
            "Lean hit a resource limit or abnormal exit while checking structural observations (not a refusal): {why}"
        ));
    }
    let prefix = if with_references {
        "could not confirm linked reference or structural observations against the imported package"
    } else {
        "could not confirm structural observations against the imported package"
    };
    Err(if detail.is_empty() {
        prefix.into()
    } else {
        format!("{prefix}: {detail}")
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn qualify(s: &str) -> String {
        if s.starts_with("c_") || s.starts_with("HaleIR.") {
            s.into()
        } else {
            format!("HaleIR.Equations4.{s}")
        }
    }

    fn declarations() -> BTreeMap<String, Decl> {
        // 1 is the member, 2 the reference and 7 an internal helper.
        // The reference also belongs to this group.
        let command = "HaleIR.Structural.Command.Projects source command commandResult";
        let outcome = "HaleIR.Structural.Command.Projects source command specifiedResult";
        [
            ("c_4", "f1 f2", "returns_1 returns_2"),
            (
                "c_4_projection",
                "Request.r1 Request.r2 Request.r7",
                "run_1 run_2 run_7",
            ),
            ("c_4_print_1_as_2", "Request.r1 f2", "run_1 returns_1"),
            ("command", "", "Request.r1 Request.r2"),
            ("commandResult", "", "f1 f2"),
            ("c_4_command", command, "run_1 run_2"),
            ("returns_1", "f1 f2", ""),
            ("returns_2", "f2", ""),
            ("c_4_outcome", outcome, "c_4_command returns_1"),
        ]
        .into_iter()
        .map(|(name, ty, body)| {
            let names = |xs: &str| xs.split_whitespace().map(qualify).collect::<Vec<_>>();
            let d = json!({"name":qualify(name), "module":"Proofs", "kind":"theorem",
                "signature":"", "sorry":false, "unsafe":false, "native_decide":false,
                "type_uses":names(ty), "proof_uses":names(body)});
            (qualify(name), serde_json::from_value(d).unwrap())
        })
        .collect()
    }

    #[test]
    fn optional_structural_proofs_cannot_be_reassigned_to_linked_evidence() {
        let inventory = super::super::inventory;
        let mut manifest = json!({
            "theorems":[{"ordinal":4,"theorem":"c_4"},{"ordinal":5,"theorem":"c_5"}],
            "not_emitted":[], "files":{"Artifact.lean":"digest"},
            "artifact":{
                "bindings":[{"ordinal":5,"theorem":"c_5_bytes","cost_theorem":"c_5_cost"}],
                "entries":[{"execution":"dispatch_checked"}],
                "coverage":{"call_sites":[{"enclosing_theorem":"owner"}]},
                "command":{"theorem":"command_checked","reference_outcome":"c_4_outcome",
                    "prints":"command_prints","input_frame":"command_input",
                    "evidence":"instruction-semantics"}
            }
        });
        // Even if the optional projection row is missing, referencing
        // the outcome does not itself establish a linked claim.
        let (roots, report) = inventory(&manifest).unwrap();
        assert_eq!(report["linked_claims"], 1);
        assert_eq!(report["model_only_ordinals"], json!([4]));
        assert!(!roots.contains("c_4_outcome"));
        for root in [
            "c_4",
            "c_4_outcome",
            "c_4_command",
            "c_4_print_1_as_2",
            "c_4_projection",
            "c_4_capacity",
            "c_4_capacity_bytes",
            "c_4_capacity_buffer",
        ] {
            for path in [
                "/bindings/0/theorem",
                "/bindings/0/cost_theorem",
                "/command/theorem",
                "/command/prints",
                "/command/input_frame",
                "/entries/0/execution",
                "/coverage/call_sites/0/enclosing_theorem",
            ] {
                let mut bad = manifest.clone();
                *bad["artifact"].pointer_mut(path).unwrap() = json!(root);
                let error = inventory(&bad).unwrap_err();
                assert!(
                    error.contains("model proof") && error.contains(root),
                    "{path}: {error}"
                );
            }
        }
        // Keep a genuine artifact root but move the binding to a sibling.
        manifest["artifact"]["bindings"][0]["ordinal"] = json!(4);
        assert!(inventory(&manifest)
            .unwrap_err()
            .contains("belongs to claim 5"));
    }

    #[test]
    fn check_direct_requests_and_member_dependencies_before_folding() {
        let row = json!({"ordinal":4,"theorem":"c_4_projection",
            "functions":[{"index":1,"name":"apply"},{"index":2,"name":"reference"},{"index":7,"name":"helper"}],
            "command":"c_4_command","outcome":"c_4_outcome",
            "word_transfers":[{"request":1,"reference":2,"theorem":"c_4_print_1_as_2",
                "conditional":true,"requires":["member_execution","prints_word"]}]});
        check(&row, &declarations()).unwrap();
        let products = || {
            let mut product = declarations();
            for i in [1, 2] {
                let mut wrapper = declarations().remove(&qualify("commandResult")).unwrap();
                wrapper.proof_uses = BTreeSet::from([qualify(&format!("f{i}"))]);
                product.insert(qualify(&format!("entry{i}")), wrapper);
                let member = product.get_mut(&qualify(&format!("returns_{i}"))).unwrap();
                member.type_uses = (i..=2).map(|j| qualify(&format!("entry{j}"))).collect();
            }
            product
        };
        let mut product = products();
        check(&row, &product).unwrap();
        for (name, wrong) in [
            ("returns_2", "HaleIR.Equations8.entry2"),
            ("returns_2", "f2"),
            ("returns_1", "entry7"),
        ] {
            let mut forged = products();
            forged
                .get_mut(&qualify(name))
                .unwrap()
                .type_uses
                .insert(qualify(wrong));
            assert!(check(&row, &forged).is_err(), "{name}: {wrong}");
        }
        product.get_mut(&qualify("entry2")).unwrap().proof_uses = BTreeSet::from([qualify("f1")]);
        assert!(check(&row, &product).is_err());

        let mut wrong = row.clone();
        wrong["functions"][2]["index"] = json!(9);
        // Distinct indices and correct root names still pass inventory.
        let m = json!({"theorems":[{"ordinal":4,"theorem":"c_4"}],"not_emitted":[],
            "structural_projections":[wrong]});
        super::super::inventory(&m).unwrap();
        assert!(check(&wrong, &declarations()).is_err());

        for (root, old, new, in_type) in [
            ("c_4_projection", "run_7", "run_9", false),
            ("c_4_projection", "Request.r7", "Request.r9", true),
            ("c_4_print_1_as_2", "f2", "f7", true),
            ("c_4_print_1_as_2", "Request.r1", "Request.r2", true),
            (
                "c_4_print_1_as_2",
                "run_1",
                "HaleIR.Equations8.run_1",
                false,
            ),
            ("c_4_print_1_as_2", "returns_1", "returns_2", false),
            ("command", "Request.r1", "Request.r7", false),
            ("commandResult", "f1", "f7", false),
            ("c_4_command", "run_1", "run_7", false),
            ("c_4_outcome", "specifiedResult", "commandResult", true),
            ("c_4_outcome", "c_4_command", "c_8_command", false),
            ("c_4_outcome", "returns_1", "returns_2", false),
        ] {
            let mut ds = declarations();
            let d = ds.get_mut(&qualify(root)).unwrap();
            let deps = if in_type {
                &mut d.type_uses
            } else {
                &mut d.proof_uses
            };
            assert!(deps.remove(&qualify(old)));
            deps.insert(qualify(new));
            assert!(check(&row, &ds).is_err(), "{root} {old} -> {new}");
        }

        // Previously emitted subsets still work. A command can contain
        // just a literal print after substitution of a pure initializer.
        let mut partial = row;
        for key in ["outcome", "word_transfers", "command"] {
            partial.as_object_mut().unwrap().remove(key);
            check(&partial, &declarations()).unwrap();
        }
        partial["command"] = json!("c_4_command");
        let mut ds = declarations();
        for name in ["command", "commandResult", "c_4_command"] {
            ds.get_mut(&qualify(name)).unwrap().proof_uses.clear();
        }
        check(&partial, &ds).unwrap();
    }

    #[test]
    fn structural_lean_failures_distinguish_resource_limits_from_semantic_mismatches() {
        super::check_structural_lean_status(Some(0), "", "", true).unwrap();

        for (code, out, err) in [
            (
                Some(1),
                "CheckStructural.lean:185:0: error: (deterministic) timeout at `whnf`, maximum number of heartbeats (200000) has been reached",
                "",
            ),
            (
                Some(1),
                "",
                "CheckStructural.lean:185:0: error: excessive memory consumption detected at `whnf` (threshold: 4096 MiB)",
            ),
            (None, "", ""),
            (Some(137), "", "Killed"),
            (Some(0), "", "PANIC at Lean.Kernel"),
        ] {
            let msg = super::check_structural_lean_status(code, out, err, true).unwrap_err();
            assert!(msg.contains("not a refusal"), "{msg}");
            assert!(!msg.contains("could not confirm"), "{msg}");
        }

        let worker_err = super::check_structural_lean_status(
            Some(1),
            "/tmp/CheckStructural.lean:201:0: error: exact statement mismatch for frame_0_5_worker (native caller worker)",
            "",
            true,
        )
        .unwrap_err();
        assert!(
            worker_err.contains(
                "could not confirm linked reference or structural observations against the imported package: exact statement mismatch for frame_0_5_worker (native caller worker)"
            ),
            "{worker_err}"
        );
        assert!(!worker_err.contains("not a refusal"), "{worker_err}");

        let body_err = super::check_structural_lean_status(
            Some(1),
            "/tmp/CheckStructural.lean:208:0: error: exact definition mismatch for frame_0_body_5 (native caller body)",
            "",
            true,
        )
        .unwrap_err();
        assert!(
            body_err.contains("exact definition mismatch for frame_0_body_5 (native caller body)"),
            "{body_err}"
        );
        assert!(!body_err.contains("not a refusal"), "{body_err}");
    }
}
