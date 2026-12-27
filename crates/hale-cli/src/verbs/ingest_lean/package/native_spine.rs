//! Check universal recursive maps read from a linked native file
//! (`HaleNative.Spine`) against the imported group, and, when the linked
//! file is supplied, the windows and runtime addresses the reader was
//! given against that file. A projection, copy theorem or closed command
//! cannot occupy a member slot.
use super::{native_window, ordinal, rows, theorem, BTreeMap, Decl, Value};
use crate::verbs::lean_evidence::{label, lean_list};
use std::fmt::Write;

/// The premises of a native recursive binding, as the emitter states them.
const REQUIRES: &str = "linked native file, faithful private symbols, live parent arena, well-formed immutable constructor input, sufficient stack, successful fresh aligned disjoint allocations and noninterfering arena operations";
/// The most code a worker or its copier may have.
const CODE: u64 = 16 * 1024;
const ALLOCS: [&str; 2] = ["lotus_arena_alloc", "lotus_arena_alloc_reusable"];
const ROLES: [(&str, &str); 3] = [
    ("create", "lotus_arena_create_subregion"),
    ("set", "lotus_set_caller_arena"),
    ("release", "lotus_arena_destroy"),
];

/// Whether the package's recursive bindings are native: its target is
/// not Wasm32 and an entry carries a worker window.
pub(super) fn native(m: &Value) -> bool {
    let a = &m["artifact"];
    !a["target"].as_str().is_some_and(|t| t.starts_with("wasm32"))
        && a["entries"]
            .as_array()
            .into_iter()
            .flatten()
            .any(|e| e.get("worker").is_some())
}

fn ns_of(invocation: &str) -> Result<(u64, u64), String> {
    let rest = invocation
        .strip_prefix("c_")
        .and_then(|s| s.strip_suffix("_map"))
        .ok_or("invalid native recursive invocation")?;
    let (id, f) = rest.split_once("_f").ok_or("invalid native recursive invocation")?;
    Ok((
        id.parse().map_err(|_| "invalid native recursive invocation")?,
        f.parse().map_err(|_| "invalid native recursive invocation")?,
    ))
}

pub(super) fn checks(m: &Value, ds: &BTreeMap<String, Decl>) -> Result<String, String> {
    let a = &m["artifact"];
    let mut groups: BTreeMap<u64, (u64, BTreeMap<u64, String>)> = BTreeMap::new();
    let mut tests = String::new();
    for row in a["bindings"].as_array().into_iter().flatten() {
        if row["observation"] != "recursive-image" {
            continue;
        }
        let id = ordinal(row)?;
        let claim = format!("c_{id}");
        let root = theorem(row, "theorem")?;
        let uses = ds.get(root).ok_or("missing binding declaration")?;
        let field = |k: &str| row[k].as_u64().ok_or_else(|| format!("missing recursive {k}"));
        let (f, i, r) = (field("function")?, field("structural_member")?, field("structural_reference")?);
        let text = |k: &str| {
            row[k]
                .as_str()
                .filter(|s| !s.is_empty())
                .ok_or_else(|| format!("missing recursive {k}"))
        };
        let (symbol, copier) = (text("symbol")?, text("copier")?);
        let ns = format!("NativeMap{id}_{f}");
        let exec = format!("c_{id}_f{f}_map");
        let refinement = format!("c_{id}_f{f}_copy");
        let source = format!("HaleIR.Equations{id}");
        let mut es = rows(a, "entries")?.iter().filter(|e| e["invocation"] == exec);
        let entry = es.next().ok_or("missing recursive invocation")?;
        let evidence = label("native_spine", &serde_json::json!([row, entry]));
        if es.next().is_some()
            || root != format!("c_{id}_f{f}_bytes")
            || entry["function"] != f
            || entry["symbol"] != symbol
            || entry["abi"] != "hale-arena"
            || entry["arity"] != 1
            || entry["evidence"] != "instruction-semantics"
            || entry["requires"] != REQUIRES
            || entry["refinement"] != refinement
            || entry["worker"]["symbol"] != symbol
            || entry["copier"]["symbol"] != copier
            || row.as_object().is_some_and(|o| o.len() != 8)
            || !ds
                .get(&claim)
                .is_some_and(|d| d.type_uses.contains("HaleIR.ReturnsLike"))
            || !uses.proof_uses.contains(&claim)
            || !uses.proof_uses.contains(&exec)
            || !uses.type_uses.contains("HaleNative.Spine.Runs")
            || !ds
                .get(&format!("{ns}.entry"))
                .is_some_and(|d| d.proof_uses.contains(&format!("{ns}.{evidence}")))
            || !ds.get(&exec).is_some_and(|d| d.proof_uses.contains(&refinement))
        {
            return Err(format!("native recursive image evidence mismatch for {root}"));
        }
        let (reference, members) = groups.entry(id).or_insert_with(|| (r, BTreeMap::new()));
        if *reference != r || members.insert(f, format!("f{i}")).is_some() {
            return Err(format!("inconsistent recursive group for {claim}"));
        }
        let run = format!("HaleNative.Spine.Runs {ns}.entry");
        writeln!(
            tests,
            "
run_cmd Lean.Elab.Command.liftTermElabM do
  checkNativeImage `{ns}.Input.image `{ns}.entry `HaleNative.Spine.Entry.input
  checkNativeImage `{ns}.Output.image `{ns}.entry `HaleNative.Spine.Entry.output
example : ∀ x, {run} .copy ({ns}.Output.image x) ({ns}.Output.image x) := @{refinement}
example : ∀ x, {run} .worker ({ns}.Input.image x) ({ns}.Output.image ({source}.f{i} x)) := @{exec}
example : ∀ x, {run} .worker ({ns}.Input.image x) ({ns}.Output.image ({source}.f{r} x)) := @{root}"
        )
        .unwrap();
    }
    if groups.is_empty() {
        return Ok(String::new());
    }
    let mut out = include_str!("../../../../../../lean/Verification/CheckMap.lean").to_owned();
    out.push_str(include_str!(
        "../../../../../../lean/Verification/CheckNativeSpine.lean"
    ));
    for (id, (reference, members)) in groups {
        let pairs = members
            .iter()
            .map(|(f, i)| format!("({f}, `HaleIR.Equations{id}.{i})"))
            .collect::<Vec<_>>();
        writeln!(
            out,
            "run_cmd Lean.Elab.Command.liftTermElabM do
  checkMap `c_{id} `HaleIR.Equations{id}.f{reference} {}",
            lean_list(&pairs)
        )
        .unwrap();
    }
    out.push_str(&tests);
    Ok(out)
}

/// The windows and runtime addresses of each native recursive entry,
/// found again in the supplied linked file, as equalities against the
/// imported entry. A file that disagrees with a row is refused here.
pub(super) fn input(artifact: &Value, bytes: &[u8]) -> Result<Option<String>, String> {
    let entries: Vec<&Value> = artifact["entries"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|e| e.get("worker").is_some())
        .collect();
    if entries.is_empty() {
        return Ok(None);
    }
    let target = artifact["target"].as_str().ok_or("missing artifact target")?;
    let spec = hale_types::target::TargetSpec::parse(target)
        .map_err(|_| "invalid native recursive artifact target".to_string())?;
    let arm = match spec.arch {
        hale_types::target::TargetArch::Aarch64 => true,
        hale_types::target::TargetArch::X86_64 => false,
        _ => return Err("native recursive entry on a non-native target".into()),
    };
    let public = |name: &str| native_window::window_size(spec, bytes, name, true, 128).map(|w| w.address);
    let allocs = ALLOCS.iter().map(|n| public(n)).collect::<Result<Vec<_>, _>>()?;
    let mut roles = BTreeMap::new();
    for (role, name) in ROLES {
        roles.insert(role, (name, public(name)?));
    }
    let mut check = String::from("import Main\n");
    for e in entries {
        let invocation = e["invocation"].as_str().ok_or("missing recursive invocation")?;
        let (id, f) = ns_of(invocation)?;
        let ns = format!("NativeMap{id}_{f}");
        // The runtime row has to name these routines at these addresses.
        let expected_runtime = serde_json::json!({
            "alloc": ALLOCS.iter().zip(&allocs).map(|(n, a)| serde_json::json!({"symbol":n,"address":a})).collect::<Vec<_>>(),
            "create": {"symbol":roles["create"].0,"address":roles["create"].1},
            "set": {"symbol":roles["set"].0,"address":roles["set"].1},
            "release": {"symbol":roles["release"].0,"address":roles["release"].1},
        });
        if e["runtime"] != expected_runtime {
            return Err("linked file runtime routines do not match the native recursive entry".into());
        }
        let mut windows = Vec::new();
        for key in ["worker", "copier"] {
            let row = &e[key];
            let symbol = row["symbol"].as_str().ok_or("missing recursive window symbol")?;
            let w = native_window::window_size(spec, bytes, symbol, false, CODE)?;
            if (w.bytes.len() as u64) >= CODE
                || row["address"] != w.address
                || row["offset"] != w.offset
                || row["window"] != w.bytes.len()
            {
                return Err("linked recursive window does not match the manifest".into());
            }
            windows.push((w.address, lean_list(w.bytes)));
        }
        writeln!(
            check,
            "example : {ns}.entry.arm = {arm} := rfl
example : {ns}.entry.worker = {} := rfl
example : {ns}.entry.code = {} := rfl
example : {ns}.entry.copier = {} := rfl
example : {ns}.entry.copyCode = {} := rfl
example : {ns}.entry.roles = {{ alloc := {}, create := {}, set := {}, release := {} }} := rfl",
            windows[0].0,
            windows[0].1,
            windows[1].0,
            windows[1].1,
            lean_list(&allocs),
            roles["create"].1,
            roles["set"].1,
            roles["release"].1,
        )
        .unwrap();
    }
    Ok(Some(check))
}
