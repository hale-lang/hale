//! Audit linked `[U8; K]` output-buffer publication proofs against the
//! imported model stream, byte-fit premise, Wasm bytes and writer entry.
use super::*;
use std::{collections::BTreeSet, fs, path::Path};

const LINKED_OUTPUT: &str =
    include_str!("../../../../../../../lean/Verification/LinkedOutput.lean");
const WASM_OUTPUT: &str = include_str!("../../../../../../../lean/Verification/WasmOutput.lean");

pub(in crate::verbs::ingest_lean::package) fn check_theories(
    m: &Value,
    dir: &Path,
) -> Result<(), String> {
    let has_writers = m["artifact"]["byte_transfers"]
        .as_array()
        .into_iter()
        .flatten()
        .any(|t| t.get("output_writers").is_some());
    if !has_writers {
        return Ok(());
    }
    let text = fs::read_to_string(dir.join("Artifact.lean")).map_err(|e| e.to_string())?;
    if !text.contains(LINKED_OUTPUT) || !text.contains(WASM_OUTPUT) {
        return Err(
            "Artifact.lean does not embed the canonical LinkedOutput and WasmOutput theories"
                .into(),
        );
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
pub(super) fn check(
    tests: &mut String,
    ds: &BTreeMap<String, Decl>,
    id: u64,
    ns: &str,
    output: &str,
    ready: &str,
    i: u64,
    budget: u64,
    transfer: &Value,
    row: &Value,
    assumptions: &str,
    result: &str,
    extra: &str,
    run: &str,
) -> Result<(), String> {
    let Some(_writers_val) = transfer.get("output_writers") else {
        return Ok(());
    };
    let writers = rows(transfer, "output_writers")?;
    if writers.is_empty() {
        return Err("empty output_writers array".into());
    }
    let f = row["function"]
        .as_u64()
        .ok_or("missing recursive function for output writer")?;
    let map_ns = format!("LinkedMap{id}_{f}");
    let stream_image = format!("c_{id}_f{f}_stream_image");
    let stream_decl = ds
        .get(&stream_image)
        .ok_or_else(|| format!("missing output stream image theorem {stream_image}"))?;
    if stream_decl.module != "Artifact" || !stream_decl.theorem() || !stream_decl.has_body() {
        return Err(format!(
            "invalid output stream image theorem {stream_image}"
        ));
    }

    let mut seen_fns = BTreeSet::new();
    for w in writers {
        let wf = w["function"]
            .as_u64()
            .ok_or("missing output writer function")?;
        if !seen_fns.insert(wf) {
            return Err(format!("duplicate output writer function {wf}"));
        }
        let symbol = w["symbol"]
            .as_str()
            .filter(|s| !s.is_empty())
            .ok_or("missing output writer symbol")?;
        let write_root = theorem(w, "theorem")?;
        let writer_def = theorem(w, "writer")?;
        let entry_def = theorem(w, "entry")?;
        let cap = w["capacity"]
            .as_u64()
            .filter(|&c| (1..(1u64 << 31)).contains(&c))
            .ok_or("invalid output writer capacity")?;
        let byte_tag = w["byte_tag"]
            .as_u64()
            .filter(|&t| t < (1u64 << 32))
            .ok_or("invalid output writer byte_tag")?;
        let tail_slot = w["tail_slot"]
            .as_u64()
            .filter(|&t| t <= 1)
            .ok_or("invalid output writer tail_slot")?;
        let slots = &w["slots"];
        let xs = slots["input"].as_u64().ok_or("missing writer input slot")?;
        let dst = slots["buffer"]
            .as_u64()
            .ok_or("missing writer buffer slot")?;
        let off = slots["offset"]
            .as_u64()
            .ok_or("missing writer offset slot")?;
        let room = slots["room"].as_u64().ok_or("missing writer room slot")?;
        let mut perm = [xs, dst, off, room];
        perm.sort_unstable();
        if perm != [0, 1, 2, 3] {
            return Err(format!(
                "invalid output writer slot permutation for {write_root}"
            ));
        }

        let root_decl = ds
            .get(write_root)
            .ok_or_else(|| format!("missing output writer theorem {write_root}"))?;
        if ![
            output,
            ready,
            "HaleTrace.Output.LinkedWriter.publish",
            writer_def,
            &format!("{ns}.returns_{i}"),
            &format!("{ns}.run_{i}"),
        ]
        .iter()
        .all(|dep| root_decl.proof_uses.contains(*dep))
        {
            return Err(format!("missing output writer dependency for {write_root}"));
        }

        let plans_thm = format!("{writer_def}_plans");
        let is_some_thm = format!("{writer_def}_isSome");
        let valid_thm = format!("{writer_def}_valid");
        let entry_eq_thm = format!("{writer_def}_entry_eq");
        let writer_decl = ds
            .get(writer_def)
            .ok_or_else(|| format!("missing output writer definition {writer_def}"))?;
        if writer_decl.module != "Artifact"
            || writer_decl.kind != "def"
            || !writer_decl.has_body()
            || ![
                "HaleWasm.Output.wasmLinkedWriter",
                "artifactBytes",
                entry_def,
                &entry_eq_thm,
                &stream_image,
                &valid_thm,
                &is_some_thm,
            ]
            .iter()
            .all(|dep| writer_decl.proof_uses.contains(*dep))
        {
            return Err(format!("invalid output writer definition {writer_def}"));
        }

        let valid_decl = ds
            .get(&valid_thm)
            .ok_or_else(|| format!("missing output writer validity theorem {valid_thm}"))?;
        if valid_decl.module != "Artifact"
            || !valid_decl.theorem()
            || !valid_decl.has_body()
            || !valid_decl.proof_uses.contains(&plans_thm)
        {
            return Err(format!(
                "invalid output writer validity theorem {valid_thm}"
            ));
        }

        let entry_decl = ds
            .get(entry_def)
            .ok_or_else(|| format!("missing output writer entry {entry_def}"))?;
        if entry_decl.module != "Artifact"
            || entry_decl.kind != "def"
            || !entry_decl.has_body()
            || !["Option.get", "HaleWasm.Output.readEntry", "artifactBytes"]
                .iter()
                .all(|dep| entry_decl.proof_uses.contains(*dep))
        {
            return Err(format!("invalid output writer entry {entry_def}"));
        }

        let plans_decl = ds
            .get(&plans_thm)
            .ok_or_else(|| format!("missing output writer plan theorem {plans_thm}"))?;
        if plans_decl.module != "Artifact"
            || !plans_decl.theorem()
            || !plans_decl.has_body()
            || !plans_decl.type_uses.contains("HaleTrace.Output.ValidPlans")
            || !plans_decl.type_uses.contains("HaleWasm.Output.readPlans")
            || !plans_decl.type_uses.contains("artifactBytes")
        {
            return Err(format!("invalid output writer plan theorem {plans_thm}"));
        }

        let sym = lean_list(symbol.as_bytes());
        let cell_fields = if tail_slot == 1 {
            format!("[.word w, .ref ({map_ns}.Output.image t)]")
        } else {
            format!("[.ref ({map_ns}.Output.image t), .word w]")
        };
        writeln!(
            tests,
            "
example : {ns}.stream.words = {ns}.words := rfl
example : {ns}.stream.terminal = {ns}.terminal := rfl
example : ∀ w t, {map_ns}.Output.image ({ns}.stream.cons w t) =
    HaleWasm.Heap.Image.node {byte_tag} {cell_fields} := fun _ _ => rfl
example :
    HaleWasm.Output.readEntry artifactBytes {sym} {xs} {dst} {off} {room} = some {entry_def} ∧
    {writer_def}.Ctx = HaleTrace.Env ∧
    {writer_def}.limit = {entry_def}.bytes ∧
    {writer_def}.byteTag = {byte_tag} ∧
    {writer_def}.tailSlot = {tail_slot} ∧
    HEq {writer_def}.Ready
      (HaleTrace.Output.WriterReady
        (HaleWasm.Output.writerCfg {entry_def} {cap} {xs} {dst} {off} {room} {byte_tag} {tail_slot})) ∧
    HEq {writer_def}.Exec
      (fun (ctx : HaleTrace.Env) R Wset m post =>
        HaleTrace.Output.ExecRec R Wset {entry_def}.selfId
          (HaleWasm.Output.writerCfg {entry_def} {cap} {xs} {dst} {off} {room} {byte_tag} {tail_slot}).quiet
          128 [0, 1, 2, 3, 4] {entry_def}.tree {entry_def}.tree ctx 0 (fun _ => 8) m post) :=
  HaleWasm.Output.wasmLinkedWriter_spec (w := {writer_def}) (entry := {entry_def}) rfl
example : ∀ x{extra}, {run} ∧
    ({assumptions}∀ (ctx : {writer_def}.Ctx) (Keep : BitVec 64 → Prop)
      (m : HaleMemory.Bytes) (imgSpan : HaleMemory.Span)
      (fuel outPtr dst : Nat) (off : BitVec 64),
      {writer_def}.Ready ctx outPtr dst off x{budget} →
      imgSpan.stop ≤ {writer_def}.limit →
      dst + {cap} ≤ {writer_def}.limit →
      imgSpan.disjoint ⟨dst, {cap}⟩ →
      HaleTrace.Output.StoredImage 4 m imgSpan fuel
        (HaleWasm.Output.toOutputImage ({map_ns}.Output.image {result})) outPtr →
      (∀ a, HaleTrace.Output.UnionSpan imgSpan ⟨dst, {cap}⟩ a → Keep a) →
      HaleTrace.Output.Published {ns}.stream
        (fun y => HaleWasm.Output.toOutputImage ({map_ns}.Output.image y))
        {writer_def} ctx Keep m imgSpan fuel outPtr dst off x{budget} {result}) :=
  @{write_root}"
        )
        .unwrap();
    }
    Ok(())
}
