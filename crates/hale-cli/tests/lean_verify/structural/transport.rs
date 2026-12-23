use super::{check, deflate_entry, deflate_library, fs, lake, repo, run, scratch, Command, Path};
use serde_json::Value;

fn manifest(dir: &Path) -> Value {
    serde_json::from_slice(&fs::read(dir.join("pkg/MANIFEST.json")).unwrap()).unwrap()
}

fn execute(dir: &Path) {
    let (code, out, err) = run(&["run", "main.hl"], dir);
    assert_eq!(code, 0, "{out} {err}");
}

fn unchanged_bounds(dir: &Path, src: &str, expected: usize) -> String {
    fs::write(dir.join("main.hl"), src).unwrap();
    let (code, out, err) = run(
        &["verify", "main.hl", "--lean", "pkg", "--lean-derive"],
        dir,
    );
    assert_eq!(code, 0, "{out} {err}");
    let m = manifest(dir);
    assert_eq!(m["term_proofs"].as_array().unwrap().len(), expected);
    let rows = m["sequence_bounds"].as_array().unwrap();
    assert_eq!(rows.len(), expected);
    for row in rows {
        assert_eq!(row["byte_output"]["conditional"], true);
        assert!(row.get("word_fit").is_none());
    }
    fs::read_to_string(dir.join("pkg/Proofs.lean")).unwrap()
}

#[test]
fn copy_distances_and_error_arms_do_not_take_literal_obligations() {
    let dir = scratch("typed-plan-ranges");
    let src = format!("{}\n{}", deflate_library(), deflate_entry("plan_ranges"));
    let proof = check(&dir, &src);
    execute(&dir);
    let m = manifest(&dir);
    let rows = m["sequence_bounds"].as_array().unwrap();
    assert_eq!(rows.len(), 3);
    for row in &rows[..2] {
        assert!(row.get("word_fit").is_none());
    }
    assert_eq!(rows[2]["word_fit"]["theorem"], "c_2_capacity_bytes");
    // Both direct Plan callers must provide byte-valued literals.
    // Each implication includes the member and the reference.
    assert_eq!(proof.matches("theorem conditionalReady :").count(), 2);
    assert_eq!(
        proof
            .matches("x0 → HaleIR.Structural.Output.Ready source")
            .count(),
        4
    );
    assert_eq!(
        proof
            .matches("  | .c7 w0 w1 => w0.toNat < 256 ∧ selected_")
            .count(),
        3
    );
    assert_eq!(proof.matches("  | .c8 _ w1 => selected_").count(), 3);
    assert!(proof.contains("Or.resolve_right"));
    assert!(proof.contains("theorem c_2_capacity_bytes :"));

    let wide = src
        .replace(
            "Action::Literal(x & 255, prepare(t))",
            "Action::Literal(x & 511, prepare(t))",
        )
        .replace("== 1020,", "== 1276,");
    assert_ne!(wide, src);
    let remaining = unchanged_bounds(&dir, &wide, 3);
    execute(&dir);
    assert_eq!(remaining.matches("theorem conditionalReady :").count(), 2);
    assert!(!remaining.contains("theorem c_2_capacity_bytes :"));
    // Both programs check a different resolved load. Equality remains
    // available, while no arm can discharge the copy payload bound.
    let stale = src.replace("if load(h, d) == 256", "if load(h, d + 1) == 256");
    assert_ne!(stale, src);
    let remaining = unchanged_bounds(&dir, &stale, 3);
    assert!(!remaining.contains("theorem conditionalReady :"));
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn interleaved_fields_follow_the_actual_producer_arguments() {
    let dir = scratch("mail-fields");
    let src = fs::read_to_string(repo().join("tests/lean/verification/mail_ranges.hl")).unwrap();
    let proof = check(&dir, &src);
    execute(&dir);
    let m = manifest(&dir);
    let rows = m["sequence_bounds"].as_array().unwrap();
    assert!(rows[0].get("word_fit").is_none());
    assert_eq!(rows[1]["word_fit"]["theorem"], "c_1_capacity_bytes");
    assert!(rows[2].get("word_fit").is_none());
    assert_eq!(proof.matches("theorem conditionalReady :").count(), 2);
    assert_eq!(
        proof
            .matches("x0 → x2.toNat < 256 → HaleIR.Structural.Output.Ready")
            .count(),
        2
    );
    assert!(proof.contains("  | .c2 w0 w1 _ => selected_"));
    assert!(proof.contains(" w0 ∧ w1.toNat < 256 ∧ True"));

    if let Some(lake) = lake() {
        // Keep tail closure but erase the payload premise. The generated
        // consumer proof must now fail independently of the compiler.
        let changed = proof.replacen("w1.toNat < 256 ∧ True", "True ∧ True", 1);
        assert_ne!(changed, proof);
        fs::write(dir.join("Erased.lean"), changed).unwrap();
        let result = Command::new(lake)
            .args(["env", "lean", "../Erased.lean"])
            .current_dir(dir.join("pkg"))
            .output()
            .unwrap();
        let log = String::from_utf8_lossy(&result.stdout);
        assert!(
            !result.status.success() && log.contains("mismatch"),
            "{log}"
        );
    }

    // The constructor helper requires its final argument. Moving an
    // unchecked ID there leaves a new public input obligation.
    let swapped = src
        .replace(
            "submit(id, pack(t), x & 255)",
            "submit(x & 255, pack(t), id)",
        )
        .replace("== 255,", "== 1003,");
    assert_ne!(swapped, src);
    let conditional = unchanged_bounds(&dir, &swapped, 3);
    execute(&dir);
    assert_eq!(conditional.matches("theorem conditionalReady :").count(), 3);
    assert!(conditional.contains("  | .c2 w0 _ w2 => w0.toNat < 256 ∧ selected_"));

    let wide = src
        .replace("x & 255", "x & 511")
        .replace("== 255,", "== 511,");
    assert_ne!(wide, src);
    let remaining = unchanged_bounds(&dir, &wide, 3);
    execute(&dir);
    assert_eq!(remaining.matches("theorem conditionalReady :").count(), 2);
    fs::remove_dir_all(dir).unwrap();
}
