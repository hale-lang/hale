//! Link physical `[U8; K]` output-buffer writers in linked native artifacts
//! (`macOS ARM64` and `Linux SysV x86-64`) to bounded structural streams
//! (`HaleNative.Spine` + `HaleTrace.Output.nativeLinkedWriter`).
//!
//! Discovery reuses the target-neutral structural AST/IR writer analysis
//! (`spine::output_buffer::discover_writers_with`) without symbol-name or
//! fixture heuristics. Unmodified image-only programs without a physical
//! `[U8; K]` writer emit zero writer entries.
use super::*;
use crate::verbs::check::lean::byte_premises;
use hale_model::proof::structural::Sort;
use hale_syntax::ast::Program as AstProgram;
use hale_types::target::TargetArch;
use std::{collections::BTreeMap, fmt::Write, path::PathBuf};

const LINKED_OUTPUT: &str =
    include_str!("../../../../../../../../../../lean/Verification/LinkedOutput.lean");
const NATIVE_OUTPUT: &str =
    include_str!("../../../../../../../../../../lean/Verification/NativeOutput.lean");

const CODE: u64 = 16 * 1024;
const CREATE: &str = "lotus_arena_create_subregion";
const SET: &str = "lotus_set_caller_arena";
const RELEASE: &str = "lotus_arena_destroy";

fn library(text: &mut String) {
    if !text.starts_with("import Lean\n") {
        text.insert_str(0, "import Lean\n");
    }
    if !text.contains(LINKED_OUTPUT) {
        text.push_str(LINKED_OUTPUT);
    }
    if !text.contains(NATIVE_OUTPUT) {
        text.push_str(NATIVE_OUTPUT);
    }
}

fn binding_run_rel(binding: &serde_json::Value, map_ns: &str) -> Result<String, String> {
    if binding["observation"] == "initialized-recursive-image" {
        let initial = binding["initial_words"]
            .as_array()
            .filter(|a| !a.is_empty())
            .ok_or("missing initial words on native recursive binding")?
            .iter()
            .map(|x| {
                x.as_i64()
                    .map(|v| format!("({}#64)", v as u64))
                    .ok_or_else(|| "invalid initial word on native recursive binding".to_owned())
            })
            .collect::<Result<Vec<_>, _>>()?;
        let forwarded = binding
            .get("forwarded_words")
            .and_then(|v| v.as_u64())
            .unwrap_or(0) as usize;
        let control = binding
            .get("initial_offset")
            .and_then(|v| v.as_u64())
            .unwrap_or(forwarded as u64) as usize;
        let mut values = (1..=forwarded).map(|j| format!("x{j}")).collect::<Vec<_>>();
        values.splice(control..control, initial);
        Ok(format!(
            "HaleNative.Spine.Processes {map_ns}.entry {}",
            lean_list(&values)
        ))
    } else {
        Ok(format!("HaleNative.Spine.Runs {map_ns}.entry .worker"))
    }
}

#[allow(clippy::too_many_arguments)]
pub(in super::super::super) fn emit(
    programs: &BTreeMap<PathBuf, AstProgram>,
    model: &ApplicationModel,
    checks: &hale_types::proof::Evaluation<'_, '_>,
    table: &ClaimIrTable,
    theorems: &[Theorem],
    target: TargetSpec,
    bytes: &[u8],
    text: &mut String,
    bindings: &[serde_json::Value],
) -> Result<Vec<serde_json::Value>, String> {
    let arm = match target.arch {
        TargetArch::Aarch64 => true,
        TargetArch::X86_64 => false,
        _ => return Ok(Vec::new()),
    };

    let mut rows = Vec::new();
    let mut resolved_runtime: Option<(u64, u64, u64, serde_json::Value)> = None;

    for t in theorems {
        let n = t.ordinal;
        let has_native_binding = bindings.iter().any(|b| {
            b["ordinal"] == n
                && matches!(
                    b["observation"].as_str(),
                    Some("recursive-image" | "initialized-recursive-image")
                )
        });
        if !has_native_binding {
            continue;
        }
        let Some(ClaimIr::Proof(q)) = table.rows.iter().find(|r| r.ordinal == n).map(|r| &r.law)
        else {
            continue;
        };
        if !matches!(q.predicate, Predicate::Refines(_)) {
            continue;
        }
        let Ok(evidence) = checks.evaluate(q) else {
            continue;
        };
        let [Evidence::Structural(proof)] = evidence.as_slice() else {
            continue;
        };
        let Some(bound) = &proof.capacity else {
            continue;
        };
        let Some(cell) = bound.byte_output(proof.program) else {
            continue;
        };
        let out_family = bound.result;
        let byte_tag = cell.tag;
        let tail_slot = cell.tail;
        let variants = &proof.program.families[out_family].variants;
        if tail_slot > 1 || byte_tag >= variants.len() || variants[byte_tag].1.len() != 2 {
            continue;
        }

        let capacity_thm = bound.theorem(n);
        let (ready, premises, writer_requires) =
            if proof.bytes.as_ref().is_some_and(|p| p.unconditional()) {
                (
                    format!("{capacity_thm}_bytes"),
                    &[][..],
                    json!([
                        "linked_native_executable_mapping",
                        "faithful_private_and_runtime_symbols",
                        "live_disjoint_input_image_and_destination_buffer",
                        "sufficient_stack_and_noninterfering_arena_subregion_operations"
                    ]),
                )
            } else if let Some(slots) = byte_premises(proof) {
                (
                    "conditionalReady".to_owned(),
                    slots,
                    json!([
                        "conditional_word_fit",
                        "linked_native_executable_mapping",
                        "faithful_private_and_runtime_symbols",
                        "live_disjoint_input_image_and_destination_buffer",
                        "sufficient_stack_and_noninterfering_arena_subregion_operations"
                    ]),
                )
            } else {
                continue;
            };

        let out_record = &proof.program.families[out_family].record;
        let mut defined_err = None;
        let writers =
            spine::output_buffer::discover_writers_with(programs, model, out_record, |name| {
                match native_window::defined(target, bytes, name, false) {
                    Ok(found) => found,
                    Err(e) => {
                        defined_err = Some(e);
                        false
                    }
                }
            });
        if let Some(err) = defined_err {
            return Err(err);
        }
        if writers.is_empty() {
            continue;
        }

        let (create_addr, set_addr, release_addr, runtime_row) = match &resolved_runtime {
            Some(rt) => rt.clone(),
            None => {
                let at_pub =
                    |name: &str| window_size(target, bytes, name, true, 128).map(|w| w.address);
                let (c, s, r) = (at_pub(CREATE)?, at_pub(SET)?, at_pub(RELEASE)?);
                let row = json!({
                    "create": {"symbol": CREATE, "address": c},
                    "set": {"symbol": SET, "address": s},
                    "release": {"symbol": RELEASE, "address": r}
                });
                let tuple = (c, s, r, row);
                resolved_runtime = Some(tuple.clone());
                tuple
            }
        };

        let mut writer_windows = Vec::with_capacity(writers.len());
        for w in &writers {
            let win = window_size(target, bytes, &w.symbol, false, CODE)?;
            if (win.bytes.len() as u64) >= CODE {
                return Err(format!(
                    "native output writer `{}` exceeds reader window limit",
                    w.symbol
                ));
            }
            let win_row = json!({
                "symbol": w.symbol,
                "address": win.address,
                "offset": win.offset,
                "window": win.bytes.len()
            });
            writer_windows.push((win.address, lean_list(win.bytes), win_row));
        }

        library(text);

        let reference = proof.spec.1;
        for (position, (id, i, _)) in proof.entries.iter().enumerate() {
            let f = id.index();
            let Some(binding) = bindings.iter().find(|b| {
                b["ordinal"] == n
                    && b["function"] == f
                    && matches!(
                        b["observation"].as_str(),
                        Some("recursive-image" | "initialized-recursive-image")
                    )
            }) else {
                continue;
            };
            let binding_thm = binding["theorem"]
                .as_str()
                .ok_or("missing native recursive binding theorem")?;
            let label = format!("c_{n}_f{f}");
            let map_ns = format!("NativeMap{n}_{f}");
            let run_rel = binding_run_rel(binding, &map_ns)?;

            let types = &proof.program.functions[*i].inputs;
            let mut vars = Vec::with_capacity(types.len());
            let mut bind = String::new();
            for (slot, ty) in types.iter().enumerate() {
                let arg = if slot == 0 {
                    "x".to_owned()
                } else {
                    format!("x{slot}")
                };
                let t_lean = match ty {
                    Sort::Word => "BitVec 64".to_owned(),
                    Sort::Data(k) => format!("D{k}"),
                };
                write!(bind, " ({arg} : {t_lean})").unwrap();
                vars.push(arg);
            }

            let mut assumptions = String::new();
            let mut hypotheses = String::new();
            for &slot in premises {
                let arg = &vars[slot];
                let premise = match types[slot] {
                    Sort::Word => format!("{arg}.toNat < 256"),
                    Sort::Data(k) if k == bound.result => format!("Exact (words {arg})"),
                    Sort::Data(k) => format!("selected_{k} {arg}"),
                };
                write!(assumptions, "{premise} → ").unwrap();
                write!(hypotheses, " h{slot}").unwrap();
            }

            let member = ".2".repeat(position);
            let args = vars.join(" ");
            let tuple = vars.join(", ");
            let room_var = &vars[bound.budget];

            writeln!(
                text,
                "
open HaleIR.Equations{n} in
theorem {label}_stream_image :
    HaleTrace.Output.StreamImage stream
      (fun y => HaleNative.Output.toOutputImage ({map_ns}.Output.image y))
      {byte_tag} {tail_slot} := by
  refine ⟨by decide, by decide, fun y => ?_⟩
  cases y with"
            )
            .unwrap();
            for (tag, (_, fields)) in variants.iter().enumerate() {
                if tag == byte_tag {
                    let pat = if tail_slot == 1 { "w rest" } else { "rest w" };
                    writeln!(
                        text,
                        "  | c{tag} {pat} => exact Or.inr ⟨w, rest, rfl, rfl, by simp [stream, span] <;> omega, rfl⟩"
                    )
                    .unwrap();
                } else {
                    let pat = (0..fields.len())
                        .map(|j| format!(" a{j}"))
                        .collect::<String>();
                    writeln!(
                        text,
                        "  | c{tag}{pat} =>\n    exact Or.inl ⟨rfl, rfl, {tag},\n      match HaleNative.Output.toOutputImage ({map_ns}.Output.image (.c{tag}{pat})) with | .node _ fs => fs | _ => [],\n      by decide, by decide, rfl⟩"
                    )
                    .unwrap();
                }
            }

            for (w, (w_addr, w_code, win_row)) in writers.iter().zip(&writer_windows) {
                let wf = w.function;
                let cap = w.capacity;
                let (xs, dst, off, room) = (w.xs_slot, w.dst_slot, w.off_slot, w.room_slot);
                let writer_def = format!("{label}_writer_{wf}");
                let code_def = format!("{writer_def}_code");
                let entry_def = format!("{writer_def}_entry");
                let write_root = format!("{label}_write_{wf}");

                let row = json!({
                    "ordinal": n,
                    "function": f,
                    "binding": binding_thm,
                    "writer_function": wf,
                    "symbol": w.symbol,
                    "theorem": write_root,
                    "writer": writer_def,
                    "entry": entry_def,
                    "capacity": cap,
                    "byte_tag": byte_tag,
                    "tail_slot": tail_slot,
                    "slots": {
                        "input": xs,
                        "buffer": dst,
                        "offset": off,
                        "room": room
                    },
                    "bits": 64,
                    "window": win_row,
                    "runtime": runtime_row,
                    "scope": "linked_stores",
                    "evidence": "instruction-semantics",
                    "requires": writer_requires
                });
                let evidence_label = crate::verbs::lean_evidence::label("native_output", &row);

                writeln!(
                    text,
                    "
def {code_def} : List Nat := {w_code}

def {evidence_label} : HaleNative.Output.OutputEntry := {{
  arm := {arm}
  address := {w_addr}
  code := {code_def}
  createId := {create_addr}
  setId := {set_addr}
  releaseId := {release_addr}
}}

def {entry_def} : HaleNative.Output.OutputEntry := {evidence_label}

open HaleTrace.Output in
set_option linter.unusedSimpArgs false in
theorem {writer_def}_plans :
    ∃ pt pb,
      HaleNative.Output.readPlans {entry_def} {cap} {xs} {dst} {off} {room} {byte_tag} {tail_slot} =
        some (pt, pb) ∧
      HaleTrace.Output.ValidPlans {cap} pt pb := by
  have hdec := checkedVal
    (HaleNative.Output.readPlans {entry_def} {cap} {xs} {dst} {off} {room} {byte_tag} {tail_slot})
  generalize he : {entry_def} = ent at hdec ⊢
  rw [hdec]
  first
  | refine ⟨_, _, rfl, ?_⟩
  | fail \"the linked native output writer was not accepted\"
  clear he hdec ent
  intro offW roomW
  have hoff := offW.isLt
  have hroom := roomW.isLt
  dsimp only [HaleTrace.Output.WriterPlan.eval, HaleTrace.Output.ScalarTest.holds,
    HaleTrace.Rel.test, HaleTrace.Output.ScalarExpr.eval]
  simp only [HaleTrace.Output.GuardLemmas.mask8_eq,
    HaleTrace.Output.GuardLemmas.beq64_nat,
    HaleTrace.Output.GuardLemmas.slt_toInt,
    HaleTrace.Output.GuardLemmas.sle_toInt,
    HaleTrace.Output.GuardLemmas.toInt_zero64,
    HaleTrace.Output.GuardLemmas.toInt_neg1_64,
    HaleTrace.Output.GuardLemmas.bor_toInt_neg,
    HaleTrace.Output.GuardLemmas.bor_toInt_le_neg1,
    HaleTrace.Output.GuardLemmas.bor_toInt_gt_neg1,
    HaleTrace.Output.GuardLemmas.bor_toInt_nonneg,
    HaleTrace.Output.GuardLemmas.xor_msb_toInt,
    HaleTrace.Output.GuardLemmas.xor_msb_toInt_comm,
    HaleTrace.Output.GuardLemmas.toNat_and_msb64,
    HaleTrace.Output.GuardLemmas.toNat_and_msb64_comm,
    HaleTrace.Output.GuardLemmas.toNat_bor_lt_msb64]
  simp (config := {{ground := true}}) only [HaleTrace.Output.GuardLemmas.toInt_eq64,
    HaleTrace.Output.GuardLemmas.toNat_sub64,
    HaleTrace.Output.GuardLemmas.toNat_add64,
    HaleTrace.Output.GuardLemmas.toNat_ofNat64]
  simp only [decide_eq_true_eq]
  repeat' (first | split | split at *)
  all_goals
    first
    | decide
    | (constructor <;> decide)
    | omega
    | fail \"the linked native output writer guards do not enforce capacity bounds\"

theorem {writer_def}_isSome :
    (HaleNative.Output.readPlans {entry_def} {cap} {xs} {dst} {off} {room} {byte_tag} {tail_slot}).isSome = true := by
  obtain ⟨pt, pb, h, _⟩ := {writer_def}_plans
  simp [h]

theorem {writer_def}_tree_eq :
    let pair :=
      (HaleNative.Output.readPlans {entry_def} {cap} {xs} {dst} {off} {room} {byte_tag} {tail_slot}).get
        {writer_def}_isSome
    HaleTrace.Output.readWriterTree
      (HaleNative.Output.writerCfg {entry_def} {cap} {xs} {dst} {off} {room} {byte_tag} {tail_slot})
      (HaleNative.Output.readTree {entry_def}) = some (pair.1, pair.2) :=
  HaleNative.Output.readWriterTree_of_readPlans {writer_def}_isSome

theorem {writer_def}_valid :
    let pair :=
      (HaleNative.Output.readPlans {entry_def} {cap} {xs} {dst} {off} {room} {byte_tag} {tail_slot}).get
        {writer_def}_isSome
    HaleTrace.Output.ValidPlans {cap} pair.1 pair.2 :=
  HaleNative.Output.validPlans_of_readPlans {writer_def}_plans {writer_def}_isSome

def {writer_def} :
    HaleTrace.Output.LinkedWriter 64 8 {cap}
      HaleIR.Equations{n}.stream
      (fun y => HaleNative.Output.toOutputImage ({map_ns}.Output.image y)) :=
  HaleNative.Output.nativeLinkedWriter
    {entry_def} {cap} {xs} {dst} {off} {room} {byte_tag} {tail_slot}
    ((HaleNative.Output.readPlans {entry_def} {cap} {xs} {dst} {off} {room} {byte_tag} {tail_slot}).get
      {writer_def}_isSome).1
    ((HaleNative.Output.readPlans {entry_def} {cap} {xs} {dst} {off} {room} {byte_tag} {tail_slot}).get
      {writer_def}_isSome).2
    HaleIR.Equations{n}.stream {map_ns}.Output.image
    {label}_stream_image
    {writer_def}_tree_eq
    {writer_def}_valid

open HaleIR.Equations{n} HaleIR.Structural.Output in
theorem {write_root}{bind} :
    {run_rel} ({map_ns}.Input.image x) ({map_ns}.Output.image (f{reference} {args})) ∧
    ({assumptions}∀ (ctx : {writer_def}.Ctx) (Keep : BitVec 64 → Prop)
      (m : HaleMemory.Bytes) (imgSpan : HaleMemory.Span)
      (fuel outPtr dst : Nat) (off : BitVec 64),
      {writer_def}.Ready ctx outPtr dst off {room_var} →
      imgSpan.stop ≤ {writer_def}.limit →
      dst + {cap} ≤ {writer_def}.limit →
      imgSpan.disjoint ⟨dst, {cap}⟩ →
      HaleTrace.Output.StoredImage 8 m imgSpan fuel
        (HaleNative.Output.toOutputImage ({map_ns}.Output.image (f{reference} {args}))) outPtr →
      (∀ a, HaleTrace.Output.UnionSpan imgSpan ⟨dst, {cap}⟩ a → Keep a) →
      HaleTrace.Output.Published stream
        (fun y => HaleNative.Output.toOutputImage ({map_ns}.Output.image y))
        {writer_def} ctx Keep m imgSpan fuel outPtr dst off {room_var} (f{reference} {args})) := by
  have same : f{i} {args} = f{reference} {args} := returns_{i} ({tuple}) trivial
  refine ⟨by rw [← same]; exact {label}_map {args}, ?_⟩
  intro{hypotheses} ctx Keep m imgSpan fuel outPtr dst off hctx himg hdst hdisj hstored hkeep
  have ready := {ready}{member}.1 {args}{hypotheses}
  exact {writer_def}.publish (by decide) ready (run_{i} {args}) same
    ctx Keep m imgSpan fuel outPtr dst hctx himg hdst hdisj hstored hkeep"
                )
                .unwrap();

                rows.push(row);
            }
        }
    }
    Ok(rows)
}
