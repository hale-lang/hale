//! Inventory an emitted package, build its pinned Lean project and
//! extract the union of the dependency cones in one environment.
//! Never infer target coverage from the existence of a model theorem.
mod results;
mod sampling;
use super::{declarations, lake, project, sha, Decl, DUMP, USAGE};
use hale_types::proof::structural::Capacity;
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Component, Path},
    process::Command,
};

mod byte_output;
mod components;
mod device;
mod inferred;
mod lifecycle;
mod methods;
#[path = "../check/lean/native_window.rs"]
#[allow(dead_code)]
mod native_window;
mod native_frame;
mod native_output;
mod native_spine;
mod origin;
mod structural;
mod spine;
mod wasm;
mod wasm_receiver;

fn check_files(dir: &Path, manifest: &Value) -> Result<(), String> {
    let files = manifest["files"]
        .as_object()
        .ok_or("missing package files")?;
    for required in [
        "Main.lean",
        "Proofs.lean",
        "lakefile.toml",
        "lean-toolchain",
    ] {
        if !files.contains_key(required) {
            return Err(format!("missing {required} digest"));
        }
    }
    for (name, digest) in files {
        if !Path::new(name)
            .components()
            .all(|c| matches!(c, Component::Normal(_)))
        {
            return Err("invalid package path".into());
        }
        let bytes = fs::read(dir.join(name)).map_err(|e| format!("{name}: {e}"))?;
        if digest != &sha(&bytes) {
            return Err(format!("stale package file {name}"));
        }
    }
    Ok(())
}

fn repetition_rows(m: &Value) -> Result<Vec<&Value>, String> {
    let mut rows = Vec::new();
    for key in ["idempotency", "inferred_repetition"] {
        if let Some(xs) = m.get(key) {
            let xs = xs.as_array().ok_or("invalid repetition inventory")?;
            if key == "inferred_repetition" {
                for r in xs {
                    let projection = m["method_projections"].as_array().into_iter().flatten()
                        .find(|p| p["function"] == r["function"])
                        .ok_or("missing method projection for inferred repetition")?;
                    if projection["callee"] != r["callee"] {
                        return Err("direct callee mismatch for inferred repetition".into());
                    }
                }
            }
            rows.extend(xs);
        }
    }
    Ok(rows)
}

fn theorem<'a>(row: &'a Value, key: &str) -> Result<&'a str, String> {
    row[key]
        .as_str()
        .filter(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_'))
        .ok_or_else(|| format!("missing or invalid {key}"))
}

fn rows<'a>(obj: &'a Value, key: &str) -> Result<&'a [Value], String> {
    obj[key]
        .as_array()
        .map(Vec::as_slice)
        .ok_or_else(|| format!("missing {key} array"))
}

fn ordinal(row: &Value) -> Result<u64, String> {
    row["ordinal"]
        .as_u64()
        .ok_or_else(|| "missing claim ordinal".into())
}

/// How a linked proof relates bytes to its model: by recognizing a
/// fixed instruction sequence, or by interpreting the instructions.
/// Only an explicit label counts. A record with no label, or one this
/// version does not know, is reported as unknown: a package emitted
/// before the field existed must not be credited with either.
fn tally(evidence: &mut [usize; 3], record: &Value) {
    let slot = match record["evidence"].as_str() {
        Some("template") => 0,
        Some("instruction-semantics") => 1,
        _ => 2,
    };
    evidence[slot] += 1;
}

// Only the proof term establishes a bound. Check that the report
// partitions the actual destination slots before exposing coverage.
fn component_coverage(row: &Value, indices: &[u64]) -> Result<(), String> {
    let mut reports = rows(row, "components")?.iter().peekable();
    if reports.peek().is_none() || row["scope"] != "written_components"
        || row.get("source_error").is_some()
    {
        return Err("invalid vector transfer scope".into());
    }
    let mut missing = Vec::new();
    for (slot, index) in indices.iter().enumerate() {
        let Some(entry) = reports.next_if(|r| r["slot"] == slot) else {
            missing.push(slot);
            continue;
        };
        if entry["index"] != *index {
            return Err(format!("incorrect component destination at slot {slot}"));
        }
        let [lo, hi] = rows(entry, "error")? else {
            return Err(format!("missing error interval at slot {slot}"));
        };
        if !matches!((lo.as_i64(), hi.as_i64()), (Some(a), Some(b)) if a <= b) {
            return Err(format!("invalid signed error interval at slot {slot}"));
        }
    }
    if reports.next().is_some() || row["complete"] != missing.is_empty()
        || row["unresolved_slots"] != json!(missing)
    {
        return Err("inconsistent component coverage".into());
    }
    Ok(())
}

#[cfg(test)]
fn inventory(m: &Value) -> Result<(BTreeSet<&str>, Value), String> {
    inventory_with_origins(m, &mut origin::Roots::default())
}

fn inventory_with_origins<'a>(
    m: &'a Value,
    origins: &mut origin::Roots<'a>,
) -> Result<(BTreeSet<&'a str>, Value), String> {
    let mut roots = BTreeSet::new();
    let mut claims = BTreeMap::new();
    let mut vectors = BTreeMap::new();
    let mut linked = BTreeSet::new();
    for (key, emitted) in [("theorems", true), ("not_emitted", false)] {
        for row in rows(m, key)? {
            let id = ordinal(row)?;
            let proof = if emitted {
                let name = theorem(row, "theorem")?;
                if name != format!("c_{id}") {
                    return Err(format!("unexpected theorem for claim {id}"));
                }
                roots.insert(name);
                Some(name)
            } else {
                None
            };
            let verdict = if emitted {
                json!("holds")
            } else {
                row["verdict"].clone()
            };
            let mut claim = json!({
                "ordinal": id, "name": row["name"], "model": proof,
                "bindings": [], "verdict": verdict, "reason": row["reason"]
            });
            // Explanations are optional reporting metadata. Never derive
            // a root, a binding or an admission decision from one.
            if !emitted && verdict == "uncertified" {
                if let Some(p) = row.get("proof") {
                    if ordinal(p)? != id {
                        return Err(format!("proof diagnostic belongs to another claim than {id}"));
                    }
                    claim["proof"] = p.clone();
                }
            }
            if claims.insert(id, claim).is_some() {
                return Err(format!("duplicate claim ordinal {id}"));
            }
        }
    }
    if m.get("array_routines").is_some() {
        for row in rows(m, "array_routines")? {
            let id = row["function"].as_u64().ok_or("invalid array routine function")?;
            match row["status"].as_str() {
                Some("proved") => {
                    let name = theorem(row, "theorem")?;
                    if name != format!("returns_{id}") || !roots.insert(name) {
                        return Err(format!("invalid array routine for function {id}"));
                    }
                }
                Some("open") if row.get("theorem").is_none() && row["reason"].is_string() => {}
                _ => return Err(format!("invalid array routine status for function {id}")),
            }
        }
    }
    if m.get("buffers").is_some() {
        for row in rows(m, "buffers")? {
            let id = row["function"].as_u64().ok_or("invalid buffer function id")?;
            let name = theorem(row, "theorem")?;
            if name != format!("bounds_{id}") || !roots.insert(name) {
                return Err(format!("invalid buffer root for function {id}"));
            }
            if let Some(execution) = row.get("execution") {
                if row.get("store").is_none() {
                    return Err(format!("missing assignment for execution {id}"));
                }
                match execution["status"].as_str() {
                    Some("proved") => {
                        let root = theorem(execution, "theorem")?;
                        if root != format!("execution_{id}") || !roots.insert(root) {
                            return Err(format!("invalid ordered execution for function {id}"));
                        }
                    }
                    Some("open") if execution.get("theorem").is_none() => {}
                    _ => return Err(format!("invalid execution status for function {id}")),
                }
                if let Some(calls) = execution.get("calls") {
                    if execution["status"] != "proved"
                        || m["derivation"]["theorem"] != "derivation_checked"
                        || !m["files"]["Lower.lean"].is_string()
                    {
                        return Err(format!("missing execution or typed rows for function {id}"));
                    }
                    match calls["status"].as_str() {
                        Some("proved") => {
                            let root = theorem(calls, "theorem")?;
                            if root != format!("buffer_calls_{id}") || !roots.insert(root) {
                                return Err(format!("invalid call binding for function {id}"));
                            }
                        }
                        Some("open") if calls.get("theorem").is_none() && calls["reason"].is_string() => {}
                        _ => return Err(format!("invalid call binding status for function {id}")),
                    }
                }
            }
            if let Some(store) = row.get("store") {
                if store.get("words").is_some() {
                    let mut indices = Vec::new();
                    let mut offsets = BTreeSet::new();
                    for (slot, word) in rows(store, "words")?.iter().enumerate() {
                        let index = word["index"].as_u64().ok_or("invalid output index")?;
                        if word["slot"] != slot || !offsets.insert(index.wrapping_mul(8)) {
                            return Err(format!("invalid word {slot} for function {id}"));
                        }
                        indices.push(index);
                    }
                    if indices.len() < 2 {
                        return Err(format!("missing output words for function {id}"));
                    }
                    vectors.insert(id, indices);
                }
                let root = theorem(store, "theorem")?;
                if root != format!("store_{id}") || !roots.insert(root) {
                    return Err(format!("invalid store root for function {id}"));
                }
                let root = theorem(&store["little_endian"], "theorem")?;
                if root != format!("bytes_{id}") || !roots.insert(root) {
                    return Err(format!("invalid byte memory root for function {id}"));
                }
            }
        }
    }
    if m.get("external_transfers").is_some() {
        for row in rows(m, "external_transfers")? {
            let function = row["function"].as_u64().ok_or("invalid transfer function")?;
            let name = theorem(row, "theorem")?;
            if !roots.contains(format!("bounds_{function}").as_str()) || !roots.insert(name) {
                return Err(format!("invalid transfer root for function {function}"));
            }
            if let Some(indices) = vectors.get(&function) {
                if row["origin"] != "buffer" || row.get("ordinal").is_some()
                    || row.get("member").is_some() || name != format!("transfer_buffer_{function}")
                {
                    return Err(format!("invalid component transfer for function {function}"));
                }
                component_coverage(row, indices)?;
                if let Some(run) = row.get("trajectory") {
                    let ordered = theorem(run, "execution")?;
                    let root = theorem(run, "theorem")?;
                    if ordered != format!("execution_{function}")
                        || !roots.contains(ordered)
                        || root != format!("trajectory_{function}")
                        || !roots.insert(root)
                    {
                        return Err(format!(
                            "invalid repeated execution for function {function}"
                        ));
                    }
                }
            } else {
                if row.get("trajectory").is_some() {
                    return Err(format!("missing component stores for function {function}"));
                }
                let id = ordinal(row)?;
                let member = row["member"].as_u64().ok_or("invalid transfer member")?;
                if !claims.get(&id).is_some_and(|c| !c["model"].is_null())
                    || name != format!("transfer_{id}_{member}") || row.get("components").is_some()
                    || row["scope"] == "written_components" || row.get("origin").is_some()
                {
                    return Err(format!("invalid transfer root for claim {id}"));
                }
            }
            if let Some(written) = row.get("written") {
                let root = theorem(written, "theorem")?;
                if root != format!("store_{function}") || !roots.contains(root) {
                    return Err(format!("missing store evidence for transfer {name}"));
                }
                let bytes = theorem(&row["little_endian"], "theorem")?;
                if bytes != format!("bytes_{function}") || !roots.contains(bytes) {
                    return Err(format!("missing byte projection for transfer {name}"));
                }
            } else if row.get("little_endian").is_some()
                || roots.contains(format!("store_{function}").as_str())
            {
                return Err(format!("missing written result for transfer {name}"));
            }
        }
    }
    if m.get("structural_projections").is_some() {
        for row in rows(m, "structural_projections")? {
            let id = ordinal(row)?;
            let name = theorem(row, "theorem")?;
            let claim = claims.get_mut(&id).ok_or("unknown structural claim")?;
            let functions = rows(row, "functions")?;
            let mut indices = BTreeSet::new();
            let mut names = BTreeSet::new();
            for f in functions {
                let i = f["index"].as_u64().ok_or("missing projection index")?;
                let n = f["name"].as_str().ok_or("missing projection name")?;
                if n.is_empty() || !indices.insert(i) || !names.insert(n) {
                    return Err(format!("ambiguous projection for claim {id}"));
                }
            }
            if functions.is_empty() || !claim["model"].is_string()
                || name != format!("c_{id}_projection") || !roots.insert(name)
            {
                return Err(format!("invalid structural projection for claim {id}"));
            }
            if let Some(fit) = row.get("word_fit") {
                let fit = byte_output::word_fit(fit, id)?;
                if !indices.contains(&fit.reference)
                    || !fit.members.iter().all(|i| indices.contains(i))
                    || !roots.insert(fit.theorem)
                {
                    return Err(format!("invalid word fit for claim {id}"));
                }
            }
            if let Some(size) = byte_output::projected_size(row, id)? {
                if !indices.contains(&size.reference)
                    || size.producer().is_some_and(|i| !indices.contains(&i))
                    || !size.members.iter().all(|i| indices.contains(i))
                    || !roots.insert(size.theorem)
                    || size.slice.is_some_and(|name| !roots.insert(name))
                    || row.get("writer_size").is_some() || row.get("reader_bound").is_some() {
                    return Err(format!("invalid map size for claim {id}"));
                }
            }
            if let Some(root) = byte_output::size(row, id)? {
                if !indices.contains(&root.member) || !indices.contains(&root.reference)
                    || !roots.insert(root.theorem) {
                    return Err(format!("invalid {} for claim {id}", root.key()));
                }
            }
            if row.get("command").is_some() {
                let command = theorem(row, "command")?;
                if command != format!("c_{id}_command") || !roots.insert(command) {
                    return Err(format!("invalid command projection for claim {id}"));
                }
            }
            if row.get("outcome").is_some() {
                let result = theorem(row, "outcome")?;
                if row.get("command").is_none() || result != format!("c_{id}_outcome")
                    || !roots.insert(result) {
                    return Err(format!("invalid command outcome for claim {id}"));
                }
            }
            // Conditional observation transport is a model dependency.
            // Only a separate artifact proof may add a linked binding.
            if row.get("word_transfers").is_some() {
                let transfers = rows(row, "word_transfers")?;
                let reference = transfers.first().and_then(|t| t["reference"].as_u64())
                    .ok_or("missing word transfer reference")?;
                for transfer in transfers {
                    let t = theorem(transfer, "theorem")?;
                    let request = transfer["request"].as_u64().ok_or("missing word transfer request")?;
                    if !indices.contains(&request) || !indices.contains(&reference)
                        || transfer["reference"] != reference
                        || t != format!("c_{id}_print_{request}_as_{reference}")
                        || transfer["conditional"] != true
                        || transfer["requires"] != json!(["member_execution", "prints_word"])
                        || !roots.insert(t)
                    {
                        return Err(format!("invalid word transfer for claim {id}"));
                    }
                }
            }
            claim["structural_projection"] = row.clone();
        }
    }
    if m.get("sequence_bounds").is_some() {
        for bound in rows(m, "sequence_bounds")? {
            let id = ordinal(bound)?;
            let name = theorem(bound, "theorem")?;
            let claim = claims.get_mut(&id).ok_or("unknown sequence claim")?;
            let expected = bound["argument"]
                .as_u64()
                .and_then(|slot| Capacity::theorem_at(id, slot))
                .ok_or_else(|| format!("invalid capacity argument for claim {id}"))?;
            if !claim["model"].is_string()
                || name != expected
                || claim.get("sequence_bound").is_some()
                || claim["structural_projection"].get("word_fit").is_some()
                || bound["unit"] != "nonterminal_constructor"
                || bound["interpretation"] != "unsigned"
                || !roots.insert(name)
            {
                return Err(format!("invalid sequence bound for claim {id}"));
            }
            if let Some(output) = bound.get("byte_output") {
                let root = byte_output::validate(output, name, id)?;
                if claim.get("structural_projection").is_none() || !roots.insert(root) {
                    return Err(format!("invalid byte output for claim {id}"));
                }
            }
            if let Some(fit) = bound.get("word_fit") {
                let proof = theorem(fit, "theorem")?;
                if bound.get("byte_output").is_none()
                    || *fit != json!({
                        "theorem": format!("{name}_bytes"), "adapter": format!("{name}_buffer"),
                        "proves": "each_word_fits_one_byte", "scope": "model"
                    })
                    || !roots.insert(proof)
                {
                    return Err(format!("invalid word fit for claim {id}"));
                }
            }
            if let Some(fit) = bound.get("conditional_word_fit") {
                let (root, _) = byte_output::conditions(fit, id, name)?;
                if bound.get("byte_output").is_none() || bound.get("word_fit").is_some()
                    || !roots.insert(root)
                {
                    return Err(format!("invalid conditional word fit for claim {id}"));
                }
            }
            claim["sequence_bound"] = bound.clone();
        }
    }
    if m.get("sampling").is_some() {
        for row in rows(m, "sampling")? {
            let id = ordinal(row)?;
            let slot = row["slot"].as_u64().ok_or("missing accumulator slot")?;
            let inputs = row["inputs"].as_u64().ok_or("missing input count")?;
            let name = theorem(row, "theorem")?;
            if slot >= inputs || name != format!("c_{id}_sampling_{slot}")
                || !claims.get(&id).is_some_and(|c| c["model"].is_string())
                || !roots.insert(name)
            {
                return Err(format!("invalid sampling proof for claim {id}"));
            }
            if let Some(cap) = row.get("capacity") {
                let t = theorem(cap, "theorem")?;
                let range = cap["range_ordinal"].as_u64().ok_or("missing range claim")?;
                if t != format!("{name}_capacity") || range == id
                    || !claims.get(&range).is_some_and(|c| c["model"].is_string())
                    || !roots.insert(t)
                {
                    return Err(format!("invalid chunk proof for claim {id}"));
                }
            }
            if let Some(output) = row.get("output") {
                let t = theorem(output, "theorem")?;
                let n = output["draws"].as_u64().ok_or("missing sample count")?;
                let limit = row["capacity"]["max_chunk"].as_u64().ok_or("missing chunk limit")?;
                if t != format!("{name}_output") || n == 0 || n > limit
                    || !roots.insert(t)
                {
                    return Err(format!("invalid sampled output for claim {id}"));
                }
                if let Some(trace) = output.get("trace") {
                    let t = theorem(trace, "theorem")?;
                    if t != format!("{name}_trace") || trace["status"] != "conditional"
                        || !roots.insert(t)
                    {
                        return Err(format!("invalid sampled trace for claim {id}"));
                    }
                }
                if let Some(source) = output.get("source") {
                    match source["status"].as_str() {
                        Some("checked") => {
                            let t = theorem(source, "theorem")?;
                            if t != format!("{name}_command")
                                || source["entry"] != format!("sweep_{id}_{slot}_source")
                                || output.get("trace").is_none() || !roots.insert(t)
                            {
                                return Err(format!("invalid sampled command for claim {id}"));
                            }
                        }
                        Some("open") if source.get("theorem").is_none()
                            && source.get("entry").is_none()
                            && source["reason"].is_string() => {}
                        _ => return Err(format!("invalid sampled command status for claim {id}")),
                    }
                }
                if let Some(crew) = output.get("crew") {
                    // Workers have no one order of calls, so the row has
                    // neither the ordered trace nor its command.
                    if crew["status"] != "checked"
                        || theorem(crew, "theorem")? != format!("{name}_crew")
                        || theorem(crew, "sums")? != format!("{name}_sums")
                        || crew["entry"] != format!("sweep_{id}_{slot}_crew")
                        || output["source"]["status"] == "checked"
                        || output.get("trace").is_some()
                        || crew["workers"].as_u64().is_none_or(|n| {
                            n == 0 || crew["threads"].as_u64().is_none_or(|t| t > n)
                        })
                        || crew["tasks"].as_array().is_none_or(|tasks| {
                            crew["workers"].as_u64() != Some(tasks.len() as u64)
                                || tasks.iter().any(|t| {
                                    !t["locus"].is_string()
                                        || !t["fields"].is_u64()
                                        || !t["draws"].is_u64()
                                })
                        })
                        || !["collector", "handler", "topic"].iter().all(|k| crew[*k].is_string())
                        || !crew["counter"].is_u64()
                        || !crew["payload"].is_array()
                        || !roots.insert(theorem(crew, "theorem")?)
                        || !roots.insert(theorem(crew, "sums")?)
                    {
                        return Err(format!("invalid sampled crew for claim {id}"));
                    }
                }
                if let Some(frames) = output.get("frames") {
                    let t = theorem(frames, "theorem")?;
                    if t != format!("{name}_frames") || frames["status"] != "conditional"
                        || output.get("trace").is_none() || !roots.insert(t)
                    {
                        return Err(format!("invalid sampled frames for claim {id}"));
                    }
                }
                if let Some(v) = output.get("visibility") {
                    match v["status"].as_str() {
                        Some("checked") => {
                            let t = theorem(v, "theorem")?;
                            if t != format!("{name}_visibility")
                                || !roots.insert(t)
                                || ["first", "later", "missed", "overlap", "boundary"]
                                    .iter()
                                    .any(|k| v[*k].as_u64().is_none())
                            {
                                return Err(format!("invalid visibility proof for claim {id}"));
                            }
                            if let Some(depth) = v.get("depth") {
                                let name_in_package = theorem(depth, "theorem")?;
                                if name_in_package != format!("{name}_depth")
                                    || !roots.insert(name_in_package)
                                    || depth["gap_upper_bound"].as_u64().is_none()
                                {
                                    return Err(format!("invalid depth proof for claim {id}"));
                                }
                            }
                            if let Some(scene) = v.get("scene") {
                                match scene["status"].as_str() {
                                    Some("checked") => {
                                        let t = theorem(scene, "theorem")?;
                                        let axes = rows(output, "axes")?;
                                        let steps = rows(scene, "steps")?;
                                        if t != format!("{name}_scene")
                                            || !roots.insert(t)
                                            || v.get("depth").is_none()
                                            || axes.is_empty() || steps.len() != axes.len()
                                            || axes.iter().chain(steps).any(|n| n.as_u64().is_none_or(|d| d == 0))
                                            || rows(scene, "objects")?.is_empty()
                                            || scene["slab_half_width"].as_u64().is_none()
                                            || scene["background"].as_i64().is_none()
                                        {
                                            return Err(format!("invalid camera for claim {id}"));
                                        }
                                        if let Some(host) = scene.get("host") {
                                            let t = theorem(host, "theorem")?;
                                            if t != format!("{name}_marginal")
                                                || !roots.insert(t)
                                                || host["status"] != "conditional"
                                            {
                                                return Err(format!("invalid marginal law for claim {id}"));
                                            }
                                        }
                                        if let Some(recording) = scene.get("recording") {
                                            let t = theorem(recording, "theorem")?;
                                            if t != format!("{name}_recorded")
                                                || !roots.insert(t)
                                                || recording["status"] != "conditional"
                                                || scene.get("host").is_none()
                                                || output.get("frames").is_none()
                                            {
                                                return Err(format!("invalid recorded image for claim {id}"));
                                            }
                                        }
                                    }
                                    Some("open") if scene.get("theorem").is_none()
                                        && scene.get("host").is_none()
                                        && scene.get("recording").is_none() => {}
                                    _ => return Err(format!("invalid camera status for claim {id}")),
                                }
                            }
                        }
                        Some("open") if ["theorem", "depth", "scene"].iter().all(|k| v.get(*k).is_none()) => {}
                        _ => return Err(format!("invalid visibility status for claim {id}")),
                    }
                }
                if let Some(v) = output.get("variance") {
                    match v["status"].as_str() {
                        Some("checked") => {
                            let t = theorem(v, "theorem")?;
                            if t != format!("{name}_error") || v["numerator"].as_u64().is_none()
                                || v["denominator"].as_u64().unwrap_or(0) == 0 || !roots.insert(t)
                            {
                                return Err(format!("invalid error coefficient for claim {id}"));
                            }
                        }
                        Some("symbolic") if v.get("theorem").is_none() => {}
                        _ => return Err(format!("invalid variance status for claim {id}")),
                    }
                }
            }
        }
    }
    let d = &m["derivation"];
    if !d.is_null() && d.get("theorem").is_some() {
        if !m["files"]["Derivation.lean"].is_string() {
            return Err("missing derivation proof module".into());
        }
        // A claim theorem is not a substitute for checking the lower rows.
        let name = theorem(d, "theorem")?;
        if name != "derivation_checked" || d.get("skipped").is_some() {
            return Err("invalid derivation theorem".into());
        }
        roots.insert(name);
        let mut executions = BTreeSet::new();
        for run in rows(d, "runs")? {
            let id = ordinal(run)?;
            let name = theorem(run, "theorem")?;
            if !claims.get(&id).is_some_and(|c| c["model"].is_string())
                || name != format!("c_{id}_runs")
                || !executions.insert(id)
            {
                return Err(format!("invalid execution theorem for claim {id}"));
            }
            roots.insert(name);
        }
        if d.get("runs_skipped").is_some() {
            for skipped in rows(d, "runs_skipped")? {
                let id = ordinal(skipped)?;
                if !claims.get(&id).is_some_and(|c| c["model"].is_string())
                    || !executions.insert(id)
                    || skipped.get("theorem").is_some()
                {
                    return Err(format!("invalid skipped execution for claim {id}"));
                }
            }
        }
    } else if !d.is_null()
        && (!d["skipped"].is_string() || d.get("runs").is_some() || d.get("runs_skipped").is_some())
    {
        return Err("invalid derivation record".into());
    }
    let a = &m["artifact"];
    let mut sites = &[][..];
    let mut receivers = Vec::new();
    let mut evidence = [0usize; 3];
    if !a.is_null() {
        if !m["files"]["Artifact.lean"].is_string() {
            return Err("missing linked proof module".into());
        }
        for binding in rows(a, "bindings")? {
            let id = ordinal(binding)?;
            if binding.get("payload_size").is_some()
                || binding.get("traversal_bound").is_some()
                || binding.get("payload_slice").is_some()
                || binding.get("word_fit").is_some()
            {
                return Err(format!(
                    "model payload observation on a linked binding for {id}"
                ));
            }
            let row = claims
                .get_mut(&id)
                .filter(|r| r["model"].is_string())
                .ok_or_else(|| format!("artifact binding without a model theorem for {id}"))?;
            let t = origins.read(binding, "theorem")?;
            if !roots.insert(t) {
                return Err(format!("duplicate binding {t}"));
            }
            if binding.get("cost_theorem").is_some() {
                roots.insert(origins.read(binding, "cost_theorem")?);
            }
            if let Some(peer) = binding.get("reader_comparison") {
                let f = binding["function"].as_u64().ok_or("missing compared member")?;
                let name = origins.comparison(peer, id, f)?;
                if !roots.insert(name) {
                    return Err(format!("invalid reader comparison for {id}"));
                }
            }
            linked.insert(id);
            row["bindings"]
                .as_array_mut()
                .unwrap()
                .push(binding.clone());
        }
        if a.get("byte_transfers").is_some() {
            for transfer in rows(a, "byte_transfers")? {
                let id = ordinal(transfer)?;
                let row = claims.get_mut(&id).ok_or("missing publication claim")?;
                let bound = &row["sequence_bound"];
                let conditional = bound.get("conditional_word_fit").is_some();
                if !conditional && bound.get("word_fit").is_none() {
                    return Err(format!("invalid publication evidence for claim {id}: missing byte guarantee"));
                }
                let name = origins.publication(transfer, conditional, &mut roots)?;
                if !roots.insert(name)
                    || !rows(row, "bindings")?
                        .iter()
                        .any(|b| b["theorem"] == transfer["binding"])
                {
                    return Err(format!("invalid publication evidence for {name}"));
                }
                row.as_object_mut()
                    .unwrap()
                    .entry("byte_transfers")
                    .or_insert_with(|| json!([]))
                    .as_array_mut()
                    .unwrap()
                    .push(transfer.clone());
            }
        }
        // Per-member theorems remain available for replay. Neither the
        // group's linked verdict nor its public binding follows from them.
        if a.get("partial_groups").is_some() {
            for group in rows(a, "partial_groups")? {
                let id = ordinal(group)?;
                let claim = claims
                    .get_mut(&id)
                    .filter(|r| r["model"].is_string() && r.get("partial_group").is_none())
                    .ok_or_else(|| format!("invalid or duplicate partial group for {id}"))?;
                let members = rows(group, "members")?;
                if linked.contains(&id) || members.is_empty() || rows(group, "unbound")?.is_empty()
                {
                    return Err(format!(
                        "expected a proper subset of the linked group for {id}"
                    ));
                }
                for member in members {
                    if member.get("payload_size").is_some()
                        || member.get("traversal_bound").is_some()
                        || member.get("payload_slice").is_some()
                        || member.get("word_fit").is_some()
                    {
                        return Err(format!(
                            "model payload observation on a partial member for {id}"
                        ));
                    }
                    let root = origins.member(member, id)?;
                    if !roots.insert(root) {
                        return Err(format!("duplicate partial group member {root}"));
                    }
                }
                claim["partial_group"] = group.clone();
            }
        }
        // A native caller reduces a member to its callees. The claim's
        // linked verdict does not follow from it; its theorems are replayed.
        if a.get("callers").is_some() {
            for caller in rows(a, "callers")? {
                let id = ordinal(caller)?;
                let claim = claims
                    .get_mut(&id)
                    .filter(|r| r["model"].is_string())
                    .ok_or_else(|| format!("native caller without a model theorem for {id}"))?;
                for key in ["theorem", "source"] {
                    if !roots.insert(origins.read(caller, key)?) {
                        return Err(format!("duplicate native caller theorem for {id}"));
                    }
                }
                for d in rows(caller, "defs")? {
                    roots.insert(origins.read(d, "theorem")?);
                }
                if caller.get("worker").is_some_and(|w| !w.is_null()) {
                    roots.insert(origins.read(&caller["worker"], "theorem")?);
                }
                claim
                    .as_object_mut()
                    .unwrap()
                    .entry("native_callers")
                    .or_insert_with(|| json!([]))
                    .as_array_mut()
                    .unwrap()
                    .push(caller.clone());
            }
        }
        if a.get("output_writers").is_some() {
            if a["target"]
                .as_str()
                .is_some_and(|t| t.starts_with("wasm32"))
            {
                return Err("top-level output_writers is only valid on native artifacts".into());
            }
            let items = rows(a, "output_writers")?;
            if items.is_empty() {
                return Err("empty native output_writers array".into());
            }
            let mut seen_writers = BTreeSet::new();
            for w in items {
                let id = ordinal(w)?;
                let f = w["function"]
                    .as_u64()
                    .ok_or("missing native output writer member function")?;
                let wf = w["writer_function"]
                    .as_u64()
                    .ok_or("missing native output writer function")?;
                if !seen_writers.insert((id, f, wf)) {
                    return Err(format!(
                        "duplicate native output writer ({id}, {f}, {wf})"
                    ));
                }
                let claim = claims
                    .get_mut(&id)
                    .filter(|r| r["model"].is_string())
                    .ok_or_else(|| format!("native output writer without a model theorem for {id}"))?;
                let bound = &claim["sequence_bound"];
                let conditional = bound.get("conditional_word_fit").is_some();
                if bound.get("byte_output").is_none()
                    || (!conditional && bound.get("word_fit").is_none())
                {
                    return Err(format!(
                        "invalid native output writer for claim {id}: missing byte guarantee"
                    ));
                }
                if !rows(claim, "bindings")?.iter().any(|b| {
                    b["function"] == f
                        && b["theorem"] == w["binding"]
                        && matches!(
                            b["observation"].as_str(),
                            Some("recursive-image" | "initialized-recursive-image")
                        )
                }) {
                    return Err(format!(
                        "native output writer for claim {id} has no matching native recursive binding"
                    ));
                }
                origins.native_output_writer(w, a, conditional, &mut roots)?;
                claim
                    .as_object_mut()
                    .unwrap()
                    .entry("output_writers")
                    .or_insert_with(|| json!([]))
                    .as_array_mut()
                    .unwrap()
                    .push(w.clone());
            }
        }
        if let Some(command) = a.get("command") {
            roots.insert(origins.read(command, "theorem")?);
            for key in ["prints", "input_frame", "calls"] {
                if command.get(key).is_some() {
                    roots.insert(origins.read(command, key)?);
                }
            }
            tally(&mut evidence, command);
        }
        if let Some(allocator) = a.get("allocator") {
            roots.insert(origins.read(allocator, "theorem")?);
            tally(&mut evidence, allocator);
            for key in ["growth", "serialization", "reservation"] {
                if let Some(record) = allocator.get(key) {
                    roots.insert(origins.read(record, "theorem")?);
                    tally(&mut evidence, record);
                }
            }
        }
        for (key, root) in [
            ("parser_results", "parser_execution"),
            ("frame_readers", "frame_execution"),
            ("word_helpers", "word_execution"),
            ("state_updates", "update_execution"),
        ] {
            if a.get(key).is_some() {
                if key == "frame_readers"
                    && (rows(a, key)?.is_empty()
                        || !a["target"].as_str().is_some_and(|t| t.starts_with("wasm32")))
                {
                    return Err("invalid Wasm frame reader inventory".into());
                }
                for helper in rows(a, key)? {
                    if !roots.insert(origins.read(helper, root)?) {
                        return Err(format!("duplicate structural helper in {key}"));
                    }
                    if key == "parser_results" {
                        if let Some(r) = helper.get("reader") {
                            for reader in std::iter::once(r).chain(r.get("tokens")) {
                                for entry in [reader, &reader["unit"], &reader["unit"]["final"]] {
                                    if !roots.insert(origins.read(entry, root)?) {
                                        return Err("duplicate parser reader".into());
                                    }
                                }
                            }
                        }
                        if let Some(blocks) = helper.get("blocks") {
                            if !roots.insert(origins.read(blocks, root)?) {
                                return Err("duplicate block worker".into());
                            }
                        }
                        if helper.get("prefixes").is_none() {
                            continue;
                        }
                        for prefix in rows(helper, "prefixes")? {
                            if !roots.insert(origins.read(prefix, root)?) {
                                return Err("duplicate parser prefix".into());
                            }
                        }
                    }
                }
            }
        }
        if a.get("frame_readers").is_some() {
            spine::frame_inventory(a)?;
        }
        for entry in rows(a, "entries")? {
            tally(&mut evidence, entry);
            if entry["abi"] == "hale-receiver" {
                receivers.push(json!({"symbol":entry["symbol"],"offsets":entry["offsets"],
                    "storage":entry["storage"],"exchange":entry["exchange"]}));
            }
            for key in [
                "invocation",
                "commit",
                "routed",
                "update",
                "storage",
                "exchange",
                "dispatch",
                "refinement",
                "execution",
                "ownership",
                "method_step",
                "repetition",
            ] {
                if entry.get(key).is_some() {
                    roots.insert(origins.read(entry, key)?);
                }
            }
            if entry.get("caller_segments").is_some() {
                for segment in rows(entry, "caller_segments")? {
                    let source = theorem(segment, "source")?;
                    let root = origins.read(segment, "theorem")?;
                    if root != format!("wasm_{source}")
                        || !rows(m, "lifecycle_pairs")?.iter().any(|row| {
                            row["function"] == entry["function"] && row["theorem"] == source
                                && ["hook", "position", "ordinal"].iter().all(|&k| row[k] == segment[k])
                                && segment["sites"] == json!([row["first_site"], row["second_site"]])
                        })
                        || !roots.insert(root)
                    {
                        return Err(format!("unmatched caller segment {root}"));
                    }
                    if segment["store"].is_object() {
                        let routed = origins.read(&segment["store"], "routed")?;
                        if routed != format!("{root}_routed") || !roots.insert(routed) {
                            return Err(format!("unmatched Wasm routed interval {routed}"));
                        }
                    }
                    if segment.get("verified").is_some() {
                        let checked = origins.read(segment, "verified")?;
                        if checked != format!("{root}_verified") || !roots.insert(checked) {
                            return Err(format!("unmatched Wasm execution witness {checked}"));
                        }
                    }
                }
            }
            for key in ["execution", "abort"] {
                if entry["runtime"].get(key).is_some() {
                    roots.insert(origins.read(&entry["runtime"], key)?);
                }
            }
            for key in ["runtime", "regions"] {
                if entry[key].get("theorem").is_some() {
                    roots.insert(origins.read(&entry[key], "theorem")?);
                }
            }
            // What every run of an entry in a scratch subregion does.
            if entry["regions"].get("execution").is_some() {
                roots.insert(origins.read(&entry["regions"], "execution")?);
            }
        }
        // The linked entries of functions over the caller's arrays. Each
        // is held to the ordered routine the same package proves.
        if a.get("buffers").is_some() {
            let mut seen = BTreeSet::new();
            for row in rows(a, "buffers")? {
                let id = row["function"].as_u64().ok_or("invalid linked buffer function")?;
                let alone = roots.contains(format!("returns_{id}").as_str());
                if !seen.insert(id) || !(alone || roots.contains(format!("bounds_{id}").as_str())) {
                    return Err(format!("invalid linked buffer row for function {id}"));
                }
                match row["status"].as_str() {
                    Some("linked") => {
                        components::linked(row, id, a["target"].as_str().unwrap_or_default())?;
                        let root = origins.read(row, "theorem")?;
                        if !(alone || roots.contains(format!("execution_{id}").as_str())) || !roots.insert(root) {
                            return Err(format!("missing source execution for linked buffer {id}"));
                        }
                        tally(&mut evidence, row);
                    }
                    Some("open") if row.get("theorem").is_none() && row["reason"].is_string() => {}
                    _ => return Err(format!("invalid linked buffer status for function {id}")),
                }
            }
        }
        if let Some(v) = a["coverage"]["call_sites"].as_array() {
            sites = v;
        }
    }
    let mut enclosed = 0;
    for site in sites {
        if !site["enclosing_theorem"].is_null() {
            roots.insert(origins.read(site, "enclosing_theorem")?);
            enclosed += 1;
        }
    }
    let repetitions = repetition_rows(m)?;
    if let Some(projections) = m.get("method_projections") {
        let mut checked = BTreeSet::new();
        for row in projections.as_array().ok_or("invalid method projections")? {
            let id = row["function"].as_u64().ok_or("missing function identity")?;
            let root = theorem(row, "theorem")?;
            if let Some(callee) = row.get("callee") {
                let target = callee.as_u64().ok_or("invalid projected callee")?;
                let source = if d["theorem"].is_null() { "slice" } else { "full" };
                if !checked.contains(&target) || row["edge_source"] != source {
                    return Err(format!("invalid projection dependency {id} -> {target}"));
                }
            }
            if let Some(view) = row.get("retry") {
                let linked = repetitions.iter()
                    .find(|r| r["function"] == id && r["status"] == "proved")
                    .ok_or_else(|| format!("missing repetition proof for method {id}"))?;
                let same = theorem(view, "agreement")?;
                let stable = theorem(view, "theorem")?;
                if linked["callee"] != row["callee"] {
                    return Err(format!("direct callee mismatch for retry correspondence {id}"));
                }
                if same != format!("retry_view_{id}") || !roots.insert(same)
                    || stable != format!("functional_retry_{id}") || !roots.insert(stable)
                    || view["pack"] != format!("pack_{id}") || view["unpack"] != format!("unpack_{id}")
                {
                    return Err(format!("invalid retry correspondence for method {id}"));
                }
                for key in ["invocations", "lost_retry"] {
                    if view.get(key).is_some() {
                        let runs = theorem(view, key)?;
                        if runs != format!("{key}_{id}") || !roots.insert(runs) {
                            return Err(format!("invalid invocation history for method {id}"));
                        }
                    }
                }
                if let Some(history) = view.get("history") {
                    let trace = theorem(history, "theorem")?;
                    if history["status"] != "conditional"
                        || history["provider"] != format!("reports_{id}")
                        || history["provider"] != linked["storage"]["history"]["reports"]
                        || trace != format!("functional_history_{id}") || !roots.insert(trace)
                    {
                        return Err(format!("invalid functional history for method {id}"));
                    }
                    if let Some(inner) = history.get("internal") {
                        let hidden = theorem(inner, "theorem")?;
                        if inner["status"] != "conditional"
                            || hidden != format!("private_history_{id}") || !roots.insert(hidden)
                        {
                            return Err(format!("invalid private history for method {id}"));
                        }
                    }
                }
            }
            if let Some(direct) = row.get("direct_repetition") {
                let pending = repetitions.iter().any(|r| r["function"] == id &&
                    r["callee"] == row["callee"] && r["source"] == "composition" &&
                    r["status"] == "unresolved");
                if row.get("retry").is_some() || row.get("callee").is_none() || !pending {
                    return Err(format!("invalid direct repetition for method {id}"));
                }
                if direct.get("lost_retry").is_some() {
                    let lost = theorem(direct, "lost_retry")?;
                    if direct["status"] != "proved" || lost != format!("lost_retry_{id}") || !roots.insert(lost) {
                        return Err(format!("invalid direct loss history for method {id}"));
                    }
                }
                let name = match direct["status"].as_str() {
                    Some("proved") => Some(format!("invocations_{id}")),
                    Some("refuted") => {
                        let witness = &direct["counterexample"];
                        for (key, fields) in [("state", "fields"), ("arguments", "arguments")] {
                            let values = rows(witness, key)?;
                            if values.len() != rows(row, fields)?.len() || values.iter().any(|x| !x.is_i64()) {
                                return Err(format!("invalid retry witness for method {id}"));
                            }
                        }
                        Some(format!("retry_witness_{id}"))
                    }
                    Some("unresolved") if direct["theorem"].is_null() => None,
                    _ => return Err(format!("invalid direct repetition for method {id}")),
                };
                if let Some(expected) = name {
                    let t = theorem(direct, "theorem")?;
                    if t != expected || !roots.insert(t) {
                        return Err(format!("invalid direct repetition theorem for method {id}"));
                    }
                }
            }
            if !checked.insert(id) || root != format!("method_behavior_{id}") || !roots.insert(root) {
                return Err(format!("invalid method projection {id}"));
            }
        }
    }
    // Method annotations have resolved function identities of their
    // own. Both a proof and a counterexample can supply a theorem root.
    // Neither belongs in the denominator of claims-block ordinals.
    if !repetitions.is_empty() {
        let mut functions = BTreeSet::new();
        let mut proved = BTreeSet::new();
        let mut stores = BTreeMap::new();
        let mut guarded = BTreeSet::new();
        for method in repetitions {
            let id = method["function"]
                .as_u64()
                .ok_or("missing method identity")?;
            if !functions.insert(id) {
                return Err(format!("duplicate method evidence for function {id}"));
            }
            if method.get("projection_theorem").is_some() {
                let t = theorem(method, "projection_theorem")?;
                if t != format!("method_projection_{id}") || method["status"] == "assumed" || !roots.insert(t) {
                    return Err(format!("invalid projection for function {id}"));
                }
            }
            if method.get("failure_theorem").is_some() || method.get("rejections").is_some() {
                let failure = theorem(method, "failure_theorem")?;
                if failure != format!("failure_preserves_{id}") || !roots.insert(failure)
                    || rows(method, "rejections")?.is_empty()
                    || method["status"] == "assumed"
                {
                    return Err(format!("invalid failure theorem for function {id}"));
                }
                guarded.insert(id);
            }
            if let Some(storage) = method.get("storage") {
                let leaf = if method["source"] == "composition" {
                    let target = method["callee"].as_u64().ok_or("missing callee")?;
                    *stores.get(&target).ok_or("missing callee storage contract")?
                } else {
                    id
                };
                let projection = theorem(storage, "projection")?;
                let after = theorem(storage, "theorem")?;
                if method["status"] != "proved" || storage["status"] != "conditional"
                    || storage["operation"] != leaf || projection != format!("implements_{id}")
                    || after != format!("after_commit_{id}") || !roots.insert(projection)
                    || !roots.insert(after)
                {
                    return Err(format!("invalid storage evidence for function {id}"));
                }
                if let Some(history) = storage.get("history") {
                    let reports = theorem(history, "reports")?;
                    let trace = theorem(history, "theorem")?;
                    // Prior packages had no separate refusal trace. If a
                    // route is supplied, it must follow this method and
                    // the guard of the resolved storage operation.
                    if history.get("events").is_some() || history.get("uncommitted_rejection").is_some() {
                        let gate = if guarded.contains(&leaf) {
                            json!(format!("admission_{leaf}"))
                        } else {
                            Value::Null
                        };
                        if history["events"]["completed"] != "events"
                            || history["events"]["refused"] != "stopped"
                            || history["events"]["route"] != format!("events_{id}")
                            || history.get("uncommitted_rejection") != Some(&gate)
                        {
                            return Err(format!("invalid history evidence for function {id}"));
                        }
                    }
                    if history["status"] != "conditional" || reports != format!("reports_{id}")
                        || trace != format!("history_{id}") || !roots.insert(reports)
                        || !roots.insert(trace)
                    {
                        return Err(format!("invalid history evidence for function {id}"));
                    }
                }
                stores.insert(id, leaf);
            }
            match method["status"].as_str() {
                Some(status @ ("proved" | "refuted")) => {
                    if method["source"] == "composition" {
                        let target = method["callee"].as_u64().ok_or("missing callee")?;
                        let source = if d["theorem"].is_null() { "slice" } else { "full" };
                        if status != "proved" || !proved.contains(&target) || method["edge_source"] != source {
                            return Err(format!("invalid repetition dependency {id} -> {target}"));
                        }
                    }
                    if status == "proved" {
                        proved.insert(id);
                    }
                    let name = theorem(method, "theorem")?;
                    let prefix = if status == "proved" {
                        "idempotent"
                    } else {
                        "not_idempotent"
                    };
                    if name != format!("{prefix}_{id}") || !roots.insert(name) {
                        return Err(format!("invalid method theorem {name}"));
                    }
                }
                Some("assumed" | "unresolved") if method["theorem"].is_null() => {}
                _ => return Err("inconsistent method evidence".into()),
            }
        }
    }
    device::inventory(m, &mut roots)?;
    if m.get("mapped_weights").is_some() {
        for row in rows(m, "mapped_weights")? {
            let fn_id = row["function"].as_u64().ok_or("invalid mapped_weights function")?;
            let fn_usize = usize::try_from(fn_id).map_err(|_| "invalid mapped_weights function")?;
            let transfer_thm = theorem(row, "transfer")?;
            let mapped_thm = theorem(row, "theorem")?;
            let out_port = row["output_port"]
                .as_u64()
                .and_then(|p| usize::try_from(p).ok())
                .ok_or("invalid mapped_weights output_port")?;
            let eligible: Vec<usize> = serde_json::from_value(row["eligible_ports"].clone())
                .map_err(|_| "invalid mapped_weights eligible_ports")?;
            if eligible.is_empty()
                || eligible.contains(&out_port)
                || mapped_thm != format!("mapped_{transfer_thm}")
                || !roots.contains(transfer_thm)
                || !roots.contains(format!("store_{fn_id}").as_str())
                || !roots.insert(mapped_thm)
            {
                return Err(format!("invalid mapped_weights record for function {fn_id}"));
            }
            let dispatches_val: Vec<Value> = match row.get("dispatches") {
                None => Vec::new(),
                Some(_) => {
                    let ds = rows(row, "dispatches")?;
                    if ds.is_empty() {
                        return Err(format!("empty mapped_weights dispatches for {fn_id}"));
                    }
                    for d in ds {
                        let owner = d["owner"].as_u64().ok_or("invalid mapped dispatch owner")?;
                        let external = d["external"]
                            .as_u64()
                            .ok_or("invalid mapped dispatch external")?;
                        let disp_thm = theorem(d, "dispatch")?;
                        let mdisp_thm = theorem(d, "theorem")?;
                        if disp_thm != format!("dispatch_{owner}_{external}_{fn_id}")
                            || mdisp_thm != format!("mapped_{disp_thm}")
                            || !roots.contains(disp_thm)
                            || !roots.insert(mdisp_thm)
                        {
                            return Err(format!("invalid mapped dispatch for function {fn_id}"));
                        }
                    }
                    ds.to_vec()
                }
            };
            let expected = crate::verbs::buffer_reports::mapped_transfer(
                fn_usize,
                transfer_thm,
                mapped_thm,
                out_port,
                &eligible,
                &dispatches_val,
            );
            if row != &expected {
                return Err(format!("invalid mapped_weights contract for function {fn_id}"));
            }
        }
    }
    if m.get("buffer_pipelines").is_some() {
        let mut seen_pipes = BTreeSet::new();
        for row in rows(m, "buffer_pipelines")? {
            let fn_id = row["function"]
                .as_u64()
                .and_then(|n| usize::try_from(n).ok())
                .ok_or("invalid pipeline function")?;
            let s1_id = row["stage1"]
                .as_u64()
                .and_then(|n| usize::try_from(n).ok())
                .ok_or("invalid pipeline stage1")?;
            let s2_id = row["stage2"]
                .as_u64()
                .and_then(|n| usize::try_from(n).ok())
                .ok_or("invalid pipeline stage2")?;
            let pipe_thm = theorem(row, "theorem")?;
            let ports1: Vec<usize> = serde_json::from_value(row["ports1"].clone())
                .map_err(|_| "invalid pipeline ports1")?;
            let ports2: Vec<usize> = serde_json::from_value(row["ports2"].clone())
                .map_err(|_| "invalid pipeline ports2")?;
            let mid_port = row["mid_port"]
                .as_u64()
                .and_then(|n| usize::try_from(n).ok())
                .ok_or("invalid pipeline mid_port")?;
            let out_port = row["out_port"]
                .as_u64()
                .and_then(|n| usize::try_from(n).ok())
                .ok_or("invalid pipeline out_port")?;
            let widths: Vec<Option<usize>> = serde_json::from_value(row["widths"].clone())
                .map_err(|_| "invalid pipeline widths")?;
            let reads: Vec<(usize, Option<usize>)> = serde_json::from_value(row["reads"].clone())
                .map_err(|_| "invalid pipeline reads")?;
            let e2e = rows(row, "end_to_end")?;
            let out_ranges = rows(row, "output_ranges")?;
            let eligible_mapped: Vec<usize> =
                serde_json::from_value(row["eligible_mapped_ports"].clone())
                    .map_err(|_| "invalid pipeline eligible_mapped_ports")?;
            if mid_port == out_port
                || eligible_mapped.contains(&mid_port)
                || eligible_mapped.contains(&out_port)
                || !seen_pipes.insert(fn_id)
                || pipe_thm != format!("pipeline_{fn_id}")
                || !roots.contains(format!("bytes_{s1_id}").as_str())
                || !roots.contains(format!("bytes_{s2_id}").as_str())
                || !roots.insert(pipe_thm)
            {
                return Err(format!("invalid buffer_pipeline root for function {fn_id}"));
            }
            for entry in e2e {
                let [lo, hi] = rows(entry, "error")? else {
                    return Err("invalid pipeline end_to_end error".into());
                };
                if !matches!((lo.as_i64(), hi.as_i64()), (Some(a), Some(b)) if a <= b) {
                    return Err("invalid pipeline end_to_end interval".into());
                }
            }
            for entry in out_ranges {
                let [lo, hi] = rows(entry, "range")? else {
                    return Err("invalid pipeline output_range".into());
                };
                if !matches!((lo.as_i64(), hi.as_i64()), (Some(a), Some(b)) if a <= b) {
                    return Err("invalid pipeline output_range interval".into());
                }
            }
            let accel_val = if let Some(acc) = row.get("accelerated_stage1") {
                let accel_thm = theorem(acc, "theorem")?;
                let w_id = acc["wrapper"].as_u64().ok_or("invalid accel wrapper")?;
                let ext_id = acc["external"].as_u64().ok_or("invalid accel external")?;
                let fb_id = acc["fallback"]
                    .as_u64()
                    .and_then(|n| usize::try_from(n).ok())
                    .ok_or("invalid accel fallback")?;
                let disp_thm = theorem(acc, "dispatch")?;
                let success = acc["success_status"]
                    .as_i64()
                    .ok_or("invalid accel success_status")?;
                let expected_acc = json!({
                    "theorem": format!("pipeline_accel_{fn_id}"),
                    "wrapper": w_id,
                    "external": ext_id,
                    "fallback": s1_id,
                    "dispatch": format!("dispatch_{w_id}_{ext_id}_{s1_id}"),
                    "success_status": success,
                    "status": "conditional",
                    "independent_stage2_saturation_on_untrusted_device": "proved_under_frame",
                    "recovery_on_device_failure": "proved_under_frame_and_mapped_placement",
                    "requires": [
                        crate::verbs::buffer_reports::FITS,
                        "mid_port_ne_out_port",
                        "stage2_non_mid_ports_disjoint_from_mid_port",
                        "stage1_mapped_placement",
                        "stage1_device_writes_only_mid_words"
                    ]
                });
                if fb_id != s1_id
                    || accel_thm != format!("pipeline_accel_{fn_id}")
                    || acc != &expected_acc
                    || m["derivation"]["theorem"] != "derivation_checked"
                    || !roots.contains(disp_thm)
                    || !roots.insert(accel_thm)
                {
                    return Err(format!("invalid accelerated_stage1 for pipeline {fn_id}"));
                }
                Some(acc.clone())
            } else {
                None
            };
            let expected = crate::verbs::buffer_reports::pipeline_report(
                fn_id,
                s1_id,
                s2_id,
                &ports1,
                &ports2,
                mid_port,
                out_port,
                &widths,
                &reads,
                e2e,
                out_ranges,
                &eligible_mapped,
                accel_val,
            );
            if row != &expected {
                return Err(format!("invalid buffer_pipeline contract for function {fn_id}"));
            }
        }
    }
    inferred::inventory(m, &mut roots)?;
    lifecycle::inventory(m, &mut roots)?;
    if !a.is_null() {
        let wasm = a["target"].as_str().unwrap_or_default().starts_with("wasm32-");
        if a.get("quantized_transfers").is_some() {
            let mut seen_qt = BTreeSet::new();
            for row in rows(a, "quantized_transfers")? {
                let fn_id = row["function"]
                    .as_u64()
                    .and_then(|n| usize::try_from(n).ok())
                    .ok_or("invalid linked quantized transfer function")?;
                let transfer_thm = theorem(row, "transfer")?;
                let root = origins.read(row, "theorem")?;
                let scatter = match row["kind"].as_str() {
                    Some("scatter") => true,
                    Some("word") => false,
                    _ => return Err("invalid linked quantized transfer kind".into()),
                };
                let model_row = m["external_transfers"]
                    .as_array()
                    .and_then(|ts| {
                        ts.iter().find(|t| {
                            t["theorem"].as_str() == Some(transfer_thm)
                                && t["function"].as_u64() == Some(fn_id as u64)
                                && t.get("written").is_some()
                                && (t["origin"] == "buffer") == scatter
                        })
                    })
                    .ok_or_else(|| format!("missing written model transfer for {root}"))?;
                let _ = model_row;
                let expected =
                    crate::verbs::buffer_reports::linked_transfer(fn_id, transfer_thm, scatter, wasm);
                if row != &expected
                    || root != format!("linked_{transfer_thm}")
                    || !seen_qt.insert(transfer_thm)
                    || !roots.contains(format!("carries_{fn_id}").as_str())
                    || !roots.contains(format!("execution_{fn_id}").as_str())
                    || !roots.contains(transfer_thm)
                    || !roots.insert(root)
                {
                    return Err(format!("invalid linked quantized transfer {root}"));
                }
            }
        }
        if a.get("mapped_weights").is_some() {
            let mut seen_mw = BTreeSet::new();
            for row in rows(a, "mapped_weights")? {
                let fn_id = row["function"]
                    .as_u64()
                    .and_then(|n| usize::try_from(n).ok())
                    .ok_or("invalid linked mapped_weights function")?;
                let source_thm = theorem(row, "source")?;
                let root = origins.read(row, "theorem")?;
                let out_port = row["output_port"]
                    .as_u64()
                    .and_then(|n| usize::try_from(n).ok())
                    .ok_or("invalid linked mapped_weights output_port")?;
                let eligible: Vec<usize> = serde_json::from_value(row["eligible_ports"].clone())
                    .map_err(|_| "invalid linked mapped_weights eligible_ports")?;
                let model_row = m["mapped_weights"]
                    .as_array()
                    .and_then(|ms| {
                        ms.iter().find(|r| {
                            r["theorem"].as_str() == Some(source_thm)
                                && r["function"].as_u64() == Some(fn_id as u64)
                                && r["output_port"].as_u64() == Some(out_port as u64)
                                && r["eligible_ports"] == row["eligible_ports"]
                        })
                    })
                    .ok_or_else(|| format!("missing model mapped_weights for {root}"))?;
                let model_disps = model_row["dispatches"]
                    .as_array()
                    .map_or(&[][..], Vec::as_slice);
                let dispatches_val: Vec<Value> = match row.get("dispatches") {
                    None => {
                        if !model_disps.is_empty() {
                            return Err(format!("missing linked mapped dispatches for {root}"));
                        }
                        Vec::new()
                    }
                    Some(_) => {
                        let ds = rows(row, "dispatches")?;
                        if ds.is_empty() || ds.len() != model_disps.len() {
                            return Err(format!("mismatched linked mapped dispatches for {root}"));
                        }
                        for (d, md) in ds.iter().zip(model_disps.iter()) {
                            let owner = d["owner"].as_u64().ok_or("invalid dispatch owner")?;
                            let ext = d["external"].as_u64().ok_or("invalid dispatch external")?;
                            let src = theorem(d, "source")?;
                            let droot = origins.read(d, "theorem")?;
                            if md["owner"].as_u64() != Some(owner)
                                || md["external"].as_u64() != Some(ext)
                                || md["theorem"].as_str() != Some(src)
                                || droot != format!("linked_{src}")
                                || *d != json!({"owner":owner,"external":ext,"source":src,"theorem":droot})
                                || !roots.contains(src)
                                || !roots.insert(droot)
                            {
                                return Err(format!("invalid linked mapped dispatch {droot}"));
                            }
                        }
                        ds.to_vec()
                    }
                };
                let expected = crate::verbs::buffer_reports::linked_mapped_transfer(
                    fn_id,
                    source_thm,
                    out_port,
                    &eligible,
                    &dispatches_val,
                    wasm,
                );
                if row != &expected
                    || root != format!("linked_{source_thm}")
                    || !seen_mw.insert(source_thm)
                    || !roots.contains(format!("carries_{fn_id}").as_str())
                    || !roots.contains(format!("execution_{fn_id}").as_str())
                    || !roots.contains(source_thm)
                    || !roots.insert(root)
                {
                    return Err(format!("invalid linked mapped_weights {root}"));
                }
            }
        }
        if a.get("buffer_pipelines").is_some() {
            let mut seen_lp = BTreeSet::new();
            for row in rows(a, "buffer_pipelines")? {
                let fn_id = row["function"]
                    .as_u64()
                    .and_then(|n| usize::try_from(n).ok())
                    .ok_or("invalid linked pipeline function")?;
                let s1_id = row["stage1"]
                    .as_u64()
                    .and_then(|n| usize::try_from(n).ok())
                    .ok_or("invalid linked pipeline stage1")?;
                let s2_id = row["stage2"]
                    .as_u64()
                    .and_then(|n| usize::try_from(n).ok())
                    .ok_or("invalid linked pipeline stage2")?;
                let mid_port = row["mid_port"]
                    .as_u64()
                    .and_then(|n| usize::try_from(n).ok())
                    .ok_or("invalid linked pipeline mid_port")?;
                let out_port = row["out_port"]
                    .as_u64()
                    .and_then(|n| usize::try_from(n).ok())
                    .ok_or("invalid linked pipeline out_port")?;
                let src_thm = theorem(row, "source")?;
                let root = origins.read(row, "theorem")?;
                let model_row = m["buffer_pipelines"]
                    .as_array()
                    .and_then(|ps| {
                        ps.iter().find(|p| {
                            p["function"].as_u64() == Some(fn_id as u64)
                                && p["stage1"].as_u64() == Some(s1_id as u64)
                                && p["stage2"].as_u64() == Some(s2_id as u64)
                                && p["mid_port"].as_u64() == Some(mid_port as u64)
                                && p["out_port"].as_u64() == Some(out_port as u64)
                                && p["theorem"].as_str() == Some(src_thm)
                        })
                    })
                    .ok_or_else(|| format!("missing model buffer_pipeline for {root}"))?;
                let accel_val = match (row.get("accelerated_stage1"), model_row.get("accelerated_stage1")) {
                    (None, None) => None,
                    (Some(acc), Some(macc)) => {
                        let asrc = theorem(acc, "source")?;
                        let aroot = origins.read(acc, "theorem")?;
                        let w_id = acc["wrapper"].as_u64().ok_or("invalid linked accel wrapper")?;
                        let ext_id = acc["external"].as_u64().ok_or("invalid linked accel external")?;
                        let success = acc["success_status"]
                            .as_i64()
                            .ok_or("invalid linked accel success_status")?;
                        let expected_acc = json!({
                            "source": asrc,
                            "theorem": format!("linked_{asrc}"),
                            "wrapper": w_id,
                            "external": ext_id,
                            "fallback": s1_id,
                            "success_status": success,
                            "status": "conditional",
                            "independent_stage2_saturation_on_untrusted_device": "proved_under_frame",
                            "recovery_on_device_failure": "proved_under_frame_and_mapped_placement"
                        });
                        if macc["theorem"].as_str() != Some(asrc)
                            || macc["wrapper"].as_u64() != Some(w_id)
                            || macc["external"].as_u64() != Some(ext_id)
                            || macc["success_status"].as_i64() != Some(success)
                            || acc != &expected_acc
                            || !roots.contains(asrc)
                            || !roots.insert(aroot)
                        {
                            return Err(format!("invalid linked accelerated_stage1 {aroot}"));
                        }
                        Some(acc.clone())
                    }
                    _ => return Err(format!("mismatched accelerated_stage1 on {root}")),
                };
                let expected = crate::verbs::buffer_reports::linked_pipeline_report(
                    fn_id, s1_id, s2_id, mid_port, out_port, accel_val, wasm,
                );
                if row != &expected
                    || src_thm != format!("pipeline_{fn_id}")
                    || root != format!("linked_pipeline_{fn_id}")
                    || !seen_lp.insert(fn_id)
                    || !roots.contains(format!("carries_{s1_id}").as_str())
                    || !roots.contains(format!("carries_{s2_id}").as_str())
                    || !roots.contains(format!("execution_{s1_id}").as_str())
                    || !roots.contains(format!("execution_{s2_id}").as_str())
                    || !roots.contains(src_thm)
                    || !roots.insert(root)
                {
                    return Err(format!("invalid linked buffer_pipeline {root}"));
                }
            }
        }
    }
    if roots.is_empty() {
        return Err("no emitted theorem to ingest".into());
    }
    let mut open = vec![];
    let mut model_only = vec![];
    for (&id, row) in &claims {
        if row["model"].is_null() {
            open.push(id)
        } else if !linked.contains(&id) {
            model_only.push(id)
        }
    }
    let mut summary = json!({
        "claims":claims.len(),"model_theorems":claims.len()-open.len(),
        "linked_claims":linked.len(),"open_ordinals":open,"model_only_ordinals":model_only,
        "array_routines":m["array_routines"],"buffers":m["buffers"],"linked_buffers":a["buffers"],"external_transfers":m["external_transfers"],
        "claim_rows":claims.into_values().collect::<Vec<_>>(),
        "evidence":{"template":evidence[0],"instruction_semantics":evidence[1],"unknown":evidence[2]},
        "theorem_roots":roots.len(),"target":a["target"],"artifact_sha256":a["sha256"],
        "call_sites":sites,"enclosing_proofs":enclosed,"whole_program":false,
        "idempotency":m["idempotency"],"sampling":m["sampling"],"inferred_repetition":m["inferred_repetition"],
        "method_projections":m["method_projections"],
        "allocator":a["allocator"],"command":a["command"],"receivers":receivers,
        "derivation":d["theorem"],"skipped_derivation":d["skipped"],
        "executions":d["runs"],"skipped_executions":d["runs_skipped"],"saturation":m["saturation"]
    });
    if let Some(pairs) = m.get("lifecycle_pairs") {
        summary["lifecycle_pairs"] = pairs.clone();
    }
    if let Some(mw) = m.get("mapped_weights") {
        summary["mapped_weights"] = mw.clone();
    }
    if let Some(bp) = m.get("buffer_pipelines") {
        summary["buffer_pipelines"] = bp.clone();
    }
    if let Some(qt) = a.get("quantized_transfers") {
        summary["linked_quantized_transfers"] = qt.clone();
    }
    if let Some(lmw) = a.get("mapped_weights") {
        summary["linked_mapped_weights"] = lmw.clone();
    }
    if let Some(lbp) = a.get("buffer_pipelines") {
        summary["linked_buffer_pipelines"] = lbp.clone();
    }
    Ok((roots, summary))
}

/// A manifest is outside Lean's kernel. Compare the immediate proof
/// constants before walking dependencies or folding imported modules.
/// The transitive cone of a caller can contain several valid leaves.
fn check_callees(m: &Value, declarations: &BTreeMap<String, Decl>) -> Result<(), String> {
    device::check_callees(m, declarations)?;
    wasm::check_values(m, declarations)?;
    for row in m["mapped_weights"].as_array().into_iter().flatten() {
        let name = theorem(row, "theorem")?;
        let transfer = theorem(row, "transfer")?;
        let proof = declarations
            .get(name)
            .ok_or_else(|| format!("missing theorem `{name}`"))?;
        if !proof.proof_uses.contains(transfer) {
            return Err(format!("mapped transfer dependency mismatch for {name}"));
        }
        for d in row["dispatches"].as_array().into_iter().flatten() {
            let mdisp = theorem(d, "theorem")?;
            let disp = theorem(d, "dispatch")?;
            let dproof = declarations
                .get(mdisp)
                .ok_or_else(|| format!("missing theorem `{mdisp}`"))?;
            if !dproof.proof_uses.contains(disp) {
                return Err(format!("mapped dispatch dependency mismatch for {mdisp}"));
            }
        }
    }
    for row in m["buffer_pipelines"].as_array().into_iter().flatten() {
        let name = theorem(row, "theorem")?;
        let s1 = row["stage1"].as_u64().ok_or("invalid pipeline stage1")?;
        let s2 = row["stage2"].as_u64().ok_or("invalid pipeline stage2")?;
        let proof = declarations
            .get(name)
            .ok_or_else(|| format!("missing theorem `{name}`"))?;
        let b1 = format!("bytes_{s1}");
        let b2 = format!("bytes_{s2}");
        if !proof.proof_uses.contains(&b1) || !proof.proof_uses.contains(&b2) {
            return Err(format!("pipeline stage dependency mismatch for {name}"));
        }
        if let Some(acc) = row.get("accelerated_stage1") {
            let accel_thm = theorem(acc, "theorem")?;
            let disp_thm = theorem(acc, "dispatch")?;
            let aproof = declarations
                .get(accel_thm)
                .ok_or_else(|| format!("missing theorem `{accel_thm}`"))?;
            if !aproof.proof_uses.contains(name) || !aproof.proof_uses.contains(disp_thm) {
                return Err(format!(
                    "accelerated pipeline dependency mismatch for {accel_thm}"
                ));
            }
        }
    }
    let check_linked_entry = |id: u64| -> Result<String, String> {
        let entry_name = format!("linked_run_{id}");
        let carries_name = format!("carries_{id}");
        let d = declarations
            .get(&entry_name)
            .ok_or_else(|| format!("missing definition `{entry_name}`"))?;
        if !d.proof_uses.contains(&carries_name) {
            return Err(format!(
                "linked entry `{entry_name}` does not depend on `{carries_name}`"
            ));
        }
        Ok(entry_name)
    };
    for row in m["artifact"]["quantized_transfers"].as_array().into_iter().flatten() {
        let id = row["function"].as_u64().ok_or("invalid linked transfer function")?;
        let name = theorem(row, "theorem")?;
        let transfer = theorem(row, "transfer")?;
        let entry_name = check_linked_entry(id)?;
        let exec_name = format!("execution_{id}");
        let proof = declarations
            .get(name)
            .ok_or_else(|| format!("missing theorem `{name}`"))?;
        if !proof.proof_uses.contains(&entry_name)
            || !proof.proof_uses.contains(&exec_name)
            || !proof.proof_uses.contains(transfer)
        {
            return Err(format!("linked quantized transfer dependency mismatch for {name}"));
        }
    }
    for row in m["artifact"]["mapped_weights"].as_array().into_iter().flatten() {
        let id = row["function"].as_u64().ok_or("invalid linked mapped function")?;
        let name = theorem(row, "theorem")?;
        let src = theorem(row, "source")?;
        let entry_name = check_linked_entry(id)?;
        let exec_name = format!("execution_{id}");
        let proof = declarations
            .get(name)
            .ok_or_else(|| format!("missing theorem `{name}`"))?;
        if !proof.proof_uses.contains(&entry_name)
            || !proof.proof_uses.contains(&exec_name)
            || !proof.proof_uses.contains(src)
        {
            return Err(format!("linked mapped_weights dependency mismatch for {name}"));
        }
        for d in row["dispatches"].as_array().into_iter().flatten() {
            let dname = theorem(d, "theorem")?;
            let dsrc = theorem(d, "source")?;
            let dproof = declarations
                .get(dname)
                .ok_or_else(|| format!("missing theorem `{dname}`"))?;
            if !dproof.proof_uses.contains(&entry_name) || !dproof.proof_uses.contains(dsrc) {
                return Err(format!("linked mapped dispatch dependency mismatch for {dname}"));
            }
        }
    }
    for row in m["artifact"]["buffer_pipelines"].as_array().into_iter().flatten() {
        let name = theorem(row, "theorem")?;
        let src = theorem(row, "source")?;
        let s1 = row["stage1"].as_u64().ok_or("invalid linked pipeline stage1")?;
        let s2 = row["stage2"].as_u64().ok_or("invalid linked pipeline stage2")?;
        let e1 = check_linked_entry(s1)?;
        let e2 = check_linked_entry(s2)?;
        let ex1 = format!("execution_{s1}");
        let ex2 = format!("execution_{s2}");
        let proof = declarations
            .get(name)
            .ok_or_else(|| format!("missing theorem `{name}`"))?;
        for needed in [e1.as_str(), e2.as_str(), ex1.as_str(), ex2.as_str(), src] {
            if !proof.proof_uses.contains(needed) {
                return Err(format!("linked pipeline dependency mismatch for {name} -> {needed}"));
            }
        }
        if let Some(acc) = row.get("accelerated_stage1") {
            let aname = theorem(acc, "theorem")?;
            let asrc = theorem(acc, "source")?;
            let aproof = declarations
                .get(aname)
                .ok_or_else(|| format!("missing theorem `{aname}`"))?;
            for needed in [e1.as_str(), e2.as_str(), ex2.as_str(), asrc] {
                if !aproof.proof_uses.contains(needed) {
                    return Err(format!(
                        "linked accelerated pipeline dependency mismatch for {aname} -> {needed}"
                    ));
                }
            }
        }
    }
    for row in m["buffers"].as_array().into_iter().flatten() {
        let execution = &row["execution"];
        if let Some(name) = execution["calls"]["theorem"].as_str() {
            let expected = theorem(execution, "theorem")?;
            let proof = declarations.get(name).ok_or_else(|| format!("missing theorem `{name}`"))?;
            let direct = proof.proof_uses.iter().filter(|dep| dep.strip_prefix("execution_")
                .is_some_and(|id| id.parse::<u64>().is_ok()));
            if !direct.map(String::as_str).eq([expected]) {
                return Err(format!("ordered execution dependency mismatch for {name}"));
            }
        }
    }
    for row in m["method_projections"].as_array().into_iter().flatten() {
        let name = theorem(row, "theorem")?;
        let proof = declarations.get(name).ok_or_else(|| format!("missing theorem `{name}`"))?;
        let expected = row.get("callee").map(|c| format!("method_behavior_{c}"));
        let direct = proof.proof_uses.iter().filter(|dep| dep.strip_prefix("method_behavior_")
            .is_some_and(|id| id.parse::<u64>().is_ok()));
        if !direct.eq(expected.iter()) {
            return Err(format!("direct callee mismatch for {name}"));
        }
        let result = &row["direct_repetition"];
        for direct in ["theorem", "lost_retry"].into_iter().filter_map(|key| result[key].as_str()) {
            let uses = &declarations.get(direct).ok_or_else(|| format!("missing theorem `{direct}`"))?.proof_uses;
            let stable = format!("Functional.idempotent_{}", row["function"]);
            if !uses.contains(name) || (result["status"] == "proved" && !uses.contains(&stable)) {
                return Err(format!("direct repetition dependency mismatch for {name}"));
            }
        }
        if let Some(view) = row.get("retry") {
            let same = theorem(view, "agreement")?;
            let stable = theorem(view, "theorem")?;
            let agreement = declarations.get(same).ok_or_else(|| format!("missing theorem `{same}`"))?;
            let law = declarations.get(stable).ok_or_else(|| format!("missing theorem `{stable}`"))?;
            let expected = row.get("callee").map(|c| format!("retry_view_{c}"));
            let direct = agreement.proof_uses.iter().filter(|dep| dep.strip_prefix("retry_view_")
                .is_some_and(|id| id.parse::<u64>().is_ok()));
            let source = format!("idempotent_{}", row["function"]);
            if !direct.eq(expected.iter()) || !law.proof_uses.iter().any(|dep| dep == same)
                || !law.proof_uses.iter().any(|dep| dep == &source)
                || !law.proof_uses.iter().any(|dep| dep == name)
            {
                return Err(format!("retry correspondence dependency mismatch for {name}"));
            }
            for key in ["invocations", "lost_retry"] {
                if view.get(key).is_none() {
                    continue;
                }
                let runs = theorem(view, key)?;
                let terms = declarations.get(runs).ok_or_else(|| format!("missing theorem `{runs}`"))?;
                if !terms.proof_uses.contains(name) || !terms.proof_uses.contains(stable) {
                    return Err(format!("invocation history dependency mismatch for {name}"));
                }
            }
            if let Some(history) = view.get("history") {
                for part in std::iter::once(history).chain(history.get("internal")) {
                    let trace = theorem(part, "theorem")?;
                    let terms = declarations.get(trace).ok_or_else(|| format!("missing theorem `{trace}`"))?;
                    if !terms.proof_uses.contains(same) || !terms.proof_uses.contains(stable) {
                        return Err(format!("functional history dependency mismatch for {name}"));
                    }
                }
            }
        }
    }
    for method in repetition_rows(m)? {
        let Some(name) = method["theorem"].as_str() else {
            continue;
        };
        let proof = declarations
            .get(name)
            .ok_or_else(|| format!("missing theorem `{name}`"))?;
        let expected = if method["source"] == "composition" {
            Some(format!("idempotent_{}", method["callee"]))
        } else {
            None
        };
        let direct = proof.proof_uses.iter().filter(|dep| {
            dep.strip_prefix("idempotent_")
                .is_some_and(|id| id.parse::<u64>().is_ok())
        });
        if !direct.eq(expected.iter()) || method.get("callee").is_some() != expected.is_some() {
            return Err(format!("direct callee mismatch for {name}"));
        }
        if let Some(storage) = method.get("storage") {
            let project = theorem(storage, "projection")?;
            let root = theorem(storage, "theorem")?;
            let id = method["function"].as_u64().ok_or("missing storage operation")?;
            let step = match method["callee"].as_u64() {
                Some(target) => format!("implements_{target}"),
                None => format!("method_projection_{id}"),
            };
            let mut dependencies = vec![(project, step.as_str()), (root, project), (root, name)];
            let prior;
            if let Some(history) = storage.get("history") {
                let reports = theorem(history, "reports")?;
                let trace = theorem(history, "theorem")?;
                match method["callee"].as_u64() {
                    Some(target) => {
                        prior = format!("reports_{target}");
                        dependencies.push((reports, &prior));
                    }
                    None => {
                        dependencies.extend([(reports, step.as_str()), (reports, project)]);
                    }
                }
                dependencies.extend([(trace, reports), (trace, name)]);
            }
            for (src, needed) in dependencies {
                if !declarations.get(src).is_some_and(|d| d.proof_uses.iter().any(|dep| dep == needed)) {
                    return Err(format!("storage dependency mismatch for {src} -> {needed}"));
                }
            }
        }
    }
    for entry in m["artifact"]["entries"].as_array().into_iter().flatten() {
        wasm::dependencies(m, entry, declarations)?;
        for segment in entry["caller_segments"].as_array().into_iter().flatten() {
            let root = theorem(segment, "theorem")?;
            let proof = declarations.get(root).ok_or_else(|| format!("missing theorem `{root}`"))?;
            for dep in [theorem(segment, "source")?, theorem(entry, "dispatch")?] {
                if !proof.proof_uses.contains(dep) {
                    return Err(format!("missing direct caller dependency {root} -> {dep}"));
                }
            }
        }
    }
    inferred::dependencies(m, declarations)?;
    lifecycle::dependencies(m, declarations)
}

// Share one invocation for inventory checks that need imported terms.
fn check_inventory(m: &Value, lake: &Path, dir: &Path, out: &Path) -> Result<(), String> {
    let mut text = String::new();
    inferred::batches::statements(m, &mut text)?;
    let frame_end = text.len();
    lifecycle::statements(m, &mut text)?;
    let calls_end = text.len();
    wasm::statements(m, &mut text)?;
    let results = results::statements(m)?;
    if text.is_empty() && results.is_empty() {
        return Ok(());
    }
    let helper = out.join("FrameInventory.lean");
    std::fs::write(&helper, format!("import Main\n{results}{text}")).map_err(|e| e.to_string())?;
    let status = Command::new(lake)
        .current_dir(dir)
        .args(["env", "lean"])
        .arg(&helper)
        .status()
        .map_err(|e| e.to_string())?;
    if !status.success() {
        let frames = "commit boundaries do not match the imported frame";
        let calls = "lifecycle rows do not match the imported calls";
        let mut reasons = Vec::new();
        if frame_end > 0 {
            reasons.push(frames);
        }
        if calls_end > frame_end {
            reasons.push(calls);
        }
        if text.len() > calls_end {
            reasons.push("Wasm method layouts do not match the imported steps or Wasm receiver layouts do not match the imported methods");
        }
        if !results.is_empty() {
            reasons.push("linked result bindings do not match the imported claims");
        }
        return Err(reasons.join(" or "));
    }
    Ok(())
}

pub(super) fn ingest(args: &[String], fold: bool) -> Result<(), String> {
    let (dir, artifact, out) = match args {
        [dir, flag, out] if flag == "-o" => (dir, None, out),
        [dir, a, path, flag, out] if flag == "-o" && a == "--artifact" => (dir, Some(path), out),
        _ => return Err(USAGE.into()),
    };
    let io = |e: std::io::Error| e.to_string();
    let dir = Path::new(dir);
    let bytes = fs::read(dir.join("MANIFEST.json")).map_err(io)?;
    let manifest: Value = serde_json::from_slice(&bytes).map_err(|e| e.to_string())?;
    check_files(dir, &manifest)?;
    let mut origins = origin::Roots::default();
    let (roots, mut summary) = inventory_with_origins(&manifest, &mut origins)?;
    // What ties the interpreted input to the supplied file: the bytes
    // of a Wasm32 module, the image, data and reader of a native linked
    // sampling theorem, and the resolved windows and rodata of native
    // linked buffer entries.
    let (input, native_buffers, native_spines, native_callers, native_writers) =
        if let Some(file) = artifact {
            let data = fs::read(file).map_err(io)?;
            if summary["artifact_sha256"] != sha(&data) || manifest["artifact"]["size"] != data.len()
            {
                return Err("linked file does not match the manifest".into());
            }
            let primary = match wasm_input(&summary["target"], &data)? {
                Some(check) => Some((
                    "WasmInput.lean",
                    // Both start with the package's import.
                    match sampling::native_input(&manifest, &data)? {
                        Some(crew) => check + crew.trim_start_matches("import Main\n"),
                        None => check,
                    },
                    "could not match the supplied Wasm file to imported artifactBytes",
                )),
                None => sampling::native_input(&manifest, &data)?.map(|check| {
                    (
                        "NativeInput.lean",
                        check,
                        "could not match the supplied linked file to the imported command image",
                    )
                }),
            };
            (
                primary,
                native_buffer_input(&manifest["artifact"], &data)?,
                native_spine::input(&manifest["artifact"], &data)?,
                native_frame::input(&manifest, &data)?,
                native_output::input(&manifest, &data)?,
            )
        } else if summary["target"]
            .as_str()
            .is_some_and(|t| t.starts_with("wasm32"))
        {
            // A Wasm32 command's module is in the package: how its cells
            // compute is held to the row there. A crew's reader inputs come
            // from its row alone and are held to it without the file.
            sampling::wasm_arithmetic(&manifest, &embedded_module(dir)?)?;
            let crew = sampling::native_input(&manifest, &[])?.map(|check| {
                (
                    "CrewInput.lean",
                    check,
                    "could not match the Wasm crew's definitions to its row",
                )
            });
            (crew, None, None, None, None)
        } else {
            (None, None, None, None, None)
        };
    summary["manifest_sha256"] = json!(sha(&bytes));
    summary["artifact_digest_checked"] = json!(artifact.is_some());
    let roots: Vec<_> = roots.into_iter().collect();
    fs::create_dir(out).map_err(io)?;
    let path = Path::new(out).canonicalize().map_err(io)?;
    let helper = path.join("Dump.lean");
    let list = path.join("roots.txt");
    let dump = path.join("declarations.jsonl");
    fs::write(&list, roots.join("\n")).map_err(io)?;
    fs::write(&helper, DUMP).map_err(io)?;
    let lake = lake().ok_or("lake not found")?;
    if !Command::new(&lake)
        .current_dir(dir)
        .args(["build", "Main"])
        .status()
        .map_err(io)?
        .success()
    {
        return Err("Lean did not build the package".into());
    }
    if let Some((name, input, refusal)) = input {
        let check = path.join(name);
        fs::write(&check, input).map_err(io)?;
        if !Command::new(&lake)
            .current_dir(dir)
            .args(["env", "lean"])
            .arg(&check)
            .status()
            .map_err(io)?
            .success()
        {
            return Err(refusal.into());
        }
    }
    if let Some(input) = native_buffers {
        let check = path.join("NativeBufferInput.lean");
        fs::write(&check, input).map_err(io)?;
        if !Command::new(&lake)
            .current_dir(dir)
            .args(["env", "lean"])
            .arg(&check)
            .status()
            .map_err(io)?
            .success()
        {
            return Err("could not match the supplied native file to imported buffer windows".into());
        }
    }
    if let Some(input) = native_spines {
        let check = path.join("NativeSpineInput.lean");
        fs::write(&check, input).map_err(io)?;
        if !Command::new(&lake)
            .current_dir(dir)
            .args(["env", "lean"])
            .arg(&check)
            .status()
            .map_err(io)?
            .success()
        {
            return Err("could not match the supplied native file to imported recursive windows".into());
        }
    }
    if let Some(input) = native_callers {
        let check = path.join("NativeFrameInput.lean");
        fs::write(&check, input).map_err(io)?;
        if !Command::new(&lake)
            .current_dir(dir)
            .args(["env", "lean"])
            .arg(&check)
            .status()
            .map_err(io)?
            .success()
        {
            return Err("could not match the supplied native file to imported caller code".into());
        }
    }
    if let Some(input) = native_writers {
        let check = path.join("NativeOutputInput.lean");
        fs::write(&check, input).map_err(io)?;
        if !Command::new(&lake)
            .current_dir(dir)
            .args(["env", "lean"])
            .arg(&check)
            .status()
            .map_err(io)?
            .success()
        {
            return Err(
                "could not match the supplied native file to imported output writer windows".into(),
            );
        }
    }
    check_files(dir, &manifest)?;
    check_inventory(&manifest, &lake, dir, &path)?;
    components::check(&manifest, &lake, dir, &path)?;
    if !Command::new(&lake)
        .current_dir(dir)
        .args(["env", "lean", "--run"])
        .arg(&helper)
        .arg("Main")
        .arg(format!("@{}", list.display()))
        .arg(&dump)
        .status()
        .map_err(io)?
        .success()
    {
        return Err("could not extract all manifest theorem roots".into());
    }
    let input = fs::read_to_string(dump).map_err(io)?;
    let rows = declarations(&input)?;
    origins.check(&rows)?;
    for row in manifest["structural_projections"].as_array().into_iter().flatten() {
        structural::check(row, &rows)?;
    }
    structural::linked(&manifest["artifact"], &rows)?;
    structural::observations(&manifest, &rows, &lake, dir, &path)?;
    check_callees(&manifest, &rows)?;
    byte_output::dependencies(&manifest, &rows, &lake, dir, &path)?;
    components::links(&manifest, &rows)?;
    sampling::check(&manifest, &rows)?;
    sampling::confirm(&manifest, &lake, dir, &path)?;
    wasm_receiver::histories(&manifest, &rows)?;
    methods::check(&manifest, &rows)?;
    let (src, mut coverage) = project(&input, &rows, &roots, "package", fold)?;
    results::check_roles(&manifest["artifact"])?;
    println!("{} claims, {} model theorems, {} linked claims, {} theorem roots, {} declarations, {} flagged",
        summary["claims"],summary["model_theorems"],summary["linked_claims"],roots.len(),
        coverage["reachable_symbols"],coverage["flagged"].as_array().unwrap().len());
    coverage["package"] = summary;
    fs::write(path.join("main.hl"), src).map_err(io)?;
    fs::write(path.join("coverage.json"), format!("{coverage:#}\n")).map_err(io)?;
    Ok(())
}

/// The module a Wasm32 package states as `artifactBytes`: its size, then
/// its bytes as one number, the last first, under a high 0x01. A
/// package without one has no module here.
fn embedded_module(dir: &Path) -> Result<Vec<u8>, String> {
    let text = fs::read_to_string(dir.join("Artifact.lean")).map_err(|e| e.to_string())?;
    let Some((_, rest)) = text.split_once("def artifactBytes : HaleWasm.Bytes := ⟨") else {
        return Ok(Vec::new());
    };
    let (size, rest) = rest.split_once(',').ok_or("malformed artifactBytes")?;
    let size: usize = size.trim().parse().map_err(|_| "malformed artifactBytes")?;
    let hex = rest.trim_start().strip_prefix("0x01").ok_or("malformed artifactBytes")?;
    let hex = hex.get(..2 * size).ok_or("malformed artifactBytes")?;
    (0..size)
        .map(|i| {
            let at = 2 * (size - 1 - i);
            u8::from_str_radix(&hex[at..at + 2], 16).map_err(|_| "malformed artifactBytes".into())
        })
        .collect()
}

// The manifest digest identifies the supplied file. Only an equality
// against the imported definition also binds it to the interpreted bytes.
// Encode the complete sequence, including trailing zeros, in the same
// little-endian representation as HaleWasm.Bytes.
fn wasm_input(target: &Value, bytes: &[u8]) -> Result<Option<String>, String> {
    use std::fmt::Write;
    let wasm = target.as_str().is_some_and(|s| s.starts_with("wasm32-"));
    if wasm != bytes.starts_with(b"\0asm\x01\0\0\0") {
        return Err("linked Wasm input does not match the artifact target".into());
    }
    if !wasm {
        return Ok(None);
    }
    let mut check = format!(
        "import Main\nexample : artifactBytes = (⟨{}, 0x01",
        bytes.len()
    );
    for byte in bytes.iter().rev() {
        write!(check, "{byte:02x}").unwrap();
    }
    check.push_str("⟩ : HaleWasm.Bytes) := rfl\n");
    Ok(Some(check))
}

fn native_buffer_input(artifact: &Value, bytes: &[u8]) -> Result<Option<String>, String> {
    use std::fmt::Write;
    let target = artifact["target"].as_str().unwrap_or_default();
    if target.starts_with("wasm32-") {
        return Ok(None);
    }
    let Some(buffers) = artifact["buffers"].as_array() else {
        return Ok(None);
    };
    let linked_rows: Vec<&Value> = buffers
        .iter()
        .filter(|row| row["status"] == "linked")
        .collect();
    if linked_rows.is_empty() {
        return Ok(None);
    }
    let target_spec = hale_types::target::TargetSpec::parse(target)
        .map_err(|_| "invalid native buffer artifact target".to_string())?;
    const LIMIT: u64 = 1024;
    const RUNTIME_WINDOW: u64 = 128;
    const RUNTIME: [&str; 3] = [
        "lotus_arena_create_subregion",
        "lotus_arena_destroy",
        "lotus_set_caller_arena",
    ];
    let mut resolved_runtime = BTreeMap::new();
    for name in RUNTIME {
        if native_window::defined(target_spec, bytes, name, true)? {
            let w = native_window::window_size(target_spec, bytes, name, true, RUNTIME_WINDOW)?;
            resolved_runtime.insert(name.to_owned(), w.address);
        }
    }
    let fmt_bytes = |bs: &[u8]| {
        bs.iter()
            .map(u8::to_string)
            .collect::<Vec<_>>()
            .join(", ")
    };
    let mut check = String::new();
    for row in linked_rows {
        let id = row["function"].as_u64().ok_or("invalid linked buffer function")?;
        let symbol = row["symbol"].as_str().ok_or("invalid linked buffer symbol")?;
        let addr = row["address"].as_u64().ok_or("invalid linked buffer address")?;
        let off = row["offset"].as_u64().ok_or("invalid linked buffer offset")?;
        let win = row["window"].as_u64().ok_or("invalid linked buffer window")?;
        let reported_runtime: BTreeMap<String, u64> =
            serde_json::from_value(row["runtime"]["targets"].clone())
                .map_err(|_| "invalid linked buffer runtime targets")?;
        if reported_runtime != resolved_runtime {
            return Err("linked file runtime targets do not match manifest".into());
        }
        let resolved = native_window::window_size(target_spec, bytes, symbol, false, LIMIT)?;
        if (resolved.bytes.len() as u64) >= LIMIT {
            return Err("linked buffer entry exceeds reader window limit".into());
        }
        if resolved.address != addr
            || resolved.offset != off
            || (resolved.bytes.len() as u64) != win
        {
            return Err("linked buffer entry mapping does not match manifest".into());
        }
        writeln!(
            check,
            "example : array_window_{id} = [{}] := rfl",
            fmt_bytes(resolved.bytes)
        )
        .unwrap();
        if row.get("rodata").is_some() {
            let mut ro_items = Vec::new();
            for r in rows(row, "rodata")? {
                let raddr = r["address"].as_u64().ok_or("invalid rodata address")?;
                let roff = r["offset"].as_u64().ok_or("invalid rodata offset")?;
                let expected: [u8; 8] = serde_json::from_value(r["bytes"].clone())
                    .map_err(|_| "invalid rodata bytes")?;
                let Some((resolved_off, resolved_word)) =
                    native_window::readonly_word(target_spec, bytes, raddr)?
                else {
                    return Err(
                        "linked file has no verified read-only word at reported address".into(),
                    );
                };
                if resolved_off != roff || resolved_word != expected {
                    return Err("linked file rodata mapping does not match manifest".into());
                }
                let word = u64::from_le_bytes(resolved_word);
                ro_items.push(format!("({raddr}, {word})"));
            }
            writeln!(
                check,
                "example : array_rodata_{id} = [{}] := rfl",
                ro_items.join(", ")
            )
            .unwrap();
        }
        if row.get("helpers").is_some() {
            let mut h_items = Vec::new();
            for h in rows(row, "helpers")? {
                let hsym = h["symbol"].as_str().ok_or("invalid helper symbol")?;
                let haddr = h["address"].as_u64().ok_or("invalid helper address")?;
                let hoff = h["offset"].as_u64().ok_or("invalid helper offset")?;
                let hwin = h["window"].as_u64().ok_or("invalid helper window")?;
                let resolved_h =
                    native_window::window_size(target_spec, bytes, hsym, false, LIMIT)?;
                if (resolved_h.bytes.len() as u64) >= LIMIT {
                    return Err("linked helper window exceeds reader limit".into());
                }
                if resolved_h.address != haddr
                    || resolved_h.offset != hoff
                    || (resolved_h.bytes.len() as u64) != hwin
                {
                    return Err("linked helper mapping does not match manifest".into());
                }
                h_items.push(format!("({haddr}, [{}])", fmt_bytes(resolved_h.bytes)));
            }
            writeln!(
                check,
                "example : array_helpers_{id} = [{}] := rfl",
                h_items.join(", ")
            )
            .unwrap();
        }
    }
    if check.is_empty() {
        return Ok(None);
    }
    Ok(Some(format!(
        "import Main\nset_option maxRecDepth 16384\n{check}"
    )))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn array_safety_and_transfer_are_independent_of_target_evidence() {
        let mut m = json!({
            "theorems":[{"ordinal":2, "theorem":"c_2"}], "not_emitted": [],
            "buffers":[{"function":7, "theorem":"bounds_7"}],
            "external_transfers":[{"ordinal":2, "member":1, "function":7,
                "theorem":"transfer_2_1", "success":{"status":"conditional"}}]
        });
        let (roots, summary) = inventory(&m).unwrap();
        assert_eq!(roots, BTreeSet::from(["bounds_7", "c_2", "transfer_2_1"]));
        assert_eq!(summary["linked_claims"], 0);
        assert_eq!(summary["external_transfers"], m["external_transfers"]);
        for key in ["ordinal", "member", "function"] {
            let mut wrong = m.clone();
            wrong["external_transfers"][0][key] = json!(9);
            assert!(inventory(&wrong).is_err());
        }
        m["external_transfers"][0]["written"] = json!({"theorem":"store_7"});
        assert!(inventory(&m).is_err());
        m["buffers"][0]["store"] = json!({"theorem":"store_7"});
        assert!(inventory(&m).is_err());
        m["buffers"][0]["store"]["little_endian"] = json!({"theorem":"bytes_7"});
        assert!(inventory(&m).is_err());
        m["external_transfers"][0]["little_endian"] = json!({"theorem":"bytes_7"});
        let roots = inventory(&m).unwrap().0;
        assert!(roots.contains("store_7") && roots.contains("bytes_7"));
        let mut ordered = m.clone();
        ordered["buffers"][0]["execution"] = json!({"status":"proved", "theorem":"execution_7"});
        assert!(inventory(&ordered).unwrap().0.contains("execution_7"));
        ordered["buffers"][0]["execution"]["theorem"] = json!("execution_6");
        assert!(inventory(&ordered).is_err());
        ordered["buffers"][0]["execution"]["status"] = json!("open");
        assert!(inventory(&ordered).is_err());
        ordered["buffers"][0]["execution"] = json!({"status":"open","reason":"needs loop invariant"});
        assert!(!inventory(&ordered).unwrap().0.contains("execution_7"));
        let mut missing = m.clone();
        let transfer = missing["external_transfers"][0].as_object_mut().unwrap();
        transfer.remove("little_endian");
        transfer.remove("written");
        assert!(inventory(&missing).is_err());
        m["buffers"][0]["store"]["theorem"] = json!("store_8");
        assert!(inventory(&m).is_err());
        m["buffers"] = json!([]);
        assert!(inventory(&m).is_err());
    }

    #[test]
    fn a_linked_buffer_needs_its_source_execution_and_every_premise() {
        let targets = BTreeMap::from([("lotus_arena_destroy".to_owned(), 64)]);
        let row = crate::verbs::buffer_reports::linked(7, "settle", &[1, 2], &targets, [4096, 0, 32]);
        let m = json!({
            "theorems":[], "not_emitted":[], "files":{"Artifact.lean":"sha"},
            "buffers":[{"function":7, "theorem":"bounds_7",
                "store":{"theorem":"store_7", "little_endian":{"theorem":"bytes_7"}},
                "execution":{"status":"proved", "theorem":"execution_7"}}],
            "artifact":{"entries":[], "bindings":[], "buffers":[row]}
        });
        let (roots, summary) = inventory(&m).unwrap();
        assert!(roots.contains("carries_7"));
        assert_eq!(summary["linked_buffers"], m["artifact"]["buffers"]);
        assert_eq!(summary["linked_claims"], 0);
        assert_eq!(summary["evidence"]["instruction_semantics"], 1);
        let refused = |change: &dyn Fn(&mut Value)| {
            let mut wrong = m.clone();
            change(&mut wrong);
            assert!(inventory(&wrong).is_err(), "{wrong}");
        };
        refused(&|m| m["buffers"][0]["execution"] = json!({"status":"open","reason":"no order"}));
        refused(&|m| m["artifact"]["buffers"][0]["theorem"] = json!("carries_8"));
        refused(&|m| m["artifact"]["buffers"][0]["function"] = json!(8));
        refused(&|m| m["artifact"]["buffers"][0]["requires"] = json!([]));
        refused(&|m| m["artifact"]["buffers"][0]["status"] = json!("open"));
        refused(&|m| {
            let again = m["artifact"]["buffers"][0].clone();
            m["artifact"]["buffers"].as_array_mut().unwrap().push(again);
        });
        let mut open = m.clone();
        open["artifact"]["buffers"][0] = json!({"function":7,"symbol":"settle","status":"open","reason":"vector registers"});
        assert!(!inventory(&open).unwrap().0.contains("carries_7"));
    }

    #[test]
    fn buffer_calls_require_the_same_execution_and_derived_lower_rows() {
        let mut m = json!({
            "theorems":[], "not_emitted":[],
            "buffers":[{"function":7, "theorem":"bounds_7",
                "store":{"theorem":"store_7", "little_endian":{"theorem":"bytes_7"}},
                "execution":{"status":"proved", "theorem":"execution_7",
                    "calls":{"status":"proved", "theorem":"buffer_calls_7"}}}]
        });
        assert!(inventory(&m).is_err());
        m["derivation"] = json!({"theorem":"derivation_checked","runs":[]});
        m["files"] = json!({"Derivation.lean":"sha","Lower.lean":"sha"});
        let (roots, summary) = inventory(&m).unwrap();
        assert!(roots.contains("buffer_calls_7"));
        assert_eq!(summary["model_theorems"], 0);
        assert_eq!(summary["linked_claims"], 0);
        assert_eq!(summary["buffers"], m["buffers"]);
        let mut wrong = m.clone();
        wrong["buffers"][0]["execution"]["calls"]["theorem"] = json!("buffer_calls_8");
        assert!(inventory(&wrong).is_err());
        wrong["buffers"][0]["execution"]["calls"]["status"] = json!("open");
        assert!(inventory(&wrong).is_err());
        let calls = json!({"status":"open","reason":"missing direct typed call site"});
        m["buffers"][0]["execution"]["calls"] = calls.clone();
        let roots = inventory(&m).unwrap().0;
        assert!(roots.contains("execution_7") && !roots.contains("buffer_calls_7"));
        m["buffers"][0]["execution"] = json!({"status":"open","calls":calls});
        assert!(inventory(&m).is_err());
    }

    #[test]
    fn sampling_inventory_records_each_slot_once_under_a_proved_claim() {
        let mut m = json!({
            "theorems": [{"ordinal":3, "name":"add", "theorem":"c_3"}],
            "not_emitted": [{"ordinal":0, "name":"open", "verdict":"uncertified"}],
            "sampling": [{"ordinal":3, "inputs":2, "slot":1, "theorem":"c_3_sampling_1"}]
        });
        let (roots, summary) = inventory(&m).unwrap();
        assert_eq!(roots, BTreeSet::from(["c_3", "c_3_sampling_1"]));
        assert_eq!(summary["model_theorems"], 1);
        assert_eq!(summary["sampling"], m["sampling"]);
        let valid = m["sampling"][0].clone();
        m["sampling"][0]["capacity"] =
            json!({"range_ordinal":0,"theorem":"c_3_sampling_1_capacity"});
        assert!(inventory(&m).is_err());
        m["theorems"].as_array_mut().unwrap().push(json!({"ordinal":5,"name":"range","theorem":"c_5"}));
        m["sampling"][0]["capacity"]["range_ordinal"] = json!(5);
        assert!(inventory(&m).unwrap().0.contains("c_3_sampling_1_capacity"));
        m["sampling"][0]["output"] = json!({"theorem":"c_3_sampling_1_output","draws":4});
        assert!(inventory(&m).is_err());
        m["sampling"][0]["capacity"]["max_chunk"] = json!(4);
        assert!(inventory(&m).unwrap().0.contains("c_3_sampling_1_output"));
        m["sampling"][0]["output"]["trace"] =
            json!({"theorem":"c_3_sampling_1_trace","status":"conditional"});
        assert!(inventory(&m).unwrap().0.contains("c_3_sampling_1_trace"));
        m["sampling"][0]["output"]["trace"]["status"] = json!("unconditional");
        assert!(inventory(&m).is_err());
        m["sampling"][0]["output"]["trace"]["status"] = json!("conditional");
        m["sampling"][0]["output"]["trace"]["theorem"] = json!("c_3_sampling_0_trace");
        assert!(inventory(&m).is_err());
        m["sampling"][0]["output"]["trace"]["theorem"] = json!("c_3_sampling_1_trace");
        m["sampling"][0]["output"]["source"] =
            json!({"status":"open","reason":"unsupported"});
        assert!(!inventory(&m).unwrap().0.contains("c_3_sampling_1_command"));
        m["sampling"][0]["output"]["source"] = json!({
            "theorem":"c_3_sampling_1_command","entry":"sweep_3_1_source","status":"checked"
        });
        assert!(inventory(&m).unwrap().0.contains("c_3_sampling_1_command"));
        for (key, value) in [
            ("status", "open"), ("entry", "sweep_3_2_source"), ("theorem", "c_3_sampling_0_command")
        ] {
            let mut wrong = m.clone();
            wrong["sampling"][0]["output"]["source"][key] = json!(value);
            assert!(inventory(&wrong).is_err());
        }
        let mut missing = m.clone();
        missing["sampling"][0]["output"].as_object_mut().unwrap().remove("trace");
        assert!(inventory(&missing).is_err());
        m["sampling"][0]["output"]["frames"] =
            json!({"theorem":"c_3_sampling_1_frames","status":"conditional"});
        assert!(inventory(&m).unwrap().0.contains("c_3_sampling_1_frames"));
        for (key, value) in [("status", "checked"), ("theorem", "c_3_sampling_0_frames")] {
            let mut wrong = m.clone();
            wrong["sampling"][0]["output"]["frames"][key] = json!(value);
            assert!(inventory(&wrong).is_err());
        }
        let mut missing = m.clone();
        missing["sampling"][0]["output"].as_object_mut().unwrap().remove("trace");
        assert!(inventory(&missing).is_err());
        m["sampling"][0]["output"]["visibility"] = json!({"status":"checked","theorem":"c_3_sampling_1_visibility","first":1,"later":0,"missed":0,"overlap":0,"boundary":0});
        assert!(inventory(&m)
            .unwrap()
            .0
            .contains("c_3_sampling_1_visibility"));
        m["sampling"][0]["output"]["visibility"]["depth"] =
            json!({"theorem":"c_3_sampling_1_depth","gap_upper_bound":10});
        assert!(inventory(&m).unwrap().0.contains("c_3_sampling_1_depth"));
        m["sampling"][0]["output"]["axes"] = json!([2]);
        m["sampling"][0]["output"]["visibility"]["scene"] = json!({
            "theorem":"c_3_sampling_1_scene","status":"checked","steps":[3],
            "objects":[{"center":[1],"value":3,"squared_radius":1,"depth":5,"closed":true}],
            "background":0,"slab_half_width":4
        });
        assert!(inventory(&m).unwrap().0.contains("c_3_sampling_1_scene"));
        for axes in [json!([]), json!([0]), json!([2, 1]), json!([-1])] {
            let mut wrong = m.clone();
            wrong["sampling"][0]["output"]["axes"] = axes;
            assert!(inventory(&wrong).is_err());
        }
        let mut wrong = m.clone();
        wrong["sampling"][0]["output"]["visibility"]["scene"]["steps"] = json!([0]);
        assert!(inventory(&wrong).is_err());
        m["sampling"][0]["output"]["visibility"]["scene"]["host"] =
            json!({"theorem":"c_3_sampling_1_marginal","status":"conditional"});
        assert!(inventory(&m).unwrap().0.contains("c_3_sampling_1_marginal"));
        m["sampling"][0]["output"]["visibility"]["scene"]["recording"] =
            json!({"theorem":"c_3_sampling_1_recorded","status":"conditional"});
        assert!(inventory(&m).unwrap().0.contains("c_3_sampling_1_recorded"));
        for (key, value) in [("status", "checked"), ("theorem", "c_2_sampling_1_recorded")] {
            let mut wrong = m.clone();
            wrong["sampling"][0]["output"]["visibility"]["scene"]["recording"][key] = json!(value);
            assert!(inventory(&wrong).is_err());
        }
        let mut missing = m.clone();
        missing["sampling"][0]["output"].as_object_mut().unwrap().remove("frames");
        assert!(inventory(&missing).is_err());
        let mut missing = m.clone();
        missing["sampling"][0]["output"]["visibility"]["scene"]
            .as_object_mut().unwrap().remove("host");
        assert!(inventory(&missing).is_err());
        m["sampling"][0]["output"]["visibility"]["scene"]["host"]["status"] = json!("unconditional");
        assert!(inventory(&m).is_err());
        m["sampling"][0]["output"]["visibility"]["scene"]["host"]["status"] = json!("conditional");
        m["sampling"][0]["output"]["visibility"]["scene"]["status"] = json!("open");
        assert!(inventory(&m).is_err());
        m["sampling"][0]["output"]["visibility"]["scene"] =
            json!({"status":"open","reason":"no_regular_grid_fit"});
        m["sampling"][0]["output"]["visibility"]["depth"]["gap_upper_bound"] = json!(-1);
        assert!(inventory(&m).is_err());
        m["sampling"][0]["output"]["visibility"]["status"] = json!("open");
        assert!(inventory(&m).is_err());
        m["sampling"][0]["output"]["visibility"] =
            json!({"status":"open","reason":"integer_overflow"});
        m["sampling"][0]["output"]["variance"] = json!({"status":"checked","numerator":1,"denominator":0,"theorem":"c_3_sampling_1_error"});
        assert!(inventory(&m).is_err());
        m["sampling"][0]["output"]["variance"]["denominator"] = json!(4);
        assert!(inventory(&m).unwrap().0.contains("c_3_sampling_1_error"));
        m["sampling"][0]["output"]["draws"] = json!(5);
        assert!(inventory(&m).is_err());
        m["sampling"][0]["output"]["draws"] = json!(4);
        m["sampling"][0]["capacity"]["theorem"] = json!("c_3_sampling_2_capacity");
        assert!(inventory(&m).is_err());
        m["sampling"] = json!([valid, valid]);
        assert!(inventory(&m).is_err());
        m["sampling"] = json!([valid]);
        m["sampling"][0]["inputs"] = json!(1);
        assert!(inventory(&m).is_err());
        m["sampling"][0]["inputs"] = json!(2);
        m["sampling"][0]["ordinal"] = json!(0);
        m["sampling"][0]["theorem"] = json!("c_0_sampling_1");
        assert!(inventory(&m).is_err());
    }

    #[test]
    fn written_components_must_match_the_stores_and_report_missing_slots() {
        let m = json!({
            "theorems":[{"ordinal":2, "theorem":"c_2"}], "not_emitted": [],
            "buffers":[{"function":7, "theorem":"bounds_7",
                "store":{"theorem":"store_7", "little_endian":{"theorem":"bytes_7"},
                    "words":[{"slot":0,"index":5}, {"slot":1,"index":3}]}}],
            "external_transfers":[{"origin":"buffer", "function":7,
                "theorem":"transfer_buffer_7", "written":{"theorem":"store_7"},
                "little_endian":{"theorem":"bytes_7"}, "scope":"written_components",
                "components":[{"slot":1,"index":3,"error":[-7,2]}],
                "complete":false,"unresolved_slots":[0]}]
        });
        assert_eq!(inventory(&m).unwrap().1["linked_claims"], 0);
        let mut joined = m.clone();
        joined["external_transfers"][0]["trajectory"] =
            json!({"execution":"execution_7","theorem":"trajectory_7"});
        assert!(inventory(&joined).is_err());
        joined["buffers"][0]["execution"] = json!({"status":"proved","theorem":"execution_7"});
        assert!(inventory(&joined).unwrap().0.contains("trajectory_7"));
        for (key, bad) in [("execution", "execution_8"), ("theorem", "trajectory_8")] {
            let mut wrong = joined.clone();
            wrong["external_transfers"][0]["trajectory"][key] = json!(bad);
            assert!(inventory(&wrong).is_err());
        }
        for (key, bad) in [
            ("ordinal", json!(2)),
            ("origin", json!("claim")),
            ("complete", json!(true)),
            ("unresolved_slots", json!([])),
            ("components", json!([{"slot":1,"index":5,"error":[-7,2]}])),
            ("components", json!([{"slot":1,"index":3,"error":[2,-7]}])),
            ("scope", json!("returned_value")),
        ] {
            let mut wrong = m.clone();
            wrong["external_transfers"][0][key] = bad;
            assert!(inventory(&wrong).is_err());
        }
        let mut missing = m.clone();
        missing["buffers"][0]["store"].as_object_mut().unwrap().remove("words");
        assert!(inventory(&missing).is_err());
        let mut duplicate = m.clone();
        duplicate["buffers"][0]["store"]["words"][0]["index"] = json!(3);
        assert!(inventory(&duplicate).is_err());
    }

    #[test]
    fn method_proofs_and_refutations_are_roots_but_never_claim_ordinals() {
        let mut m = json!({
            "theorems": [], "not_emitted": [],
            "idempotency": [
                {"function":5, "status":"proved", "theorem":"idempotent_5"},
                {"function":0, "status":"refuted", "theorem":"not_idempotent_0"},
                {"function":1, "status":"assumed", "theorem":null},
                {"function":2, "status":"unresolved", "theorem":null}
            ]
        });
        let (roots, summary) = inventory(&m).unwrap();
        assert_eq!(roots, BTreeSet::from(["idempotent_5", "not_idempotent_0"]));
        assert_eq!(summary["claims"], 0);
        assert_eq!(summary["model_theorems"], 0);
        assert_eq!(summary["idempotency"], m["idempotency"]);
        m["idempotency"][3]["projection_theorem"] = json!("method_projection_0");
        assert!(inventory(&m).is_err());
        m["idempotency"][3]["projection_theorem"] = json!("method_projection_2");
        assert!(inventory(&m).unwrap().0.contains("method_projection_2"));
        m["idempotency"][3]["rejections"] = json!(["Failure::Busy"]);
        assert!(inventory(&m).is_err());
        m["idempotency"][3]["failure_theorem"] = json!("failure_preserves_5");
        assert!(inventory(&m).is_err());
        m["idempotency"][3]["failure_theorem"] = json!("failure_preserves_2");
        assert!(inventory(&m).unwrap().0.contains("failure_preserves_2"));
        m["idempotency"][2]["theorem"] = json!("bogus");
        assert!(inventory(&m).is_err());
        m["idempotency"][2]["theorem"] = Value::Null;
        m["idempotency"][1]["status"] = json!("proved");
        assert!(inventory(&m).is_err());
        m["idempotency"][1]["status"] = json!("refuted");
        m["idempotency"][0]["theorem"] = Value::Null;
        assert!(inventory(&m).is_err());
    }

    #[test]
    fn inferred_history_uses_the_actual_route_and_leaf_guard() {
        let mut m = json!({
            "theorems": [], "not_emitted": [],
            "method_projections":[
                {"function":9, "theorem":"method_behavior_9"},
                {"function":3, "theorem":"method_behavior_3", "callee":9, "edge_source":"slice"}
            ],
            "inferred_repetition":[
                {"function":9,"status":"proved","theorem":"idempotent_9",
                 "rejections":["Fault::Denied"], "failure_theorem":"failure_preserves_9",
                 "storage":{"status":"conditional","operation":9,"projection":"implements_9",
                            "theorem":"after_commit_9"}},
                {"function":3,"status":"proved","theorem":"idempotent_3",
                 "callee":9,"source":"composition","edge_source":"slice",
                 "storage":{"status":"conditional","operation":9,"projection":"implements_3",
                            "theorem":"after_commit_3","history":{
                     "status":"conditional","reports":"reports_3","theorem":"history_3",
                     "events":{"route":"events_3","completed":"events","refused":"stopped"},
                     "uncommitted_rejection":"admission_9"
                 }}}
            ]
        });
        assert!(inventory(&m).unwrap().0.contains("history_3"));
        for (pointer, value) in [
            ("/storage/history/events/route", json!("events_9")),
            ("/storage/history/events/refused", json!("events")),
            ("/storage/history/uncommitted_rejection", Value::Null),
            ("/storage/history/uncommitted_rejection", json!("admission_3")),
            ("/callee", json!(7)),
        ] {
            let mut bad = m.clone();
            *bad["inferred_repetition"][1].pointer_mut(pointer).unwrap() = value;
            assert!(inventory(&bad).is_err(), "{pointer}");
        }
        m["method_projections"].as_array_mut().unwrap().pop();
        assert!(inventory(&m).is_err());
    }

    #[test]
    fn a_caller_needs_an_earlier_proof_of_its_resolved_callee() {
        let mut m = json!({
            "theorems": [], "not_emitted": [],
            "idempotency": [
                {"function":4,"status":"proved","theorem":"idempotent_4"},
                {"function":7,"status":"refuted","theorem":"not_idempotent_7"},
                {"function":2,"status":"proved","theorem":"idempotent_2",
                 "source":"composition","callee":4,"edge_source":"slice"}
            ]
        });
        assert_eq!(inventory(&m).unwrap().0.len(), 3);
        for target in [2, 7, 99] {
            m["idempotency"][2]["callee"] = json!(target);
            assert!(inventory(&m).is_err());
        }
        m["idempotency"][2]["callee"] = json!(4);
        m["idempotency"][2]["edge_source"] = json!("full");
        assert!(inventory(&m).is_err());
    }

    #[test]
    fn structural_execution_evidence_has_its_own_claim_and_dependencies() {
        let entry = json!({"ordinal":4,"theorem":"c_4_projection",
            "functions":[{"index":1,"name":"resolve"},{"index":5,"name":"target"}]});
        let mut m = json!({"theorems":[{"ordinal":4,"theorem":"c_4"}],
            "not_emitted":[{"ordinal":1,"verdict":"uncertified"}],
            "structural_projections":[entry]});
        let (roots, report) = inventory(&m).unwrap();
        assert_eq!(roots.len(), 2);
        assert!(roots.contains("c_4_projection"));
        assert_eq!(report["linked_claims"], 0);
        m["structural_projections"][0]["command"] = json!("c_4_command");
        let (roots, report) = inventory(&m).unwrap();
        assert!(roots.contains("c_4_command"));
        assert_eq!(report["linked_claims"], 0);
        assert_eq!(report["claim_rows"][1]["structural_projection"]["command"], "c_4_command");
        let mut bad = m.clone();
        m["structural_projections"][0]["outcome"] = json!("c_4_outcome");
        let (roots, report) = inventory(&m).unwrap();
        assert!(roots.contains("c_4_outcome"));
        assert_eq!(report["linked_claims"], 0);
        assert_eq!(report["claim_rows"][1]["structural_projection"]["outcome"], "c_4_outcome");
        bad["structural_projections"][0]["outcome"] = json!("c_1_outcome");
        assert!(inventory(&bad).is_err());
        bad = m.clone();
        bad["structural_projections"][0].as_object_mut().unwrap().remove("command");
        assert!(inventory(&bad).is_err());
        bad["structural_projections"][0]["command"] = json!("c_1_command");
        assert!(inventory(&bad).is_err());
        for (key, val) in [("ordinal",json!(1)),("theorem",json!("c_4")),("functions",json!([]))] {
            let mut bad = m.clone();
            bad["structural_projections"][0][key] = val;
            assert!(inventory(&bad).is_err());
        }
        m["structural_projections"][0]["functions"][1]["index"] = json!(1);
        assert!(inventory(&m).is_err());
    }

    #[test]
    fn word_transfers_need_both_projected_requests_and_remain_conditional() {
        let t = json!({"theorem":"c_4_print_1_as_5","request":1,"reference":5,
            "conditional":true,"requires":["member_execution","prints_word"]});
        let m = json!({"theorems":[{"ordinal":4,"theorem":"c_4"}],"not_emitted":[],
            "structural_projections":[{"ordinal":4,"theorem":"c_4_projection",
                "functions":[{"index":1,"name":"resolve"},{"index":5,"name":"target"}],
                "word_transfers":[t]}]});
        let (roots, report) = inventory(&m).unwrap();
        assert_eq!(roots.len(), 3);
        assert!(roots.contains("c_4_print_1_as_5"));
        assert_eq!(report["model_theorems"], 1);
        assert_eq!(report["linked_claims"], 0);
        assert_eq!(report["claim_rows"][0]["structural_projection"]["word_transfers"][0], t);
        for (key, value) in [
            ("request", json!(6)), ("reference", json!(1)), ("conditional", json!(false)),
            ("theorem", json!("c_4")), ("requires", json!(["member_execution"])),
        ] {
            let mut bad = m.clone();
            bad["structural_projections"][0]["word_transfers"][0][key] = value;
            assert!(inventory(&bad).is_err());
        }
        let mut bad = m.clone();
        bad["structural_projections"][0]["functions"][0]["index"] = json!(2);
        assert!(inventory(&bad).is_err());
        for entries in [json!([]), json!([t,t])] {
            let mut bad = m.clone();
            bad["structural_projections"][0]["word_transfers"] = entries;
            assert!(inventory(&bad).is_err());
        }
    }

    #[test]
    fn sequence_bounds_are_optional_and_keep_their_own_root() {
        let mut m = json!({"theorems":[{"ordinal":5,"theorem":"c_5"}],"not_emitted":[]});
        assert_eq!(inventory(&m).unwrap().0.len(), 1);
        let bound = json!({"ordinal":5,"theorem":"c_5_capacity","argument":1,
            "unit":"nonterminal_constructor","interpretation":"unsigned"});
        m["sequence_bounds"] = json!([bound]);
        let (roots, report) = inventory(&m).unwrap();
        assert!(roots.contains("c_5_capacity"));
        assert_eq!(report["claim_rows"][0]["sequence_bound"], bound);
        for (key, value) in [
            ("ordinal", json!(6)),
            ("theorem", json!("c_5")),
            ("argument", json!(0)),
            ("unit", json!("byte")),
            ("interpretation", json!("signed")),
        ] {
            let mut bad = m.clone();
            bad["sequence_bounds"][0][key] = value;
            assert!(inventory(&bad).is_err());
        }
        let mut moved = m.clone();
        for slot in 2..=7 {
            moved["sequence_bounds"][0]["argument"] = json!(slot);
            assert!(inventory(&moved).is_err());
            let name = format!("c_5_capacity_arg{slot}");
            moved["sequence_bounds"][0]["theorem"] = json!(name);
            assert!(inventory(&moved).unwrap().0.contains(name.as_str()));
        }
        for slot in [0, 1, 8, u64::MAX] {
            moved["sequence_bounds"][0]["argument"] = json!(slot);
            moved["sequence_bounds"][0]["theorem"] = json!(format!("c_5_capacity_arg{slot}"));
            assert!(inventory(&moved).is_err());
        }
        m["sequence_bounds"] = json!([bound, bound]);
        assert!(inventory(&m).is_err());
    }

    #[test]
    fn diagnostic_rows_cannot_reassign_claims_or_close_an_obligation() {
        let mut m=json!({"theorems":[],"not_emitted":[{"ordinal":7,"verdict":"uncertified",
            "proof":{"ordinal":7,"kind":"unsupported","theorem":"c_7"}}]});
        assert!(inventory(&m).unwrap_err().contains("no emitted theorem"));
        m["theorems"]=json!([{"ordinal":8,"theorem":"c_8"}]);
        let (roots,report)=inventory(&m).unwrap();
        assert_eq!(roots.len(),1);
        assert!(roots.contains("c_8"));
        assert_eq!(report["open_ordinals"],json!([7]));
        assert_eq!(report["claim_rows"][0]["proof"]["kind"],"unsupported");
        m["not_emitted"][0]["proof"]["ordinal"]=json!(6);
        assert!(inventory(&m).is_err());
    }

    #[test]
    fn signed_command_observation_is_an_independent_root() {
        let mut manifest = json!({
            "files": {"Artifact.lean": "digest"},
            "theorems": [{"ordinal": 1, "theorem": "c_1"}],
            "not_emitted": [],
            "artifact": {
                "bindings": [], "entries": [],
                "command": {"theorem": "command_checked"},
                "coverage": {"call_sites": []}
            }
        });
        let (base, _) = inventory(&manifest).unwrap();
        assert!(base.contains("command_checked"));
        assert!(!base.contains("command_prints"));
        let old_count = base.len();
        manifest["artifact"]["command"]["prints"] = json!("command_prints");
        let (roots, summary) = inventory(&manifest).unwrap();
        assert!(roots.contains("command_prints"));
        assert_eq!(roots.len(), old_count + 1);
        assert_eq!(summary["linked_claims"], 0);
        manifest["artifact"]["command"]["prints"] = Value::Null;
        assert!(inventory(&manifest).unwrap_err().contains("invalid prints"));
    }

    #[test]
    fn payload_observations_do_not_grant_a_target_result() {
        for key in [
            "payload_size",
            "payload_slice",
            "word_fit",
            "traversal_bound",
        ] {
            let mut member = json!({"ordinal": 1, "theorem": "linked"});
            member[key] = json!(format!("c_1_{key}"));
            let mut m = json!({
                "files": {"Artifact.lean": "digest"},
                "theorems": [{"ordinal": 1, "theorem": "c_1"}], "not_emitted": [],
                "artifact": {"bindings": [member], "entries": []}
            });
            assert!(inventory(&m).unwrap_err().contains("model payload observation"));
            m["artifact"]["bindings"] = json!([]);
            m["artifact"]["partial_groups"] = json!([{
                "ordinal": 1, "members": [member], "unbound": [3]
            }]);
            assert!(inventory(&m).unwrap_err().contains("model payload observation"));
        }
    }

    #[test]
    fn bindings_count_once_and_only_explicit_evidence_is_interpreted() {
        let mut manifest = json!({
            "files": {"Artifact.lean": "digest"},
            "theorems": [{"ordinal": 3, "theorem": "c_3"}],
            "not_emitted": [],
            "artifact": {
                "bindings": [{"ordinal": 3, "theorem": "first"}, {"ordinal": 3, "theorem": "second"}],
                "entries": [{"invocation": "one"}, {"invocation": "two", "evidence": "new-kind"}],
                "allocator": {"theorem": "allocation", "growth": {"theorem": "growth"}},
                "coverage": {"call_sites": [{"enclosing_theorem": null}, {"enclosing_theorem": "owner"}]}
            }
        });
        let (roots, summary) = inventory(&manifest).unwrap();
        assert_eq!(summary["linked_claims"], 1);
        assert_eq!(summary["enclosing_proofs"], 1);
        assert!(roots.contains("owner"));
        manifest["artifact"]["entries"][0]["execution"] = json!("commit_l1_m0");
        manifest["artifact"]["entries"][0]["ownership"] = json!("owned_l1_m0");
        manifest["artifact"]["entries"][1]["runtime"] =
            json!({"execution":"c_3_runs", "abort":"c_3_abort"});
        manifest["artifact"]["entries"][0]["regions"] =
            json!({"theorem":"scope_4", "execution":"scratch_4"});
        let (checked, _) = inventory(&manifest).unwrap();
        for name in [
            "commit_l1_m0",
            "owned_l1_m0",
            "c_3_runs",
            "c_3_abort",
            "scope_4",
            "scratch_4",
        ] {
            assert!(checked.contains(name));
        }
        assert_eq!(
            summary["evidence"],
            json!({"instruction_semantics":0,"template":0,"unknown":4})
        );

        manifest["artifact"]["entries"][0]["evidence"] = json!("instruction-semantics");
        manifest["artifact"]["entries"][1]["evidence"] = json!("template");
        let (_, summary) = inventory(&manifest).unwrap();
        assert_eq!(
            summary["evidence"],
            json!({"instruction_semantics":1,"template":1,"unknown":2})
        );

        manifest["files"]["Derivation.lean"] = json!("digest");
        manifest["derivation"] = json!({
            "theorem":"derivation_checked", "runs":[{"ordinal":3, "theorem":"c_3_runs"}]
        });
        assert!(inventory(&manifest).unwrap().0.contains("c_3_runs"));
        manifest["derivation"]["theorem"] = json!("c_3");
        assert!(inventory(&manifest)
            .unwrap_err()
            .contains("derivation theorem"));
        manifest["derivation"]["theorem"] = json!("derivation_checked");
        manifest["derivation"]["runs_skipped"] = json!([{"ordinal":3, "reason":"over budget"}]);
        assert!(inventory(&manifest)
            .unwrap_err()
            .contains("skipped execution"));
        manifest["derivation"]["runs_skipped"] = json!([]);
        manifest["derivation"]["runs"][0]["ordinal"] = json!(4);
        assert!(inventory(&manifest)
            .unwrap_err()
            .contains("invalid execution theorem"));
        manifest["derivation"] = Value::Null;
        manifest["artifact"]["bindings"][1]["ordinal"] = json!(5);
        assert!(inventory(&manifest)
            .unwrap_err()
            .contains("without a model theorem"));
    }

    #[test]
    fn linked_quantized_mapped_and_pipeline_roots_require_matching_model_and_carries_theorems() {
        use crate::verbs::buffer_reports as br;
        let targets = BTreeMap::from([("lotus_arena_destroy".to_owned(), 64)]);
        let b1 = br::linked_ext(
            1,
            "stage1",
            &[1, 2, 3],
            &targets,
            [4096, 128, 64],
            &[json!({"address": 8192, "offset": 256, "bytes": [128, 255, 255, 255, 255, 255, 255, 255]})],
            &[json!({"function": 0, "symbol": "helper", "address": 4200, "offset": 192, "window": 32})],
        );
        let b2 = br::linked(2, "stage2", &[1, 2, 3], &targets, [4300, 320, 64]);
        let comps = [json!({"slot": 0, "index": 0, "error": [-4, 4]}), json!({"slot": 1, "index": 1, "error": [-4, 4]})];
        let t1 = br::components(1, &comps, &[], true);
        let t2 = br::components(2, &comps, &[], true);
        let mw1 = br::mapped_transfer(1, "transfer_buffer_1", "mapped_transfer_buffer_1", 2, &[0, 1], &[]);
        let e2e = [json!({"slot": 0, "index": 0, "error": [-8, 8]})];
        let ranges = [json!({"slot": 0, "index": 0, "range": [0, 255]})];
        let pipe = br::pipeline_report(
            9,
            1,
            2,
            &[0, 1, 2],
            &[2, 3, 4],
            2,
            4,
            &[Some(2), Some(2), Some(2), Some(2), Some(2)],
            &[(0, Some(0)), (1, Some(0))],
            &e2e,
            &ranges,
            &[0, 1, 3],
            None,
        );
        let lqt1 = br::linked_transfer(1, "transfer_buffer_1", true, false);
        let lmw1 = br::linked_mapped_transfer(1, "mapped_transfer_buffer_1", 2, &[0, 1], &[], false);
        let lpipe = br::linked_pipeline_report(9, 1, 2, 2, 4, None, false);
        let m = json!({
            "theorems": [],
            "not_emitted": [],
            "files": {"Artifact.lean": "sha"},
            "buffers": [
                {"function": 1, "theorem": "bounds_1",
                 "store": {"theorem": "store_1", "little_endian": {"theorem": "bytes_1"},
                           "words": [{"slot": 0, "index": 0}, {"slot": 1, "index": 1}]},
                 "execution": {"status": "proved", "theorem": "execution_1"}},
                {"function": 2, "theorem": "bounds_2",
                 "store": {"theorem": "store_2", "little_endian": {"theorem": "bytes_2"},
                           "words": [{"slot": 0, "index": 0}, {"slot": 1, "index": 1}]},
                 "execution": {"status": "proved", "theorem": "execution_2"}}
            ],
            "external_transfers": [t1, t2],
            "mapped_weights": [mw1],
            "buffer_pipelines": [pipe],
            "artifact": {
                "entries": [],
                "bindings": [],
                "buffers": [b1, b2],
                "quantized_transfers": [lqt1],
                "mapped_weights": [lmw1],
                "buffer_pipelines": [lpipe]
            }
        });
        let mut origins = origin::Roots::default();
        let (roots, summary) = inventory_with_origins(&m, &mut origins).unwrap();
        for expected in [
            "carries_1",
            "carries_2",
            "linked_transfer_buffer_1",
            "linked_mapped_transfer_buffer_1",
            "linked_pipeline_9",
        ] {
            assert!(roots.contains(expected), "missing {expected}");
        }
        assert_eq!(summary["linked_claims"], 0);
        assert_eq!(summary["linked_quantized_transfers"], m["artifact"]["quantized_transfers"]);
        assert_eq!(summary["linked_mapped_weights"], m["artifact"]["mapped_weights"]);
        assert_eq!(summary["linked_buffer_pipelines"], m["artifact"]["buffer_pipelines"]);

        for mutate in [
            &(|v: &mut Value| v["artifact"]["quantized_transfers"][0]["theorem"] = json!("transfer_buffer_1")) as &dyn Fn(&mut Value),
            &|v| v["artifact"]["mapped_weights"][0]["eligible_ports"] = json!([0, 2]),
            &|v| v["artifact"]["buffer_pipelines"][0]["stage2"] = json!(1),
            &|v| v["artifact"]["buffers"][1] = json!({"function": 2, "symbol": "stage2", "status": "open", "reason": "unfollowed"}),
            &|v| v["artifact"]["buffers"][0]["rodata"] = json!([]),
        ] {
            let mut bad = m.clone();
            mutate(&mut bad);
            assert!(inventory(&bad).is_err());
        }
    }

    #[test]
    fn native_output_writers_require_matching_recursive_binding_and_byte_fit_and_fail_closed() {
        let writer = json!({
            "ordinal": 2,
            "function": 25,
            "binding": "c_2_f25_bytes",
            "writer_function": 30,
            "symbol": "write_output",
            "theorem": "c_2_f25_write_30",
            "writer": "c_2_f25_writer_30",
            "entry": "c_2_f25_writer_30_entry",
            "capacity": 16,
            "byte_tag": 1,
            "tail_slot": 1,
            "slots": {"input": 0, "buffer": 1, "offset": 2, "room": 3},
            "bits": 64,
            "window": {"symbol": "write_output", "address": 4096, "offset": 512, "window": 180},
            "runtime": {
                "create": {"symbol": "lotus_arena_create_subregion", "address": 8192},
                "set": {"symbol": "lotus_set_caller_arena", "address": 8320},
                "release": {"symbol": "lotus_arena_destroy", "address": 8448}
            },
            "scope": "linked_stores",
            "evidence": "instruction-semantics",
            "requires": [
                "linked_native_executable_mapping",
                "faithful_private_and_runtime_symbols",
                "live_disjoint_input_image_and_destination_buffer",
                "sufficient_stack_and_noninterfering_arena_subregion_operations"
            ],
            "producer": {
                "mode": "caller",
                "theorem": "c_2_f25_produce_write_30",
                "copy_theorem": "c_2_f25_copy_exec",
                "worker_theorem": "c_2_f25_worker_exec",
                "caller_theorem": "c_2_f25_caller_exec",
                "caller_entry": "c_2_f25_caller_entry",
                "entry": "NativeMap2_25.entry",
                "caller": {"symbol": "streaming", "address": 3072, "offset": 384, "window": 116},
                "worker": {"symbol": "stream", "address": 2048, "offset": 256, "window": 1024},
                "copier": {"symbol": "__hale_deep_copy.Output.shared", "address": 5120, "offset": 768, "window": 564},
                "phases": [0, 1, 2],
                "step_alloc_cap": 128,
                "copy_alloc_cap": 128,
                "open": [],
                "requires": [
                    "producer_layout_valid_and_disjoint_spans",
                    "caller_arena_bump_capacity_within_producer_budget",
                    "aligned_16_byte_arena_allocations_and_lifo_subregions"
                ]
            }
        });
        let m = json!({
            "theorems": [{"ordinal": 2, "theorem": "c_2"}],
            "not_emitted": [],
            "files": {"Artifact.lean": "sha"},
            "structural_projections": [{
                "ordinal": 2,
                "theorem": "c_2_projection",
                "functions": [{"index": 19, "name": "reference"}, {"index": 23, "name": "stream"}, {"index": 24, "name": "streaming"}]
            }],
            "sequence_bounds": [{
                "ordinal": 2,
                "theorem": "c_2_capacity",
                "argument": 1,
                "unit": "nonterminal_constructor",
                "interpretation": "unsigned",
                "byte_output": {
                    "theorem": "c_2_capacity_buffer",
                    "capacity": "c_2_capacity",
                    "scope": "model",
                    "conditional": true,
                    "requires": ["address_and_room_fit", "each_word_fits_one_byte"],
                    "backend_requires": [
                        "input_mapping",
                        "owned_writable_span",
                        "disjoint_live_inputs",
                        "matching_stores_count_and_terminal"
                    ]
                },
                "word_fit": {
                    "theorem": "c_2_capacity_bytes",
                    "adapter": "c_2_capacity_buffer",
                    "proves": "each_word_fits_one_byte",
                    "scope": "model"
                }
            }],
            "artifact": {
                "target": "aarch64-apple-darwin",
                "entries": [{
                    "function": 25,
                    "symbol": "stream",
                    "abi": "hale-arena",
                    "arity": 7,
                    "forwarded": 0,
                    "invocation": "c_2_f25_map",
                    "refinement": "c_2_f25_copy",
                    "worker": {"symbol": "stream", "address": 2048, "offset": 256, "window": 1024},
                    "copier": {"symbol": "__hale_deep_copy.Output.shared", "address": 5120, "offset": 768, "window": 564}
                }],
                "bindings": [{
                    "ordinal": 2,
                    "function": 25,
                    "symbol": "stream",
                    "theorem": "c_2_f25_bytes",
                    "observation": "initialized-recursive-image",
                    "structural_member": 24,
                    "structural_reference": 19,
                    "structural_worker": 23,
                    "initial_words": [0, 0, 0, 1, 0],
                    "forwarded_words": 1,
                    "initial_offset": 0
                }],
                "callers": [{
                    "ordinal": 2,
                    "function": 24,
                    "name": "streaming",
                    "symbol": "streaming",
                    "theorem": "frame_2_24",
                    "source": "frame_2_source_24",
                    "routine": {"symbol": "streaming", "address": 3072, "offset": 384, "size": 116, "data": []},
                    "defs": [],
                    "status": "reduced",
                    "worker": {"theorem": "frame_2_24_worker", "function": 23, "entry": "NativeMap2_25.entry", "map": "NativeMap2_25.c_2_f25_map"}
                }],
                "output_writers": [writer]
            }
        });
        let (roots, summary) = inventory(&m).unwrap();
        assert!(roots.contains("c_2_f25_write_30"));
        assert!(roots.contains("c_2_f25_produce_write_30"));
        assert_eq!(summary["linked_claims"], 1);
        assert_eq!(
            summary["claim_rows"][0]["output_writers"],
            m["artifact"]["output_writers"]
        );

        let mut worker_mode = m.clone();
        worker_mode["artifact"].as_object_mut().unwrap().remove("callers");
        let p_obj = worker_mode["artifact"]["output_writers"][0]["producer"]
            .as_object_mut()
            .unwrap();
        p_obj.insert("mode".into(), json!("worker"));
        p_obj.remove("caller_theorem");
        p_obj.remove("caller_entry");
        p_obj.remove("caller");
        p_obj.insert("open".into(), json!(["member_caller_entry"]));
        p_obj.insert(
            "requires".into(),
            json!([
                "producer_layout_valid_and_disjoint_spans",
                "caller_arena_bump_capacity_within_worker_budget",
                "aligned_16_byte_arena_allocations_and_lifo_subregions"
            ]),
        );
        let (w_roots, _) = inventory(&worker_mode).unwrap();
        assert!(w_roots.contains("c_2_f25_produce_write_30"));

        for mutate in [
            &(|v: &mut Value| v["artifact"]["target"] = json!("wasm32-unknown-unknown"))
                as &dyn Fn(&mut Value),
            &|v| v["artifact"]["output_writers"] = json!([]),
            &|v| v["artifact"]["output_writers"][0]["bits"] = json!(32),
            &|v| v["artifact"]["output_writers"][0]["slots"]["room"] = json!(2),
            &|v| v["artifact"]["output_writers"][0]["runtime"]["create"]["address"] = json!(4096),
            &|v| v["artifact"]["bindings"][0]["observation"] = json!("scalar"),
            &|v| {
                v["artifact"]["output_writers"][0]
                    .as_object_mut()
                    .unwrap()
                    .remove("producer");
            },
            &|v| v["artifact"]["output_writers"][0]["producer"]["mode"] = json!("worker"),
            &|v| {
                v["artifact"].as_object_mut().unwrap().remove("callers");
            },
            &|v| v["artifact"]["output_writers"][0]["producer"]["phases"] = json!([1, 2]),
            &|v| v["artifact"]["output_writers"][0]["producer"]["phases"] = json!([2, 0, 1]),
            &|v| {
                v["artifact"]["output_writers"][0]["producer"]["copier"]["symbol"] =
                    json!("__hale_deep_copy.Octets.shared");
            },
            &|v| {
                v["sequence_bounds"][0]
                    .as_object_mut()
                    .unwrap()
                    .remove("word_fit");
            },
            &|v| {
                v["artifact"]["output_writers"][0]["requires"] = json!([
                    "conditional_word_fit",
                    "linked_native_executable_mapping",
                    "faithful_private_and_runtime_symbols",
                    "live_disjoint_input_image_and_destination_buffer",
                    "sufficient_stack_and_noninterfering_arena_subregion_operations"
                ]);
            },
        ] {
            let mut bad = m.clone();
            mutate(&mut bad);
            assert!(inventory(&bad).is_err());
        }
    }
}
