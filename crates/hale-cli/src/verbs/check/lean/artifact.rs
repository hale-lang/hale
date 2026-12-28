//! Target-specific evidence for existing claims. The first profile
//! reflects direct Wasm calls to a single host import as syscall exposure.
//! Unsupported profiles, missing roots and incomplete certificates fail.
mod entry;

/// What the native rendering reader is applied to, from a linked file.
pub(super) fn render_inputs(
    target: hale_types::target::TargetSpec,
    bytes: &[u8],
) -> Result<crate::verbs::lean_evidence::sampling::RenderInputs, String> {
    entry::render_inputs(target, bytes)
}
pub(super) use entry::crew_inputs;

/// Whether a Wasm32 module's `main` keeps a binary64 local.
pub(super) fn float_main(module: &[u8]) -> bool {
    entry::float_main(module)
}
use super::{lean_list, Destination, Projection, Theorem};
use hale_frontend::snapshot::Snapshot;
use hale_model::{ApplicationModel, FunctionKind};
use std::{collections::BTreeMap, fmt::Write, io::Read, path::Path};

const WASM: &str = include_str!("../../../../../../lean/Verification/Wasm.lean");
const TRANSFER: &str = include_str!("../../../../../../lean/Verification/Transfer.lean");
const LIMIT: u64 = 32768;

pub(super) fn emit<'a>(
    snap: &Snapshot,
    path: &Path,
    model: &'a ApplicationModel,
    checks: &hale_types::proof::Evaluation<'a, '_>,
    table: &hale_model::ClaimIrTable,
    p: &Projection,
    theorems: &[Theorem],
    model_of: &BTreeMap<u32, String>,
    stable: &std::collections::BTreeSet<hale_model::FunctionId>,
    lifecycle: &[serde_json::Value],
    inferred_states: &[serde_json::Value],
    sampled: &[serde_json::Value],
    transfers: &[serde_json::Value],
    mapped_weights: &[serde_json::Value],
    buffer_pipelines: &[serde_json::Value],
) -> Result<(String, serde_json::Value), String> {
    let target = snap
        .demand_target()
        .map_err(|_| "could not resolve artifact target")?;
    if let Some(package) = entry::emit(
        snap.programs(),
        target.effective,
        path,
        model,
        checks,
        table,
        p,
        theorems,
        model_of,
        stable,
        lifecycle,
        inferred_states,
        sampled,
        transfers,
        mapped_weights,
        buffer_pipelines,
    )? {
        return Ok(package);
    }
    if !target.is_wasm32() {
        return Err("no artifact proof profile for the selected native claims".into());
    }
    let mut bytes = Vec::new();
    std::fs::File::open(path)
        .and_then(|f| f.take(LIMIT + 1).read_to_end(&mut bytes))
        .map_err(|e| format!("cannot read {}: {e}", path.display()))?;
    if !bytes.starts_with(b"\0asm\x01\0\0\0") || bytes.len() as u64 > LIMIT {
        return Err("expected a Wasm v1 module of at most 32768 bytes".into());
    }
    let mut text=format!("import Proofs\n\n{WASM}\n{TRANSFER}\nopen HaleCore HaleWasm\n\nset_option maxHeartbeats 6000000\nset_option maxRecDepth 8192\n\ndef artifactBytes : HaleWasm.Bytes := ⟨{}, 0x01",bytes.len());
    for byte in bytes.iter().rev() {
        write!(text, "{byte:02x}").unwrap();
    }
    text.push_str("⟩\n");
    let mut bindings = Vec::new();
    for t in theorems {
        let Some(ro) = &t.runs else { continue };
        let Destination::Effects { class, atoms } = &ro.d else {
            continue;
        };
        if class != "syscall" {
            continue;
        }
        let roots = p.roots(ro.s, ro.during);
        let [f] = roots[..] else {
            return Err(format!(
                "`{}` must select exactly one exported function",
                t.name
            ));
        };
        let entry = &model.entities.functions[f];
        if ro.via != (true, true)
            || !ro.avoid.is_empty()
            || ro.during.is_some()
            || entry.kind != FunctionKind::Free
            || !model
                .analyses
                .proof_bodies
                .functions
                .get(&entry.name)
                .is_some_and(|b| b.export)
        {
            return Err(format!(
                "`{}` needs an unrestricted reachability claim on an @export fn",
                t.name
            ));
        }
        let (n, src, atoms, md) = (t.ordinal, ro.s, lean_list(atoms), &model_of[&t.ordinal]);
        let name = lean_list(entry.display.as_bytes());
        writeln!(
            text,
            "
def export_{n} : List Nat := {name}
def image_{n} := (load artifactBytes export_{n}).get (by decide +kernel)
def region_{n} := candidate image_{n} {f}

theorem c_{n}_bytes : isolated artifactBytes export_{n} := by
  refine ⟨image_{n}, (Option.some_get (by decide +kernel)).symm, ?_⟩
  exact transfer (m := {md}) (atoms := {atoms}) (src := {src}) (f := {f}) (R := region_{n})
    c_{n} (by decide +kernel) (by decide +kernel) (by decide +kernel)"
        )
        .unwrap();
        bindings.push(serde_json::json!({"ordinal":n,"export":entry.display,"theorem":format!("c_{n}_bytes")}));
    }
    if bindings.is_empty() {
        return Err(
            "no certified forbid reaches(group, effects(syscall)) claim for this artifact".into(),
        );
    }
    let digest = openssl::sha::sha256(&bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<String>();
    let meta = serde_json::json!({"profile":"wasm32-env-notify-v1","size":bytes.len(),
        "target":target.effective.triple,"sha256":digest,"entries":[],"bindings":bindings});
    Ok((text, meta))
}
