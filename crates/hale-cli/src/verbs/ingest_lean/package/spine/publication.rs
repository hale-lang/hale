//! A successful caller publication combines a retained execution with
//! an independently checked range implication. It never certifies a store.
use super::*;
use crate::verbs::ingest_lean::package::byte_output;

pub(super) fn check(
    tests: &mut String,
    ds: &BTreeMap<String, Decl>,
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
    Ok(())
}
