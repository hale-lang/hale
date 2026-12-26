//! Compare the generated sampling inventory with the compiled theorem
//! graph before import folding. The manifest alone cannot supply evidence.
mod comparison;
pub(super) use comparison::confirm;

use super::{theorem, BTreeMap, Decl, Value};
use crate::verbs::lean_evidence::label;

type Dump = BTreeMap<String, Decl>;

fn proof<'a>(dump: &'a Dump, name: &str) -> Result<&'a Decl, String> {
    dump.get(name)
        .filter(|d| d.module == "Proofs" && d.theorem() && d.body_present == Some(true))
        .ok_or_else(|| format!("missing sampling proof `{name}`"))
}

fn definition(dump: &Dump, name: &str) -> bool {
    dump.get(name)
        .is_some_and(|d| d.module == "Proofs" && d.kind == "def" && d.body_present == Some(true))
}

fn linked(manifest: &Value, dump: &Dump) -> Result<(), String> {
    let artifact = &manifest["artifact"];
    let command = &artifact["command"];
    if command["theorem"] != "command_rendered"
        && command.get("sampling").is_none()
        && command["observation"] != "ordered_sampled_lines"
        && command["observation"] != "any_schedule_sampled_image"
    {
        return Ok(());
    }
    let name = theorem(command, "sampling")?;
    let row = manifest["sampling"]
        .as_array()
        .and_then(|rows| rows.iter().find(|r| r["theorem"] == name))
        .ok_or("missing linked sampling observation")?;
    let out = &row["output"];
    if command["observation"] == "any_schedule_sampled_image" {
        return linked_crew(artifact, row, dump);
    }
    let sweep = theorem(out, "command")?;
    let source = &out["source"];
    let index = command["function"]
        .as_u64()
        .ok_or("missing rendering entry")? as usize;
    // A native command names the two numbers its reader was given. The
    // rest of its row is fixed text, as a Wasm32 row is.
    let wasm = artifact["target"]
        .as_str()
        .is_some_and(|t| t.starts_with("wasm32"));
    // A command whose cells compute in binary64 has its own row: its
    // reader, its theorem and one more premise.
    let float = command["arithmetic"] == "binary64";
    let contract = if wasm && float {
        crate::verbs::lean_evidence::sampling::linked_float(index, row)
    } else if wasm {
        crate::verbs::lean_evidence::sampling::linked(index, row)
    } else {
        let number = |key: &str| {
            command[key]
                .as_u64()
                .ok_or("linked sampling contract mismatch")
        };
        let row_of = if float {
            crate::verbs::lean_evidence::sampling::linked_native_float
        } else {
            crate::verbs::lean_evidence::sampling::linked_native
        };
        row_of(index, row, number("draw")?, number("cell")?)
    };
    if source["status"] != "checked"
        || *command != contract
        || !artifact["entries"]
            .as_array()
            .is_some_and(|xs| xs.iter().any(|x| x["function"] == out["member"]))
    {
        return Err("linked sampling contract mismatch".into());
    }
    let root = dump
        .get("command_rendered")
        .ok_or("missing linked sampling theorem")?;
    let machine = dump
        .get("renderedMachine")
        .ok_or("missing linked sampling machine")?;
    let inputs = [
        theorem(source, "theorem")?,
        theorem(out, "theorem")?,
        theorem(&out["trace"], "theorem")?,
    ];
    let (corresponds, certified, reads): (_, _, &[&str]) = if wasm && float {
        (
            "HaleRaster.Float.Corresponds",
            "HaleRaster.Float.certified",
            &["HaleWasm.RasterFloat.readCommand", "artifactBytes"],
        )
    } else if wasm {
        (
            "HaleWasm.Raster.Corresponds",
            "HaleWasm.Raster.certified",
            &["HaleWasm.Raster.readCommand", "artifactBytes"],
        )
    } else if float {
        (
            "HaleRaster.Float.Corresponds",
            "HaleRaster.Float.certified",
            &[
                "HaleRaster.Native.readFloat",
                "renderTarget",
                "commandImage",
                "renderData",
            ],
        )
    } else {
        (
            "HaleRaster.Corresponds",
            "HaleRaster.certified",
            &[
                "HaleRaster.Native.read",
                "renderTarget",
                "commandImage",
                "renderData",
            ],
        )
    };
    let expected = [
        corresponds,
        "renderedMachine",
        sweep,
        theorem(source, "entry")?,
        inputs[1],
    ];
    let supplied = root
        .bindings
        .iter()
        .filter(|b| b.consumer == certified && !b.provider.contains('.'))
        .map(|b| b.provider.as_str());
    if root.module != "Artifact"
        || !root.theorem()
        || root.body_present != Some(true)
        || !expected.iter().all(|d| root.type_uses.contains(*d))
        || !supplied.eq(inputs)
        || machine.module != "Artifact"
        || machine.kind != "def"
        || machine.body_present != Some(true)
        || !reads
            .iter()
            .chain([&sweep])
            .all(|d| machine.proof_uses.contains(*d))
    {
        return Err("linked sampling dependency mismatch".into());
    }
    Ok(())
}

/// The linked theorem of a command with workers rests on one theorem for
/// each thread, about that worker's task and what was read of its code,
/// and one for the collector's handler. What the readers were applied to
/// is held to the linked file in `native_input`.
fn linked_crew(artifact: &Value, row: &Value, dump: &Dump) -> Result<(), String> {
    let command = &artifact["command"];
    let out = &row["output"];
    let crew = &out["crew"];
    let index = command["function"]
        .as_u64()
        .ok_or("missing rendering entry")? as usize;
    let workers = crew["workers"].as_u64().ok_or("missing crew workers")?;
    let wasm = artifact["target"]
        .as_str()
        .ok_or("missing linked crew target")?
        .starts_with("wasm32");
    let threads = if wasm { 0 } else { workers };
    // Each worker's theorem names the crew's arithmetic: one whose code is
    // integer arithmetic shows no cell of it computes in binary64, so a
    // package whose workers do cannot leave the binary64 premise out.
    let (works, other) = if command["code"]["arithmetic"] == "binary64" {
        ("HaleRaster.Crew.Works", "HaleRaster.Crew.WorksInteger")
    } else {
        ("HaleRaster.Crew.WorksInteger", "HaleRaster.Crew.Works")
    };
    let contract = crate::verbs::lean_evidence::sampling::linked_crew;
    if crew["status"] != "checked"
        || crew["threads"].as_u64() != Some(threads)
        || *command != contract(index, row, &command["code"], wasm)
        || !artifact["entries"]
            .as_array()
            .is_some_and(|xs| xs.iter().any(|x| x["function"] == out["member"]))
    {
        return Err("linked crew contract mismatch".into());
    }
    let (sweep, entry) = (theorem(out, "command")?, theorem(crew, "entry")?);
    let output = theorem(out, "theorem")?;
    let find = |name: &str, theorem: bool| {
        dump.get(name)
            .filter(|d| {
                d.module == "Artifact"
                    && d.body_present == Some(true)
                    && if theorem {
                        d.theorem()
                    } else {
                        d.kind == "def"
                    }
            })
            .ok_or_else(|| format!("missing linked crew declaration `{name}`"))
    };
    let holds = |uses: &std::collections::BTreeSet<String>, names: &[&str]| {
        names.iter().all(|n| uses.contains(*n))
    };
    let root = find("command_rendered", true)?;
    let collector = find("crew_collector", true)?;
    let mut good = holds(
        &root.type_uses,
        &[
            "HaleRaster.Crew.Corresponds",
            "HaleRaster.Crew.linked",
            "crewCollector",
            sweep,
            output,
        ],
    ) && holds(
        &root.proof_uses,
        &["HaleRaster.Crew.certified", "crew_collector", entry],
    ) && holds(
        &collector.type_uses,
        &[
            "HaleRaster.Crew.Handled.matches",
            "crewCollector",
            sweep,
            entry,
        ],
    ) && holds(
        &find("crewCollector", false)?.proof_uses,
        if wasm {
            &[
                "HaleRaster.Crew.Linear.collected",
                "artifactBytes",
                "crewMain",
            ]
        } else {
            &["HaleRaster.Crew.collected", "crewHandler", "crewPrints"]
        },
    ) && (!wasm
        || holds(
            &find("crewMain", false)?.proof_uses,
            &["HaleRaster.Crew.Linear.started", "artifactBytes"],
        ));
    for i in 0..workers {
        let thread = format!("crewThread_{i}");
        let checked = format!("crew_thread_{i}");
        let enters = format!("crewEntry_{i}");
        let reads: &[&str] = if wasm {
            &[
                "HaleRaster.Crew.Linear.threaded",
                "artifactBytes",
                "crewMain",
                sweep,
            ]
        } else {
            &["HaleRaster.Crew.threaded", &enters, sweep]
        };
        good = good
            && root.type_uses.contains(&thread)
            && root.proof_uses.contains(&checked)
            && !find(&checked, true)?.type_uses.contains(other)
            && holds(
                &find(&checked, true)?.type_uses,
                &[works, &thread, &format!("{entry}_{i}"), sweep, output],
            )
            && holds(&find(&thread, false)?.proof_uses, reads);
    }
    if !good {
        return Err("linked crew dependency mismatch".into());
    }
    Ok(())
}

/// The theorem of a command with workers is about the crew that is named
/// in the row, and rests on the output theorem and the crew's own sums.
fn crew(out: &Value, dump: &Dump, sampling: &str, sweep: &str) -> Result<(), String> {
    let row = &out["crew"];
    if row.is_null() {
        return Ok(());
    }
    let entry = theorem(row, "entry")?;
    let sums = theorem(row, "sums")?;
    let root = proof(dump, theorem(row, "theorem")?)?;
    let parents = |d: &Decl, consumer: &str| -> Vec<String> {
        d.bindings
            .iter()
            .filter(|b| b.consumer == consumer && !b.provider.contains('.'))
            .map(|b| b.provider.clone())
            .collect()
    };
    let reduced = proof(dump, sums)?;
    if row["status"] != "checked"
        || !definition(dump, entry)
        || !["HaleIR.Sampling.Fleet.Renders", entry, sweep]
            .iter()
            .all(|d| root.type_uses.contains(*d))
        || !["HaleIR.Sampling.Fleet.Reduced", sweep]
            .iter()
            .all(|d| reduced.type_uses.contains(*d))
        || parents(root, "HaleIR.Sampling.Fleet.source") != [theorem(out, "theorem")?, sums]
        || parents(reduced, "HaleIR.Sampling.Fleet.reduced") != [sampling]
    {
        return Err(format!("sampling crew mismatch for {sampling}"));
    }
    Ok(())
}

/// Whether a Wasm32 command row says how its cells compute as the module
/// does: `arithmetic` is `binary64` exactly where `main` keeps a binary64
/// local. `module` is the supplied file, or without one the package's
/// own `artifactBytes`, which its theorems are about.
pub(super) fn wasm_arithmetic(manifest: &Value, module: &[u8]) -> Result<(), String> {
    let command = &manifest["artifact"]["command"];
    if command["theorem"] != "command_rendered"
        || command["observation"] == "any_schedule_sampled_image"
    {
        return Ok(());
    }
    let float = crate::verbs::check::lean::float_main(module);
    if (command["arithmetic"] == "binary64") != float {
        return Err("linked sampling input mismatch".into());
    }
    Ok(())
}

/// A native linked sampling theorem is about the package's own image,
/// data and reader. Find the three again in the linked file, as the
/// compiler does, and state in Lean that the package's are those. The
/// row's two numbers are compared here. A Wasm32 package has the whole
/// module, which is compared elsewhere. Of a command with workers, what
/// its reader is applied to is compared here on every target.
pub(super) fn native_input(manifest: &Value, file: &[u8]) -> Result<Option<String>, String> {
    let artifact = &manifest["artifact"];
    let command = &artifact["command"];
    let triple = artifact["target"].as_str().unwrap_or_default();
    let crewed = command["observation"] == "any_schedule_sampled_image";
    if command["theorem"] != "command_rendered" {
        return Ok(None);
    }
    if triple.starts_with("wasm32") && !crewed {
        // The module is compared elsewhere. How its cells compute is
        // found again here, in the supplied file; without one, in the
        // package's own module (`wasm_arithmetic`).
        if !file.is_empty() {
            wasm_arithmetic(manifest, file)?;
        }
        return Ok(None);
    }
    let target = hale_types::target::TargetSpec::known()
        .into_iter()
        .find(|t| t.triple == triple)
        .ok_or("linked sampling input mismatch")?;
    if crewed {
        let row = manifest["sampling"]
            .as_array()
            .and_then(|rows| rows.iter().find(|r| r["theorem"] == command["sampling"]))
            .ok_or("linked crew input mismatch")?;
        let (defs, code) = crate::verbs::check::lean::crew_inputs(target, file, row)
            .map_err(|_| "linked crew input mismatch")?;
        if command["code"] != code {
            return Err("linked crew input mismatch".into());
        }
        let mut text = String::from("import Main\n");
        for (name, ty, value) in defs {
            text.push_str(&format!("example : {name} = ({value} : {ty}) := rfl\n"));
        }
        return Ok(Some(text));
    }
    let found = crate::verbs::check::lean::render_inputs(target, file)
        .map_err(|_| "linked sampling input mismatch")?;
    if command["draw"] != found.draw
        || command["cell"] != found.cell
        || (command["arithmetic"] == "binary64") != found.float
    {
        return Err("linked sampling input mismatch".into());
    }
    Ok(Some(format!(
        "import Main
example : renderTarget = {} := rfl
example : commandImage = ({} : HaleCommand.Image) := rfl
example : renderData = {} := rfl
",
        found.target, found.image, found.data
    )))
}

pub(super) fn check(manifest: &Value, dump: &Dump) -> Result<(), String> {
    linked(manifest, dump)?;
    let Some(rows) = manifest["sampling"].as_array() else {
        return Ok(());
    };
    for row in rows {
        let name = theorem(row, "theorem")?;
        let expected = label("sampling", row);
        let root = proof(dump, name)?;
        if !root.proof_uses.iter().eq([&expected]) {
            return Err(format!(
                "sampling evidence mismatch for {name}, regenerate the package with --lean-derive"
            ));
        }
        let mut contracts = row.clone();
        crate::verbs::lean_evidence::sampling::describe(&mut contracts);
        if &contracts != row {
            return Err(format!("sampling contract mismatch for {name}"));
        }
        let checked = proof(dump, &expected)?;
        let claim = format!("c_{}", row["ordinal"]);
        proof(dump, &claim)?;
        // The refinement can be a projection of a conjunction. Inspect
        // direct constants here, even when the argument head is And.right.
        if !checked.type_uses.contains("HaleIR.Sampling.Image")
            || !checked.proof_uses.contains("HaleIR.Sampling.checked")
            || !checked.proof_uses.contains(&claim)
        {
            return Err(format!("missing sampling refinement for {name}"));
        }
        let cap = &row["capacity"];
        if let Some(t) = cap["theorem"].as_str() {
            let bound = proof(dump, t)?;
            let range = format!("c_{}", cap["range_ordinal"]);
            proof(dump, &range)?;
            if !bound.proof_uses.contains("HaleIR.Sampling.bounded")
                || !bound.proof_uses.contains(&claim)
                || !bound.proof_uses.contains(&range)
            {
                return Err(format!("missing sampling range for {t}"));
            }
        }
        let Some(out) = row.get("output") else {
            continue;
        };
        let sweep = theorem(out, "command")?;
        let camera = format!("camera_{}_{}", row["ordinal"], row["slot"]);
        // Match actual theorem applications. Bindings are ordered by
        // consumer and argument index. Local tactic proofs have dotted
        // names and cannot stand in for a named parent theorem.
        let application =
            |part: &Value, consumer: &str, parents: &[&Value], extra: Option<&str>| {
                let Some(t) = part["theorem"].as_str() else {
                    return Ok(());
                };
                let current = proof(dump, t)?;
                let consumer = format!("HaleIR.Sampling.{consumer}");
                let supplied = current
                    .bindings
                    .iter()
                    .filter(|b| b.consumer == consumer && !b.provider.contains('.'))
                    .map(|b| Some(b.provider.as_str()));
                if !supplied.eq(parents.iter().map(|p| p["theorem"].as_str()))
                    || [Some(sweep), extra]
                        .into_iter()
                        .flatten()
                        .any(|d| !current.type_uses.contains(d) || !definition(dump, d))
                {
                    return Err(format!("sampling dependency mismatch for {t}"));
                }
                Ok(())
            };
        let trace = &out["trace"];
        let frames = &out["frames"];
        let source = &out["source"];
        let visible = &out["visibility"];
        let depth = &visible["depth"];
        let scene = &visible["scene"];
        let host = &scene["host"];
        application(out, "Sweep.certified", &[row, cap], None)?;
        application(trace, "Host.certified", &[out], None)?;
        application(frames, "Recording.certified", &[out, trace], None)?;
        application(
            source,
            "Command.project",
            &[trace],
            source["entry"].as_str(),
        )?;
        crew(out, dump, name, sweep)?;
        application(&out["variance"], "Rendered.squared", &[out], None)?;
        application(visible, "Visibility.certify", &[out], None)?;
        application(depth, "Visibility.Depth.certified", &[visible], None)?;
        application(
            scene,
            "Visibility.Orthographic.certify",
            &[out, visible, depth],
            Some(&camera),
        )?;
        application(host, "Marginal.certified", &[scene, out], Some(&camera))?;
        application(
            &scene["recording"],
            "Recording.image",
            &[frames, scene, host],
            Some(&camera),
        )?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{check, label, Dump};
    use serde_json::json;

    #[test]
    fn relabeling_does_not_remove_host_or_convergence_premises() {
        let name = "c_0_sampling_0";
        let mut original = json!({"theorem":name,"output":{
            "trace":{}, "visibility":{"status":"checked","scene":{
                "status":"checked","recording":{}
            }}
        }});
        crate::verbs::lean_evidence::sampling::describe(&mut original);
        for path in [
            "/backend/convergence_requires",
            "/output/trace/requires",
            "/output/visibility/scene/recording/requires",
        ] {
            let mut changed = original.clone();
            *changed.pointer_mut(path).unwrap() = json!([]);
            let root = json!({"name":name,"module":"Proofs","kind":"theorem","signature":"P",
                "body_present":true,"sorry":false,"unsafe":false,"native_decide":false,
                "type_uses":[],"proof_uses":[label("sampling",&changed)]});
            let dump: Dump = serde_json::from_value(json!({(name):root})).unwrap();
            let err = check(&json!({"sampling":[changed]}), &dump).unwrap_err();
            assert!(err.contains("sampling contract mismatch"), "{path} {err}");
        }
    }
}
