//! `scripts/lean-reads.txt` is rendered from the registry, never edited.
//!
//! The Lean emitter is a consumer the registry names (`proof_facts`,
//! `claims`, `model`, `transitions`, `digests`, `target_capability`, and
//! whatever a later entry adds). `hale_graph::lean_reads` closes those
//! families over their inputs and lists every path whose change reaches
//! the emitter through one of them; `scripts/ci-scope.sh` reads the list
//! for its shadow `lean_shadow=` decision. The two cannot drift because
//! this test holds them byte-equal:
//!
//! ```text
//! HALE_REGEN_LEAN_READS=1 cargo test -p hale-graph --test lean_reads
//! ```
use std::path::PathBuf;

fn workspace_root() -> PathBuf {
    let mut p = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    p.pop();
    p.pop();
    p
}

fn list_path() -> PathBuf {
    workspace_root().join("scripts/lean-reads.txt")
}

#[test]
fn scripts_lean_reads_txt_is_the_rendered_list() {
    let rendered = hale_graph::render_lean_reads(&workspace_root());
    let path = list_path();
    if std::env::var("HALE_REGEN_LEAN_READS").as_deref() == Ok("1") {
        std::fs::write(&path, &rendered).expect("write scripts/lean-reads.txt");
        return;
    }
    let on_disk =
        std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("read {}: {e}", path.display()));
    assert!(
        on_disk == rendered,
        "scripts/lean-reads.txt differs from the registry's rendering. It is generated: \
         regenerate it with HALE_REGEN_LEAN_READS=1 cargo test -p hale-graph --test \
         lean_reads, and review the diff as a CI-selection change."
    );
}

#[test]
fn every_listed_path_exists() {
    let root = workspace_root();
    let rendered = hale_graph::render_lean_reads(&root);
    let missing: Vec<&str> = rendered
        .lines()
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .filter(|p| {
            let full = root.join(p);
            if p.ends_with('/') { !full.is_dir() } else { !full.is_file() }
        })
        .collect();
    assert!(missing.is_empty(), "lean-reads.txt names paths that do not exist: {missing:?}");
}

#[test]
fn a_listed_module_files_directory_is_listed_too() {
    // The proof engine is `proof.rs` and everything under `proof/`; a
    // change to `proof/structural/reduce/spine/framed.rs` reaches the
    // emitter as a change to `proof.rs` does (L-8a of the delivery thread).
    let dirs = hale_graph::lean_read_dirs(&workspace_root());
    for d in ["crates/hale-types/src/proof/", "crates/hale-types/src/proof/structural/"] {
        assert!(dirs.contains(&d.to_string()), "{d} missing from {dirs:?}");
    }
}

#[test]
fn the_proof_seam_and_the_model_are_read() {
    let families = hale_graph::lean_consumed_families();
    for name in ["proof_facts", "claims", "model"] {
        assert!(families.contains(&name), "{name} is not among the emitter's families: {families:?}");
    }
    let reads = hale_graph::lean_reads();
    assert!(reads.contains(&"crates/hale-model/src/"), "the model crate is the exchange");
    assert!(reads.contains(&"crates/hale-lean/src/"), "the standalone emitter also triggers replay");
    assert!(reads.contains(&"crates/hale-types/src/proof.rs"), "the proof engine's producer");
    for tree in hale_graph::LEAN_EMITTER_TREES {
        assert!(reads.contains(tree), "the emitter's own tree {tree} is listed");
    }
}

#[test]
fn a_family_nobody_downstream_of_the_emitter_reads_is_not_listed() {
    // `view` is Reserved and computes nothing; nothing the emitter reads
    // names it as an input.
    assert!(!hale_graph::lean_consumed_families().contains(&"view"));
}
