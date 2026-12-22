use super::{fs, lake, manifest, repo, run, scratch};
use std::path::Path;

fn package(dir: &Path, source: &str, pass: bool) -> serde_json::Value {
    fs::write(dir.join("main.hl"), source).unwrap();
    let (code, out, err) = run(
        &["verify", "main.hl", "--lean", "pkg", "--lean-derive"],
        dir,
    );
    assert_eq!(code == 0, pass, "{out} {err}");
    manifest(dir)
}

fn check(dir: &Path) {
    if lake().is_some() {
        let (code, out, err) = run(
            &["verify", "main.hl", "--lean-derive", "--check-lean", "pkg"],
            dir,
        );
        assert_eq!(code, 0, "{out} {err}");
    }
}

#[test]
fn signed_differences_include_the_exact_integer_error() {
    let dir = scratch("signed-error");
    let src = fs::read_to_string(repo().join("tests/lean/verification/quantized.hl")).unwrap();
    let m = package(&dir, &src, true);
    assert_eq!(m["term_proofs"], serde_json::json!([0, 1]));
    check(&dir);
    let pkg = dir.join("pkg");
    let text = fs::read_to_string(pkg.join("Proofs.lean")).unwrap();
    assert_eq!(text.matches("theorem signed_1_0_").count(), 1);
    assert!(text.contains("HaleIR.Range.exactDelta"));
    assert!(text.contains("(signed_1_0_0 x0 x1 x2 x3).1"));
    assert!(text.contains("(-1792 : Int) ≤"));
    if let Some(lake) = lake() {
        let bad = text.replacen("(-1792 : Int) ≤", "(-1791 : Int) ≤", 1);
        assert_ne!(text, bad);
        fs::write(pkg.join("Tighter.lean"), bad).unwrap();
        let r = std::process::Command::new(lake)
            .args(["env", "lean", "Tighter.lean"])
            .current_dir(&pkg)
            .output()
            .unwrap();
        assert!(!r.status.success(), "an off-by-one lower endpoint replayed");
    }
    // All inputs -1 attain the upper bound. Dropping another bit also
    // invalidates it. The independent accumulator proof must survive.
    for (before, after) in [("<= 1778", "<= 1777"), ("x & 248", "x & 240")] {
        let changed = src.replace(before, after);
        assert_ne!(src, changed);
        let m = package(&dir, &changed, false);
        assert_eq!(m["term_proofs"], serde_json::json!([0]), "{m}");
        assert_eq!(m["not_emitted"][0]["verdict"], "violated", "{m}");
        assert_eq!(m["not_emitted"][0]["ordinal"], 1);
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn right_factor_and_noncontiguous_masks() {
    let dir = scratch("channel-range");
    let src = fs::read_to_string(repo().join("crates/hale-cli/tests/fixtures/calibration/main.hl"))
        .unwrap();
    let m = package(&dir, &src, true);
    assert_eq!(m["term_proofs"], serde_json::json!([0]));
    let text = fs::read_to_string(dir.join("pkg/Proofs.lean")).unwrap();
    assert!(text.contains("HaleIR.Range.byRight"));
    check(&dir);
    let changed = src.replace("x & 74", "x & 98");
    let m = package(&dir, &changed, false);
    assert!(m.get("term_proofs").is_none(), "{m}");
    assert_eq!(m["not_emitted"][0]["verdict"], "uncertified", "{m}");
    fs::remove_dir_all(dir).unwrap();
}
