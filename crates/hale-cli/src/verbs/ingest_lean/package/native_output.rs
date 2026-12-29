//! Audit native (`macOS ARM64` and `Linux SysV x86-64`) physical `[U8; K]`
//! output-buffer publication proofs against the imported model stream,
//! byte-fit premise, native recursive binding, and executable binary windows.
use super::{byte_output, native_window, ordinal, rows, theorem, BTreeMap, BTreeSet, Decl, Value};
use crate::verbs::lean_evidence::{label, lean_list};
use serde_json::json;
use std::{fmt::Write, fs, path::Path};

const LINKED_OUTPUT: &str = include_str!("../../../../../../lean/Verification/LinkedOutput.lean");
const NATIVE_OUTPUT: &str = include_str!("../../../../../../lean/Verification/NativeOutput.lean");

const CODE: u64 = 16 * 1024;
const ROLES: [(&str, &str); 3] = [
    ("create", "lotus_arena_create_subregion"),
    ("set", "lotus_set_caller_arena"),
    ("release", "lotus_arena_destroy"),
];

pub(super) fn check_theories(m: &Value, dir: &Path) -> Result<(), String> {
    if m["artifact"].get("output_writers").is_none() {
        return Ok(());
    }
    let text = fs::read_to_string(dir.join("Artifact.lean")).map_err(|e| e.to_string())?;
    if !text.contains(LINKED_OUTPUT) || !text.contains(NATIVE_OUTPUT) {
        return Err(
            "Artifact.lean does not embed the canonical LinkedOutput and NativeOutput theories"
                .into(),
        );
    }
    Ok(())
}

pub(super) fn input(manifest: &Value, bytes: &[u8]) -> Result<Option<String>, String> {
    let a = &manifest["artifact"];
    let Some(_writers_val) = a.get("output_writers") else {
        return Ok(None);
    };
    let writers = rows(a, "output_writers")?;
    if writers.is_empty() {
        return Err("empty native output_writers array".into());
    }
    let target = a["target"].as_str().ok_or("missing artifact target")?;
    let spec = hale_types::target::TargetSpec::parse(target)
        .map_err(|_| "invalid native output writer artifact target".to_owned())?;
    let arm = match spec.arch {
        hale_types::target::TargetArch::Aarch64 => true,
        hale_types::target::TargetArch::X86_64 => false,
        _ => return Err("native output writer on a non-native target".into()),
    };

    let public =
        |name: &str| native_window::window_size(spec, bytes, name, true, 128).map(|w| w.address);
    let mut roles = BTreeMap::new();
    for (role, name) in ROLES {
        roles.insert(role, (name, public(name)?));
    }
    let expected_runtime = json!({
        "create": {"symbol": roles["create"].0, "address": roles["create"].1},
        "set": {"symbol": roles["set"].0, "address": roles["set"].1},
        "release": {"symbol": roles["release"].0, "address": roles["release"].1},
    });

    let mut check = String::from("import Main\n");
    let mut checked_callers = BTreeSet::new();
    let mut checked_entries = BTreeSet::new();
    for w in writers {
        if w["runtime"] != expected_runtime {
            return Err(
                "linked file runtime routines do not match the native output writer entry".into(),
            );
        }
        let symbol = w["symbol"]
            .as_str()
            .filter(|s| !s.is_empty())
            .ok_or("missing native output writer symbol")?;
        let entry_def = theorem(w, "entry")?;
        let win_row = &w["window"];
        let resolved = native_window::window_size(spec, bytes, symbol, false, CODE)?;
        if (resolved.bytes.len() as u64) >= CODE
            || win_row["symbol"] != symbol
            || win_row["address"] != resolved.address
            || win_row["offset"] != resolved.offset
            || win_row["window"] != resolved.bytes.len()
        {
            return Err("linked native output writer window does not match the manifest".into());
        }
        writeln!(
            check,
            "example : {entry_def}.arm = {arm} := rfl
example : {entry_def}.address = {} := rfl
example : {entry_def}.code = {} := by decide +kernel
example : {entry_def}.createId = {} := rfl
example : {entry_def}.setId = {} := rfl
example : {entry_def}.releaseId = {} := rfl",
            resolved.address,
            lean_list(resolved.bytes),
            roles["create"].1,
            roles["set"].1,
            roles["release"].1,
        )
        .unwrap();

        if let Some(prod) = w.get("producer") {
            let map_entry = prod["entry"]
                .as_str()
                .filter(|s| !s.is_empty())
                .ok_or("missing producer map entry")?;
            if checked_entries.insert(map_entry.to_owned()) {
                for (kind, field) in [("worker", "worker"), ("copier", "copier")] {
                    let sub = &prod[kind];
                    let sym = sub["symbol"]
                        .as_str()
                        .filter(|s| !s.is_empty())
                        .ok_or("missing producer binary symbol")?;
                    let r_sub = native_window::window_size(spec, bytes, sym, false, CODE)?;
                    if (r_sub.bytes.len() as u64) >= CODE
                        || sub["address"] != r_sub.address
                        || sub["offset"] != r_sub.offset
                        || sub["window"] != r_sub.bytes.len()
                    {
                        return Err(format!(
                            "linked producer {kind} window `{sym}` does not match the manifest"
                        ));
                    }
                    let code_field = if kind == "worker" { "code" } else { "copyCode" };
                    writeln!(
                        check,
                        "example : {map_entry}.{field} = {} := rfl\nexample : {map_entry}.{code_field} = {} := by decide +kernel",
                        r_sub.address,
                        lean_list(r_sub.bytes),
                    )
                    .unwrap();
                }
            }
            if prod["mode"] == "caller" {
                let caller_entry = theorem(prod, "caller_entry")?;
                if checked_callers.insert(caller_entry.to_owned()) {
                    let c_sub = &prod["caller"];
                    let c_sym = c_sub["symbol"]
                        .as_str()
                        .filter(|s| !s.is_empty())
                        .ok_or("missing producer caller symbol")?;
                    let r_c = native_window::window_size(spec, bytes, c_sym, false, CODE)?;
                    if (r_c.bytes.len() as u64) >= CODE
                        || c_sub["address"] != r_c.address
                        || c_sub["offset"] != r_c.offset
                        || c_sub["window"] != r_c.bytes.len()
                    {
                        return Err(
                            "linked producer caller window does not match the manifest".into()
                        );
                    }
                    writeln!(
                        check,
                        "example : {caller_entry}.address = {} := rfl\nexample : {caller_entry}.code = {} := by decide +kernel",
                        r_c.address,
                        lean_list(r_c.bytes),
                    )
                    .unwrap();
                }
            }
        }
    }
    Ok(Some(check))
}

fn binding_run_and_extra(binding: &Value, map_ns: &str) -> Result<(String, String), String> {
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
        let forwarded = match binding.get("forwarded_words") {
            None => 0,
            Some(v) => v
                .as_u64()
                .filter(|n| (1..30).contains(n))
                .ok_or("invalid forwarded words")? as usize,
        };
        let control = match binding.get("initial_offset") {
            None => forwarded,
            Some(v) => v
                .as_u64()
                .filter(|k| (*k as usize) < forwarded)
                .ok_or("invalid initializer position")? as usize,
        };
        let vars = (1..=forwarded).map(|j| format!("x{j}")).collect::<Vec<_>>();
        let extra = vars.iter().map(|v| format!(" {v}")).collect::<String>();
        let mut values = vars;
        values.splice(control..control, initial);
        let run = format!(
            "HaleNative.Spine.Processes {map_ns}.entry {}",
            lean_list(&values)
        );
        Ok((run, extra))
    } else if binding["observation"] == "recursive-image" {
        Ok((
            format!("HaleNative.Spine.Runs {map_ns}.entry .worker"),
            String::new(),
        ))
    } else {
        Err("native output writer requires a native recursive image binding".into())
    }
}

pub(super) fn checks(m: &Value, ds: &BTreeMap<String, Decl>) -> Result<String, String> {
    let a = &m["artifact"];
    let Some(_writers_val) = a.get("output_writers") else {
        return Ok(String::new());
    };
    let writers = rows(a, "output_writers")?;
    if writers.is_empty() {
        return Err("empty native output_writers array".into());
    }
    let arm = a["target"]
        .as_str()
        .is_some_and(|t| t.starts_with("aarch64"));

    let mut tests = String::new();
    let mut seen = BTreeSet::new();

    for w in writers {
        let id = ordinal(w)?;
        let f = w["function"]
            .as_u64()
            .ok_or("missing native output writer member function")?;
        let wf = w["writer_function"]
            .as_u64()
            .ok_or("missing native output writer function")?;
        if !seen.insert((id, f, wf)) {
            return Err(format!("duplicate native output writer ({id}, {f}, {wf})"));
        }

        let binding_thm = theorem(w, "binding")?;
        let binding = rows(a, "bindings")?
            .iter()
            .find(|b| b["ordinal"] == id && b["function"] == f && b["theorem"] == binding_thm)
            .ok_or_else(|| format!("missing native recursive binding {binding_thm}"))?;
        let i = binding["structural_member"]
            .as_u64()
            .ok_or("missing structural_member on native recursive binding")?;
        let r = binding["structural_reference"]
            .as_u64()
            .ok_or("missing structural_reference on native recursive binding")?;

        let bound = rows(m, "sequence_bounds")?
            .iter()
            .find(|b| b["ordinal"] == id && b.get("byte_output").is_some())
            .ok_or_else(|| format!("missing byte_output sequence bound for claim {id}"))?;
        let budget = bound["argument"]
            .as_u64()
            .ok_or("missing sequence bound budget argument")?;
        let capacity_thm = theorem(bound, "theorem")?;
        let (ready, premises) = if let Some(fit) = bound.get("word_fit") {
            (theorem(fit, "theorem")?, &[][..])
        } else if let Some(fit) = bound.get("conditional_word_fit") {
            let (ready, _) = byte_output::conditions(fit, id, capacity_thm)?;
            (ready, rows(fit, "requires")?)
        } else {
            return Err(format!(
                "missing byte-fit proof for native output writer on claim {id}"
            ));
        };

        let ns = format!("HaleIR.Equations{id}");
        let map_ns = format!("NativeMap{id}_{f}");
        let exec_map = format!("c_{id}_f{f}_map");
        let stream_image = format!("c_{id}_f{f}_stream_image");
        let (run_rel, extra) = binding_run_and_extra(binding, &map_ns)?;

        let mut assumptions = String::new();
        for h in premises {
            let slot = h["argument"].as_u64().ok_or("missing byte premise slot")?;
            let arg = if slot == 0 {
                "x".to_owned()
            } else {
                format!("x{slot}")
            };
            let term = match h["predicate"]
                .as_str()
                .ok_or("missing byte premise predicate")?
            {
                "byte" => format!("{arg}.toNat < 256"),
                "exact_words" => format!("HaleIR.Structural.Output.Exact ({ns}.words {arg})"),
                p => format!("{ns}.{p} {arg}"),
            };
            write!(assumptions, "{term} → ").unwrap();
        }

        let write_root = theorem(w, "theorem")?;
        let writer_def = theorem(w, "writer")?;
        let entry_def = theorem(w, "entry")?;
        let code_def = format!("{writer_def}_code");
        let evidence = label("native_output", w);

        let cap = w["capacity"]
            .as_u64()
            .filter(|&c| (1..(1u64 << 31)).contains(&c))
            .ok_or("invalid native output writer capacity")?;
        let byte_tag = w["byte_tag"]
            .as_u64()
            .filter(|&t| t < (1u64 << 32))
            .ok_or("invalid native output writer byte_tag")?;
        let tail_slot = w["tail_slot"]
            .as_u64()
            .filter(|&t| t <= 1)
            .ok_or("invalid native output writer tail_slot")?;
        let slots = &w["slots"];
        let xs = slots["input"].as_u64().ok_or("missing writer input slot")?;
        let dst = slots["buffer"]
            .as_u64()
            .ok_or("missing writer buffer slot")?;
        let off = slots["offset"]
            .as_u64()
            .ok_or("missing writer offset slot")?;
        let room = slots["room"].as_u64().ok_or("missing writer room slot")?;

        let stream_decl = ds
            .get(&stream_image)
            .ok_or_else(|| format!("missing native output stream image theorem {stream_image}"))?;
        if stream_decl.module != "Artifact" || !stream_decl.theorem() || !stream_decl.has_body() {
            return Err(format!(
                "invalid native output stream image theorem {stream_image}"
            ));
        }

        let root_decl = ds
            .get(write_root)
            .ok_or_else(|| format!("missing native output writer theorem {write_root}"))?;
        if ![
            exec_map.as_str(),
            ready,
            "HaleTrace.Output.LinkedWriter.publish",
            writer_def,
            &format!("{ns}.returns_{i}"),
            &format!("{ns}.run_{i}"),
        ]
        .iter()
        .all(|dep| root_decl.proof_uses.contains(*dep))
        {
            return Err(format!(
                "missing native output writer dependency for {write_root}"
            ));
        }

        let entry_decl = ds
            .get(entry_def)
            .ok_or_else(|| format!("missing native output writer entry {entry_def}"))?;
        let ev_decl = ds
            .get(&evidence)
            .ok_or_else(|| format!("missing native output writer digest entry {evidence}"))?;
        if entry_decl.module != "Artifact"
            || entry_decl.kind != "def"
            || !entry_decl.has_body()
            || !entry_decl.proof_uses.contains(&evidence)
            || ev_decl.module != "Artifact"
            || ev_decl.kind != "def"
            || !ev_decl.has_body()
            || !ev_decl.proof_uses.contains(&code_def)
        {
            return Err(format!(
                "invalid native output writer entry {entry_def} for {write_root}"
            ));
        }

        let plans_thm = format!("{writer_def}_plans");
        let is_some_thm = format!("{writer_def}_isSome");
        let valid_thm = format!("{writer_def}_valid");

        let plans_decl = ds
            .get(&plans_thm)
            .ok_or_else(|| format!("missing native output writer plan theorem {plans_thm}"))?;
        if plans_decl.module != "Artifact"
            || !plans_decl.theorem()
            || !plans_decl.has_body()
            || !plans_decl.type_uses.contains("HaleTrace.Output.ValidPlans")
            || !plans_decl.type_uses.contains("HaleNative.Output.readPlans")
            || !plans_decl.type_uses.contains(entry_def)
        {
            return Err(format!(
                "invalid native output writer plan theorem {plans_thm}"
            ));
        }

        let valid_decl = ds
            .get(&valid_thm)
            .ok_or_else(|| format!("missing native output writer validity theorem {valid_thm}"))?;
        if valid_decl.module != "Artifact"
            || !valid_decl.theorem()
            || !valid_decl.has_body()
            || !valid_decl.proof_uses.contains(&plans_thm)
        {
            return Err(format!(
                "invalid native output writer validity theorem {valid_thm}"
            ));
        }

        let writer_decl = ds
            .get(writer_def)
            .ok_or_else(|| format!("missing native output writer definition {writer_def}"))?;
        if writer_decl.module != "Artifact"
            || writer_decl.kind != "def"
            || !writer_decl.has_body()
            || ![
                "HaleNative.Output.nativeLinkedWriter",
                entry_def,
                &stream_image,
                &valid_thm,
                &is_some_thm,
            ]
            .iter()
            .all(|dep| writer_decl.proof_uses.contains(*dep))
        {
            return Err(format!(
                "invalid native output writer definition {writer_def}"
            ));
        }

        let cell_fields = if tail_slot == 1 {
            format!("[.word w, .ref ({map_ns}.Output.image t)]")
        } else {
            format!("[.ref ({map_ns}.Output.image t), .word w]")
        };
        let sp = if arm { 31 } else { 4 };
        let regs = if arm {
            "[0, 1, 2, 3, 4]"
        } else {
            "[7, 6, 2, 1, 8]"
        };
        let result = format!("({ns}.f{r} x{extra})");
        let run = format!("{run_rel} ({map_ns}.Input.image x) ({map_ns}.Output.image {result})");
        writeln!(
            tests,
            "
example : {ns}.stream.words = {ns}.words := rfl
example : {ns}.stream.terminal = {ns}.terminal := rfl
example : ∀ w t, {map_ns}.Output.image ({ns}.stream.cons w t) =
    HaleNative.Spine.Image.node {byte_tag} {cell_fields} := fun _ _ => rfl
example : {entry_def}.arm = {arm} := rfl
example :
    {writer_def}.Ctx = HaleTrace.Env ∧
    {writer_def}.limit = 2^64 ∧
    {writer_def}.byteTag = {byte_tag} ∧
    {writer_def}.tailSlot = {tail_slot} ∧
    HEq {writer_def}.Ready
      (HaleTrace.Output.WriterReady
        (HaleNative.Output.writerCfg {entry_def} {cap} {xs} {dst} {off} {room} {byte_tag} {tail_slot})) ∧
    HEq {writer_def}.Exec
      (fun (ctx : HaleTrace.Env) R Wset m post =>
        HaleTrace.Output.ExecRec R Wset {entry_def}.selfId
          (HaleNative.Output.writerCfg {entry_def} {cap} {xs} {dst} {off} {room} {byte_tag} {tail_slot}).quiet
          {sp} {regs}
          (HaleNative.Output.readTree {entry_def}) (HaleNative.Output.readTree {entry_def})
          ctx 0 (fun _ => 8) m post) :=
  HaleNative.Output.nativeLinkedWriter_spec (w := {writer_def}) (e := {entry_def}) rfl
example : ∀ x{extra}, {run} ∧
    ({assumptions}∀ (ctx : {writer_def}.Ctx) (Keep : BitVec 64 → Prop)
      (m : HaleMemory.Bytes) (imgSpan : HaleMemory.Span)
      (fuel outPtr dst : Nat) (off : BitVec 64),
      {writer_def}.Ready ctx outPtr dst off x{budget} →
      imgSpan.stop ≤ {writer_def}.limit →
      dst + {cap} ≤ {writer_def}.limit →
      imgSpan.disjoint ⟨dst, {cap}⟩ →
      HaleTrace.Output.StoredImage 8 m imgSpan fuel
        (HaleNative.Output.toOutputImage ({map_ns}.Output.image {result})) outPtr →
      (∀ a, HaleTrace.Output.UnionSpan imgSpan ⟨dst, {cap}⟩ a → Keep a) →
      HaleTrace.Output.Published {ns}.stream
        (fun y => HaleNative.Output.toOutputImage ({map_ns}.Output.image y))
        {writer_def} ctx Keep m imgSpan fuel outPtr dst off x{budget} {result}) :=
  @{write_root}"
        )
        .unwrap();

        if binding["observation"] == "initialized-recursive-image" {
            let prod = w.get("producer").ok_or_else(|| {
                format!("missing producer bridge on native output writer {write_root}")
            })?;
            let produce_root = theorem(prod, "theorem")?;
            let copy_thm = theorem(prod, "copy_theorem")?;
            let worker_thm = theorem(prod, "worker_theorem")?;

            let init_words_raw = rows(binding, "initial_words")?;
            let initial_u64 = init_words_raw
                .iter()
                .map(|x| {
                    x.as_i64()
                        .map(|v| v as u64)
                        .ok_or_else(|| "invalid initial word on native recursive binding".to_owned())
                })
                .collect::<Result<Vec<_>, _>>()?;
            let forwarded = match binding.get("forwarded_words") {
                None => 0usize,
                Some(v) => v
                    .as_u64()
                    .filter(|n| (1..30).contains(n))
                    .ok_or("invalid forwarded words")? as usize,
            };
            let control = match binding.get("initial_offset") {
                None => forwarded,
                Some(v) => v
                    .as_u64()
                    .filter(|k| (*k as usize) < forwarded)
                    .ok_or("invalid initializer position")? as usize,
            };
            let arity = initial_u64.len() + forwarded - 1;
            let phases_lean = lean_list(
                &rows(prod, "phases")?
                    .iter()
                    .map(|p| {
                        p.as_i64()
                            .map(|v| format!("({}#64)", v as u64))
                            .ok_or_else(|| "invalid producer phase".to_owned())
                    })
                    .collect::<Result<Vec<_>, _>>()?,
            );

            for (role_label, thm_name) in [("copy", copy_thm), ("worker", worker_thm)] {
                let d = ds.get(thm_name).ok_or_else(|| {
                    format!("missing native producer {role_label} theorem {thm_name}")
                })?;
                if d.module != "Artifact" || !d.theorem() || !d.has_body() {
                    return Err(format!(
                        "invalid native producer {role_label} theorem {thm_name}"
                    ));
                }
            }

            let prod_decl = ds.get(produce_root).ok_or_else(|| {
                format!("missing native producer-to-writer theorem {produce_root}")
            })?;

            let scalar_vars = (1..=forwarded).map(|j| format!("x{j}")).collect::<Vec<_>>();
            let mut init_terms = scalar_vars.clone();
            init_terms.splice(
                control..control,
                initial_u64.iter().map(|v| format!("({v}#64)")),
            );

            writeln!(
                tests,
                "
example : HaleNative.Output.checkCopy {map_ns}.entry 128 = true := {copy_thm}
example : HaleNative.Output.checkWorkerPhases {map_ns}.entry {phases_lean} {phases_lean} {arity} 128 = true := {worker_thm}"
            )
            .unwrap();

            if prod["mode"] == "caller" {
                let caller_thm = theorem(prod, "caller_theorem")?;
                let caller_entry = theorem(prod, "caller_entry")?;
                let caller_code_def = format!("c_{id}_f{f}_caller_code");
                let caller_ev = label("native_producer_caller", &prod["caller"]);

                let c_entry_decl = ds.get(caller_entry).ok_or_else(|| {
                    format!("missing native producer caller entry {caller_entry}")
                })?;
                let c_ev_decl = ds.get(&caller_ev).ok_or_else(|| {
                    format!("missing native producer caller digest entry {caller_ev}")
                })?;
                let c_thm_decl = ds.get(caller_thm).ok_or_else(|| {
                    format!("missing native producer caller theorem {caller_thm}")
                })?;
                if c_entry_decl.module != "Artifact"
                    || c_entry_decl.kind != "def"
                    || !c_entry_decl.has_body()
                    || !c_entry_decl.proof_uses.contains(&caller_ev)
                    || c_ev_decl.module != "Artifact"
                    || c_ev_decl.kind != "def"
                    || !c_ev_decl.has_body()
                    || !c_ev_decl.proof_uses.contains(&caller_code_def)
                    || c_thm_decl.module != "Artifact"
                    || !c_thm_decl.theorem()
                    || !c_thm_decl.has_body()
                {
                    return Err(format!(
                        "invalid native producer caller evidence for {produce_root}"
                    ));
                }

                if ![
                    "HaleNative.Output.produce_and_publish",
                    copy_thm,
                    worker_thm,
                    caller_thm,
                    exec_map.as_str(),
                    ready,
                    writer_def,
                    &format!("{ns}.returns_{i}"),
                    &format!("{ns}.run_{i}"),
                ]
                .iter()
                .all(|dep| prod_decl.proof_uses.contains(*dep))
                {
                    return Err(format!(
                        "missing native producer-to-writer dependency for {produce_root}"
                    ));
                }

                let mut expected_cws = (1..=forwarded)
                    .map(|j| format!("HaleNative.Output.CallerWord.param {j}"))
                    .collect::<Vec<_>>();
                expected_cws.splice(
                    control..control,
                    initial_u64
                        .iter()
                        .map(|v| format!("HaleNative.Output.CallerWord.lit ({v}#64)")),
                );
                let expected_cws_lean = lean_list(&expected_cws);

                let mut placed_vals =
                    vec!["L.callerHandle".to_owned(), "BitVec.ofNat 64 inPtr".to_owned()];
                placed_vals.extend(scalar_vars);
                let placed_vals_lean = lean_list(&placed_vals);

                writeln!(
                    tests,
                    "example : HaleNative.Output.checkCaller {map_ns}.entry {caller_entry} {expected_cws_lean} = true := {caller_thm}
example : ∀ x{extra},
    {assumptions}∀ (L : HaleNative.Output.ProducerLayout {cap})
      (inFuel inPtr : Nat) (callerEnv : HaleTrace.Env)
      (ast₀ : HaleNative.Output.ArenaState) (m₀ : HaleMemory.Bytes)
      (off : BitVec 64),
      L.Valid →
      ast₀.scopes = [] →
      L.callerSpan.start ≤ ast₀.cur →
      ast₀.cur + HaleNative.Output.producerBudget 128 128
        ({map_ns}.Input.image x) ({map_ns}.Output.image {result}) ≤
          L.callerSpan.stop →
      HaleTrace.Output.StoredImage 8 m₀ L.inSpan inFuel
        (HaleNative.Output.toOutputImage ({map_ns}.Input.image x)) inPtr →
      HaleTrace.Output.PlacedArgs
        ({map_ns}.entry.params.take {})
        {placed_vals_lean}
        callerEnv.reg →
      HaleNative.Output.ProducedAndPublished L {map_ns}.entry
        {caller_entry} 128 128
        ({map_ns}.Input.image x) {map_ns}.Output.image {ns}.stream {writer_def}
        callerEnv ast₀ m₀ off x{budget} {result} :=
  @{produce_root}",
                    2 + forwarded
                )
                .unwrap();
            } else if prod["mode"] == "worker" {
                if ![
                    "HaleNative.Output.produce_worker_and_publish",
                    copy_thm,
                    worker_thm,
                    exec_map.as_str(),
                    ready,
                    writer_def,
                    &format!("{ns}.returns_{i}"),
                    &format!("{ns}.run_{i}"),
                ]
                .iter()
                .all(|dep| prod_decl.proof_uses.contains(*dep))
                {
                    return Err(format!(
                        "missing native worker-to-writer dependency for {produce_root}"
                    ));
                }

                let mut placed_w_vals =
                    vec!["L.callerHandle".to_owned(), "BitVec.ofNat 64 inPtr".to_owned()];
                let init_len = init_terms.len();
                placed_w_vals.extend(init_terms);
                let placed_w_lean = lean_list(&placed_w_vals);

                writeln!(
                    tests,
                    "example : ∀ x{extra},
    {assumptions}∀ (L : HaleNative.Output.ProducerLayout {cap})
      (inFuel inPtr : Nat) (workerEnv : HaleTrace.Env)
      (ast₀ : HaleNative.Output.ArenaState) (m₀ : HaleMemory.Bytes)
      (off : BitVec 64),
      L.Valid →
      L.callerSpan.start ≤ ast₀.cur →
      ast₀.cur + HaleNative.Output.workerBudget 128 128
        ({map_ns}.Input.image x) ({map_ns}.Output.image {result}) ≤
          L.callerSpan.stop →
      HaleTrace.Output.StoredImage 8 m₀ L.inSpan inFuel
        (HaleNative.Output.toOutputImage ({map_ns}.Input.image x)) inPtr →
      HaleTrace.Output.PlacedArgs
        ({map_ns}.entry.params.take {})
        {placed_w_lean}
        workerEnv.reg →
      HaleNative.Output.WorkerProducedAndPublished L {map_ns}.entry 128 128
        ({map_ns}.Input.image x) {map_ns}.Output.image {ns}.stream {writer_def}
        workerEnv ast₀ m₀ off x{budget} {result} :=
  @{produce_root}",
                    2 + init_len
                )
                .unwrap();
            } else {
                return Err(format!("invalid native producer mode for {produce_root}"));
            }
        }
    }
    Ok(tests)
}
