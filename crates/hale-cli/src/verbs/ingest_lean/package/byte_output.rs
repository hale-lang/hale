//! Only the generated model adapter can receive conditional byte-output
//! credit. Check the actual proof arguments before any dependency folding.
use super::{ordinal, theorem, Command, Decl, Path};
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, BTreeSet},
    fmt::Write,
};

pub(super) fn validate<'a>(row: &'a Value, capacity: &str, id: u64) -> Result<&'a str, String> {
    if *row
        != json!({
            "theorem": format!("{capacity}_buffer"), "capacity": capacity,
            "scope": "model", "conditional": true,
            "requires": ["address_and_room_fit", "each_word_fits_one_byte"],
            "backend_requires": ["input_mapping", "owned_writable_span",
                "disjoint_live_inputs", "matching_stores_count_and_terminal"]
        })
    {
        return Err(format!("invalid conditional byte output for claim {id}"));
    }
    theorem(row, "theorem")
}

pub(super) struct Writer<'a> {
    pub theorem: &'a str,
    pub member: u64,
    pub reference: u64,
    stride: u64,
    overhead: u64,
    bytes: bool,
}

pub(super) fn writer(row: &Value, id: u64) -> Result<Writer<'_>, String> {
    let term = theorem(row, "theorem")?;
    let number = |key: &str| {
        row[key]
            .as_u64()
            .ok_or_else(|| format!("invalid writer {key}"))
    };
    if term != format!("c_{id}_size")
        || row["unit"] != "nonterminal_constructor"
        || row["scope"] != "model"
    {
        return Err(format!("invalid writer size for claim {id}"));
    }
    Ok(Writer {
        theorem: term,
        member: number("member")?,
        reference: number("reference")?,
        stride: number("per_element")?,
        overhead: number("overhead")?,
        bytes: row["byte_fit"].as_bool().ok_or("missing writer byte fit")?,
    })
}

impl Writer<'_> {
    pub(super) fn result(&self, ns: &str) -> String {
        let size = format!("{ns}.inputSpan x * {} + {}", self.stride, self.overhead);
        let output = format!("({ns}.f{} x)", self.reference);
        let contract = if self.bytes { "Ready" } else { "Provides" };
        format!("{ns}.span {output} = {size} ∧ HaleIR.Structural.Output.{contract} {ns}.source (.r{} x) {ns}.stream {output} ({size})",self.member)
    }
}

// The only qualified theorem admitted here is the existing implication
// in this equation namespace. Reconstruct every Lean name from integers.
pub(super) fn conditions<'a>(
    fit: &'a Value,
    id: u64,
    parent: &str,
) -> Result<(&'a str, String), String> {
    let ns = format!("HaleIR.Equations{id}");
    let root = fit["theorem"]
        .as_str()
        .ok_or("missing conditional byte proof")?;
    let args = super::rows(fit, "requires")?;
    if args.is_empty()
        || root != format!("{ns}.conditionalReady")
        || fit
            != &json!({"theorem":root, "adapter":format!("{parent}_buffer"), "scope":"model",
            "proves":"each_word_fits_one_byte", "requires":args})
    {
        return Err(format!("invalid conditional byte proof for claim {id}"));
    }
    let mut seen = BTreeSet::new();
    let mut checks = Vec::new();
    for arg in args {
        let slot = arg["argument"]
            .as_u64()
            .ok_or("missing byte input argument")?;
        let predicate = arg["predicate"].as_str().ok_or("missing byte predicate")?;
        if !seen.insert(slot) || arg != &json!({"argument":slot, "predicate":predicate}) {
            return Err(format!("invalid byte premise for claim {id}"));
        }
        if predicate == "byte" {
            checks.push(format!("({slot}, .byte)"));
        } else if predicate == "exact_words" {
            checks.push(format!("({slot}, .words `{ns}.words)"));
        } else {
            let family = predicate
                .strip_prefix("selected_")
                .and_then(|k| k.parse::<u64>().ok())
                .filter(|k| predicate == format!("selected_{k}"))
                .ok_or("invalid byte predicate")?;
            checks.push(format!("({slot}, .selected `{ns}.selected_{family})"));
        }
    }
    Ok((root, format!("[{}]", checks.join(", "))))
}

const ADAPTER: &str = "HaleIR.Structural.Output.provides";

fn slot(adapter: &Decl, name: &str) -> Result<usize, String> {
    adapter
        .hypotheses
        .iter()
        .flatten()
        .find(|h| h.name == name)
        .map(|h| h.index)
        .ok_or_else(|| format!("missing byte output premise {name}"))
}

fn indices<'a>(names: impl Iterator<Item = &'a String>, prefix: &str) -> BTreeSet<u64> {
    names
        .filter_map(|n| n.strip_prefix(prefix)?.parse().ok())
        .collect()
}

pub(super) fn dependencies(
    m: &Value,
    declarations: &BTreeMap<String, Decl>,
    lake: &Path,
    dir: &Path,
    out: &Path,
) -> Result<(), String> {
    let mut checks = String::new();
    let get = |name: &str| {
        declarations
            .get(name)
            .filter(|d| d.theorem() && d.module == "Proofs" && d.body_present == Some(true))
            .ok_or_else(|| format!("missing byte output dependency {name}"))
    };
    for projection in m["structural_projections"].as_array().into_iter().flatten() {
        let Some(row) = projection.get("writer_size") else {
            continue;
        };
        let id = ordinal(projection)?;
        let w = writer(row, id)?;
        let ns = format!("HaleIR.Equations{id}");
        let size = get(w.theorem)?;
        let claim = get(&format!("c_{id}"))?;
        let member = w.member;
        let runs = format!("{ns}.run_{member}");
        let returns = format!("{ns}.returns_{member}");
        if !claim.proof_uses.contains(&returns)
            || !size.proof_uses.contains(&returns)
            || !size.proof_uses.contains(&runs)
            || !size.proof_uses.contains(&format!("{ns}.emittedSpan"))
            || !size.proof_uses.contains(ADAPTER)
            || indices(size.type_uses.iter(), &format!("{ns}.Request.r"))
                != BTreeSet::from([member])
            || indices(size.type_uses.iter(), &format!("{ns}.f")) != BTreeSet::from([w.reference])
        {
            return Err(format!("writer size dependency mismatch for claim {id}"));
        }
        writeln!(
            checks,
            "
run_cmd Lean.Elab.Command.liftTermElabM do
  checkWriterSpan `{ns}.inputSpan none
  checkWriterSpan `{ns}.span (some `{ns}.words)
example : {ns}.stream.span = {ns}.span := rfl
example : {ns}.stream.words = {ns}.words := rfl
example : ∀ x, {} := @{}",
            w.result(&ns),
            w.theorem
        )
        .unwrap();
    }
    for bound in m["sequence_bounds"].as_array().into_iter().flatten() {
        let id = ordinal(bound)?;
        let parent = theorem(bound, "theorem")?;
        let capacity = get(parent)?;
        let ns = format!("HaleIR.Equations{id}");
        let budget = bound["argument"]
            .as_u64()
            .ok_or("missing capacity argument")?;
        let entries = indices(capacity.type_uses.iter(), &format!("{ns}.entry"));
        let claim = get(&format!("c_{id}"))?;
        if entries.is_empty() || entries != indices(claim.type_uses.iter(), &format!("{ns}.entry"))
        {
            return Err(format!(
                "capacity does not cover the projected entries for {parent}"
            ));
        }
        // A name and its digest can be updated together without changing
        // which argument the kernel actually bounds. Check every conjunct,
        // including length-only claims without a byte adapter.
        let functions = entries
            .iter()
            .map(|i| format!("(`{ns}.entry{i}, `{ns}.f{i})"))
            .collect::<Vec<_>>()
            .join(", ");
        writeln!(
            checks,
            "run_cmd Lean.Elab.Command.liftTermElabM do
  checkCapacity `{parent} `{ns}.span {budget} [{functions}]"
        )
        .unwrap();

        let Some(output) = bound.get("byte_output") else {
            continue;
        };
        let name = theorem(output, "theorem")?;
        let proof = get(name)?;
        let adapter = get(ADAPTER)?;
        let run = slot(adapter, "run")?;
        let size = slot(adapter, "bound")?;
        let requests = indices(proof.type_uses.iter(), &format!("{ns}.Request.r"));
        let functions = m["structural_projections"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|p| p["ordinal"] == id)
            .and_then(|p| p["functions"].as_array())
            .ok_or_else(|| format!("missing byte output projection for {name}"))?;
        let projected = functions
            .iter()
            .filter_map(|f| f["index"].as_u64())
            .collect::<BTreeSet<_>>();
        let runs = indices(
            proof
                .bindings
                .iter()
                .filter(|b| b.consumer == ADAPTER && b.index == run)
                .map(|b| &b.provider),
            &format!("{ns}.run_"),
        );
        let direct = proof
            .proof_uses
            .iter()
            .filter(|n| n.starts_with("c_") && n.contains("_capacity"));
        // The capacity theorem is a right-associated conjunction of bounds.
        // Its projections must supply the bound argument of the adapter.
        let mut supplies = proof
            .bindings
            .iter()
            .filter(|b| b.consumer == ADAPTER && b.index == size)
            .peekable();
        if !direct.eq([parent])
            || supplies.peek().is_none()
            || !supplies.all(|b| {
                b.provider == parent
                    || (matches!(b.provider.as_str(), "And.left" | "And.right")
                        && proof
                            .bindings
                            .iter()
                            .any(|p| p.consumer == b.provider && p.provider == parent))
            })
            || !proof
                .type_uses
                .contains("HaleIR.Structural.Output.Provides")
            || !proof.type_uses.contains(&format!("{ns}.source"))
            || !proof.type_uses.contains(&format!("{ns}.stream"))
            || requests.is_empty()
            || !requests.is_subset(&projected)
            || requests != entries
            || requests != runs
        {
            return Err(format!("byte output dependency mismatch for {name}"));
        }
        let producers = indices(proof.type_uses.iter(), &format!("{ns}.f"));
        let Some(&reference) = producers
            .first()
            .filter(|i| producers.len() == 1 && entries.contains(*i))
        else {
            return Err(format!("invalid byte reference for {name}"));
        };
        let calls = requests
            .iter()
            .map(|i| format!("`{ns}.Request.r{i}"))
            .collect::<Vec<_>>()
            .join(", ");
        let mut observation = |kind: &str, root: &str, premises: &str| {
            writeln!(checks, "run_cmd Lean.Elab.Command.liftTermElabM do
  checkOutput `HaleIR.Structural.Output.{kind} `{root} `{ns}.f{reference} `{ns}.source `{ns}.stream {budget} [{calls}] {premises}").unwrap();
        };
        observation("Provides", name, "[]");
        let fit = if let Some(fit) = bound.get("word_fit") {
            Some((theorem(fit, "theorem")?, "[]".to_owned()))
        } else {
            bound
                .get("conditional_word_fit")
                .map(|fit| conditions(fit, id, parent))
                .transpose()?
        };
        if let Some((root, premises)) = fit {
            let ready = get(root)?;
            let references = indices(ready.type_uses.iter(), &format!("{ns}.f"));
            // Ready.mk is a constructor. Its argument positions do not
            // appear in the theorem-to-theorem binding inventory. Check
            // the complete set of proof-only constants from the generated
            // module. One correct conjunct cannot stand in for a sibling
            // whose adapter or producer came from a different proof.
            let direct: BTreeSet<_> = ready
                .proof_uses
                .difference(&ready.type_uses)
                .filter(|n| {
                    declarations.get(*n).is_some_and(|d| {
                        d.module == "Proofs"
                            && !matches!(d.kind.as_str(), "constructor" | "inductive")
                    })
                })
                .cloned()
                .collect();
            let expected: BTreeSet<_> = references
                .iter()
                .map(|i| format!("{ns}.octets_{i}"))
                .chain(std::iter::once(name.to_owned()))
                .collect();
            if !ready.type_uses.contains("HaleIR.Structural.Output.Ready")
                || !ready.type_uses.contains(&format!("{ns}.source"))
                || !ready.type_uses.contains(&format!("{ns}.stream"))
                || indices(ready.type_uses.iter(), &format!("{ns}.Request.r")) != requests
                || references != producers
                || !ready
                    .proof_uses
                    .contains("HaleIR.Structural.Output.Ready.mk")
                || direct != expected
                || !direct.iter().all(|dep| get(dep).is_ok())
            {
                return Err(format!("byte range dependency mismatch for {root}"));
            }

            observation("Ready", root, &premises);
        }
    }
    if checks.is_empty() {
        return Ok(());
    }
    let helper = out.join("CheckByteRanges.lean");
    const CHECK: &str = include_str!("../../../../../../lean/Verification/CheckByteRanges.lean");
    std::fs::write(&helper, format!("{CHECK}\n{checks}")).map_err(|e| e.to_string())?;
    let status = Command::new(lake)
        .current_dir(dir)
        .args(["env", "lean"])
        .arg(&helper)
        .status()
        .map_err(|e| e.to_string())?;
    if !status.success() {
        return Err(
            "could not confirm capacity or byte range against the imported declarations".into(),
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::super::inventory;
    use serde_json::json;

    #[test]
    fn byte_output_requires_one_structural_bound_and_all_conditions() {
        let bound = json!({
            "ordinal": 7, "theorem": "c_7_capacity_arg2", "argument": 2,
            "unit": "nonterminal_constructor", "interpretation": "unsigned",
            "byte_output": {
                "theorem": "c_7_capacity_arg2_buffer", "capacity": "c_7_capacity_arg2",
                "scope": "model", "conditional": true,
                "requires": ["address_and_room_fit", "each_word_fits_one_byte"],
                "backend_requires": ["input_mapping", "owned_writable_span",
                    "disjoint_live_inputs", "matching_stores_count_and_terminal"]
            }
        });
        let m = json!({
            "theorems": [{"ordinal": 7, "theorem": "c_7"}], "not_emitted": [],
            "structural_projections": [{"ordinal": 7, "theorem": "c_7_projection",
                "functions": [{"index": 2, "name": "limit"}]}],
            "sequence_bounds": [bound]
        });
        let (roots, summary) = inventory(&m).unwrap();
        assert!(roots.contains("c_7_capacity_arg2_buffer"));
        assert_eq!(summary["claim_rows"][0]["sequence_bound"], bound);
        assert_eq!(summary["linked_claims"], 0);
        for (key, value) in [
            ("theorem", json!("c_7_capacity_buffer")),
            ("capacity", json!("c_6_capacity_arg2")),
            ("scope", json!("linked")),
            ("conditional", json!(false)),
            ("requires", json!(["address_and_room_fit"])),
            ("backend_requires", json!([])),
            ("unconditional", json!(true)),
        ] {
            let mut bad = m.clone();
            bad["sequence_bounds"][0]["byte_output"][key] = value;
            assert!(inventory(&bad).is_err(), "{key}");
        }
        let mut fitted = m.clone();
        fitted["sequence_bounds"][0]["word_fit"] = json!({
            "theorem":"c_7_capacity_arg2_bytes", "adapter":"c_7_capacity_arg2_buffer",
            "proves":"each_word_fits_one_byte", "scope":"model"
        });
        let (all, checked) = inventory(&fitted).unwrap();
        assert!(all.contains("c_7_capacity_arg2_bytes"));
        assert_eq!(checked["linked_claims"], 0);
        for (key, value) in [
            ("theorem", json!("c_7_capacity_bytes")),
            ("scope", json!("linked")),
            ("adapter", json!("c_6_capacity_arg2_buffer")),
            ("proves", json!("owned_writable_span")),
        ] {
            let mut changed = fitted.clone();
            changed["sequence_bounds"][0]["word_fit"][key] = value;
            assert!(inventory(&changed).is_err());
        }
        fitted["sequence_bounds"][0]
            .as_object_mut()
            .unwrap()
            .remove("byte_output");
        assert!(inventory(&fitted).is_err());
        let mut missing = m.clone();
        missing["structural_projections"] = json!([]);
        assert!(inventory(&missing).is_err());

        let mut relabelled = m.clone();
        relabelled["sequence_bounds"][0]
            .as_object_mut()
            .unwrap()
            .remove("byte_output");
        relabelled["files"] = json!({"Artifact.lean":"digest"});
        relabelled["artifact"] = json!({
            "entries": [], "bindings": [{"ordinal": 7, "theorem": "c_7_capacity_arg2_buffer"}]
        });
        assert!(inventory(&relabelled)
            .unwrap_err()
            .contains("not an artifact binding"));
        relabelled["artifact"]["bindings"][0]["theorem"] = json!("c_7_capacity_arg2_bytes");
        assert!(inventory(&relabelled)
            .unwrap_err()
            .contains("not an artifact binding"));

        // A second valid-looking argument for the same claim cannot
        // silently overwrite the caller contract in claim_rows.
        let mut duplicate = m;
        duplicate["sequence_bounds"]
            .as_array_mut()
            .unwrap()
            .push(json!({
                "ordinal": 7, "theorem": "c_7_capacity", "argument": 1,
                "unit": "nonterminal_constructor", "interpretation": "unsigned"
            }));
        assert!(inventory(&duplicate).is_err());
    }
}
