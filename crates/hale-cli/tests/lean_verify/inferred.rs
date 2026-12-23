use super::{lake, manifest, repo, run, scratch};
use serde_json::{json, Value};
use std::{fs, path::Path, process::Command};

fn emit(dir: &Path, source: &str, derive: bool, expected: i32) -> Value {
    fs::write(dir.join("main.hl"), source).unwrap();
    let mut args = vec!["verify", "main.hl", "--lean", "pkg"];
    if derive {
        args.push("--lean-derive");
    }
    let (code, out, err) = run(&args, dir);
    assert_eq!(code, expected, "{out} {err}");
    manifest(&dir.join("pkg"))
}

fn receiver<'a>(m: &'a Value, name: &str) -> &'a Value {
    m["saturation"]["states"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["locus"] == name)
        .unwrap()
}

#[test]
fn inferred_induction_covers_all_constructors_and_lifted_writes() {
    let dir = scratch("inferred-state");
    let source =
        fs::read_to_string(repo().join("tests/lean/verification/peak_summary.hl")).unwrap();
    let pair = json!("(cached <= source.highest)");
    assert!(!source.contains("invariant("));
    let m = emit(&dir, &source, true, 0);
    assert_eq!(m["term_proofs"], json!([0]));
    assert_eq!(m["saturation"]["strengthened"], json!([]));
    let state = receiver(&m, "Dashboard");
    assert_eq!(state["writes"], 2);
    assert!(state["inferred"].as_array().unwrap().contains(&pair));
    let induction = &state["induction"];
    assert_eq!(
        induction["fields"],
        json!(["scale", "source.highest", "cached"])
    );
    assert_eq!(induction["status"], "emitted");
    assert_eq!(induction["boundary"], "extracted_transition_table");
    assert!(receiver(&m, "Station").get("induction").is_none());
    let root = induction["theorem"].as_str().unwrap();
    let proof = fs::read_to_string(dir.join("pkg/Proofs.lean")).unwrap();
    let theorem = format!("theorem {root} :");
    let line = proof.lines().find(|l| l.starts_with(&theorem)).unwrap();
    assert!(line.contains("HaleHistory.reachable") && line.contains("((x2).toInt <= (x1).toInt)"));
    if let Some(lake) = lake() {
        let (code, out, err) = run(
            &["verify", "main.hl", "--lean-derive", "--check-lean", "pkg"],
            &dir,
        );
        assert_eq!(code, 0, "{out} {err}");
        let (code, out, err) = run(
            &[
                "ingest-lean",
                "--fold-imports",
                "--package",
                "pkg",
                "-o",
                "graph",
            ],
            &dir,
        );
        assert_eq!(code, 0, "{out} {err}");
        let graph: Value =
            serde_json::from_slice(&fs::read(dir.join("graph/coverage.json")).unwrap()).unwrap();
        assert!(graph["roots"]
            .as_array()
            .unwrap()
            .contains(&induction["theorem"]));
        assert_eq!(graph["package"]["claims"], 1);
        assert_eq!(graph["package"]["linked_claims"], 0);
        // Corrupt just the initial vector in the induction table, leaving
        // the declared preservation law and the proposed facts untouched.
        let bad = line.replacen(
            "(inv (8 : BitVec 64) (0 : BitVec 64) (0 : BitVec 64))",
            "(inv (8 : BitVec 64) (0 : BitVec 64) (1 : BitVec 64))",
            1,
        );
        assert_ne!(line, bad);
        fs::write(dir.join("BadInitial.lean"), proof.replace(line, &bad)).unwrap();
        let result = Command::new(lake)
            .args(["env", "lean", "../BadInitial.lean"])
            .current_dir(dir.join("pkg"))
            .output()
            .unwrap();
        let n = proof.lines().position(|l| l == line).unwrap() + 1;
        let log = String::from_utf8_lossy(&result.stdout);
        assert!(
            !result.status.success() && log.contains(&format!("BadInitial.lean:{n}:")),
            "{log}"
        );
    }

    // A bad explicit claim stays refuted. The independent proof of
    // reachable bounds must work even without any certified claim.
    let false_law = source.replace("scale == old(scale)", "scale < old(scale)");
    let failed = emit(&dir, &false_law, false, 1);
    assert_eq!(failed["theorems"], json!([]));
    assert_eq!(failed["not_emitted"][0]["verdict"], "violated");
    assert_eq!(receiver(&failed, "Dashboard")["induction"], *induction);
    assert!(fs::read_to_string(dir.join("pkg/Proofs.lean"))
        .unwrap()
        .contains(&theorem));

    // Both an explicit override and an independently callable child
    // reset invalidate the order. Calibration still has a separate proof.
    for (source, initial, writes) in [
        (
            source.replace(
                "let panel = Dashboard { };",
                "let panel = Dashboard { cached: 3 };",
            ),
            2,
            2,
        ),
        (
            source.replace(
                "fn sample",
                "fn reset(n: Int) { self.highest = n; } fn sample",
            ),
            1,
            3,
        ),
    ] {
        let m = emit(&dir, &source, false, 0);
        assert_eq!(m["term_proofs"], json!([0]));
        let state = receiver(&m, "Dashboard");
        assert_eq!(state["initial_vectors"], initial);
        assert_eq!(state["writes"], writes);
        assert!(!state["inferred"].as_array().unwrap().contains(&pair));
        assert_eq!(state["induction"]["status"], "emitted");
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_method_only_service_keeps_inference_when_a_different_receiver_is_unsupported() {
    let dir = scratch("inferred-service");
    let lease = fs::read_to_string(repo().join("tests/lean/verification/lease.hl")).unwrap();
    let source = lease
        .lines()
        .filter(|s| !s.contains("group leases =") && !s.contains("within_limit:"))
        .collect::<Vec<_>>()
        .join("\n");
    assert!(!source.contains("invariant("));
    let m = emit(&dir, &source, false, 0);
    let kiosk = receiver(&m, "Kiosk");
    assert_eq!(kiosk["induction"]["status"], "emitted");
    assert!(kiosk["inferred"]
        .as_array()
        .unwrap()
        .contains(&json!("(store.present <= capacity)")));
    assert_eq!(m["term_proofs"], json!([0, 1, 2, 3, 4]));
    // An unmodeled writer on the same receiver must prevent any whole-
    // state result. Method postconditions remain available separately.
    let looping = source.replace(
        "    fn open",
        "    fn rebase(n: Int) { for i in 0..n { self.bias = i; } }\n    fn open",
    );
    let blocked = emit(&dir, &looping, false, 0);
    assert_eq!(blocked["term_proofs"], m["term_proofs"]);
    assert!(!blocked["saturation"]["states"]
        .as_array()
        .unwrap()
        .iter()
        .any(|s| s["locus"] == "Kiosk"));
    assert!(!fs::read_to_string(dir.join("pkg/Proofs.lean"))
        .unwrap()
        .contains("theorem inferred_state_"));
    let partial = source
        .replace(
            "group changes",
            r#"locus Partial {
    params { label: String = "none"; id: Int = 0; }
    fn change(n: Int) { self.id = n; }
}
group partial = { Partial };
group changes"#,
        )
        .replace(
            "    answer:",
            "    label_safe: require invariant(all partial, id >= 0);\n    answer:",
        );
    let m = emit(&dir, &partial, false, 1);
    assert_eq!(m["term_proofs"], json!([1, 2, 3, 4, 5]));
    assert_eq!(m["not_emitted"][0]["name"], "label_safe");
    assert_eq!(m["not_emitted"][0]["verdict"], "uncertified");
    let accepted = receiver(&m, "Kiosk");
    assert_eq!(accepted["induction"]["status"], "emitted");
    assert_eq!(accepted["inferred"], kiosk["inferred"]);
    assert!(!m["saturation"]["states"]
        .as_array()
        .unwrap()
        .iter()
        .any(|s| s["locus"] == "Partial"));
    fs::remove_dir_all(dir).unwrap();
}
