//! The reference drives inference. An exact refinement alone need
//! not be additive, even for two identical implementations.
use super::{lake, repo, run, scratch};
use serde_json::Value;
use std::{fs, path::Path, process::Command};

#[path = "sampling/crew.rs"]
mod crew;
#[path = "sampling/failure.rs"]
mod failure;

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

// Enumerate the support of a four-draw exposure at each position.
// Native and Wasm runs need not draw the same subpixels.
fn check_pixels(bytes: Vec<u8>) {
    let image = String::from_utf8(bytes).unwrap();
    let mut values = image.split_whitespace();
    for token in ["P2", "8", "8", "1020"] {
        assert_eq!(values.next(), Some(token));
    }
    for row in 0i32..8 {
        for col in 0i32..8 {
            let samples = [0, 1, 2, 3].map(|draw| {
                let x = col * 2 + draw % 2;
                let y = row * 2 + draw / 2;
                if (x - 5).pow(2) + (y - 8).pow(2) <= 16 {
                    224
                } else if (x - 10).pow(2) + (y - 7).pow(2) <= 25 {
                    96
                } else {
                    16
                }
            });
            let pixel: i32 = values.next().unwrap().parse().unwrap();
            let possible = (0..256).any(|bits: usize| {
                (0..4)
                    .map(|i| samples[(bits >> (2 * i)) & 3usize])
                    .sum::<i32>()
                    == pixel
            });
            assert!(possible, "invalid observation at ({col},{row}): {pixel}");
        }
    }
    assert!(values.next().is_none());
}

#[test]
fn each_sampled_pixel_is_a_possible_exposure() {
    let dir = scratch("sampled-image");
    fs::copy(
        repo().join("tests/lean/verification/rays.hl"),
        dir.join("main.hl"),
    )
    .unwrap();
    let (code, out, err) = run(&["build", "main.hl", "-o", "app"], &dir);
    assert_eq!(code, 0, "{out} {err}");
    let native = Command::new(dir.join("app"))
        .current_dir(&dir)
        .output()
        .unwrap();
    assert!(native.status.success());
    check_pixels(native.stdout);
    if ["node", "wasm-ld"]
        .iter()
        .all(|cmd| Command::new(cmd).arg("--version").output().is_ok())
    {
        let (code, out, err) = run(
            &["build", "main.hl", "--target", "wasm32", "-o", "app.wasm"],
            &dir,
        );
        assert_eq!(code, 0, "{out} {err}");
        let wasm = Command::new("node")
            .arg("app.mjs")
            .current_dir(&dir)
            .output()
            .unwrap();
        assert!(wasm.status.success());
        check_pixels(wasm.stdout);
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn package_audit_checks_sampling_records_against_the_compiled_proofs() {
    if lake().is_none() {
        return;
    }
    let dir = scratch("sampling-inventory");
    let src = fs::read_to_string(repo().join("tests/lean/verification/rays.hl")).unwrap();
    let mut manifest = emit(&dir, &src, true, true);
    let audit = |m: &Value, dest: &str, expected: Option<&str>| {
        fs::write(
            dir.join("pkg/MANIFEST.json"),
            serde_json::to_vec_pretty(m).unwrap(),
        )
        .unwrap();
        let (code, out, err) = run(
            &[
                "ingest-lean",
                "--fold-imports",
                "--package",
                "pkg",
                "-o",
                dest,
            ],
            &dir,
        );
        let coverage = dir.join(dest).join("coverage.json");
        if let Some(reason) = expected {
            assert_ne!(code, 0, "{out} {err}");
            assert!(err.contains(reason), "{out} {err}");
            assert!(!coverage.exists());
        } else {
            assert_eq!(code, 0, "{out} {err}");
            let report: Value = serde_json::from_slice(&fs::read(coverage).unwrap()).unwrap();
            assert_eq!(report["package"]["sampling"], m["sampling"]);
            assert!(report["flagged"].as_array().unwrap().is_empty());
        }
    };
    audit(&manifest, "original", None);
    for (dest, pointer, replacement) in [
        (
            "assumptions",
            "/visibility/scene/recording/requires",
            serde_json::json!([]),
        ),
        (
            "geometry",
            "/visibility/scene/objects/0/squared_radius",
            Value::from(15),
        ),
        ("error", "/variance/numerator", Value::from(0)),
    ] {
        let mut altered = manifest.clone();
        *altered["sampling"][0]["output"]
            .pointer_mut(pointer)
            .unwrap() = replacement;
        assert_ne!(altered, manifest);
        audit(&altered, dest, Some("sampling evidence mismatch"));
    }
    let path = dir.join("pkg/Proofs.lean");
    let proof = fs::read_to_string(&path).unwrap();
    let write = |manifest: &mut Value, altered: &str| {
        fs::write(&path, altered).unwrap();
        let digest: String = openssl::sha::sha256(altered.as_bytes())
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        manifest["files"]["Proofs.lean"] = Value::from(digest);
    };
    // The two projected headers still agree and all application proofs
    // check. The label and proof graph have not changed. The imported
    // sweep now emits Q2, whereas the inventory still claims P2.
    assert_eq!(proof.matches("\"P2\"").count(), 2);
    let stale = proof.replace("\"P2\"", "\"Q2\"");
    write(&mut manifest, &stale);
    audit(
        &manifest,
        "stale",
        Some("could not confirm sampling inventory against the imported proofs"),
    );

    // Inline the very same frames proof. The theorem still checks, and
    // the named frames theorem still exists, but that edge has gone.
    let frames = proof
        .lines()
        .find(|line| line.starts_with("  HaleIR.Sampling.Recording.certified c_"))
        .unwrap();
    let altered = proof.replacen(
        "Recording.image c_0_sampling_0_frames ",
        &format!("Recording.image ({frames}) "),
        1,
    );
    assert_ne!(altered, proof);
    write(&mut manifest, &altered);
    audit(
        &manifest,
        "inlined",
        Some("sampling dependency mismatch for c_0_sampling_0_recorded"),
    );
    fs::remove_dir_all(dir).unwrap();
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
    assert_eq!(row["capacity"]["range_ordinal"], 1);
    assert_eq!(row["capacity"]["max_chunk"], i64::MAX / 224);
    let image = &row["output"];
    assert_eq!(image["theorem"], "c_0_sampling_0_output");
    assert_eq!(image["trace"]["theorem"], "c_0_sampling_0_trace");
    assert_eq!(image["trace"]["status"], "conditional");
    assert_eq!(image["frames"]["theorem"], "c_0_sampling_0_frames");
    assert_eq!(image["frames"]["status"], "conditional");
    assert_eq!(image["source"]["status"], "checked");
    assert_eq!(image["source"]["entry"], "sweep_0_0_source");
    assert_eq!(image["source"]["theorem"], "c_0_sampling_0_command");
    assert_eq!(image["source"]["printed_slot"], 2);
    assert_eq!(image["axes"], serde_json::json!([8, 8]));
    assert_eq!(image["draws"], 4);
    let visible = &image["visibility"];
    assert_eq!(visible["theorem"], "c_0_sampling_0_visibility");
    assert_eq!(visible["first"], 49);
    assert_eq!(visible["later"], 61);
    assert_eq!(visible["missed"], 146);
    assert_eq!(visible["overlap"], 20);
    assert_eq!(visible["boundary"], 16);
    assert_eq!(visible["depth"]["theorem"], "c_0_sampling_0_depth");
    assert_eq!(visible["depth"]["gap_upper_bound"], 25);
    let camera = &visible["scene"];
    assert_eq!(camera["theorem"], "c_0_sampling_0_scene");
    assert_eq!(camera["host"]["theorem"], "c_0_sampling_0_marginal");
    assert_eq!(camera["host"]["status"], "conditional");
    assert_eq!(camera["recording"]["theorem"], "c_0_sampling_0_recorded");
    assert_eq!(camera["recording"]["status"], "conditional");
    assert_eq!(camera["slab_half_width"], 5);
    assert_eq!(camera["steps"], serde_json::json!([2, 2]));
    assert_eq!(camera["background"], 16);
    assert_eq!(
        camera["objects"],
        serde_json::json!([
            {"center":[8,5],"squared_radius":16,"closed":true,"value":224,"depth":6},
            {"center":[7,10],"squared_radius":25,"closed":true,"value":96,"depth":17}
        ])
    );
    assert_eq!(image["draws_from_zero_below"], 4);
    assert_eq!(image["variance"]["theorem"], "c_0_sampling_0_error");
    assert_eq!(image["variance"]["numerator"], 67296);
    assert_eq!(image["variance"]["denominator"], 1);
    assert_eq!(
        image["prefix_lines"],
        serde_json::json!(["P2", "8 8", "1020"])
    );
    replay(&dir);

    if let Some(lake) = lake() {
        let proof = fs::read_to_string(dir.join("pkg/Proofs.lean")).unwrap();
        let check = |source: &str, valid: bool| {
            fs::write(dir.join("Changed.lean"), source).unwrap();
            let output = Command::new(&lake)
                .args(["env", "lean", "../Changed.lean"])
                .current_dir(dir.join("pkg"))
                .output()
                .unwrap();
            let log = String::from_utf8_lossy(&output.stdout);
            assert_eq!(output.status.success(), valid, "{log}");
            if !valid {
                assert!(log.contains("error"), "{log}");
            }
        };

        check(include_str!("sampling/marginals.lean"), true);

        // Replay each changed declaration with the exact dependencies
        // from the checked package. First check all unmodified copies so
        // an extraction or import error cannot count as a rejection.
        let block = |start: &str| proof.split("\n\n").find(|s| s.starts_with(start)).unwrap();
        let output = format!(
            "{}\n\n{}",
            block("def sweep_0_0 "),
            block("theorem c_0_sampling_0_output ")
        )
        .replace("sweep_0_0", "probe_sweep");
        let imports = "import Proofs\nopen HaleCore\n";
        let mut original = imports.to_string();
        let mut changes = Vec::new();
        for (declaration, before, after) in [
            (
                block("theorem c_0_sampling_0 :"),
                "⟨0, by decide⟩ :=",
                "⟨1, by decide⟩ :=",
            ),
            (
                output.as_str(),
                "draws := 4\n",
                "draws := 41175768021673107\n",
            ),
            (
                block("theorem c_0_sampling_0_error "),
                "(67296 : Rat)",
                "(67295 : Rat)",
            ),
            (
                block("theorem c_0_sampling_0_visibility "),
                "⟨49,61,146,20,16⟩",
                "⟨49,61,146,19,16⟩",
            ),
            (
                block("theorem c_0_sampling_0_depth "),
                "(25 : Nat) :=",
                "(24 : Nat) :=",
            ),
        ] {
            let copy = declaration.replacen("theorem c_0_sampling_0", "theorem probe", 1);
            assert!(copy.contains(before), "{before}");
            original.push_str(&copy);
            original.push('\n');
            changes.push(format!("{imports}{}", copy.replace(before, after)));
        }
        let scene = format!(
            "{}\n\n{}",
            block("def camera_0_0 "),
            block("theorem c_0_sampling_0_scene ")
        )
        .replace("camera_0_0", "probe_camera")
        .replacen("theorem c_0_sampling_0_scene", "theorem probe_scene", 1);
        original.push_str(&scene);
        // Change a center, exchange the subpixel grid, or put the
        // selected solids into slabs narrower than their radii.
        for (before, after) in [
            ("⟨[8,5],16", "⟨[8,4],16"),
            ("[2,2]", "[1,4]"),
            ("(16), 5⟩", "(16), 4⟩"),
        ] {
            assert!(scene.contains(before), "{before}");
            changes.push(format!("{imports}{}", scene.replace(before, after)));
        }
        check(&original, true);
        for changed in &changes {
            check(changed, false);
        }

        // Changes to the generic semantics require fresh proofs.
        // Stop before the independent geometry corollaries.
        let (prefix, _) = proof.split_once("\ntheorem c_0_sampling_0_depth ").unwrap();
        for (before, after) in [
            (
                "iid p n (fun xs => f (a :: xs))",
                "f (List.replicate (n + 1) a)",
            ),
            ("toString (value p)", "toString (value p + 1)"),
            (
                "if closed then decide (0 ≤ score)",
                "if closed then decide (0 < score)",
            ),
        ] {
            let bad = prefix.replace(before, after);
            assert_ne!(bad, prefix);
            check(&bad, false);
        }
    }
    // Change both functions to elliptical cross sections. Priority
    // and statistical proofs survive without an exact spherical fit.
    let elliptic = src
        .replace("dx * dx + dy * dy", "dx * dx + 2 * (dy * dy)")
        .replace(
            "square(x - 5) + square(y - 8)",
            "square(x - 5) + 2 * square(y - 8)",
        );
    assert_ne!(src, elliptic);
    let m = emit(&dir, &elliptic, true, true);
    let image = &m["sampling"][0]["output"];
    assert_eq!(
        image["visibility"]["scene"]["reason"],
        "no_regular_grid_fit"
    );
    assert_eq!(image["visibility"]["status"], "checked");
    assert_eq!(image["variance"]["status"], "checked");
    replay(&dir);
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
fn camera_substitution_keeps_the_line_and_draw_interface_explicit() {
    let src = fs::read_to_string(repo().join("tests/lean/verification/rays.hl")).unwrap();
    let dir = scratch("camera-agreement");
    let first = emit(&dir, &src, true, true);
    let original = &first["sampling"][0]["output"];
    let changed = src.replace(
        "return total + intensity(x, y, draw);",
        "return intensity(x, y, draw) + total;",
    );
    assert_ne!(src, changed);
    let alternate = emit(&dir, &changed, true, true);
    let other = &alternate["sampling"][0]["output"];
    assert_eq!(
        other["visibility"]["scene"],
        original["visibility"]["scene"]
    );
    assert_eq!(other["prefix_lines"], original["prefix_lines"]);
    assert_eq!(other["draws"], original["draws"]);
    replay(&dir);
    // Both claims and the inferred scene also hold for a different
    // header or number of draws. The agreement theorem needs more.
    for (variant, field) in [
        (
            changed.replace("println(1020);", "println(1021);"),
            "prefix_lines",
        ),
        (changed.replace("for i in 0..4", "for i in 0..3"), "draws"),
    ] {
        let m = emit(&dir, &variant, true, true);
        let output = &m["sampling"][0]["output"];
        assert_eq!(
            output["visibility"]["scene"],
            original["visibility"]["scene"]
        );
        assert_ne!(output[field], original[field]);
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn negative_contributions_and_a_nonleading_running_total() {
    let dir = scratch("signed-readings");
    let m = emit(&dir, RESERVE, true, true);
    assert_eq!(m["sampling"][0]["theorem"], "c_0_sampling_1");
    assert!(m["sampling"][0].get("capacity").is_none());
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

#[test]
fn signed_observations_follow_each_coordinate_of_the_actual_loop() {
    let src = include_str!("../fixtures/demand_thresholds/main.hl");
    let dir = scratch("sampled-thresholds");
    let m = emit(&dir, src, true, true);
    let row = &m["sampling"][0];
    assert_eq!(row["slot"], 1);
    assert_eq!(row["output"]["theorem"], "c_1_sampling_1_output");
    assert_eq!(row["output"]["axes"], serde_json::json!([3]));
    assert_eq!(row["output"]["draws"], 5);
    assert_eq!(row["output"]["draws_from_zero_below"], 7);
    assert_eq!(row["output"]["variance"]["numerator"], 256);
    assert_eq!(row["output"]["variance"]["denominator"], 7);
    let visible = &row["output"]["visibility"];
    assert_eq!(visible["theorem"], "c_1_sampling_1_visibility");
    assert_eq!(visible["first"], 12);
    assert_eq!(visible["later"], 0);
    assert_eq!(visible["missed"], 9);
    assert_eq!(visible["overlap"], 0);
    assert_eq!(visible["boundary"], 3);
    assert_eq!(visible["depth"]["theorem"], "c_1_sampling_1_depth");
    assert_eq!(visible["depth"]["gap_upper_bound"], 5);
    assert_eq!(visible["scene"]["reason"], "no_regular_grid_fit");
    assert_eq!(row["output"]["prefix_lines"], serde_json::json!([]));
    replay(&dir);
    // Signed overflow in a score input prevents the mathematical
    // interpretation. The wrapping signal and image law still hold.
    let overflow = src.replace("demand - 1", "demand + 9223372036854775807");
    assert_ne!(overflow, src);
    let m = emit(&dir, &overflow, true, true);
    let image = &m["sampling"][0]["output"];
    assert_eq!(
        image["visibility"],
        serde_json::json!({"status":"open", "reason":"integer_overflow"})
    );
    assert_eq!(image["variance"]["status"], "checked");
    replay(&dir);
    // Equality is a different comparison. It does not get a margin
    // proof by treating a zero signed score as a closed inequality.
    let equality = src
        .replace("level > demand", "level != demand")
        .replace("demand >= level", "demand == level");
    let m = emit(&dir, &equality, true, true);
    let image = &m["sampling"][0]["output"];
    assert_eq!(
        image["visibility"],
        serde_json::json!({"status":"open", "reason":"unsupported_comparison"})
    );
    assert_eq!(image["variance"]["status"], "checked");
    replay(&dir);
    // A symbolic error identity does not require enumerating a large
    // domain to compute its value.
    let wide = src.replace("next_int(7)", "next_int(1000000)");
    let m = emit(&dir, &wide, true, true);
    assert_eq!(m["sampling"][0]["output"]["variance"]["status"], "symbolic");
    assert_eq!(
        m["sampling"][0]["output"]["visibility"]["reason"],
        "finite_evaluation_budget"
    );
    assert_eq!(
        m["sampling"][0]["output"]["theorem"],
        "c_1_sampling_1_output"
    );
    replay(&dir);
    // Preserve lexical order across the draw even when it is preceded
    // by a local that the remaining assignment uses.
    let early = src
        .replace("let demand =", "let origin = threshold + 1; let demand =")
        .replace("demand - 1", "demand - origin");
    let m = emit(&dir, &early, true, true);
    let command = &m["sampling"][0]["output"]["source"];
    assert_eq!(command["status"], "checked");
    assert_eq!(command["bindings"], 3);
    replay(&dir);

    // An oversized lexical block still has a small closed reduction.
    let locals: String = (0..129).map(|i| format!("let v{i} = {i}; ")).collect();
    let many = src.replace("let demand =", &format!("{locals}let demand ="));
    let m = emit(&dir, &many, true, true);
    let image = &m["sampling"][0]["output"];
    assert_eq!(
        image["source"],
        serde_json::json!({
            "status":"open","reason":"sampled_command_depth"
        })
    );
    assert_eq!(image["frames"]["status"], "conditional");
    assert_eq!(image["variance"]["status"], "checked");
    assert_eq!(image["theorem"], "c_1_sampling_1_output");

    // The same pointwise proofs still hold if the command duplicates
    // a draw, prints a different value, or exceeds its signed capacity.
    let hoist = src
        .replace("let demand = std::rand::next_int(7);", "")
        .replace(
            "for k in",
            "let demand = std::rand::next_int(7);\n        for k in",
        );
    for changed in [
        hoist,
        src.replace("println(total);", "println(total + 1);"),
        src.replace("let mut total = 0;", "let mut total = 1;"),
        src.replace("2 * threshold, total, net", "2 * threshold, total + 1, net"),
        src.replace("next_int(7)", "next_int(0)"),
        src.replace("0..5", "0..1844674407370955162"),
        src.replace(
            "let net = demand - 1;",
            "let net = demand - 1; println(net);",
        ),
    ] {
        assert_ne!(changed, src);
        let m = emit(&dir, &changed, true, true);
        let row = &m["sampling"][0];
        assert_eq!(row["capacity"]["theorem"], "c_1_sampling_1_capacity");
        assert!(row.get("output").is_none(), "{changed} {row}");
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn constant_ranges_can_reduce_during_replay() {
    let dir = scratch("zero-signal");
    let src = include_str!("../fixtures/zero_signal/main.hl");
    let m = emit(&dir, src, true, true);
    let bound = &m["sampling"][0]["capacity"];
    assert_eq!(bound["minimum"], 0);
    assert_eq!(bound["maximum"], 0);
    assert_eq!(bound["max_chunk"], u64::MAX);
    replay(&dir);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn the_range_must_bound_the_actual_contribution() {
    let source = include_str!("../fixtures/corrections/main.hl");
    let dir = scratch("sample-capacity");
    let m = emit(&dir, source, true, true);
    let row = &m["sampling"][0];
    assert_eq!(row["slot"], 1);
    let bound = &row["capacity"];
    assert_eq!(bound["theorem"], "c_1_sampling_1_capacity");
    assert_eq!(bound["range_ordinal"], 0);
    assert_eq!(bound["minimum"], -2);
    assert_eq!(bound["maximum"], 3);
    assert_eq!(bound["max_chunk"], i64::MAX / 3);
    replay(&dir);
    if let Some(lake) = lake() {
        // Even with valid pointwise laws, the kernel must refuse one
        // more contribution than the signed endpoint allows.
        let proof = fs::read_to_string(dir.join("pkg/Proofs.lean")).unwrap();
        let bad = proof.replace(&(i64::MAX / 3).to_string(), &(i64::MAX / 3 + 1).to_string());
        assert_ne!(bad, proof);
        fs::write(dir.join("TooLong.lean"), bad).unwrap();
        let output = Command::new(lake)
            .args(["env", "lean", "../TooLong.lean"])
            .current_dir(dir.join("pkg"))
            .output()
            .unwrap();
        let log = String::from_utf8_lossy(&output.stdout);
        assert!(!output.status.success() && log.contains("false"), "{log}");
    }
    // A compound guard projects to Boolean IR but its independent
    // range theorem uses propositions.
    let guarded = source
        .replace("sensor > center", "sensor > center && sensor != 100")
        .replace(
            "r <= p { return a - 2; }",
            "r > p && r != 100 { return a + 3; }",
        )
        .replace("\n    return a + 3;", "\n    return a - 2;");
    let m = emit(&dir, &guarded, true, true);
    assert_eq!(m["sampling"][0]["capacity"]["max_chunk"], i64::MAX / 3);
    replay(&dir);
    // A failed bound must leave the independent fold law available.
    let bad = source.replace("result <= 3", "result <= 2");
    let m = emit(&dir, &bad, true, false);
    assert_eq!(m["not_emitted"][0]["verdict"], "violated");
    assert_eq!(m["sampling"][0]["theorem"], "c_1_sampling_1");
    assert!(m["sampling"][0].get("capacity").is_none());

    // An equal range on an unrelated implementation cannot become
    // evidence for this one. Both declared claims still hold.
    let unrelated = source.replace("group corrections = { correction };",
        "fn other(x: Int, y: Int) -> Int { if x >= y { return 3; } return -2; }\ngroup corrections = { other };");
    let m = emit(&dir, &unrelated, true, true);
    assert_eq!(m["sampling"][0]["theorem"], "c_1_sampling_1");
    assert!(m["sampling"][0].get("capacity").is_none());
    fs::remove_dir_all(dir).unwrap();
}
