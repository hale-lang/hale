use super::{fixture, fs, lake, manifest, repo, run, scratch};
use serde_json::{json, Value};
use std::path::Path;

fn package(dir: &Path, derive: bool) -> Value {
    let mut args = vec!["verify", "main.hl", "--lean", "pkg"];
    if derive {
        args.push("--lean-derive");
    }
    let (code, out, err) = run(&args, dir);
    assert_eq!(code, 0, "{out} {err}");
    manifest(dir)
}

#[test]
fn dispatch_carries_the_actual_rounded_words_and_failure_path() {
    let dir = fixture("accelerated_layer.hl", "device-route");
    fs::copy(
        repo().join("tests/lean/verification/rounded_layer.hl"),
        dir.join("rounded_layer.hl"),
    )
    .unwrap();
    let m = package(&dir, true);
    let t = &m["external_transfers"][0];
    let d = &t["dispatches"][0];
    let id = t["function"].as_u64().unwrap();
    let (owner, external) = (&d["owner"], &d["external"]);
    let root = format!("dispatch_{owner}_{external}_{id}");
    assert_eq!(m["term_proofs"], json!([0, 1]));
    assert_eq!(d["theorem"], root);
    assert_eq!(d["status"], "conditional");
    assert_eq!(d["handle"], 3);
    assert_eq!(d["reads"], json!([[0, 0], [1, 0], [1, 1]]));
    assert_eq!(d["success_status"], 0);
    assert_eq!(
        d["repeat_inputs_requires"][2],
        "writes_only_output_words_at_every_reachable_heap"
    );
    assert_eq!(d["trajectory"], format!("trajectory_{id}"));
    assert_eq!(d["calls"], format!("buffer_calls_{id}"));
    assert_eq!(d["success_requires"][2], "signed_error_per_observed_word");
    assert_eq!(d["recovery_requires"][2], "writes_only_output_words");
    assert_eq!(t["components"][0]["error"], json!([-2032, 2048]));
    assert_eq!(t["components"][1]["error"], json!([-4064, 4096]));
    assert_eq!(t["complete"], true);
    if let Some(lake) = lake() {
        let pkg = dir.join("pkg");
        let audit = |out: &str| {
            run(
                &[
                    "ingest-lean",
                    "--fold-imports",
                    "--package",
                    "pkg",
                    "-o",
                    out,
                ],
                &dir,
            )
        };
        let (code, out, err) = audit("good");
        assert_eq!(code, 0, "{out} {err}");
        let coverage: Value =
            serde_json::from_slice(&fs::read(dir.join("good/coverage.json")).unwrap()).unwrap();
        assert_eq!(coverage["package"]["external_transfers"][0], *t);
        assert_eq!(coverage["package"]["linked_claims"], 0);
        // Check a missing target and a genuine typed edge substituted for
        // the foreign call. Keeping both edges selected is insufficient.
        let lean = fs::read_to_string(pkg.join("Proofs.lean")).unwrap();
        let start = lean.find(&format!("theorem {root} :")).unwrap();
        let block = lean[start..]
            .split_once("\ntheorem c_")
            .unwrap()
            .0
            .replace(&root, "candidate");
        for forged in [99999, id] {
            let wrong = block.replace(
                &format!("⟨{owner}, {external}, {id},"),
                &format!("⟨{owner}, {forged}, {id},"),
            );
            assert_ne!(wrong, block);
            fs::write(
                dir.join("Wrong.lean"),
                format!("import Proofs\nset_option maxHeartbeats 4000000 in\n{wrong}\n"),
            )
            .unwrap();
            let r = std::process::Command::new(&lake)
                .args(["env", "lean", "../Wrong.lean"])
                .current_dir(&pkg)
                .output()
                .unwrap();
            let log = String::from_utf8_lossy(&r.stdout);
            assert!(!r.status.success() && log.contains("decide"), "{log}");
        }

        let mut changed = m.clone();
        changed["external_transfers"][0]["dispatches"][0]["success_status"] = json!(1);
        let mut swapped = m.clone();
        swapped["buffers"][0]["reads"] = json!([[0, 0], [1, 1], [1, 0]]);
        swapped["external_transfers"][0]["dispatches"][0]["reads"] =
            json!([[0, 0], [1, 1], [1, 0]]);
        let mut missing = m.clone();
        missing["external_transfers"][0]["dispatches"][0]["recovery_requires"] = json!([]);
        let mut once = m.clone();
        once["external_transfers"][0]["dispatches"][0]["repeat_inputs_requires"] =
            d["preservation_requires"].clone();
        for (name, draft, reason) in [
            ("once", once, "invalid dispatch record"),
            ("changed", changed, "confirm component coverage"),
            ("swapped", swapped, "confirm component coverage"),
            ("missing", missing, "invalid dispatch record"),
        ] {
            fs::write(
                pkg.join("MANIFEST.json"),
                serde_json::to_vec(&draft).unwrap(),
            )
            .unwrap();
            let (code, out, err) = audit(name);
            assert!(code != 0 && err.contains(reason), "{name} {out} {err}");
            assert!(!dir.join(name).join("coverage.json").exists());
        }
    }
    let plain = package(&dir, false);
    assert_eq!(plain["term_proofs"], m["term_proofs"]);
    assert_eq!(
        plain["external_transfers"][0]["trajectory"],
        t["trajectory"]
    );
    assert!(plain["external_transfers"][0].get("dispatches").is_none());
    assert!(!fs::read_to_string(dir.join("pkg/Proofs.lean"))
        .unwrap()
        .contains("structure Dispatched"));
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn an_unrelated_nonzero_protocol_preserves_separate_evidence() {
    let dir = scratch("device-sensors");
    let src = include_str!("../../../../../tests/lean/verification/sensor_fallback.hl");
    let emit = |text: &str| {
        fs::write(dir.join("main.hl"), text).unwrap();
        package(&dir, true)
    };
    let m = emit(src);
    let t = &m["external_transfers"][0];
    let d = &t["dispatches"][0];
    assert_eq!(d["success_status"], 7);
    assert_eq!(d["reads"], json!([[0, 0]]));
    assert_eq!(d["calls"], m["buffers"][0]["execution"]["theorem"]);
    if lake().is_some() {
        let (code, out, err) = run(
            &["verify", "main.hl", "--check-lean", "pkg", "--lean-derive"],
            &dir,
        );
        assert_eq!(code, 0, "{out} {err}");
    }
    // The protocol and second output remain usable when the return
    // expression no longer identifies a unique first reference.
    let conflict = emit(&src.replace(
        "return (x - dst[0])",
        "return 0 * ((data & 252) - dst[0]) + (x - dst[0])",
    ));
    let partial = &conflict["external_transfers"][0];
    assert_eq!(conflict["term_proofs"], m["term_proofs"]);
    assert_eq!(partial["dispatches"], t["dispatches"]);
    assert_eq!(partial["complete"], false);
    assert_eq!(partial["unresolved_slots"], json!([0]));
    assert_eq!(partial["components"], json!([t["components"][1]]));
    for bad in [
        src.replace("!= 7", "== 7"),
        src.replace("return reply;", "return reply + 1;"),
        src.replace("meter(key, xs[0])", "meter(xs[0], key)"),
        src.replace("sample(xs, dst);", "sample(xs, dst); sample(xs, dst);"),
        src.replace(
            "@ffi(\"c\") fn meter(key: Int, value: Int) -> Int;",
            "fn meter(key: Int, value: Int) -> Int { return key + value; }",
        ),
    ] {
        assert_ne!(src, bad);
        let alt = emit(&bad);
        let row = &alt["external_transfers"][0];
        assert!(row.get("dispatches").is_none(), "{bad}");
        assert_eq!(row["trajectory"], t["trajectory"]);
        assert_eq!(alt["term_proofs"], m["term_proofs"]);
        assert_eq!(row["components"], t["components"]);
    }
    fs::remove_dir_all(dir).unwrap();
}

// The stub validates the ABI arguments but writes nothing. A successful
// status alone really does leave stale output visible. Failure must run the
// ordinary fallback, and the original failure status must remain observable.
#[test]
fn host_status_controls_the_native_fallback() {
    let dir = fixture("accelerated_layer.hl", "device-ffi");
    fs::copy(
        repo().join("tests/lean/verification/rounded_layer.hl"),
        dir.join("rounded_layer.hl"),
    )
    .unwrap();
    let path = dir.join("main.hl");
    let main = fs::read_to_string(&path).unwrap();
    let (setup, _) = main.split_once("    std::test::assert(").unwrap();
    let calls = r#"    std::test::assert(dispatch([0], weights, dst, 42) == 0, "success status");
    std::test::assert(dst[1] == 0 && dst[3] == 0, "no automatic writes on success");
    std::test::assert(dispatch([0], weights, dst, 17) == -6, "original failure status");
    std::test::assert(dst[1] == 61440 && dst[3] == 57344, "recovery overwrites destinations");
    std::test::assert(dst[0] == 5 && dst[2] == 7 && dst[4] == 11, "frame");
    std::test::assert(weights[0] == 67372036 && weights[1] == 134744072, "live inputs");
}"#;
    fs::write(path, format!("{setup}{calls}\n")).unwrap();
    fs::write(
        dir.join("glue.c"),
        r#"#include <stdint.h>
int64_t run_layer(int64_t handle, int64_t data, int64_t first, int64_t second) {
    if (data != 0 || first != 67372036 || second != 134744072) return -99;
    return handle == 42 ? 0 : -6;
}
"#,
    )
    .unwrap();
    let (code, out, err) = run(&["run", "--csrc", "glue.c", "main.hl"], &dir);
    assert_eq!(code, 0, "{out} {err}");
    fs::remove_dir_all(dir).unwrap();
}
