//! The model names every invocation in a claim. Linked coverage must
//! account for each one, even when several methods return the same word.
use super::{ordinal, rows, theorem, BTreeMap, BTreeSet, Decl, Value};

pub(super) fn check(m: &Value, ds: &BTreeMap<String, Decl>) -> Result<(), String> {
    let a = &m["artifact"];
    let wasm = a["target"]
        .as_str()
        .is_some_and(|t| t.starts_with("wasm32-"));
    let mut groups = BTreeMap::new();
    for row in a["bindings"].as_array().into_iter().flatten() {
        groups
            .entry(ordinal(row)?)
            .or_insert_with(Vec::new)
            .push(row);
    }
    for (id, bindings) in groups {
        let claim = format!("c_{id}");
        let model = ds
            .get(&claim)
            .ok_or_else(|| format!("missing model theorem {claim}"))?;
        let mut expected: BTreeSet<u64> = model
            .type_uses
            .iter()
            .filter_map(|name| name.strip_prefix("Functional.invoke_")?.parse().ok())
            .collect();
        if expected.is_empty() {
            // Heap invariants also observe a commit, by locus.
            // A method binding instead names the invoked function.
            if bindings.iter().any(|r| {
                r.get("function").is_some()
                    && r["observation"]
                        .as_str()
                        .is_some_and(|o| o.starts_with("method-commit"))
            }) {
                return Err(format!("method binding without invocation for {claim}"));
            }
            continue;
        }
        for row in bindings {
            let root = theorem(row, "theorem")?;
            let proof = ds
                .get(root)
                .ok_or_else(|| format!("missing method binding {root}"))?;
            let f = row["function"]
                .as_u64()
                .ok_or("missing method binding function")?;
            let matching = |r: &&Value| r["function"] == f;
            let mut entries = rows(a, "entries")?.iter().filter(matching);
            let mut methods = a["methods"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(matching);
            let entry = entries
                .next()
                .ok_or_else(|| format!("missing method entry for {root}"))?;
            // An invocation can be linked on Wasm without a separate
            // repetition step. wasm::check_step already checks the
            // obligation to supply that step and any explicit open row.
            let method = methods.next().filter(|m| m["status"] == "linked");
            let step = format!("handles_{f}");
            let valid_step = match method {
                Some(m) => m["theorem"] == step && (!wasm || entry["method_step"] == step),
                None => wasm && entry.get("method_step").is_none(),
            };
            if !expected.remove(&f)
                || entries.next().is_some()
                || methods.next().is_some()
                || !entry["symbol"].is_string()
                || entry["symbol"] != row["symbol"]
                || !valid_step
                || !proof.proof_uses.contains(&claim)
                || model.type_uses.contains("HaleIR.Refines")
                    != proof.proof_uses.contains("HaleReference.member")
            {
                return Err(format!("method binding mismatch for {root} and {claim}"));
            }
            let observed = if wasm {
                wasm_observation(f, entry, proof, ds)?
            } else {
                native_observation(id, f, entry, row, proof, ds)?
            };
            if row["observation"] != observed
                || method.is_some_and(|m| m["reply"] != (observed != "method-commit"))
            {
                return Err(format!(
                    "method observation mismatch for {root}, expected {observed}"
                ));
            }
        }
        if !expected.is_empty() {
            return Err(format!(
                "incomplete method bindings for {claim}, missing {expected:?}"
            ));
        }
    }
    Ok(())
}

// A scalar invocation observes a word. A live record invocation observes
// the receipt stored in memory. In both cases the method owns the tree.
fn wasm_observation(
    f: u64,
    entry: &Value,
    proof: &Decl,
    ds: &BTreeMap<String, Decl>,
) -> Result<&'static str, String> {
    let root = &proof.name;
    let invoke = format!("service_{f}_invoke");
    if !matches!(
        entry["profile"].as_str(),
        Some("wasm-service" | "wasm-scalar" | "wasm-direct")
    ) || entry["abi"] != "hale-receiver"
        || entry["invocation"] != invoke
        || !ds
            .get(&invoke)
            .is_some_and(|d| d.type_uses.contains(&format!("Functional.invoke_{f}")))
        || !proof.proof_uses.contains(&invoke)
        || !proof
            .type_uses
            .contains(&format!("WasmService{f}.serviceTree"))
        || !proof
            .type_uses
            .contains(&format!("WasmService{f}.locations"))
    {
        return Err(format!(
            "Wasm method binding mismatch for {root} and {invoke}"
        ));
    }
    Ok(
        match (
            proof.type_uses.contains("HaleWasm.Trace.Scalar.Ready"),
            proof.type_uses.contains("HaleWasm.Trace.Live"),
        ) {
            (true, false) if entry["parameter"] == "word" => "method-commit-and-word",
            (false, true) if entry["parameter"] == "record" => "method-commit-and-receipt",
            _ => {
                return Err(format!(
                    "missing or ambiguous Wasm method observation for {root}"
                ))
            }
        },
    )
}

fn native_observation(
    id: u64,
    f: u64,
    entry: &Value,
    row: &Value,
    proof: &Decl,
    ds: &BTreeMap<String, Decl>,
) -> Result<&'static str, String> {
    let root = &proof.name;
    let step = format!("handles_{f}");
    let reply = format!("hreply_{f}");
    if entry["execution"] != step
        || row["execution"] != step
        || !proof.proof_uses.contains(&step)
        || !proof.type_uses.contains("HaleTrace.Upholds")
        || !proof.type_uses.contains(&format!("htree_{f}"))
        || !proof.type_uses.contains(&format!("hclaim_{id}_{f}"))
        || !ds.get(&step).is_some_and(|d| d.type_uses.contains(&reply))
    {
        return Err(format!(
            "native method binding mismatch for {root} and {step}"
        ));
    }
    let uses = &ds
        .get(&reply)
        .ok_or_else(|| format!("missing {reply}"))?
        .proof_uses;
    let record =
        uses.contains("HaleTrace.Reply.ofRecord") || uses.contains("HaleTrace.Reply.record");
    Ok(match (uses.contains("HaleTrace.Reply.ofOption"), record) {
        (true, false) => "method-commit-and-word",
        (false, true) => "method-commit-and-receipt",
        (false, false) if uses.contains("HaleTrace.Reply.other") => "method-commit",
        _ => {
            return Err(format!(
                "missing or ambiguous native method observation for {root}"
            ))
        }
    })
}
