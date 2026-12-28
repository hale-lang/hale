//! A successful caller publication combines a retained execution with
//! an independently checked range implication. It never certifies a store.
use super::*;
use crate::verbs::ingest_lean::package::byte_output;

pub(super) fn check(
    tests: &mut String,
    ds: &BTreeMap<String, Decl>,
    m: &Value,
    projected: &[Value],
    bound: &Value,
    transfer: &Value,
    row: &Value,
    extra: &str,
    run: &str,
) -> Result<(), String> {
    let id = ordinal(row)?;
    let ns = format!("HaleIR.Equations{id}");
    let root = theorem(transfer, "theorem")?;
    let output = theorem(row, "theorem")?;
    let i = row["structural_member"]
        .as_u64()
        .ok_or("missing byte member")?;
    let r = row["structural_reference"]
        .as_u64()
        .ok_or("missing byte reference")?;
    let budget = bound["argument"].as_u64().ok_or("missing byte capacity")?;
    let capacity = theorem(bound, "theorem")?;
    let (ready, premises) = if let Some(fit) = bound.get("word_fit") {
        (theorem(fit, "theorem")?, &[][..])
    } else {
        let fit = &bound["conditional_word_fit"];
        let (ready, _) = byte_output::conditions(fit, id, capacity)?;
        (ready, rows(fit, "requires")?)
    };
    let decl = ds.get(root).ok_or("missing publication theorem")?;
    if row["capacity"] != capacity
        || transfer["binding"] != output
        || ![
            output,
            ready,
            "HaleIR.Structural.Output.Ready.write",
            &format!("{ns}.returns_{i}"),
            &format!("{ns}.run_{i}"),
        ]
        .iter()
        .all(|s| decl.proof_uses.contains(*s))
    {
        return Err(format!("missing publication dependency for {root}"));
    }
    for site in transfer["source_calls"].as_array().into_iter().flatten() {
        let term = theorem(site, "theorem")?;
        let path = rows(site, "path")?
            .iter()
            .map(|j| j.as_u64().ok_or("invalid source reader path"))
            .collect::<Result<Vec<_>, _>>()?;
        let caller = path.first().ok_or("empty source reader path")?;
        if path
            .iter()
            .any(|j| !projected.iter().any(|f| f["index"] == *j))
        {
            return Err(format!("unprojected reader caller for {term}"));
        }
        let uses = &ds
            .get(term)
            .ok_or("missing source reader theorem")?
            .proof_uses;
        let run_name = format!("{ns}.run_{caller}");
        if !uses.contains(&run_name)
            || !uses.contains(root)
            || !uses.contains(&format!("{ns}.returns_{i}"))
        {
            return Err(format!("missing reader dependencies for {term}"));
        }
        let mut producer = "none".to_string();
        let mut stage = "none".to_string();
        if let Some(prepared) = site.get("prepared") {
            let proof = theorem(prepared, "theorem")?;
            let j = prepared["producer"]
                .as_u64()
                .ok_or("missing reader producer")?;
            if premises.len() != 1
                || premises[0]["argument"] != 0
                || !projected.iter().any(|f| f["index"] == j)
            {
                return Err(format!("invalid reader producer for {term}"));
            }
            let supplies = format!("{ns}.Prepared{j}.established");
            let deps = &ds
                .get(proof)
                .ok_or("missing prepared publication")?
                .proof_uses;
            if !deps.contains(term) || !deps.contains(&supplies) {
                return Err(format!("missing producer dependencies for {proof}"));
            }
            let final_use = if prepared.get("delivery").is_some() {
                let delivery = theorem(prepared, "delivery")?;
                let edges = &ds
                    .get(delivery)
                    .ok_or("missing delivery theorem")?
                    .proof_uses;
                if ![
                    term,
                    proof,
                    &run_name,
                    "HaleIR.Structural.Output.publishPrefix",
                ]
                .iter()
                .all(|dep| edges.contains(*dep))
                {
                    return Err(format!("missing delivery dependency for {delivery}"));
                }
                if let Some(pass) = prepared.get("stage") {
                    stage =
                        super::retained::check(tests, ds, projected, row, term, delivery, pass)?;
                }
                for frame in prepared["frames"].as_array().into_iter().flatten() {
                    super::frame::check(tests, ds, m, row, site, frame)?;
                }
                format!("some (`{delivery}, `{ns}.words)")
            } else {
                "none".to_owned()
            };
            producer = format!("(some (`{proof}, `{ns}.f{j}, `{supplies}, {final_use}))");
        }
        let names = path
            .iter()
            .map(|j| format!("`{ns}.f{j}"))
            .collect::<Vec<_>>()
            .join(", ");
        writeln!(
            tests,
            "\nrun_cmd Lean.Elab.Command.liftTermElabM do
  checkReaderUse `{term} `{root} `{run_name} `{ns}.source `{ns}.Request.r{caller} `{ns}.Request.r{i} `{ns}.f{i} `{ns}.f{r} [{names}] {producer} {stage}"
        )
        .unwrap();
    }
    // conditions has checked the canonical slot and family numbers.
    let mut assumptions = String::new();
    for h in premises {
        let slot = h["argument"].as_u64().ok_or("missing byte argument")?;
        let arg = if slot == 0 {
            "x".to_owned()
        } else {
            format!("x{slot}")
        };
        let term = match h["predicate"].as_str().ok_or("missing byte premise")? {
            "byte" => format!("{arg}.toNat < 256"),
            "exact_words" => format!("HaleIR.Structural.Output.Exact ({ns}.words {arg})"),
            p => format!("{ns}.{p} {arg}"),
        };
        write!(assumptions, "{term} → ").unwrap();
    }
    let result = format!("({ns}.f{r} x{extra})");
    writeln!(
        tests,
        "
open HaleIR.Structural.Output in
example : ∀ x{extra}, {run} ∧
    ({assumptions}∀ m b off, Fits 32 b off x{budget}.toNat →
      ∃ after, publish {ns}.stream {result} m 32 b off x{budget}.toNat =
        some (after, {ns}.span {result}, {ns}.terminal {result}) ∧
        Written {ns}.stream {result} m after 32 b off x{budget}.toNat) := @{root}"
    )
    .unwrap();
    super::output_buffer::check(
        tests,
        ds,
        id,
        &ns,
        output,
        ready,
        i,
        budget,
        transfer,
        row,
        &assumptions,
        &result,
        extra,
        run,
    )?;
    Ok(())
}
