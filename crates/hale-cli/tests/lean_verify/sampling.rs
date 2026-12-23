//! The reference drives inference. An exact refinement alone need
//! not be additive, even for two identical implementations.
use super::{lake, repo, run, scratch};
use serde_json::Value;
use std::{fs, path::Path, process::Command};

const RESERVE: &str = include_str!("../fixtures/weighted/main.hl");

fn emit(dir: &Path, src: &str, derive: bool, admit: bool) -> Value {
    fs::write(dir.join("main.hl"), src).unwrap();
    let mut args = vec!["verify", "main.hl", "--lean", "pkg"];
    if derive {
        args.push("--lean-derive");
    }
    let (code, out, err) = run(&args, dir);
    assert_eq!(code == 0, admit, "{out} {err}");
    serde_json::from_slice(&fs::read(dir.join("pkg/MANIFEST.json")).unwrap()).unwrap()
}

fn replay(dir: &Path) {
    if lake().is_some() {
        let (code, out, err) = run(
            &["verify", "main.hl", "--lean-derive", "--check-lean", "pkg"],
            dir,
        );
        assert_eq!(code, 0, "{out} {err}");
    }
}

#[test]
fn an_exact_ray_fold_is_distinct_from_a_display_error_assumption() {
    let src = fs::read_to_string(repo().join("tests/lean/verification/rays.hl")).unwrap();
    let dir = scratch("sampling");
    assert!(emit(&dir, &src, false, true).get("sampling").is_none());
    let m = emit(&dir, &src, true, true);
    let [row] = m["sampling"].as_array().unwrap().as_slice() else {
        panic!("{m}")
    };
    assert_eq!(row["theorem"], "c_0_sampling_0");
    assert_eq!(row["backend"]["requires"], "HaleIR.Sampling.Allowed");
    assert_eq!(row["slot"], 0);
    replay(&dir);

    if let Some(lake) = lake() {
        // Try to accumulate a coordinate instead. Also replace independent
        // draws with one draw repeated throughout the batch. Neither change
        // alters the ordinary refinement. Check the proofs without digests.
        let proof = fs::read_to_string(dir.join("pkg/Proofs.lean")).unwrap();
        let (prefix, rest) = proof.rsplit_once("⟨0, by decide⟩ :=").unwrap();
        let wrong_input = format!("{prefix}⟨1, by decide⟩ :={rest}");
        let correlated = proof.replace(
            "iid p n (fun xs => f (a :: xs))",
            "f (List.replicate (n + 1) a)",
        );
        for bad in [wrong_input, correlated] {
            assert_ne!(bad, proof);
            fs::write(dir.join("Changed.lean"), bad).unwrap();
            let output = Command::new(&lake)
                .args(["env", "lean", "../Changed.lean"])
                .current_dir(dir.join("pkg"))
                .output()
                .unwrap();
            let log = String::from_utf8_lossy(&output.stdout);
            assert!(!output.status.success() && log.contains("error"), "{log}");
        }
    }
    // A different radiance at the origin violates the underlying
    // claim. Its derivative must not remain in the manifest.
    let bad = src.replace("return 224;", "return 223;");
    assert_ne!(bad, src);
    let m = emit(&dir, &bad, true, false);
    assert_eq!(m["not_emitted"][0]["verdict"], "violated");
    assert_eq!(m["term_proofs"][0], 1);
    assert!(m.get("sampling").is_none());
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn negative_contributions_and_a_nonleading_running_total() {
    let dir = scratch("signed-readings");
    let m = emit(&dir, RESERVE, true, true);
    assert_eq!(m["sampling"][0]["theorem"], "c_0_sampling_1");
    replay(&dir);
    for (a, b) in [
        ("reserve + reserve", "total + total"),
        ("reserve * reserve", "total * total"),
        ("dose", "level * level"),
    ] {
        let bad = RESERVE
            .replace("reserve + dose", a)
            .replace("level * level + total", b);
        assert_ne!(bad, RESERVE);
        let m = emit(&dir, &bad, true, true);
        assert!(m.get("sampling").is_none(), "{a}: {m}");
        assert_eq!(m["term_proofs"][0], 0);
    }
    let bad = RESERVE
        .replace("input < cut", "reserve < cut")
        .replace("level >= threshold", "total >= threshold");
    let m = emit(&dir, &bad, true, true);
    assert!(m.get("sampling").is_none());
    fs::remove_dir_all(dir).unwrap();
}
