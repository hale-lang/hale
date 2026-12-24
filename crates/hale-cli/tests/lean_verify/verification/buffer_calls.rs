use super::{fixture, fs, lake, manifest, run};
use serde_json::json;

#[test]
fn ordered_call_targets_are_checked_even_for_discarded_and_pure_results() {
    let dir = fixture("buffer_calls.hl", "buffer-call-sites");
    let (code, out, err) = run(
        &["verify", "main.hl", "--lean", "pkg", "--lean-derive"],
        &dir,
    );
    assert_eq!(code, 0, "{out} {err}");
    let pkg = dir.join("pkg");
    let m = manifest(&dir);
    assert_eq!(m["term_proofs"], json!([0, 1]));
    let proved = &m["buffers"][0];
    let split = &m["buffers"][1];
    assert_eq!(proved["execution"]["calls"]["status"], "proved");
    assert_eq!(split["execution"]["status"], "proved");
    assert_eq!(split["execution"]["calls"]["status"], "proved");
    assert_eq!(split["bounds"], "proved");
    assert!(split["store"]["theorem"].is_string());

    let proof = fs::read_to_string(pkg.join("Proofs.lean")).unwrap();
    assert_eq!(proof.matches("theorem buffer_calls_").count(), 2);
    assert_eq!(proof.matches("inductive Program.Calls ").count(), 1);
    assert!(proof.contains("HaleIR.CallsChecked lower full"));
    let lower = fs::read_to_string(pkg.join("Lower.lean")).unwrap();
    let id = |name: &str| {
        lower
            .split("L_fn_")
            .find_map(|s| {
                let (id, rest) = s.split_once(' ')?;
                rest.starts_with(&format!("({name})"))
                    .then(|| id.parse::<usize>().unwrap())
            })
            .unwrap()
    };
    let (root, x, y, f, g) = (
        id("combine"),
        id("project"),
        id("other"),
        id("finish"),
        id("identity"),
    );
    assert!(proof.contains(&format!(
        "Source.Bound lower full {root} [⟨{root}, {x}⟩, ⟨{root}, {x}⟩, ⟨{root}, {y}⟩, ⟨{root}, {f}⟩, ⟨{f}, {g}⟩] source_{root}"
    )));
    if let Some(lake) = lake() {
        let (code, out, err) = run(
            &["verify", "main.hl", "--check-lean", "pkg", "--lean-derive"],
            &dir,
        );
        assert_eq!(code, 0, "{out} {err}");
        // Reuse the checked prelude and the other functions. Replay just
        // the affected source, its execution and the typed binding so
        // an error in an unrelated declaration cannot satisfy a control.
        let block = |name: &str, end: &str| {
            let start = proof.find(name).unwrap();
            proof[start..].split_once(end).unwrap().0
        };
        // Alter just the saved load, or direct the last write back to
        // the first cell. The unchanged model and bounds cannot certify
        // the different return or the different memory respectively.
        let split_id = id("split");
        let trace = block(&format!("def source_{split_id} :"), "\n/-");
        assert!(trace.contains("Scatter.atReads"));
        assert!(trace.contains("[1, 2] (by decide +kernel)"));
        for (before, after) in [
            ("[1, 2] (by decide +kernel)", "[2, 2] (by decide +kernel)"),
            ("(.load 2 (.lit (0 :", "(.load 2 (.lit (1 :"),
            ("(.store 2 (.lit (1 :", "(.store 2 (.lit (0 :"),
        ] {
            let changed = trace.replacen(before, after, 1);
            assert_ne!(trace, changed);
            let changed = changed
                .replace("source_", "altered_source_")
                .replace("execution_", "altered_execution_");
            fs::write(
                dir.join("Altered.lean"),
                format!("import Proofs\nopen HaleCore\n{changed}\n"),
            )
            .unwrap();
            let output = std::process::Command::new(&lake)
                .args(["env", "lean", "../Altered.lean"])
                .current_dir(&pkg)
                .output()
                .unwrap();
            let log = format!(
                "{}{}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            );
            assert!(
                !output.status.success()
                    && log.matches("error:").count() == 1
                    && log.contains("Altered.lean:")
                    && log.to_ascii_lowercase().contains("type mismatch")
                    && log.contains("rfl"),
                "{before}: {log}"
            );
        }
        let source = block(&format!("def source_{root} :"), "\n\n");
        let binding = block(&format!("theorem buffer_calls_{root} :"), "\n\n");
        let proof = format!("import Proofs\nopen HaleCore\n{source}\n{binding}\n")
            .replace("source_", "candidate_")
            .replace("execution_", "candidate_execution_")
            .replace("buffer_calls_", "candidate_calls_");
        let forged = proof.replacen(
            &format!("(.call (k := 1) {g} "),
            "(.call (k := 1) 99999 ",
            1,
        );
        // The sibling is also an admitted target. Only the ordered list
        // distinguishes it when the result of the first call is unused.
        let sibling = proof.replacen(
            &format!("(.call (k := 0) {x} "),
            &format!("(.call (k := 0) {y} "),
            1,
        );
        // Forging the stated list as well still needs an actual typed site.
        let both = forged.replacen(
            &format!("⟨{f}, {g}⟩] candidate_"),
            &format!("⟨{f}, 99999⟩] candidate_"),
            1,
        );
        assert_ne!(both, forged);
        let carried = proof.replace(
            "Source.Bound lower full",
            "Source.Bound { lower with carried := lower.callSites, callSites := [] } full",
        );
        let missing = proof.replace(
            "Source.Bound lower full",
            "Source.Bound lower { full with edges := [] }",
        );
        for (changed, marker) in [
            (sibling, "rfl"),
            (forged, "rfl"),
            (both, "decide"),
            (carried, "decide"),
            (missing, "decide"),
        ] {
            assert_ne!(proof, changed);
            fs::write(dir.join("Unbound.lean"), changed).unwrap();
            let output = std::process::Command::new(&lake)
                .args(["env", "lean", "../Unbound.lean"])
                .current_dir(&pkg)
                .output()
                .unwrap();
            let log = String::from_utf8_lossy(&output.stdout);
            assert!(
                !output.status.success()
                    && log.matches("error").count() == 1
                    && log.contains(marker),
                "{marker}: {log}"
            );
        }
    }
    for options in [vec![], vec!["--lean-derive", "--lean-derive-budget", "0"]] {
        let mut args = vec!["verify", "main.hl", "--lean", "pkg"];
        args.extend(options);
        let (code, out, err) = run(&args, &dir);
        assert_eq!(code, 0, "{out} {err}");
        let smaller = fs::read_to_string(pkg.join("Proofs.lean")).unwrap();
        assert!(!smaller.contains("import Lower\n"));
        assert!(!smaller.contains("inductive Program.Calls"));
        assert!(!smaller.contains("theorem buffer_calls_"));
        let m = manifest(&dir);
        assert_eq!(m["term_proofs"], json!([0, 1]));
        let row = &m["buffers"][0];
        assert!(row["execution"].get("calls").is_none());
        assert_eq!(row["execution"]["theorem"], proved["execution"]["theorem"]);
        assert_eq!(row["store"], proved["store"]);
        assert_eq!(row["bounds"], proved["bounds"]);
        assert_eq!(
            m["buffers"][1]["execution"]["theorem"],
            split["execution"]["theorem"]
        );
        assert!(m["buffers"][1]["execution"].get("calls").is_none());
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn saved_values_follow_the_store_count_through_nested_calls() {
    let dir = super::scratch("call-readback");
    let source = r#"
fn save(dst: [Int; 6], i: Int, n: Int) -> Int {
    dst[i + i] = n & 7;
    return dst[2 * i];
}

fn sample(dst: [Int; 6], x: Int, y: Int) -> Int {
    let first = save(dst, 2, x);
    let other = save(dst, 0, y);
    let again = dst[4];
    let last = save(dst, 1, x + y);
    return first + other + again + last;
}

group loops = { sample };
claims {
    low: require ensures(all loops, result >= 0);
    high: require ensures(all loops, result <= 28);
}

fn main() {}
"#;
    fs::write(dir.join("main.hl"), source).unwrap();
    let (code, out, err) = run(
        &["verify", "main.hl", "--lean", "pkg", "--lean-derive"],
        &dir,
    );
    assert_eq!(code, 0, "{out} {err}");
    let m = manifest(&dir);
    assert_eq!(m["term_proofs"], json!([0, 1]));
    let b = &m["buffers"][0];
    assert_eq!(b["execution"]["calls"]["status"], "proved");
    assert_eq!(b["store"]["words"][0]["readback_count"], 2);
    let proof = fs::read_to_string(dir.join("pkg/Proofs.lean")).unwrap();
    assert!(proof.contains("Scatter.readbacks source_"));
    if lake().is_some() {
        let (code, out, err) = run(
            &["verify", "main.hl", "--check-lean", "pkg", "--lean-derive"],
            &dir,
        );
        assert_eq!(code, 0, "{out} {err}");
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn wasm_scratch_and_output_writes_share_one_byte_heap() {
    if lake().is_none()
        || std::process::Command::new("wasm-ld")
            .arg("--version")
            .output()
            .is_err()
    {
        return;
    }
    let dir = super::scratch("wasm-scratch-buffer");
    let source = r#"
fn total(x: Int) -> Int {
    let mut n = 0;
    for i in 0..4 { n += x; }
    return n;
}
fn four(x: Int) -> Int { return x * 4; }
fn save(dst: [Int; 2], sample: Int) -> Int {
    dst[1] = sample & 31;
    return dst[1];
}

group writes = { save };
group totals = { total };
claims {
    small: require ensures(all writes, result >= 0 && result <= 31);
    count: require refines(all totals, four);
}
fn main() { }
"#;
    fs::write(dir.join("main.hl"), source).unwrap();
    let (code, out, err) = run(
        &["build", "main.hl", "--target", "wasm32", "-o", "app.wasm"],
        &dir,
    );
    assert_eq!(code, 0, "{out} {err}");

    // Proofs imports the shared byte heap for the store. Artifact needs
    // the same definitions for the scratch call and must reuse them.
    let (code, out, err) = run(
        &[
            "verify",
            "main.hl",
            "--target",
            "wasm32",
            "--lean",
            "pkg",
            "--lean-derive",
            "--lean-artifact",
            "app.wasm",
            "--check-lean",
            "pkg",
        ],
        &dir,
    );
    assert_eq!(code, 0, "{out} {err}");
    let m = manifest(&dir);
    assert_eq!(m["term_proofs"], json!([0, 1]));
    assert_eq!(m["buffers"][0]["bounds"], "proved");
    assert_eq!(m["buffers"][0]["execution"]["status"], "proved");
    let artifact = &m["artifact"];
    assert_eq!(artifact["coverage"]["model_only_ordinals"], json!([0]));
    assert_eq!(artifact["bindings"][0]["ordinal"], 1);
    assert_eq!(artifact["bindings"][0]["reference_symbol"], "four");
    let entry = &artifact["entries"][0];
    assert_eq!(entry["symbol"], "total");
    assert!(entry["regions"]["execution"].is_string());
    fs::remove_dir_all(&dir).unwrap();
}
