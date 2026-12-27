//! Milestone 3 target-independent compression verification:
//! RFC 1951 packed/computed tables, bounded sliding-window invariants,
//! single-pass online Adler-32 frame decoding, multi-distance periodic
//! overlapping copies, unrelated domains, negative mutations, and audits.
use super::{check, deflate_entry, deflate_library, fs, lake, repo, run, scratch, Command, Path};
use serde_json::{json, Value};

#[path = "compression_m3/octet_writer.rs"]
mod octet_writer;
#[path = "compression_m3/traversal.rs"]
mod traversal;

fn project(dir: &Path, src: &str, derive: bool, count: usize, proved: &[usize]) -> Value {
    fs::write(dir.join("main.hl"), src).unwrap();
    project_entry(dir, "main.hl", derive, count, proved)
}

fn project_entry(dir: &Path, entry: &str, derive: bool, count: usize, proved: &[usize]) -> Value {
    let mut args = vec!["verify", entry, "--lean", "pkg"];
    if derive {
        args.push("--lean-derive");
    }
    let (status, out, err) = run(&args, dir);
    assert_eq!(status, i32::from(proved.len() != count), "{out} {err}");
    let m: Value =
        serde_json::from_slice(&fs::read(dir.join("pkg/MANIFEST.json")).unwrap()).unwrap();
    assert_eq!(
        m.get("term_proofs").cloned().unwrap_or(json!([])),
        json!(proved)
    );
    assert_eq!(
        m["not_emitted"].as_array().map_or(0, Vec::len),
        count - proved.len()
    );
    m
}

fn copy_deflate(dir: &Path) {
    let base = repo().join("tests/lean/verification/deflate");
    let dst = dir.join("deflate");
    if !dst.exists() {
        fs::create_dir(&dst).unwrap();
    }
    for entry in fs::read_dir(base).unwrap() {
        let file = entry.unwrap();
        fs::copy(file.path(), dst.join(file.file_name())).unwrap();
    }
}

fn audit_clean(dir: &Path, pkg_name: &str, out_name: &str, expected_claims: u64) {
    audit_coverage(dir, pkg_name, out_name, expected_claims, &[]);
}

fn audit_coverage(dir: &Path, pkg_name: &str, out_name: &str, expected_claims: u64, open: &[u32]) {
    if lake().is_none() {
        return;
    }
    let out_dir = dir.join(out_name);
    if out_dir.exists() {
        fs::remove_dir_all(&out_dir).unwrap();
    }
    let (code, out, err) = run(
        &[
            "ingest-lean",
            "--fold-imports",
            "--package",
            pkg_name,
            "-o",
            out_name,
        ],
        dir,
    );
    assert_eq!(code, 0, "{out} {err}");
    assert!(out.contains("0 flagged"), "audit flagged items: {out}");
    let cov: Value =
        serde_json::from_slice(&fs::read(out_dir.join("coverage.json")).unwrap()).unwrap();
    assert_eq!(cov["package"]["open_ordinals"], json!(open));
    assert_eq!(cov["package"]["claims"], expected_claims);
    assert_eq!(
        cov["package"]["model_theorems"],
        expected_claims - open.len() as u64
    );
}

#[test]
fn rfc_tables_match_explicit_specification_and_packed_lookups_on_both_targets() {
    let dir = scratch("m3-rfc-tables");
    let src = format!("{}\n{}", deflate_library(), deflate_entry("rfc_tables"));
    let all = [0, 1, 2, 3, 4, 5, 6];
    project(&dir, &src, false, 7, &all);
    let proof = check(&dir, &src);
    assert!(proof.contains("theorem c_6_projection"));
    audit_clean(&dir, "pkg", "audit", 7);

    let (code, out, err) = run(&["run", "--lean-derive", "main.hl"], &dir);
    assert_eq!(code, 0, "{out} {err}");

    let (w_code, w_out, w_err) = run(
        &[
            "verify",
            "main.hl",
            "--target",
            "wasm32",
            "--lean",
            "pkg-wasm",
            "--lean-derive",
        ],
        &dir,
    );
    assert_eq!(w_code, 0, "{w_out} {w_err}");
    let wasm_manifest: Value =
        serde_json::from_slice(&fs::read(dir.join("pkg-wasm/MANIFEST.json")).unwrap()).unwrap();
    assert_eq!(wasm_manifest["term_proofs"], json!(all));

    if let Some(lake) = lake() {
        let tampered = proof.replacen("rfl", "exact False.elim ?_", 1);
        assert_ne!(tampered, proof);
        fs::write(dir.join("Tampered.lean"), tampered).unwrap();
        let res = Command::new(lake)
            .current_dir(dir.join("pkg"))
            .args(["env", "lean", "../Tampered.lean"])
            .output()
            .unwrap();
        assert!(!res.status.success(), "forged table proof replayed");
    }

    // Mutations across length base/extra/mask, reserved codes, and distance base/extra/mask.
    for (from, to, lost) in [
        ("if c == 265 { return 1114123; }", "if c == 265 { return 1114124; }", &[1usize][..]),
        ("if c == 265 { return 1114123; }", "if c == 265 { return 3276811; }", &[0, 2][..]),
        ("if c == 285 { 0 }", "if c == 285 { 5 }", &[0, 2][..]),
        (
            "if c >= 30 { return 0; }\n    if c < 16 {",
            "if c >= 31 { return 0; }\n    if c < 16 {",
            &[3, 4, 5][..],
        ),
        ("if (e & 8) == 0 { 1 } else { 256 }", "if (e & 8) == 0 { 1 } else { 128 }", &[6][..]),
    ] {
        let bad = src.replacen(from, to, 1);
        assert_ne!(bad, src, "{from}");
        let kept: Vec<usize> = all
            .iter()
            .copied()
            .filter(|i| !lost.contains(i))
            .collect();
        let m = project(&dir, &bad, true, 7, &kept);
        assert!(
            m["not_emitted"]
                .as_array()
                .unwrap()
                .iter()
                .all(|r| matches!(r["verdict"].as_str(), Some("violated" | "uncertified"))),
            "{from}: {m}"
        );
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn sliding_window_and_single_pass_decoder_preserve_bounds_and_malformed_precedence() {
    let dir = scratch("m3-sliding-window");
    copy_deflate(&dir);
    let src =
        fs::read_to_string(repo().join("tests/lean/verification/sliding_window.hl")).unwrap();
    let all: Vec<usize> = (0..20).collect();

    // Without `--lean-derive`, multi-helper folds and backward synthesis remain gated.
    fs::write(dir.join("main.hl"), &src).unwrap();
    let (plain_code, _, _) = run(&["verify", "main.hl", "--lean", "plain"], &dir);
    assert_eq!(plain_code, 1);

    let proof = check(&dir, &src);
    assert!(proof.contains("namespace Cut_fold_"));
    assert!(proof.contains("theorem c_0_capacity_bytes"));
    // The retained prefix is bounded even when its unmasked words
    // cannot be stored as bytes without a separate premise.
    assert!(proof.contains("theorem c_1_capacity :"));
    assert!(proof.contains("theorem c_1_capacity_buffer :"));
    assert!(!proof.contains("theorem c_1_capacity_bytes :"));
    assert!(proof.contains("theorem c_5_capacity_bytes"));
    // The one-pass member bounds the two-pass reference. Raw literal
    // operands are words, so this bound alone cannot justify byte stores.
    assert!(proof.contains("theorem c_14_capacity :"));
    assert!(proof.contains("theorem c_14_capacity_buffer :"));
    assert!(!proof.contains("theorem c_14_capacity_bytes :"));
    // Both ordinary stream and fused checksum decoder carry the same
    // negotiated window into every reachable recursive call.
    for ordinal in [9, 14] {
        let row = proof.lines().find(|l| l.starts_with(&format!("theorem c_{ordinal}_projection "))).unwrap();
        assert!(row.contains("Makes source (.call"));
        assert!(row.contains("y3 = x2 ∧ (x2 = (0#64) → y2 ="));
        assert!(row.contains("historySpan_") && row.contains(" y2 ≤ x2.toNat"));
    }
    // Before clipping, a malformed frame can emit a prefix. The
    // individual words fit independently of any caller-supplied size.
    assert!(proof.contains("theorem c_15_word_fit"));
    assert!(proof.contains("theorem c_15_traversal_bound"));
    assert!(proof.contains("span y ≤ preparedSpan x0"));
    assert!(!proof.contains("theorem c_15_capacity"));
    assert!(proof.contains("theorem c_18_capacity_bytes"));
    assert!(proof.contains("theorem c_19_capacity_bytes"));
    // A body, including an empty body, requires one flag and the
    // complete four-byte trailer even with arbitrary parser registers.
    assert!(proof.contains("theorem c_16_payload_size"));
    assert!(proof.contains("theorem c_16_payload_slice"));
    assert!(proof.contains("inputSpan ys + 5 ≤ inputSpan x0"));
    audit_clean(&dir, "pkg", "audit", 20);

    let (run_code, run_out, run_err) = run(&["run", "--lean-derive", "main.hl"], &dir);
    assert_eq!(run_code, 0, "{run_out} {run_err}");

    let (w_code, w_out, w_err) = run(
        &[
            "verify",
            "main.hl",
            "--target",
            "wasm32",
            "--lean",
            "pkg-wasm",
            "--lean-derive",
        ],
        &dir,
    );
    assert_eq!(w_code, 0, "{w_out} {w_err}");
    let m: Value =
        serde_json::from_slice(&fs::read(dir.join("pkg-wasm/MANIFEST.json")).unwrap()).unwrap();
    assert_eq!(m["term_proofs"], json!(all));
    let outcomes = m["structural_projections"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["ordinal"] == 15)
        .unwrap();
    assert_eq!(outcomes["word_fit"]["theorem"], "c_15_word_fit");
    assert_eq!(outcomes["word_fit"]["scope"], "model");
    for ord in [0u64, 3, 5, 17, 18, 19] {
        let row = m["sequence_bounds"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["ordinal"] == ord)
            .unwrap();
        assert_eq!(
            row["word_fit"]["theorem"],
            format!("c_{ord}_capacity_bytes")
        );
    }

    if let Some(lake) = lake() {
        let step_line = proof
            .lines()
            .find(|l| l.starts_with("theorem step_rule "))
            .unwrap();
        let (lhs, _) = step_line.split_once(" = ").unwrap();
        let rhs_var = lhs.split_whitespace().nth(2).unwrap().trim_start_matches('(');
        let forged = format!("{lhs} = {rhs_var} := by");
        assert_ne!(forged, step_line);
        fs::write(dir.join("ForgedFold.lean"), proof.replacen(step_line, &forged, 1)).unwrap();
        let res = Command::new(lake)
            .current_dir(dir.join("pkg"))
            .args(["env", "lean", "../ForgedFold.lean"])
            .output()
            .unwrap();
        assert!(!res.status.success(), "forged fold step replayed");
    }

    let keep_except = |drop: &[usize]| -> Vec<usize> {
        all.iter()
            .copied()
            .filter(|i| !drop.contains(i))
            .collect()
    };

    // 1. Off-by-one window retention (`w - 2 == 0`).
    let off_by_one = src.replacen("if w - 1 == 0 {", "if w - 2 == 0 {", 1);
    assert_ne!(off_by_one, src);
    project(
        &dir,
        &off_by_one,
        true,
        20,
        &keep_except(&[1, 4, 5, 6, 7, 9, 14, 18, 19]),
    );

    // 2. Widening negotiated window check (`d >= window` rejects valid boundary copies).
    let narrow_win = src.replacen("if d > window {", "if d >= window {", 1);
    assert_ne!(narrow_win, src);
    let m_narrow = project(&dir, &narrow_win, true, 20, &keep_except(&[3, 5]));
    assert_eq!(m_narrow["not_emitted"][0]["verdict"], "violated");

    // 3. Swapping Distance vs Full precedence in single-pass checked decoder.
    let bad_prec = src.replacen(
        "                        aStep(a, x),\n                        bStep(b, a, x),\n                    ),\n                ),\n            }\n        },\n        Action::Copy(d, t) -> if d > window {\n            Output { node: ResultCode::Distance }",
        "                        aStep(a, x),\n                        bStep(b, a, x),\n                    ),\n                ),\n            }\n        },\n        Action::Copy(d, t) -> if room == 0 {\n            Output { node: ResultCode::Full }\n        } else if d > window {\n            Output { node: ResultCode::Distance }",
        1,
    );
    assert_ne!(bad_prec, src);
    let m_prec = project(&dir, &bad_prec, true, 20, &keep_except(&[12, 13, 14, 18, 19]));
    assert!(
        m_prec["not_emitted"]
            .as_array()
            .unwrap()
            .iter()
            .all(|r| matches!(r["verdict"].as_str(), Some("violated" | "uncertified"))),
        "{m_prec}"
    );

    // 4. Corrupting online Adler-32 seed in `checkedWindowed`.
    let bad_adler = src.replacen(
        "streamCheckedWindow(s, n, Octets { node: Item::End }, window, w, 1, 0)",
        "streamCheckedWindow(s, n, Octets { node: Item::End }, window, w, 0, 0)",
        1,
    );
    assert_ne!(bad_adler, src);
    let m_adler = project(&dir, &bad_adler, true, 20, &keep_except(&[13, 14, 18, 19]));
    assert_eq!(m_adler["not_emitted"][0]["verdict"], "violated");

    // 5. Widening byte mask on `windowBytes` drops `c_0_capacity_bytes` (`word_fit`).
    let wide_byte = src
        .replacen("Item::More(x & 255, windowBytes", "Item::More(x & 511, windowBytes", 1)
        .replacen("limitOctets(octets(h), w)", "limitOctets(wideOctets(h), w)", 1)
        .replacen(
            "fn windowBytesSpec(",
            "fn wideOctets(h: Octets) -> Octets {\n    return match h.node {\n        Item::End -> Octets { node: Item::End },\n        Item::More(x, t) -> put(x & 511, wideOctets(t)),\n    };\n}\nfn windowBytesSpec(",
            1,
        );
    let m_wide = project(&dir, &wide_byte, true, 20, &all);
    let row0 = m_wide["sequence_bounds"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["ordinal"] == 0)
        .unwrap();
    assert!(
        row0.get("word_fit").is_none(),
        "9-bit window cells must not receive 1-byte word_fit: {row0}"
    );

    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn unbounded_sensor_output_checks_every_member_and_excludes_alarm_codes() {
    let dir = scratch("unbounded-sensor-range");
    // The recursive field comes first. Its trailing sample is a byte
    // even if an unrestricted alarm code terminates the sequence.
    let src = r#"
type Samples { node: Tick = Tick::Idle; }
type Tick = enum { Idle, Alarm(Int), Next(Samples, Int) };

fn calibrate(xs: Samples, offset: Int) -> Samples {
    return match xs.node {
        Tick::Idle -> Samples { node: Tick::Idle },
        Tick::Alarm(code) -> Samples { node: Tick::Alarm(code) },
        Tick::Next(t, x) -> Samples { node: Tick::Next(calibrate(t, offset), (x + offset) & 255) },
    };
}
fn scaled(x: Int, offset: Int) -> Int { return (x + offset) & 255; }
fn convert(xs: Samples, offset: Int) -> Samples {
    return match xs.node {
        Tick::Idle -> Samples { node: Tick::Idle },
        Tick::Alarm(code) -> Samples { node: Tick::Alarm(code) },
        Tick::Next(t, x) -> Samples { node: Tick::Next(convert(t, offset), scaled(x, offset)) },
    };
}
fn display(xs: Samples, offset: Int) -> Samples { return calibrate(xs, offset); }
group displays = { display, convert };
claims { adjusted: require refines(all displays, calibrate); }
fn main() {}
"#;
    let plain = project(&dir, src, false, 1, &[0]);
    assert!(plain["structural_projections"][0].get("word_fit").is_none());
    let m = project(&dir, src, true, 1, &[0]);
    assert!(m["sequence_bounds"].as_array().is_none_or(Vec::is_empty));
    let fit = &m["structural_projections"][0]["word_fit"];
    assert_eq!(fit["theorem"], "c_0_word_fit");
    assert_eq!(fit["members"].as_array().unwrap().len(), 2);
    assert_eq!(fit["arguments"], 2);
    audit_clean(&dir, "pkg", "audit", 1);
    if lake().is_some() {
        let mut partial = m.clone();
        partial["structural_projections"][0]["word_fit"]["members"]
            .as_array_mut()
            .unwrap()
            .pop();
        fs::write(dir.join("pkg/MANIFEST.json"), partial.to_string()).unwrap();
        let (status, out, err) = run(
            &[
                "ingest-lean",
                "--fold-imports",
                "--package",
                "pkg",
                "-o",
                "partial",
            ],
            &dir,
        );
        assert_ne!(status, 0);
        assert!(
            format!("{out} {err}").contains("dependency mismatch"),
            "{out} {err}"
        );
        // A weaker theorem still compiles and has the same dependencies.
        // The independently reconstructed type must reject the premise.
        let path = dir.join("pkg/Proofs.lean");
        let proof = fs::read_to_string(&path).unwrap();
        let changed = proof.replace(
            "theorem c_0_word_fit (x0 : D0) (x1 : BitVec 64) :",
            "theorem c_0_word_fit (x0 : D0) (x1 : BitVec 64) (_ : x1 = 0) :",
        );
        assert_ne!(proof, changed);
        let mut forged = m.clone();
        let digest: String = openssl::sha::sha256(changed.as_bytes())
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        forged["files"]["Proofs.lean"] = json!(digest);
        fs::write(path, changed).unwrap();
        fs::write(dir.join("pkg/MANIFEST.json"), forged.to_string()).unwrap();
        let (status, out, err) = run(
            &[
                "ingest-lean",
                "--fold-imports",
                "--package",
                "pkg",
                "-o",
                "weaker",
            ],
            &dir,
        );
        assert_ne!(status, 0);
        assert!(
            format!("{out} {err}").contains("could not confirm capacity"),
            "{out} {err}"
        );
        for name in ["partial", "weaker"] {
            assert!(!dir.join(name).join("coverage.json").exists());
        }
    }
    // Agreement survives wider words and raw inputs. For example,
    // an offset of zero and a sample of 256 now return 256.
    for change in ["& 511", ""] {
        let wide = project(&dir, &src.replace("& 255", change), true, 1, &[0]);
        assert!(wide["structural_projections"][0].get("word_fit").is_none());
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn periodic_overlapping_codec_verifies_multi_stage_matches_and_round_trips() {
    let dir = scratch("m3-overlap-codec");
    copy_deflate(&dir);
    let src =
        fs::read_to_string(repo().join("tests/lean/verification/overlap_codec.hl")).unwrap();
    let all: Vec<usize> = (0..20).collect();
    let keep_except = |drop: &[usize]| -> Vec<usize> {
        all.iter()
            .copied()
            .filter(|i| !drop.contains(i))
            .collect()
    };

    let proof = check(&dir, &src);
    assert!(proof.contains("theorem c_18_capacity_bytes"));
    assert!(proof.contains("theorem c_19_capacity_bytes"));
    audit_clean(&dir, "pkg", "audit", 20);

    let (w_code, w_out, w_err) = run(
        &[
            "verify",
            "main.hl",
            "--target",
            "wasm32",
            "--lean",
            "pkg-wasm",
            "--lean-derive",
        ],
        &dir,
    );
    assert_eq!(w_code, 0, "{w_out} {w_err}");
    let m: Value =
        serde_json::from_slice(&fs::read(dir.join("pkg-wasm/MANIFEST.json")).unwrap()).unwrap();
    assert_eq!(m["term_proofs"], json!(all));
    for ord in [17u64, 18, 19] {
        let row = m["sequence_bounds"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["ordinal"] == ord)
            .unwrap();
        assert_eq!(
            row["word_fit"]["theorem"],
            format!("c_{ord}_capacity_bytes")
        );
    }

    let (run_code, run_out, run_err) = run(&["run", "--lean-derive", "main.hl"], &dir);
    assert_eq!(run_code, 0, "{run_out} {run_err}");

    // Negative mutations on periodic distance-2 overlap, extra length bit,
    // extra distance bit, and coalescer state transitions.
    for (from, to, missing, bad_ord, expected_verdict) in [
        (
            "copies(4, 2,",
            "copies(4, 1,",
            &[10usize, 11, 18, 19][..],
            11u64,
            "violated",
        ),
        (
            "seven(9, bit(0,",
            "seven(9, bit(1,",
            &[10, 18, 19][..],
            10,
            "uncertified",
        ),
        (
            "seven(4, bit(0, bit(0, bit(1, bit(0, bit(0, bit(0,",
            "seven(4, bit(0, bit(0, bit(1, bit(0, bit(0, bit(1,",
            &[10, 18, 19][..],
            10,
            "uncertified",
        ),
        (
            "MatchBatch::PeriodTwoSix(a, b, t)",
            "MatchBatch::PeriodTwoSix(b, a, t)",
            &[7, 8, 11, 18, 19][..],
            7,
            "violated",
        ),
    ] {
        let bad = src.replacen(from, to, 1);
        assert_ne!(bad, src, "{from}");
        let m_bad = project(&dir, &bad, true, 20, &keep_except(missing));
        assert!(
            m_bad["not_emitted"]
                .as_array()
                .unwrap()
                .iter()
                .any(|r| r["ordinal"] == bad_ord && r["verdict"] == expected_verdict),
            "{from}: {m_bad}"
        );
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn unrelated_ring_telemetry_and_packet_bursts_check_new_rules_and_reject_forgeries() {
    let dir = scratch("m3-unrelated");

    // 1. Multi-stage framed packet bursts (4 sequential emission stages).
    let bursts =
        fs::read_to_string(repo().join("tests/lean/verification/packet_bursts.hl")).unwrap();
    let burst_proof = check(&dir, &bursts);
    assert!(
        burst_proof.contains("private theorem stage_"),
        "expected staged lemma emission: {burst_proof}"
    );
    assert!(
        burst_proof.matches("(stage_").count() >= 7,
        "expected >=4 chained stage applications on TriadFrame: {burst_proof}"
    );
    if let Some(lake) = lake() {
        let c3_arm = burst_proof
            .lines()
            .find(|l| l.trim_start().starts_with("| c3 ") && l.contains("=> exact (stage_"))
            .unwrap();
        assert_eq!(
            c3_arm.matches("(stage_").count(),
            4,
            "expected 4 chained stage applications on TriadFrame: {c3_arm}"
        );
        let first_stage = c3_arm
            .split("(stage_")
            .nth(1)
            .unwrap()
            .split_whitespace()
            .next()
            .unwrap();
        let last_stage = c3_arm
            .split("(stage_")
            .nth(4)
            .unwrap()
            .split_whitespace()
            .next()
            .unwrap();
        let tampered = burst_proof.replacen(
            &format!("(stage_{first_stage} "),
            &format!("(stage_{last_stage} "),
            1,
        );
        assert_ne!(tampered, burst_proof);
        fs::write(dir.join("TamperedStage.lean"), tampered).unwrap();
        let res = Command::new(lake)
            .current_dir(dir.join("pkg"))
            .args(["env", "lean", "../TamperedStage.lean"])
            .output()
            .unwrap();
        assert!(!res.status.success(), "mismatched stage application replayed");
    }
    audit_clean(&dir, "pkg", "audit-bursts", 1);
    let (b_code, b_out, b_err) = run(&["run", "main.hl"], &dir);
    assert_eq!(b_code, 0, "{b_out} {b_err}");

    let bad_nibble = bursts.replacen("emitCell(x & 15, rest)", "emitCell(x & 31, rest)", 1);
    project(&dir, &bad_nibble, true, 1, &[]);

    // 2. Bounded-horizon sensor ring telemetry + rolling modular seal.
    let ring =
        fs::read_to_string(repo().join("tests/lean/verification/ring_telemetry.hl")).unwrap();
    let ring_all: Vec<usize> = (0..11).collect();
    let ring_proof = check(&dir, &ring);
    assert!(ring_proof.contains("namespace Cut_fold_"));
    assert!(ring_proof.contains("theorem c_0_capacity_bytes"));
    assert!(ring_proof.contains("theorem c_10_capacity_bytes"));
    audit_clean(&dir, "pkg", "audit-ring", 11);
    let (r_code, r_out, r_err) = run(&["run", "--lean-derive", "main.hl"], &dir);
    assert_eq!(r_code, 0, "{r_out} {r_err}");

    let bad_seal = ring.replacen(
        "streamRingSealed(\n        ev,\n        quota,\n        Readings { node: SampleCell::Empty },\n        horizon,\n        expected,\n        7,\n    )",
        "streamRingSealed(\n        ev,\n        quota,\n        Readings { node: SampleCell::Empty },\n        horizon,\n        expected,\n        8,\n    )",
        1,
    );
    assert_ne!(bad_seal, ring);
    let m_seal = project(&dir, &bad_seal, true, 11, &[0, 1, 2, 3, 4, 5, 6, 7, 8]);
    assert!(
        m_seal["not_emitted"]
            .as_array()
            .unwrap()
            .iter()
            .all(|r| matches!(r["verdict"].as_str(), Some("violated" | "uncertified"))),
        "{m_seal}"
    );
    project(&dir, &ring, true, 11, &ring_all);
    let bad_lag = ring.replacen("if lag > rem {", "if lag >= rem {", 1);
    assert_ne!(bad_lag, ring);
    let m_lag = project(&dir, &bad_lag, true, 11, &[0, 1, 5, 7, 8, 9]);
    assert!(
        m_lag["not_emitted"]
            .as_array()
            .unwrap()
            .iter()
            .all(|r| matches!(r["verdict"].as_str(), Some("violated" | "uncertified"))),
        "{m_lag}"
    );

    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn history_invariants_follow_the_control_input_across_nested_calls() {
    let dir = scratch("m3-journal-reset");
    let src = fs::read_to_string(repo().join("tests/lean/verification/paused_journal.hl")).unwrap();
    project(&dir, &src, false, 1, &[0]);
    let plain = fs::read_to_string(dir.join("pkg/Proofs.lean")).unwrap();
    assert!(!plain.contains("theorem invariant_"));

    let proof = check(&dir, &src);
    let projection = proof
        .lines()
        .find(|l| l.starts_with("theorem c_0_projection "))
        .unwrap();
    assert!(projection.contains("Makes source (.call"));
    assert!(projection.contains("y1 = x1 ∧ (x1 = (17#64) → y2 ="));
    audit_clean(&dir, "pkg", "audit", 1);

    if let Some(lake) = lake() {
        // Keep all the source equations and their execution proofs.
        // Change the proposed reset value in the invariant and its use.
        let split = proof.find("def valid_").unwrap();
        let (source, rest) = proof.split_at(split);
        let forged = format!("{source}{}", rest.replace("(17#64)", "(18#64)"));
        assert_ne!(forged, proof);
        fs::write(dir.join("FalseReset.lean"), forged).unwrap();
        let result = Command::new(lake)
            .current_dir(dir.join("pkg"))
            .args(["env", "lean", "../FalseReset.lean"])
            .output()
            .unwrap();
        assert!(!result.status.success(), "wrong reset value replayed");
        assert!(
            String::from_utf8_lossy(&result.stdout).contains("FalseReset.lean:"),
            "{result:?}"
        );
    }

    // Reset on the sample instead. The implementation still refines
    // the matching reference, but mode 17 no longer forces empty state.
    let by_sample = src
        .replacen("mode == 17", "value == 17", 1)
        .replace("mode == 17", "x == 17");
    let other = check(&dir, &by_sample);
    assert!(other.contains("theorem c_0_projection "));
    assert!(!other.contains("theorem invariant_"));
}

#[test]
fn history_length_requires_room_for_the_new_head() {
    let dir = scratch("journal-history-size");
    let src = fs::read_to_string(repo().join("tests/lean/verification/replay_journal.hl")).unwrap();
    let bounded = src
        .replace("== 17", "== 0")
        .replace("phase + 1", "phase - 1");
    let proof = check(&dir, &bounded);
    let projection = proof
        .lines()
        .find(|l| l.starts_with("theorem c_1_projection "))
        .unwrap();
    assert!(projection.contains("historySpan_1 y2 ≤ x2.toNat"));
    assert!(proof.contains("theorem c_1_capacity :"));
    audit_clean(&dir, "pkg", "bounded", 2);

    // A nonzero pause value has no unsigned capacity interpretation.
    // With a late trim, the first two updates at limit one yield two
    // entries. The reset and the independent output bound still hold.
    let over = bounded.replace("phase - 1 == 0", "phase - 1 == 1");
    assert_ne!(bounded, over);
    for control in [src, over] {
        let proof = check(&dir, &control);
        assert!(proof.contains("theorem invariant_1 "));
        assert!(proof.contains("theorem c_1_capacity :"));
        assert!(!proof.contains("historySpan_"));
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn history_and_scores_do_not_replace_the_charged_word() {
    let dir = scratch("charged-replay");
    let src = fs::read_to_string(repo().join("tests/lean/verification/replay_journal.hl")).unwrap();
    // Move the public count past another word. The worker still consumes
    // its first word, and can change all the other registers on each call.
    let shifted = src.replace("clock: Int, phase: Int", "phase: Int, clock: Int");
    assert_eq!(shifted.matches("phase: Int, clock: Int").count(), 2);
    let proof = check(&dir, &shifted);
    assert!(proof.contains("theorem c_1_capacity_arg2 :"));
    assert!(proof.contains("theorem c_1_capacity_arg2_buffer :"));
    assert!(!proof.contains("theorem c_1_capacity_arg2_bytes :"));
    let m: Value =
        serde_json::from_slice(&fs::read(dir.join("pkg/MANIFEST.json")).unwrap()).unwrap();
    assert_eq!(m["sequence_bounds"][0]["ordinal"], 1);
    assert_eq!(m["sequence_bounds"][0]["argument"], 2);
    assert_eq!(m["sequence_bounds"][0]["byte_output"]["conditional"], true);
    audit_clean(&dir, "pkg", "audit", 2);

    // Agreement survives each shared error. A zero count must prevent
    // emission before the subtraction, which otherwise wraps to 2^64 - 1.
    for (from, to) in [
        ("clock - 1", "clock"),
        ("clock - 1", "phase - 1"),
        ("clock == 0", "clock == 1"),
    ] {
        assert_eq!(shifted.matches(from).count(), 4);
        let bad = shifted.replace(from, to);
        let m = project(&dir, &bad, true, 2, &[0, 1]);
        assert!(m.get("sequence_bounds").is_none(), "{from} -> {to}");
        let proof = fs::read_to_string(dir.join("pkg/Proofs.lean")).unwrap();
        assert!(proof.contains("theorem c_1 :"));
        assert!(!proof.contains("theorem c_1_capacity"));
    }
    fs::remove_dir_all(dir).unwrap();
}

fn decoder_programs() -> [String; 7] {
    let src = fs::read_to_string(repo().join("tests/lean/verification/sliding_window.hl")).unwrap();
    let (base, _) = src.split_once("fn main()").unwrap();
    // Exercise both call paths and keep all existing claims. The direct
    // refinement uses the actual results of both projected functions.
    let base = base.replacen("    baseline,", "    baseline,\n    inflate,", 1);
    let (functions, claims) = base.split_once("claims {").unwrap();
    let (prior, last) = claims.split_once("    singlePassBaseline:").unwrap();
    let last = last.trim_end().strip_suffix('}').unwrap();
    let src = format!(
        r#"{functions}group decoders = {{ inflate, inflateSinglePass }};
group scalarDecoders = {{ inflate }};
claims {{{prior}    boundedFrame: require refines(all scalarDecoders, baseline);
    singlePassBaseline:{last}    sameFrame: require refines(all decoders, frameSpec);
    sameDecoder: require refines(all singlePassDecoders, inflate);
}}

fn main() {{
    let end = Octets {{ node: Item::End }};
    let input = put(136, end);
    println(status(inflate(input, 2)) + status(inflateSinglePass(input, 2)));
}}
"#
    );

    // Agreement with the original reference can hide a shared parser
    // defect. Keep every earlier claim and give both decoders another
    // reference with an independent trailer and window calculation.
    let parser =
        fs::read_to_string(repo().join("tests/lean/verification/trailer_reader.hl")).unwrap();
    let (_, parser) = parser.split_once("};").unwrap();
    let (parser, _) = parser.split_once("fn main()").unwrap();
    let (base, main) = src.split_once("fn main()").unwrap();
    let base = base.replacen(
        "    inflate,",
        "    inflate,\n    split,\n    tabulatedWindow,",
        1,
    );
    let joined = format!(
        r#"{base}{parser}
fn independentFrame(xs: Octets, n: Int) -> Output {{
    return limit(payloadSpec(inspectFrame(xs, 0, 0)), n);
}}
claims {{ fullyParsed: require refines(all decoders, independentFrame); }}
fn main(){main}"#
    );

    // Keep the two actual readers and every earlier comparison. In
    // particular the two Frame references must not share inspection.
    let independent = deflate_entry("inspection");
    let (observations, _) = independent.split_once("fn payloadSpec(").unwrap();
    let (base, main) = joined.split_once("fn main()").unwrap();
    let combined = format!(
        "{base}{observations}
fn checkedDecode(xs: Octets, n: Int) -> Output {{
    return limit(reportedPayload(inspectFrame(xs, 0, 0)), n);
}}
claims {{ delivered: require refines(all decoders, checkedDecode); }}
fn main(){main}"
    );

    // Independently unpack the eight bit positions and append complete
    // blocks before inspection. Keep earlier laws, including the ones
    // about window retention, on this same application model.
    let seq = deflate_entry("block_sequence");
    let (seq, _) = seq.split_once("fn main()").unwrap();
    let seq = seq.replace(
        "sequence(bits(xs), bits(xs))",
        "sequence(singles(xs), singles(xs))",
    );
    let bits = deflate_entry("bit_order");
    let (bits, _) = bits.split_once("fn main()").unwrap();
    let (early, late) = combined.split_once("fn reportedPayload(").unwrap();
    let early = early.replacen(
        "    Item,",
        "    Item, Tape, Bit, bit, bits, one, finalBit, blocks, joinBlocks, suffix,",
        1,
    );
    let body = late.replacen("framedBlock(body)", "packedSequence(body)", 1);
    assert_ne!(late, body);
    let layered = format!("{early}{seq}{bits}fn reportedPayload({body}");

    // 256 and 8 agree modulo 31 for the initialized octet. They
    // cannot justify masking an arbitrary signed carry on entry.
    let weighted = layered.replace(
        "((cmf << 8) | (x & 255)) % 31",
        "((cmf & 255) * 8 + (x & 255)) % 31",
    );
    assert_ne!(weighted, layered);

    // The invalid statement is a negative control, never required
    // input for the proof of a valid initialized call.
    let caller = weighted.replace(
        "claims { header: require refines(all frames, inspectFrame); }",
        "",
    );

    // Also choose the parser without calling the implementation's
    // three-bit dispatcher. The new law must reach both readers.
    let opening = deflate_entry("block_opening");
    let (opening, _) = opening.split_once("fn main()").unwrap();
    let (prefix, body) = caller.split_once("fn sequence(").unwrap();
    let prefix = prefix.replacen(
        "blocks, joinBlocks, suffix,",
        "blocks, joinBlocks, suffix, parse, endBody, storedBlock, header, offset,",
        1,
    );
    let (body, rest) = body.split_once("fn packedSequence(").unwrap();
    let sequence = body.replace("one(xs)", "opening(xs)");
    assert_ne!(sequence, body);
    let routed = format!("{prefix}{opening}fn sequence({sequence}fn packedSequence({rest}");
    [src, joined, combined, layered, weighted, caller, routed]
}

#[test]
fn two_decoders_share_one_output_and_terminal_contract() {
    let dir = scratch("m3-decoder-contract");
    copy_deflate(&dir);
    let [src, joined, combined, layered, weighted, caller, routed] = decoder_programs();
    let manifest = project(&dir, &src, true, 23, &(0..23).collect::<Vec<_>>());
    assert_eq!(manifest["theorems"][21]["name"], "sameFrame");
    assert_eq!(manifest["theorems"][22]["name"], "sameDecoder");
    let functions = manifest["structural_projections"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["ordinal"] == 22)
        .unwrap()["functions"]
        .as_array()
        .unwrap();
    let entry = |name: &str| {
        functions
            .iter()
            .find(|f| f["name"].as_str().unwrap().rsplit("__").next() == Some(name))
            .unwrap()["index"]
            .as_u64()
            .unwrap()
    };
    let proof = fs::read_to_string(dir.join("pkg/Proofs.lean")).unwrap();
    let direct = proof
        .lines()
        .find(|l| l.starts_with("theorem c_22_projection "))
        .unwrap();
    let left = entry("inflateSinglePass");
    let right = entry("inflate");
    assert!(direct.contains(&format!(
        "Runs source (.call (.r{left} x0 x1)) value ↔ Runs source (.call (.r{right} x0 x1)) value"
    )));
    // The direct comparison has no outer limiter. Its capacity follows
    // through delivery and checksum inspection to the inner stream.
    for ordinal in [21, 22] {
        let bound = manifest["sequence_bounds"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["ordinal"] == ordinal)
            .unwrap();
        assert_eq!(bound["argument"], 1);
        assert_eq!(
            bound["word_fit"]["theorem"],
            format!("c_{ordinal}_capacity_bytes")
        );
    }
    // The closed command exercises an invalid header. Its status is
    // insensitive to room. A shifted capacity still loses all four
    // dependent open-input refinements and preserves the scalar result.
    let changed = src.replace(
        "return readBytesSinglePass(prefix(xs, 0, 0), n);",
        "return readBytesSinglePass(prefix(xs, 0, 0), n + 1);",
    );
    assert_ne!(src, changed);
    let mismatch = project(&dir, &changed, true, 23, &(0..19).collect::<Vec<_>>());
    assert_eq!(mismatch["theorems"][18]["name"], "boundedFrame");
    let all = project(&dir, &joined, true, 26, &(0..26).collect::<Vec<_>>());
    assert_eq!(all["theorems"][25]["name"], "fullyParsed");
    assert!(all["sequence_bounds"].as_array().unwrap().iter().any(|b| {
        b["ordinal"] == 25
            && b["argument"] == 1
            && b["word_fit"]["theorem"] == "c_25_capacity_bytes"
    }));
    // The masked carry changes the result at arbitrary entry. Both
    // initialized paths still reach exactly the same decoded output.
    let scoped = joined.replace("cmf << 8", "(cmf & 255) << 8");
    let keep: Vec<_> = (0..24).chain([25]).collect();
    let m = project(&dir, &scoped, true, 26, &keep);
    assert_eq!(m["not_emitted"][0]["name"], "header");
    assert_eq!(m["not_emitted"][0]["verdict"], "violated");
    let proof = fs::read_to_string(dir.join("pkg/Proofs.lean")).unwrap();
    assert!(!proof.contains("theorem c_24 :"));
    assert!(proof.contains("theorem c_25_projection :"));
    // A shifted table index changes a genuinely reachable argument.
    let bad = scoped.replace("tabulatedWindow(cmf)", "tabulatedWindow(cmf + 16)");
    project(&dir, &bad, true, 26, &(0..24).collect::<Vec<_>>());
    let m = project(&dir, &combined, true, 30, &(0..30).collect::<Vec<_>>());
    assert_eq!(m["theorems"][29]["name"], "delivered");
    assert!(m["sequence_bounds"].as_array().unwrap().iter().any(|b| {
        b["ordinal"] == 29
            && b["argument"] == 1
            && b["word_fit"]["theorem"] == "c_29_capacity_bytes"
    }));
    // Break only the independent sum. The two readers still agree
    // with each other and with the original frame reference.
    let wrong = combined.replace("(1 + lengthResidue(t)) *", "(2 + lengthResidue(t)) *");
    assert_ne!(wrong, combined);
    let retained: Vec<_> = (0..26).chain([27]).collect();
    project(&dir, &wrong, true, 30, &retained);
    let m = project(&dir, &layered, true, 36, &(0..36).collect::<Vec<_>>());
    assert_eq!(m["theorems"][35]["name"], "delivered");
    assert!(m["sequence_bounds"].as_array().unwrap().iter().any(|b| {
        b["ordinal"] == 35
            && b["argument"] == 1
            && b["word_fit"]["theorem"] == "c_35_capacity_bytes"
    }));
    let bad = layered.replace("(x & 128) >> 7", "(x & 128) >> 6");
    assert_ne!(bad, layered);
    let keep: Vec<_> = (0..28).chain(29..=32).collect();
    project(&dir, &bad, true, 36, &keep);
    let keep: Vec<_> = (0..24).chain(25..36).collect();
    let m = project(&dir, &weighted, true, 36, &keep);
    assert_eq!(m["not_emitted"][0]["name"], "header");
    assert_eq!(m["not_emitted"][0]["verdict"], "violated");
    for i in [25, 35] {
        assert!(m["sequence_bounds"].as_array().unwrap().iter().any(|b| {
            b["ordinal"] == i
                && b["argument"] == 1
                && b["word_fit"]["theorem"] == format!("c_{i}_capacity_bytes")
        }));
    }
    let clean = project(&dir, &caller, true, 35, &(0..35).collect::<Vec<_>>());
    assert_eq!(clean["theorems"][34]["name"], "delivered");
    assert!(clean["sequence_bounds"]
        .as_array()
        .unwrap()
        .iter()
        .any(|b| { b["ordinal"] == 34 && b["word_fit"]["theorem"] == "c_34_capacity_bytes" }));
    let m = project(&dir, &routed, true, 36, &(0..36).collect::<Vec<_>>());
    assert_eq!(m["theorems"][27]["name"], "openingLaw");
    assert!(m["sequence_bounds"]
        .as_array()
        .unwrap()
        .iter()
        .any(|b| { b["ordinal"] == 35 && b["word_fit"]["theorem"] == "c_35_capacity_bytes" }));
    let bad = routed.replace("header(t, 3, 0, 8, 30)", "header(t, 3, 0, 8, 31)");
    assert_ne!(bad, routed);
    let keep: Vec<_> = (0..27).chain(30..34).collect();
    project(&dir, &bad, true, 36, &keep);
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn prefix_transfer_follows_the_actual_quota_and_preserves_independent_agreement() {
    let dir = scratch("m3-prefix-quota");
    let src = fs::read_to_string(repo().join("tests/lean/verification/ring_telemetry.hl")).unwrap();
    let (base, _) = src.split_once("fn dropOldest(").unwrap();
    let src = base.to_owned()
        + r#"
fn until(log: Readings, stop: Int) -> Readings {
    return match log.node {
        SampleCell::Empty -> Readings { node: SampleCell::Empty },
        SampleCell::Push(x, rest) -> if x == stop {
            Readings { node: SampleCell::Empty }
        } else {
            Readings { node: SampleCell::Push(x, until(rest, stop)) }
        },
    };
}
fn sendRecent(log: Readings, quota: Int, stop: Int) -> Readings {
    return until(ringBytes(log, quota), stop);
}
fn flushed(log: Readings, stop: Int, n: Int) -> Readings {
    return sendRecent(log, n, stop);
}
fn expected(log: Readings, stop: Int, n: Int) -> Readings {
    return until(ringBytesSpec(log, n), stop);
}
group ringSlices = { ringBytes };
group readings = { flushed };
claims {
    ringBound: require refines(all ringSlices, ringBytesSpec);
    sameReadings: require refines(all readings, expected);
}
fn main() {}
"#;
    let rows = |s: &str, derive| {
        let m = project(&dir, s, derive, 2, &[0, 1]);
        let bounds = m["sequence_bounds"].as_array().unwrap();
        assert_eq!(bounds[0]["ordinal"], 0);
        bounds.iter().find(|b| b["ordinal"] == 1).cloned()
    };
    assert!(rows(&src, false).is_none());
    let proof = check(&dir, &src);
    assert!(proof.contains("theorem c_1_capacity_arg2_bytes :"));
    assert_eq!(rows(&src, true).unwrap()["argument"], 2);

    // The public slot changes when both readers receive the other word.
    let moved = src
        .replace("log, n, stop", "log, stop, stop")
        .replace("Spec(log, n)", "Spec(log, stop)");
    let bound = rows(&moved, true).unwrap();
    assert_eq!(bound["argument"], 1);
    assert_eq!(bound["word_fit"]["theorem"], "c_1_capacity_bytes");

    // Both pairs of implementations still agree, but neither of these
    // contexts bounds the result by the public quota.
    let shifted = src
        .replace("log, n, stop", "log, n + 1, stop")
        .replace("Spec(log, n)", "Spec(log, n + 1)");
    let doubled = src.replace(
        "SampleCell::Push(x, until(rest, stop))",
        "SampleCell::Push(x, pushReading(x, until(rest, stop)))",
    );
    for bad in [shifted, doubled] {
        assert!(rows(&bad, true).is_none());
        let proof = fs::read_to_string(dir.join("pkg/Proofs.lean")).unwrap();
        assert!(!proof.contains("theorem c_1_capacity"));
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn reachable_header_remainders_keep_the_initial_call_in_scope() {
    let dir = scratch("m3-reachable-header");
    copy_deflate(&dir);
    let src = r#"import "./deflate" as wire { Octets, Envelope, prefix, fields };

fn checked(xs: Octets) -> Envelope { return prefix(xs, 0, 0); }
fn independent(xs: Octets) -> Envelope { return fields(xs, 0, 0); }

group parsers = { prefix };
group frames = { checked };
claims {
    headerLaw: require refines(all parsers, fields);
    initialized: require refines(all frames, independent);
}
fn main() {}
"#;
    let proof = check(&dir, src);
    let head = proof
        .lines()
        .find(|l| l.starts_with("theorem reached :"))
        .unwrap();
    assert!(head.contains("x2.toNat < 256"));
    assert!(head.contains("BitVec.srem") && head.contains("BitVec.umod"));
    assert_eq!(head.matches("Makes source").count(), 2);
    assert!(head.contains("z0 (0#64) (0#64)"));
    let projection = |i| {
        proof
            .lines()
            .find(|l| l.starts_with(&format!("theorem c_{i}_projection :")))
            .unwrap()
    };
    assert!(!projection(0).contains(".reached"));
    assert!(projection(1).contains(".reached"));
    audit_clean(&dir, "pkg", "graph", 2);

    // Phase one with a negative carried word is possible at the private
    // entry. The two source implementations still agree on that domain.
    let no_range = |s: &str| {
        project(&dir, s, true, 2, &[0, 1]);
        assert!(!fs::read_to_string(dir.join("pkg/Proofs.lean"))
            .unwrap()
            .contains("theorem reached :"));
    };
    no_range(&src.replace("xs, 0, 0", "xs, 1, -1"));
    let p = dir.join("deflate/envelope.hl");
    let original = fs::read_to_string(&p).unwrap();
    assert_eq!(original.matches("(t, 1, x & 255)").count(), 2);
    fs::write(&p, original.replace("(t, 1, x & 255)", "(t, 1, x)")).unwrap();
    no_range(src);

    // The unrestricted law has no initialization premise. Even if the
    // multiply or add wraps, a permutation gives the same signed dividend.
    let (prefix, fields) = original.split_once("fn fields(").unwrap();
    let swapped = fields.replace("cmf * 256 + (x & 255)", "(x & 255) + cmf * 256");
    assert_ne!(swapped, fields);
    let write = |body: &str| fs::write(&p, format!("{prefix}fn fields({body}")).unwrap();
    write(&swapped);
    project(&dir, src, false, 2, &[]);
    let proof = check(&dir, src);
    assert!(proof.contains(":= by ac_rfl"));
    audit_clean(&dir, "pkg", "reordered", 2);

    // At phase 1, cmf = 2^55 - 1 and x = 248, adding the divisor
    // wraps the dividend. The signed remainder changes from 0 to -16.
    let carried = src.replace("xs, 0, 0", "xs, 1, 36028797018963967");
    write(&swapped.replace("+ cmf * 256)", "+ cmf * 256 + 31)"));
    project(&dir, &carried, true, 2, &[]);
    write(&swapped.replace(" % 31", " % 29"));
    project(&dir, src, true, 2, &[]);

    let packed = fields.replace("cmf * 256 + (x & 255)", "(cmf << 8) | (x & 255)");
    write(&packed);
    project(&dir, src, false, 2, &[]);
    let proof = check(&dir, src);
    assert!(proof.contains("BitVec.mul_twoPow_eq_shiftLeft"));
    assert!(proof.contains("Certified.join"));
    write(&packed.replace("cmf << 8", "(cmf & 255) << 8"));
    // With a carried -1 and next byte 8 the original dividend is -248.
    // Truncating the carry to one byte changes divisibility by 31.
    project(&dir, &src.replace("xs, 0, 0", "xs, 1, -1"), true, 2, &[]);
    let m = project(&dir, src, false, 2, &[]);
    assert_eq!(m["not_emitted"][0]["verdict"], "uncertified");
    let m = project(&dir, src, true, 2, &[1]);
    let row = &m["not_emitted"][0];
    assert_eq!(row["verdict"], "violated");
    let reason = row["reason"].as_str().unwrap();
    assert!(reason.contains("More(8, End()), -1, -1"), "{reason}");
    assert!(reason.contains("returns Missing()") && reason.contains("returns Invalid()"));
    let proof = fs::read_to_string(dir.join("pkg/Proofs.lean")).unwrap();
    assert!(!proof.contains("theorem c_0 :"));
    assert!(proof.contains("theorem c_1_projection :"));
    // Discovery must also work without any declared private comparison.
    let solo = src.replace("headerLaw: require refines(all parsers, fields);", "");
    assert!(check(&dir, &solo).lines().any(|l| {
        l.starts_with("theorem induction_") && l.matches("x2 &&& (255#64)").count() == 2
    }));
    let unsafe_seed = solo.replace("xs, 0, 0", "xs, 1, 256");
    let m = project(&dir, &unsafe_seed, true, 1, &[]);
    assert_eq!(m["not_emitted"][0]["verdict"], "violated");
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn reached_ranges_check_every_reset_and_the_product_before_remainder() {
    let dir = scratch("m3-reached-channel");
    let src = r#"type Readings { node: Reading = Reading::Done; }
type Reading = enum { Done, Step(Int, Readings), Recalibrate(Int, Readings) };

fn selectChannel(xs: Readings, previous: Int) -> Int {
    return match xs.node {
        Reading::Done -> 0,
        Reading::Step(x, rest) -> if x < 0 {
            selectChannel(rest, x & 15)
        } else { (previous * 37 + (x & 127)) % 11 },
        Reading::Recalibrate(x, rest) -> selectChannel(rest, x & 63),
    };
}
fn measured(xs: Readings) -> Int { return selectChannel(xs, 2); }
fn reference(xs: Readings, previous: Int) -> Int {
    return match xs.node {
        Reading::Done -> 0,
        Reading::Step(x, rest) -> if x < 0 {
            reference(rest, x & 15)
        } else { (previous * 37 + ((x & 127) & 127)) % 11 },
        Reading::Recalibrate(x, rest) -> reference(rest, x & 63),
    };
}
fn original(xs: Readings) -> Int { return reference(xs, 2); }

group loops = { selectChannel };
claims { recurrence: require refines(all loops, reference); }
group sensors = { measured };
claims { channel: require refines(all sensors, original); }
fn main() {}
"#;
    let proof = check(&dir, src);
    assert!(proof.contains("x1.toNat < 64"));
    assert!(proof.contains("BitVec.umod"));
    let extra = |s: &str, derive| {
        project(&dir, s, derive, 2, &[0, 1]);
        let proof = fs::read_to_string(dir.join("pkg/Proofs.lean")).unwrap();
        proof
            .lines()
            .find(|l| l.starts_with("theorem reached :"))
            .map(str::to_owned)
    };
    assert!(extra(src, false).is_none());
    assert!(extra(&src.replace("xs, 2", "xs, 128"), true)
        .unwrap()
        .contains("x1.toNat < 129"));
    for (from, to) in [
        ("xs, 2", "xs, -1"),
        ("rest, x & 15", "rest, x"),
        ("rest, x & 63", "rest, x"),
        ("previous * 37", "previous * 2305843009213693952"),
    ] {
        assert_eq!(src.matches(from).count(), 2);
        assert!(extra(&src.replace(from, to), true).is_none());
    }

    // Here the remainder is returned as data, rather than tested in a guard.
    let swapped = src.replace(
        "previous * 37 + ((x & 127) & 127)",
        "(x & 127) + previous * 37",
    );
    project(&dir, &swapped, false, 2, &[]);
    assert!(check(&dir, &swapped).contains(":= by ac_rfl"));
    let twice = "(previous * 37 + previous * 37) + (x & 127)";
    let repeated = swapped
        .replace(
            "previous * 37 + (x & 127)",
            "previous * 37 + ((x & 127) + (previous * 37))",
        )
        .replace("(x & 127) + previous * 37", twice);
    assert!(check(&dir, &repeated).contains(":= by ac_rfl"));
    let packed = swapped
        .replace("(x & 127) + previous * 37", "(x & 127) | (previous << 7)")
        .replace("previous * 37", "previous * 128");
    assert!(check(&dir, &packed).contains("Certified.join"));
    // Both sides use the same scale. One overlapping bit suffices
    // for addition and OR to disagree.
    let overlap = packed.replace("* 128", "* 64").replace("<< 7", "<< 6");
    project(&dir, &overlap, true, 2, &[]);
    for bad in [
        packed.replace("<< 7", "<< 6"),
        swapped.replace("(x & 127) + previous * 37", "(x & 127) + previous * 38"),
        repeated.replace(twice, "(x & 127) + previous * 37 + (x & 127)"),
    ] {
        let m = project(&dir, &bad, true, 2, &[]);
        assert!(m["not_emitted"]
            .as_array()
            .unwrap()
            .iter()
            .all(|r| r["verdict"] == "violated"));
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_refuted_recurrence_can_still_agree_inside_an_initialized_consumer() {
    let dir = scratch("scoped-comparison");
    let src = r#"type Readings { node: Reading = Reading::Done; }
type Reading = enum { Done, Step(Int, Readings), Recalibrate(Int, Readings) };

fn selectChannel(xs: Readings, previous: Int) -> Int {
    return match xs.node {
        Reading::Done -> 0,
        Reading::Step(x, rest) -> if x < 0 {
            selectChannel(rest, x & 63)
        } else { (previous * 128 + (x & 127)) % 11 },
        Reading::Recalibrate(x, rest) -> selectChannel(rest, x & 63),
    };
}
fn reference(xs: Readings, previous: Int) -> Int {
    return match xs.node {
        Reading::Done -> 0,
        Reading::Step(x, rest) -> if x < 0 {
            reference(rest, x & 63)
        } else { ((x & 127) | ((previous & 63) << 7)) % 11 },
        Reading::Recalibrate(x, rest) -> reference(rest, x & 63),
    };
}

fn post(y: Int) -> Int { return y + 1; }
fn read(xs: Readings) -> Int { return post(selectChannel(xs, 2)); }
fn expected(xs: Readings) -> Int { return post(reference(xs, 2)); }
group loops = { selectChannel };
group logs = { read };
claims {
    recurrence: require refines(all loops, reference);
    outer: require refines(all logs, expected);
}
fn main() {}
"#;
    let first = "    recurrence: require refines(all loops, reference);";
    let second = "    outer: require refines(all logs, expected);";
    let reversed = src.replace(&format!("{first}\n{second}"), &format!("{second}\n{first}"));
    assert_ne!(src, reversed);
    for (s, proved) in [(src, 1usize), (reversed.as_str(), 0)] {
        project(&dir, s, false, 2, &[]);
        let m = project(&dir, s, true, 2, &[proved]);
        assert_eq!(m["not_emitted"][0]["verdict"], "violated");
        let proof = fs::read_to_string(dir.join("pkg/Proofs.lean")).unwrap();
        assert!(proof.lines().any(|l| {
            l.starts_with("theorem induction_") && l.matches("x1 &&& (63#64)").count() == 2
        }));
        assert!(!proof.contains("theorem equality "));
        if lake().is_some() {
            let (code, out, err) = run(
                &[
                    "ingest-lean",
                    "--fold-imports",
                    "--package",
                    "pkg",
                    "-o",
                    "audit",
                ],
                &dir,
            );
            assert_eq!(code, 0, "{out} {err}");
            let cov: Value =
                serde_json::from_slice(&fs::read(dir.join("audit/coverage.json")).unwrap())
                    .unwrap();
            assert_eq!(cov["package"]["open_ordinals"], json!([1 - proved]));
            assert_eq!(cov["package"]["model_theorems"], 1);
            assert_eq!(cov["flagged"], json!([]));
            fs::remove_dir_all(dir.join("audit")).unwrap();
        }
    }
    project(&dir, &src.replace("xs, 2", "xs, 63"), true, 2, &[1]);
    // The two resets are both bounded, but one would require a submask
    // proof at the recursive call. A missing step cannot imply a violation.
    let mixed = src.replace("rest, x & 63)\n", "rest, x & 15)\n");
    assert_eq!(mixed.matches("rest, x & 15").count(), 2);
    let m = project(&dir, &mixed, true, 2, &[]);
    assert_eq!(m["not_emitted"][0]["verdict"], "violated");
    assert_eq!(m["not_emitted"][1]["verdict"], "uncertified");
    for bad in [
        src.replace("xs, 2", "xs, 64"),
        src.replace("reference(xs, 2)", "reference(xs, 3)"),
        src.replace("rest, x & 63", "rest, x"),
        src.replace("post(reference(xs, 2))", "post(reference(xs, 2)) + 1"),
        src.replace("fn read(xs: Readings)", "fn read(xs: Readings, n: Int)")
            .replace(
                "fn expected(xs: Readings)",
                "fn expected(xs: Readings, n: Int)",
            )
            .replace("xs, 2));", "xs, n));"),
    ] {
        let m = project(&dir, &bad, true, 2, &[]);
        assert!(m["not_emitted"]
            .as_array()
            .unwrap()
            .iter()
            .all(|r| r["verdict"] == "violated"));
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn guard_literals_propose_inputs_but_do_not_decide_the_comparison() {
    let dir = scratch("literal-guard");
    let src = r#"type Trail { node: Step = Step::Done; }
type Step = enum { Done, Record(Int, Trail) };
fn value(xs: Trail) -> Int {
    return match xs.node {
        Step::Done -> 0,
        Step::Record(x, tail) -> if x == 417 { 17 } else { value(tail) },
    };
}
fn other(xs: Trail) -> Int {
    return match xs.node {
        Step::Done -> 0,
        Step::Record(x, tail) -> if x == 417 { 18 } else { other(tail) },
    };
}
group readers = { value };
claims { reading: require refines(all readers, other); }
fn main() {}
"#;
    let m = project(&dir, src, false, 1, &[]);
    assert_eq!(m["not_emitted"][0]["verdict"], "uncertified");
    let m = project(&dir, src, true, 1, &[]);
    let row = &m["not_emitted"][0];
    assert_eq!(row["verdict"], "violated");
    let reason = row["reason"].as_str().unwrap();
    assert!(reason.contains("Record(417, Done())"), "{reason}");
    assert!(reason.contains("returns 17") && reason.contains("returns 18"));
    project(&dir, &src.replace("{ 18 }", "{ 17 }"), true, 1, &[0]);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn input_count_covers_the_first_result_and_every_restart() {
    let src = r#"type Samples { node: Input = Input::End; }
type Input = enum { End, Sample(Int, Samples) };
type Report { node: Result = Result::End; }
type Result = enum { End, Short, Fault, Reading(Int, Report) };

fn measure(xs: Samples, mode: Int, a: Int) -> Report {
    return match xs.node {
        Input::End -> if mode == 5 { Report { node: Result::End } } else { Report { node: Result::Short } },
        Input::Sample(x, t) -> if mode == 5 { measure(t, 9, x) }
            else { if mode == 9 { measure(t, 2, a + x) }
            else { if x < 0 { Report { node: Result::Fault } }
            else { Report { node: Result::Reading(a + x, measure(t, 5, 0)) } } } },
    };
}
fn reduceReading(xs: Samples, mode: Int, a: Int) -> Report {
    return match xs.node {
        Input::End -> if mode != 5 { Report { node: Result::Short } } else { Report { node: Result::End } },
        Input::Sample(x, t) -> if mode == 5 { reduceReading(t, 9, x) }
            else { if mode == 9 { reduceReading(t, 2, a + x) }
            else { if x >= 0 { Report { node: Result::Reading(a + x, reduceReading(t, 5, 0)) } }
            else { Report { node: Result::Fault } } } },
    };
}
fn scan(xs: Samples) -> Report { return measure(xs, 5, 0); }
fn expected(xs: Samples) -> Report { return reduceReading(xs, 5, 0); }
group meters = { scan };
claims { total: require refines(all meters, expected); }
fn main() {}
"#;
    let dir = scratch("reader-consumption");
    let bound = |src: &str, derive: bool| {
        let m = project(&dir, src, derive, 1, &[0]);
        m["structural_projections"][0]["reader_bound"]["input_per_output"].as_u64()
    };
    assert_eq!(bound(src, false), None);
    assert_eq!(bound(src, true), Some(3));
    let proof = check(&dir, src);
    assert!(proof.contains("theorem c_0_consumption "));
    assert!(proof.contains("≤ inputSpan x / 3"));
    audit_clean(&dir, "pkg", "meter", 1);
    // Both implementations still agree if they start or restart in the
    // middle of a group. Retaining the three-cell bound would be false.
    for edge in ["xs", "t"] {
        let alter =
            |state| src.replace(&format!("({edge}, 5, 0)"), &format!("({edge}, {state}, 0)"));
        let two = alter(9);
        assert_eq!(bound(&two, true), Some(2));
        assert!(check(&dir, &two).contains("≤ inputSpan x / 2"));
        assert_eq!(bound(&alter(2), true), None);
    }
    // Changing only one restart loses the refinement and its bound.
    let changed = src.replace("reduceReading(t, 5, 0)", "reduceReading(t, 9, 0)");
    project(&dir, &changed, true, 1, &[]);
    assert!(!fs::read_to_string(dir.join("pkg/Proofs.lean"))
        .unwrap()
        .contains("theorem c_0_consumption "));
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn exact_sizes_count_multi_field_records_and_keep_nonuniform_agreement() {
    let dir = scratch("m3-record-sizes");
    let src = r#"type Log { node: Entry = Entry::Done; }
type Entry = enum { Done, Event(Int, Log), Note(Int, Log) };
type Trace { node: Row = Row::Stop; }
type Row = enum { Stop, Data(Int, Int, Trace) };

fn record(xs: Log) -> Trace {
    return match xs.node {
        Entry::Done -> Trace { node: Row::Data(0, 9, Trace { node: Row::Stop }) },
        Entry::Event(x, t) -> Trace { node: Row::Data(x, 7, Trace { node: Row::Data(x & 127, 8, record(t)) }) },
        Entry::Note(x, t) -> Trace { node: Row::Data(x, 5, Trace { node: Row::Data(x & 63, 6, record(t)) }) },
    };
}
fn expected(xs: Log) -> Trace {
    return match xs.node {
        Entry::Done -> Trace { node: Row::Data(0, 9, Trace { node: Row::Stop }) },
        Entry::Event(x, t) -> Trace { node: Row::Data(x, 7, Trace { node: Row::Data(127 & x, 8, expected(t)) }) },
        Entry::Note(x, t) -> Trace { node: Row::Data(x, 5, Trace { node: Row::Data(63 & x, 6, expected(t)) }) },
    };
}
group loggers = { record };
claims { complete: require refines(all loggers, expected); }
fn main() {}
"#;
    let ordinary = project(&dir, src, false, 1, &[0]);
    assert!(ordinary["structural_projections"][0]
        .get("map_size")
        .is_none());
    let m = project(&dir, src, true, 1, &[0]);
    let projection = &m["structural_projections"][0];
    let bound = &projection["map_size"];
    assert_eq!(bound["per_element"], 2);
    assert_eq!(bound["overhead"], 1);
    assert_eq!(bound["unit"], "nonterminal_constructor");
    assert!(bound.get("byte_fit").is_none());
    assert!(projection.get("writer_size").is_none());
    let proof = check(&dir, src);
    assert!(proof.contains("theorem c_0_map_size"));
    audit_clean(&dir, "pkg", "audit", 1);

    let no_marker = src.replace(
        "Trace { node: Row::Data(0, 9, Trace { node: Row::Stop }) }",
        "Trace { node: Row::Stop }",
    );
    let shorter = project(&dir, &no_marker, true, 1, &[0]);
    assert_eq!(
        shorter["structural_projections"][0]["map_size"]["overhead"],
        0
    );

    // Agreement survives when both implementations emit a single
    // record for Note, but two per input no longer holds.
    let mixed = src
        .replace(
            "Trace { node: Row::Data(x & 63, 6, record(t)) }",
            "record(t)",
        )
        .replace(
            "Trace { node: Row::Data(63 & x, 6, expected(t)) }",
            "expected(t)",
        );
    let same = project(&dir, &mixed, true, 1, &[0]);
    assert!(same["structural_projections"][0].get("map_size").is_none());
    let wrong = src.replacen("0, 9, Trace", "0, 8, Trace", 1);
    let rejected = project(&dir, &wrong, true, 1, &[]);
    assert_eq!(rejected["not_emitted"][0]["verdict"], "violated");
}

#[test]
fn aligned_counts_follow_the_initializer_and_every_terminal_phase() {
    let dir = scratch("m3-jobs");
    // The phase value is unrelated to the offset within the batch.
    let src = r#"type Jobs { node: Item = Item::End; }
type Item = enum { End, More(Int, Jobs) };
fn blank(rest: Jobs) -> Jobs { return Jobs { node: Item::More(-1, rest) }; }
fn fill(n: Int) -> Jobs {
    return if n == 9 { Jobs { node: Item::End } } else {
        if n == 10 { blank(blank(Jobs { node: Item::End })) }
        else { blank(Jobs { node: Item::End }) }
    };
}
fn batch(xs: Jobs, n: Int) -> Jobs {
    return match xs.node {
        Item::End -> fill(n),
        Item::More(v, rest) -> Jobs { node: Item::More(v, batch(rest, if n == 11 { 9 } else { n + 1 })) },
    };
}
fn dispatch(xs: Jobs) -> Jobs { return batch(xs, 9); }
fn reference(xs: Jobs) -> Jobs { return batch(xs, 9); }
group senders = { dispatch };
claims { packets: require refines(all senders, reference); }
fn main() {}
"#;
    let m = project(&dir, src, true, 1, &[0]);
    let bound = &m["structural_projections"][0]["map_size"];
    assert_eq!(bound["round_to"], 3);
    assert!(bound.get("overhead").is_none());
    check(&dir, src);
    audit_clean(&dir, "pkg", "audit", 1);
    if lake().is_some() {
        // A different positive width is valid metadata in isolation.
        // Change no declarations and require a fresh type comparison.
        let mut wrong = m.clone();
        wrong["structural_projections"][0]["map_size"]["round_to"] = json!(2);
        fs::write(dir.join("pkg/MANIFEST.json"), wrong.to_string()).unwrap();
        let (code, out, err) = run(
            &[
                "ingest-lean",
                "--fold-imports",
                "--package",
                "pkg",
                "-o",
                "wrong",
            ],
            &dir,
        );
        assert_ne!(code, 0, "{out} {err}");
        assert!(
            format!("{out} {err}").contains("could not confirm capacity"),
            "{out} {err}"
        );
        assert!(!dir.join("wrong/coverage.json").exists());
    }
    for changed in [
        src.replace(
            "blank(blank(Jobs { node: Item::End }))",
            "blank(Jobs { node: Item::End })",
        ),
        src.replace("batch(xs, 9)", "batch(xs, 10)"),
        src.replace("if n == 11 { 9 } else { n + 1 }", "n + 1"),
    ] {
        let unchanged = project(&dir, &changed, true, 1, &[0]);
        assert!(unchanged["structural_projections"][0]
            .get("map_size")
            .is_none());
    }
    let wrong = src.replacen("batch(xs, 9)", "batch(xs, 10)", 1);
    let rejected = project(&dir, &wrong, true, 1, &[]);
    assert_eq!(rejected["not_emitted"][0]["verdict"], "violated");
}

#[test]
fn nested_payloads_account_for_short_inputs_and_the_success_tag() {
    let dir = scratch("m3-scheduled-tasks");
    // Task precedes the word in the list cell and follows it in the result.
    // Two trailing records and at least one start marker are consumed.
    let src = r#"type Tasks { node: Step = Step::Done; }
type Step = enum { More(Tasks, Int), Done };
type Inbox { status: State = State::Empty; }
type State = enum { Ready(Int, Tasks), Empty, Held(Int), Rejected };
fn push(t: Tasks, x: Int) -> Tasks {
    return Tasks { node: Step::More(t, x) };
}
fn file(p: Inbox, x: Int) -> Inbox {
    return match p.status {
        State::Empty -> Inbox { status: State::Held(x) },
        State::Held(n) -> Inbox { status: State::Ready(n, Tasks { node: Step::Done }) },
        State::Rejected -> Inbox { status: State::Rejected },
        State::Ready(n, xs) -> Inbox { status: State::Ready(n, push(xs, x)) },
    };
}
fn pending(xs: Tasks) -> Inbox {
    return match xs.node {
        Step::Done -> Inbox { status: State::Empty },
        Step::More(t, x) -> file(pending(t), x),
    };
}
fn schedule(xs: Tasks, start: Int) -> Inbox {
    return match xs.node {
        Step::Done -> Inbox { status: State::Empty },
        Step::More(t, x) -> if x < start { schedule(t, start) } else { pending(t) },
    };
}
fn ordered(xs: Tasks, start: Int) -> Inbox {
    return match xs.node {
        Step::Done -> Inbox { status: State::Empty },
        Step::More(t, x) -> if x >= start { pending(t) } else { ordered(t, start) },
    };
}
group planners = { ordered };
claims { available: require refines(all planners, schedule); }
fn main() {}
"#;
    let plain = project(&dir, src, false, 1, &[0]);
    assert!(plain["structural_projections"][0]
        .get("payload_size")
        .is_none());
    let m = project(&dir, src, true, 1, &[0]);
    let payload = &m["structural_projections"][0]["payload_size"];
    assert_eq!(payload["tag"], 0);
    assert_eq!(payload["field"], 1);
    assert_eq!(payload["minimum_overhead"], 3);
    assert_eq!(
        payload["slice"],
        json!({"theorem":"c_0_payload_slice","trailing":2})
    );
    assert_eq!(payload["scope"], "model");
    audit_clean(&dir, "pkg", "audit", 1);
    if lake().is_some() {
        for (key, value) in [("field", 0), ("tag", 2), ("minimum_overhead", 4)] {
            let mut wrong = m.clone();
            wrong["structural_projections"][0]["payload_size"][key] = json!(value);
            // Keep the forged counts internally consistent so that the
            // independent check actually compares them with the proof.
            if key == "minimum_overhead" {
                wrong["structural_projections"][0]["payload_size"]["slice"]["trailing"] =
                    json!(value - 1);
            }
            fs::write(dir.join("pkg/MANIFEST.json"), wrong.to_string()).unwrap();
            let (code, out, err) = run(
                &[
                    "ingest-lean",
                    "--fold-imports",
                    "--package",
                    "pkg",
                    "-o",
                    key,
                ],
                &dir,
            );
            assert_ne!(code, 0, "{out} {err}");
            assert!(
                format!("{out} {err}").contains("could not confirm capacity"),
                "{out} {err}"
            );
            assert!(!dir.join(key).join("coverage.json").exists());
        }
        // A projection that maps every word to zero still proves the
        // resulting equality in Lean. Reject its constructor semantics
        // even when the package digest and theorem name are consistent.
        let path = dir.join("pkg/Proofs.lean");
        let original = fs::read_to_string(&path).unwrap();
        let zeros = original
            .replace("=> w :: payloadWords t", "=> (0#64) :: payloadWords t")
            .replace("List.cons x2) kept", "List.cons (0#64)) kept")
            .replace("(readSlice x3 ", "(readSlice (0#64) ")
            .replace("(skipWord x3 ", "(skipWord (0#64) ");
        assert_ne!(original, zeros);
        let mut forged = m.clone();
        let digest: String = openssl::sha::sha256(zeros.as_bytes())
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        forged["files"]["Proofs.lean"] = json!(digest);
        fs::write(path, zeros).unwrap();
        fs::write(dir.join("pkg/MANIFEST.json"), forged.to_string()).unwrap();
        let (code, out, err) = run(
            &["ingest-lean", "--fold-imports", "--package", "pkg", "-o", "zeros"],
            &dir,
        );
        assert_ne!(code, 0);
        assert!(format!("{out} {err}").contains("incorrect sequence observation"), "{out} {err}");
        assert!(!dir.join("zeros/coverage.json").exists());
    }
    // Changing a copied task, including inside the caller, affects
    // neither agreement nor the bound. Only the content proof is lost.
    for changed in [
        src.replace("push(xs, x)", "push(xs, n)"),
        src.replace("file(pending(t), x)", "file(pending(t), x + 1)"),
    ] {
        let same = project(&dir, &changed, true, 1, &[0]);
        let size = &same["structural_projections"][0]["payload_size"];
        assert_eq!(size["minimum_overhead"], 3);
        assert!(size.get("slice").is_none());
        assert!(!fs::read_to_string(dir.join("pkg/Proofs.lean"))
            .unwrap()
            .contains("theorem c_0_payload_slice"));
    }
    let early = src.replace(
        "State::Held(x) }",
        "State::Ready(x, Tasks { node: Step::Done }) }",
    );
    let revised = project(&dir, &early, true, 1, &[0]);
    assert_eq!(
        revised["structural_projections"][0]["payload_size"]["minimum_overhead"],
        2
    );
    assert_eq!(
        revised["structural_projections"][0]["payload_size"]["slice"]["trailing"],
        1
    );
    for changed in [
        src.replace("push(xs, x)", "push(push(xs, x), x)"),
        src.replace("Held(Int), Rejected", "Held(Int), Rejected, Hidden(Tasks)")
            .replace(
                "State::Rejected ->",
                "State::Hidden(t) -> Inbox { status: State::Rejected }, State::Rejected ->",
            ),
    ] {
        // Both planners agree. Growth by two, or a second possible data
        // field, blocks only the extra observation.
        let same = project(&dir, &changed, true, 1, &[0]);
        assert!(same["structural_projections"][0]
            .get("payload_size")
            .is_none());
    }
    let false_guard = src.replace("x >= start", "x > start");
    let bad = project(&dir, &false_guard, true, 1, &[]);
    assert_eq!(bad["not_emitted"][0]["verdict"], "violated");
}

#[test]
fn a_shared_splitter_that_changes_words_retains_only_the_payload_bound() {
    let dir = scratch("m3-shared-body");
    copy_deflate(&dir);
    let src = fs::read_to_string(repo().join("tests/lean/verification/header.hl")).unwrap();
    let claims = [0, 1, 2];
    let exact = project(&dir, &src, true, 3, &claims);
    let library = dir.join("deflate/envelope.hl");
    let original = fs::read_to_string(&library).unwrap();
    let changed = original.replace("Field::Body(put(x, xs)", "Field::Body(put(x + 1, xs)");
    assert_ne!(original, changed);
    fs::write(library, changed).unwrap();
    let altered = project(&dir, &src, true, 3, &claims);
    fn bound(m: &Value, ordinal: u64) -> &Value {
        let row = m["structural_projections"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["ordinal"] == ordinal)
            .unwrap();
        &row["payload_size"]
    }
    for ordinal in [0, 2] {
        let size = bound(&exact, ordinal);
        assert_eq!(size["slice"]["trailing"], 4);
        let changed = bound(&altered, ordinal);
        assert_eq!(changed["minimum_overhead"], 5);
        assert!(changed.get("slice").is_none());
    }
    audit_clean(&dir, "pkg", "changed", 3);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn trailer_layout_replays_inside_the_header_in_both_orders() {
    let dir = scratch("m3-fold-trailer");
    copy_deflate(&dir);
    let src = fs::read_to_string(repo().join("tests/lean/verification/trailer_reader.hl")).unwrap();
    let ordinary = project(&dir, &src, false, 2, &[]);
    assert!(ordinary["not_emitted"]
        .as_array()
        .unwrap()
        .iter()
        .all(|r| r["verdict"] == "uncertified"));
    let layout = "claims { layout: require refines(all readers, specification); }";
    let caller = "claims { header: require refines(all frames, inspectFrame); }";
    let reversed = src
        .replace(layout, "")
        .replace(caller, &format!("{caller}\n{layout}"));
    assert_ne!(src, reversed);
    for (text, id) in [(&src, 1), (&reversed, 0)] {
        let m = project(&dir, text, true, 2, &[0, 1]);
        assert_eq!(m["theorems"][id]["name"], "header");
        let proof = fs::read_to_string(dir.join("pkg/Proofs.lean")).unwrap();
        assert_eq!(proof.matches("inductive Ready :").count(), 2);
        assert!(proof.contains(&format!("theorem c_{id}_payload_slice")));
        audit_clean(&dir, "pkg", "checked", 2);
    }

    // An error in the caller leaves the independent suffix proof intact.
    let wrong_header = src.replace("(x & 255) & 15", "(x & 255) & 31");
    project(&dir, &wrong_header, true, 2, &[0]);
    // Mutate only the imported implementation. Check a partial result,
    // the last transition to Body, and an arbitrarily long continuation.
    let file = dir.join("deflate/envelope.hl");
    let original = fs::read_to_string(&file).unwrap();
    for changed in [
        original.replace("Pending(1, x & 255)", "Pending(1, x & 127)"),
        original.replace("((x & 255) << 24)", "((x & 255) << 23)"),
        original.replace("Body(put(x, xs)", "Body(put(x + 1, xs)"),
    ] {
        assert_ne!(original, changed);
        fs::write(&file, changed).unwrap();
        project(&dir, &src, true, 2, &[]);
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn reachable_grades_preserve_the_pair_and_the_count_of_earlier_marks() {
    let dir = scratch("m3-fold-grades");
    let src = fs::read_to_string(repo().join("tests/lean/verification/grade_pair.hl")).unwrap();
    project(&dir, &src, false, 1, &[]);
    let proof = check(&dir, &src);
    assert!(proof.contains("inductive Ready :"));
    audit_clean(&dir, "pkg", "checked", 1);
    if let Some(lake) = lake() {
        // Keep the word equality intact but forge the next state's witness.
        let wrong = proof.replace("Ready.s2 x2 (x3 +", "Ready.s2 (0#64) (x3 +");
        assert_ne!(proof, wrong);
        fs::write(dir.join("Wrong.lean"), wrong).unwrap();
        let result = Command::new(lake)
            .current_dir(dir.join("pkg"))
            .args(["env", "lean", "../Wrong.lean"])
            .output()
            .unwrap();
        assert!(!result.status.success());
    }
    // Both calculations now admit bit 3 of the last grade. Addition
    // and bitwise union can disagree when that bit is already set.
    let overlap = src
        .replace("Waiting(m & 7)", "Waiting(m & 15)")
        .replace("Waiting(x & 7)", "Waiting(x & 15)");
    let bad = project(&dir, &overlap, true, 1, &[]);
    assert_eq!(bad["not_emitted"][0]["verdict"], "violated");
    for changed in [
        src.replacen("pair, n + 1", "pair, n + 2", 1),
        src.replace("score(t), x", "score(t), x + 1"),
        src.replacen("Progress::Empty }", "Progress::Waiting(0) }", 1),
    ] {
        project(&dir, &changed, true, 1, &[]);
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn invoice_table_and_suffix_proof_are_local_to_the_initialized_register() {
    let dir = scratch("m3-invoice-table");
    // A negative row changes the billing register. The first accepted
    // nonnegative row selects a fee. The suffix determines the last
    // pair of entries and increments the fee for each earlier one.
    let src = r#"type Rolls { head: Entry = Entry::Stop; }
type Entry = enum { Row(Rolls, Int), Stop };
type Invoice { state: Bill = Bill::None; }
type Bill = enum { Total(Int, Int), None, Last(Int) };

fn accrue(s: Invoice, x: Int, fee: Int) -> Invoice {
    return match s.state {
        Bill::None -> Invoice { state: Bill::Last(x & 7) },
        Bill::Last(k) -> Invoice { state: Bill::Total(((x & 31) << 3) | k, fee) },
        Bill::Total(code, n) -> Invoice { state: Bill::Total(code, n + 1) },
    };
}
fn record(xs: Rolls, fee: Int) -> Invoice {
    return match xs.head {
        Entry::Stop -> Invoice { state: Bill::None },
        Entry::Row(t, x) -> accrue(record(t, fee), x, fee),
    };
}
fn accumulate(s: Invoice, x: Int, fee: Int) -> Invoice {
    return match s.state {
        Bill::None -> Invoice { state: Bill::Last(x & 7) },
        Bill::Last(k) -> Invoice { state: Bill::Total((x & 31) * 8 + k, fee) },
        Bill::Total(code, n) -> Invoice { state: Bill::Total(code, n + 1) },
    };
}
fn total(xs: Rolls, fee: Int) -> Invoice {
    return match xs.head {
        Entry::Stop -> Invoice { state: Bill::None },
        Entry::Row(t, x) -> accumulate(total(t, fee), x, fee),
    };
}
fn rate(i: Int) -> Int {
    return if (i & 3) == 0 { 2 } else { if (i & 3) == 1 { 5 }
        else { if (i & 3) != 3 { 8 } else { 11 } } };
}
fn invoice(xs: Rolls, prior: Int) -> Invoice {
    return match xs.head {
        Entry::Stop -> Invoice { state: Bill::None },
        Entry::Row(t, x) -> if x < 0 { invoice(t, x & 63) }
        else { if (prior * 128 + (x & 127)) % 11 == 0 {
            record(t, 2 + (x & 3) * 3)
        } else { Invoice { state: Bill::None } } },
    };
}
fn audited(xs: Rolls, prior: Int) -> Invoice {
    return match xs.head {
        Entry::Stop -> Invoice { state: Bill::None },
        Entry::Row(t, x) -> if x < 0 { audited(t, x & 63) }
        else { if (((prior << 7) | (x & 127)) % 11) == 0 {
            total(t, rate(x))
        } else { Invoice { state: Bill::None } } },
    };
}
fn priced(xs: Rolls) -> Invoice { return invoice(xs, 2); }
fn report(xs: Rolls) -> Invoice { return audited(xs, 2); }
group bills = { record };
group scans = { invoice };
group jobs = { priced };
claims {
    calculation: require refines(all bills, total);
    routing: require refines(all scans, audited);
    result: require refines(all jobs, report);
}
fn main() {}
"#;
    project(&dir, src, false, 3, &[]);
    let proof = check(&dir, src);
    assert!(proof.contains("inductive Ready :"));
    assert!(proof.contains("HaleIR.Bits.masked"));
    let local = src.replace("prior << 7", "(prior & 63) << 7");
    let before = "    calculation: require refines(all bills, total);";
    let after = "    result: require refines(all jobs, report);";
    let reversed = local
        .replace(before, "")
        .replace(after, &format!("{after}\n{before}"));
    project(&dir, &reversed, true, 3, &[1, 2]);
    project(&dir, &local, true, 3, &[0, 2]);
    let proof = fs::read_to_string(dir.join("pkg/Proofs.lean")).unwrap();
    assert!(proof.lines().any(|l| {
        l.starts_with("theorem induction_") && l.matches("x1 &&& (63#64)").count() == 2
    }));
    assert!(!proof.contains("theorem c_1 :"));
    audit_coverage(&dir, "pkg", "checked", 3, &[1]);
    for bad in [
        local.replace("rate(x)", "rate(x + 1)"),
        local.replace("x & 63)", "x)"),
        local.replace("xs, 2)", "xs, 128)"),
        local.replace("!= 3 { 8 }", "!= 3 { 9 }"),
    ] {
        assert_ne!(bad, local);
        project(&dir, &bad, true, 3, &[0]);
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn terminal_inspection_checks_weighted_sums_without_discarding_earlier_failures() {
    let dir = scratch("m3-inspection");
    copy_deflate(&dir);
    let src = fs::read_to_string(repo().join("tests/lean/verification/inspection.hl")).unwrap();
    project(&dir, &src, false, 3, &[1]);
    let shared = src.replace("return halves((a", "return digest((a");
    assert_ne!(shared, src);
    project(&dir, &shared, false, 3, &[0, 1]);
    let proof = check(&dir, &src);
    assert!(proof.contains("Cut_fold_") && proof.contains("Modular_"));
    assert!(proof.contains("theorem route_observation_0 (x0 x1 : BitVec 64)"));
    audit_clean(&dir, "pkg", "checked", 3);

    for bad in [
        src.replace(
            "ResultCode::Distance -> Output { node: ResultCode::Distance }",
            "ResultCode::Distance -> Output { node: ResultCode::Checksum }",
        ),
        src.replace(
            "ResultCode::Byte(x, finish",
            "ResultCode::Byte(x & 255, finish",
        ),
    ] {
        assert_ne!(bad, src);
        let m = project(&dir, &bad, true, 3, &[0]);
        assert_eq!(m["not_emitted"][0]["verdict"], "violated");
    }
    let moved = src.replacen("            w,\n", "            w + 1,\n", 1);
    assert_ne!(moved, src);
    project(&dir, &moved, true, 3, &[0, 1]);

    // Independently renumbering the variables of the two expressions
    // would make this exchange of components appear to preserve the word.
    let swapped = src.replace("(a & 65535) | ((b", "(b & 65535) | ((a");
    assert_ne!(swapped, src);
    let m = project(&dir, &swapped, true, 3, &[1]);
    assert_eq!(m["not_emitted"][0]["verdict"], "violated");

    // Both online implementations share the imported updates and digest.
    // Mutate each in isolation. Only the independent equation and its
    // use inside the envelope should lose their proofs.
    let path = dir.join("deflate/envelope.hl");
    let original = fs::read_to_string(&path).unwrap();
    for (from, to) in [("% 65521;", "% 65520;"), ("b << 16", "b << 15")] {
        let changed = original.replacen(from, to, 1);
        assert_ne!(original, changed);
        fs::write(&path, changed).unwrap();
        let m = project(&dir, &src, true, 3, &[1]);
        if from == "b << 16" {
            assert_eq!(m["not_emitted"][0]["verdict"], "violated");
        }
    }
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn meter_dispatch_replays_its_own_equations_in_either_order() {
    let dir = scratch("meter-dispatch");
    let src = fs::read_to_string(repo().join("tests/lean/verification/meter_dispatch.hl")).unwrap();
    project(&dir, &src, false, 3, &[2]);
    let proof = check(&dir, &src);
    assert!(proof.contains("theorem route_observation_0 (x0 : BitVec 64)"));
    audit_clean(&dir, "pkg", "checked", 3);
    let outer = "    dueAmount: require refines(all charges, due);";
    let last = "    billedAmount: require refines(all settlements, billed);";
    let reversed = src
        .replace(outer, "")
        .replace(last, &format!("{last}\n{outer}"));
    assert_ne!(reversed, src);
    project(&dir, &reversed, true, 3, &[0, 1, 2]);
    for (from, to, rows) in [
        ("settle(xs, 7, fee)", "settle(xs, 8, fee)", &[1, 2][..]),
        (
            "Reading::Fault(n) -> n,",
            "Reading::Fault(n) -> n + 1,",
            &[1],
        ),
        ("total(t) + (x & 15)", "total(t) + (x & 31)", &[2]),
        ("(m & 255)", "(m & 15)", &[2]),
    ] {
        let bad = src.replacen(from, to, 1);
        assert_ne!(bad, src);
        project(&dir, &bad, true, 3, rows);
    }
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn initialized_comparison_preserves_the_input_of_a_larger_equation() {
    let dir = scratch("ticket-label");
    // clip -> low is true, but using it inside code(clip(q))
    // hides the input of display -> label. The choice equation
    // must be established locally on an initialized register.
    let src = r#"type Tickets { line: Line = Line::End; }
type Line = enum { End, Next(Int, Tickets) };
type Route { zone: Zone = Zone::Closed; }
type Zone = enum { Closed, Lane(Int) };

fn choose(xs: Tickets, zone: Int) -> Route {
    return match xs.line {
        Line::End -> Route { zone: Zone::Closed },
        Line::Next(x, t) -> if x < 0 { choose(t, x & 63) }
        else { if (zone * 128 + (x & 127)) % 7 == 0 {
            Route { zone: Zone::Lane(x) }
        } else { Route { zone: Zone::Closed } } },
    };
}
fn assign(xs: Tickets, zone: Int) -> Route {
    return match xs.line {
        Line::End -> Route { zone: Zone::Closed },
        Line::Next(x, t) -> if x < 0 { assign(t, x & 63) }
        else { if ((zone & 63) * 2 + (x & 127)) % 7 == 0 {
            Route { zone: Zone::Lane(x) }
        } else { Route { zone: Zone::Closed } } },
    };
}
fn clip(q: Route) -> Route {
    return match q.zone {
        Zone::Closed -> Route { zone: Zone::Closed },
        Zone::Lane(x) -> Route { zone: Zone::Lane(x & 15) },
    };
}
fn low(q: Route) -> Route {
    return match q.zone {
        Zone::Closed -> Route { zone: Zone::Closed },
        Zone::Lane(x) -> Route { zone: Zone::Lane(15 & x) },
    };
}
fn code(q: Route) -> Int {
    return match q.zone {
        Zone::Closed -> -1,
        Zone::Lane(x) -> 100 + x,
    };
}
fn display(q: Route) -> Int { return code(clip(q)); }
fn label(q: Route) -> Int {
    return match q.zone {
        Zone::Closed -> -1,
        Zone::Lane(x) -> 100 + (x & 15),
    };
}
fn route(xs: Tickets) -> Int { return display(choose(xs, 2)); }
fn printed(xs: Tickets) -> Int { return label(assign(xs, 2)); }

group clips = { clip };
group codes = { display };
group assignments = { choose };
group tickets = { route };
claims {
    lane: require refines(all clips, low);
    view: require refines(all codes, label);
    choice: require refines(all assignments, assign);
    result: require refines(all tickets, printed);
}
fn main() {
    let xs = Tickets { line: Line::Next(17, Tickets { }) };
    std::test::assert(route(xs) == 101, "open lane");
}
"#;
    let a = "    lane: require refines(all clips, low);";
    let b = "    result: require refines(all tickets, printed);";
    let swapped = src.replace(a, "SWAP").replace(b, a).replace("SWAP", b);
    assert_ne!(src, swapped);
    project(&dir, &swapped, true, 4, &[0, 1, 3]);
    let m = project(&dir, src, true, 4, &[0, 1, 3]);
    assert_eq!(m["not_emitted"][0]["verdict"], "violated");
    assert!(m["not_emitted"][0]["reason"]
        .as_str()
        .unwrap()
        .contains("Next(0, End()), -1"));
    audit_coverage(&dir, "pkg", "checked", 4, &[2]);
    let standalone = src.replace("    choice: require refines(all assignments, assign);", "");
    project(&dir, &standalone, true, 3, &[0, 1, 2]);
    let changed = standalone.replace("assign(xs, 2)", "assign(xs, 3)");
    assert_ne!(standalone, changed);
    project(&dir, &changed, true, 3, &[0, 1]);
    for bad in [
        src.replace("xs, 2)", "xs, 128)"),
        src.replace("63) * 2", "63) * 3"),
        src.replace("choose(t, x & 63)", "choose(t, x & 127)"),
    ] {
        assert_ne!(src, bad);
        project(&dir, &bad, true, 4, &[0, 1]);
    }
    fs::remove_dir_all(dir).unwrap();
}

fn writer_roundtrip_source() -> String {
    let [.., routed] = decoder_programs();
    let (base, _) = routed.split_once("fn main()").unwrap();
    let base = base
        .replace("group unpacked =", "group extractors =")
        .replace("all unpacked,", "all extractors,")
        .replace("    totalBytes\n};",
            "    totalBytes, padded, unpacked, relative, tokens, restored, payload, observed, openFrame, contents, stamped, original, compress, exchange\n};");
    let zlib = deflate_entry("zlib");
    let (writer, _) = zlib.split_once("group clipped").unwrap();
    format!(
        r#"{base}{writer}claims {{ stamp: require refines(all sums, original); }}
fn replayStream(xs: Octets, n: Int) -> Output {{
    return inflateSinglePass(compress(xs), n);
}}
group restoredStreams = {{ exchange, replayStream }};
claims {{ roundtrip: require refines(all restoredStreams, observed); }}
fn main() {{
    let input = put(0, put(255, put(144, put(7, Octets {{ }}))));
    std::test::assert(totalBytes(replayStream(input, 4)) == 406, "complete checksum");
    std::test::assert(status(replayStream(input, 3)) == 5, "room");
}}
"#
    )
}

fn reverse_laws(src: &str) -> String {
    // Move all laws together and put the dependent claim first.
    let mut rows = Vec::new();
    let mut body = String::new();
    let mut rest = src;
    while let Some((prefix, tail)) = rest.split_once("claims {") {
        body.push_str(prefix);
        let (claims, suffix) = tail.split_once('}').unwrap();
        rows.extend(claims.split(';').map(str::trim).filter(|s| !s.is_empty()));
        rest = suffix;
    }
    body.push_str(rest);
    rows.reverse();
    body.replace(
        "fn main()",
        &format!("claims {{\n    {};\n}}\nfn main()", rows.join(";\n    ")),
    )
}

#[test]
fn one_writer_round_trips_through_both_readers_with_all_decoder_laws() {
    let dir = scratch("m3-framed-writer");
    copy_deflate(&dir);
    let src = writer_roundtrip_source();
    let all = (0..42).collect::<Vec<_>>();
    let m = project(&dir, &src, true, 42, &all);
    assert_eq!(m["theorems"][41]["name"], "roundtrip");
    assert!(m["sequence_bounds"].as_array().unwrap().iter().any(|b| {
        b["ordinal"] == 41
            && b["argument"] == 1
            && b["word_fit"]["theorem"] == "c_41_capacity_bytes"
    }));
    let reversed = reverse_laws(&src);
    let m = project(&dir, &reversed, true, 42, &all);
    assert_eq!(m["theorems"][0]["name"], "roundtrip");
    // First change only the second caller, then only the shared writer.
    // All decoder laws and five local writer equations still hold.
    let reject = |source: &str| {
        let m = project(&dir, source, true, 42, &all[..41]);
        assert_eq!(m["not_emitted"][0]["name"], "roundtrip");
        assert_eq!(m["not_emitted"][0]["verdict"], "violated");
        let proof = fs::read_to_string(dir.join("pkg/Proofs.lean")).unwrap();
        assert!(!proof.contains("theorem c_41 :"));
    };
    let extra = src.replace(
        "inflateSinglePass(compress(xs), n);",
        "inflateSinglePass(compress(xs), n + 1);",
    );
    assert_ne!(src, extra);
    reject(&extra);
    let path = dir.join("deflate/envelope.hl");
    let original = fs::read_to_string(&path).unwrap();
    let changed = original.replace(
        "wrap(encode(xs), adler(xs, 1, 0))",
        "wrap(encode(xs), adler(xs, 0, 0))",
    );
    assert_ne!(original, changed);
    fs::write(path, changed).unwrap();
    reject(&src);
    fs::remove_dir_all(dir).unwrap();
}

fn fused_writer() -> &'static str {
    r#"fn trailerBytes(w: Int) -> Octets {
    return put((w >> 24) & 255, put((w >> 16) & 255, put((w >> 8) & 255,
        put(w & 255, Octets { node: Item::End }))));
}

// Keep the partial octet until the end. Fill the final cell before
// attaching the four checksum octets, never emit an empty extra cell.
fn serialize(xs: Tape, used: Int, cell: Int, check: Int) -> Octets {
    return match xs.node {
        Bit::End -> if used == 0 { trailerBytes(check) }
            else { put(cell, trailerBytes(check)) },
        Bit::Next(x, t) -> if used == 7 {
            put(cell | ((x & 1) << 7), serialize(t, 0, 0, check))
        } else { serialize(t, used + 1, cell | place(used, x & 1), check) },
    };
}
fn separate(xs: Tape, used: Int, cell: Int, check: Int) -> Octets {
    return annex(pack(xs, used, cell), check);
}
fn writeFrame(xs: Octets) -> Octets {
    return put(120, put(1, serialize(frame(xs), 0, 0, adler(xs, 1, 0))));
}
group serializers = { serialize };
claims { adjacent: require refines(all serializers, separate); }
"#
}

#[test]
fn the_packed_writer_and_fused_writer_share_the_complete_frame_specification() {
    let dir = scratch("m3-fused-frame");
    copy_deflate(&dir);
    let checksum = fs::read_to_string(repo().join("tests/lean/verification/checksum.hl")).unwrap();
    let (before, main) = checksum.split_once("fn main() {").unwrap();
    let before = before
        .replace(
            "Octets, Item, put,",
            "Octets, Item, put, Tape, Bit, frame, place, annex, pack, inflate,",
        )
        .replace(
            "group frames = { compress };",
            "group frames = { compress, writeFrame };",
        );
    // Use the same independent weighted trailer, including the exact
    // header and final partial cell. The helper quantifies all four inputs.
    let writer = fused_writer();
    let src = format!(
        r#"{before}{writer}fn main() {{
    let x = put(0, put(144, put(7, put(210, put(255, Octets {{ }})))));
    std::test::assert(status(inflate(writeFrame(x), 5)) == 0, "write");
    std::test::assert(totalBytes(inflate(writeFrame(x), 5)) == 616, "bytes");{main}"#
    );
    let others = &[0, 1, 2, 4, 5, 6];
    let m = project(&dir, &src, false, 7, others);
    assert_eq!(m["not_emitted"][0]["name"], "written");
    let proof = check(&dir, &src);
    assert!(proof.contains("theorem c_3_projection"));
    assert!(proof.contains("theorem c_6_projection"));

    for (from, to) in [
        (
            "frame(xs), 0, 0, adler(xs, 1, 0)",
            "frame(xs), 0, 0, adler(xs, 0, 0)",
        ),
        ("put(120, put(1, serialize", "put(120, put(2, serialize"),
    ] {
        assert_eq!(src.matches(from).count(), 1);
        let m = project(&dir, &src.replace(from, to), true, 7, others);
        assert_eq!(m["not_emitted"][0]["name"], "written");
        assert_eq!(m["not_emitted"][0]["verdict"], "violated");
    }
    for (from, to) in [
        ("put((w >> 24) & 255", "put((w >> 16) & 255"),
        (
            "else { put(cell, trailerBytes(check)) }",
            "else { trailerBytes(check) }",
        ),
    ] {
        assert_eq!(src.matches(from).count(), 1);
        let m = project(&dir, &src.replace(from, to), true, 7, &[0, 1, 2, 4, 5]);
        assert_eq!(m["not_emitted"][0]["name"], "written");
        assert_eq!(m["not_emitted"][0]["verdict"], "violated");
        assert_eq!(m["not_emitted"][1]["name"], "adjacent");
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn queued_tasks_check_both_markers_and_the_final_count_after_substitution() {
    let dir = scratch("m3-marked-queue");
    let src = r#"type Jobs { node: Queue = Queue::End; }
type Queue = enum { End, Task(Int, Jobs) };
fn task(k: Int, rest: Jobs) -> Jobs { return Jobs { node: Queue::Task(k, rest) }; }
fn label(xs: Jobs, by: Int) -> Jobs {
    return match xs.node {
        Queue::End -> Jobs { node: Queue::End },
        Queue::Task(k, rest) -> task(k + by, label(rest, by)),
    };
}
fn finish(xs: Jobs, mark: Int) -> Jobs {
    return match xs.node {
        Queue::End -> task(mark, Jobs { node: Queue::End }),
        Queue::Task(k, rest) -> task(k, finish(rest, mark)),
    };
}
fn batch(xs: Jobs, by: Int, mark: Int) -> Jobs {
    return finish(label(xs, by), mark);
}
fn emit(xs: Jobs, by: Int, mark: Int) -> Jobs {
    return match xs.node {
        Queue::End -> task(mark, Jobs { node: Queue::End }),
        Queue::Task(k, rest) -> task(k + by, emit(rest, by, mark)),
    };
}
fn ticketCount(xs: Jobs) -> Int {
    return match xs.node {
        Queue::End -> 0,
        Queue::Task(k, rest) -> 1 + ticketCount(rest),
    };
}
fn countFrom(xs: Jobs, n: Int) -> Int {
    return match xs.node {
        Queue::End -> n,
        Queue::Task(k, rest) -> countFrom(rest, n + 1),
    };
}
fn count(xs: Jobs) -> Int { return countFrom(xs, 0); }
fn send(xs: Jobs, by: Int, mark: Int) -> Jobs {
    return task(mark, task(by, emit(xs, by, countFrom(xs, 0))));
}
fn seal(xs: Jobs, by: Int, mark: Int, n: Int) -> Jobs {
    return task(mark, task(by, finish(xs, n)));
}
fn stamped(xs: Jobs, by: Int) -> Jobs { return label(xs, by); }
fn expected(xs: Jobs, by: Int, mark: Int) -> Jobs {
    return seal(stamped(xs, by), by, mark, ticketCount(xs));
}
group finalizers = { emit };
group queues = { send };
group totals = { count };
claims {
    counts: require refines(all totals, ticketCount);
    complete: require refines(all queues, expected);
    marked: require refines(all finalizers, batch);
}
fn first(xs: Jobs) -> Int {
    return match xs.node {
        Queue::End -> -1,
        Queue::Task(k, rest) -> k,
    };
}
fn main() {
    let jobs = task(9, task(3, Jobs { }));
    std::test::assert(first(send(jobs, 2, 7)) == 7, "marker");
}
"#;
    project(&dir, src, false, 3, &[0, 2]);
    let proof = check(&dir, src);
    assert!(proof.contains("theorem c_1_projection"));
    for (from, to) in [
        (
            "seal(stamped(xs, by), by, mark",
            "seal(stamped(xs, by), mark, by",
        ),
        (
            "emit(xs, by, countFrom(xs, 0))",
            "emit(xs, by, countFrom(xs, 1))",
        ),
    ] {
        assert_eq!(src.matches(from).count(), 1);
        let m = project(&dir, &src.replace(from, to), true, 3, &[0, 2]);
        assert_eq!(m["not_emitted"][0]["name"], "complete");
    }
    let wrong = src.replace("task(k + by, emit(rest", "task(k - by, emit(rest");
    assert_ne!(wrong, src);
    let m = project(&dir, &wrong, true, 3, &[0]);
    assert_eq!(m["not_emitted"][0]["verdict"], "violated");
    assert_eq!(m["not_emitted"][1]["verdict"], "violated");
    fs::remove_dir_all(dir).unwrap();
}

fn paired_roundtrip_source() -> String {
    let program = writer_roundtrip_source();
    let (before, _) = program.split_once("fn main()").unwrap();
    // Disambiguate the envelope operation from bit placement, and
    // the checksum over input octets from the one over output bytes.
    let before = before.replace("place(", "placeField(").replace(
        "original, compress, exchange",
        "original, compress, exchange, annex, pack, frame, encode, adler, wrap, place",
    );
    let checksum = deflate_entry("checksum");
    let (checksum, _) = checksum.split_once("// Classify an arbitrary").unwrap();
    let mut checksum = checksum.to_string();
    for name in [
        "weightedTrailer",
        "lengthResidue",
        "weightedSum",
        "octetSum",
        "halves",
        "combined",
    ] {
        let distinct = format!("input{}{}", name[..1].to_uppercase(), &name[1..]);
        checksum = checksum.replace(name, &distinct);
    }
    let writer = fused_writer();
    format!(
        r#"{before}{checksum}group checksums = {{ trailerValue }};
claims {{ residue: require refines(all checksums, inputWeightedTrailer); }}
{writer}group encoders = {{ writeFrame, compress }};
claims {{ written: require refines(all encoders, expectedFrame); }}

fn scalarWritten(xs: Octets, n: Int) -> Output {{
    return inflate(writeFrame(xs), n);
}}
fn streamedWritten(xs: Octets, n: Int) -> Output {{
    return inflateSinglePass(writeFrame(xs), n);
}}
group writtenStreams = {{ scalarWritten, streamedWritten }};
claims {{ receive: require refines(all writtenStreams, observed); }}
fn main() {{
    let x = put(0, put(144, put(7, put(210, put(255, Octets {{ }})))));
    std::test::assert(status(scalarWritten(x, 5)) == 0, "ordinary");
    std::test::assert(totalBytes(streamedWritten(x, 5)) == 616, "streamed");
    std::test::assert(status(streamedWritten(x, 4)) == 5, "room");
}}
"#
    )
}

#[test]
fn both_writers_round_trip_through_both_readers_in_either_claim_order() {
    let dir = scratch("m3-paired-writers");
    copy_deflate(&dir);
    let src = paired_roundtrip_source();
    let all = (0..46).collect::<Vec<_>>();
    for (program, ordinal) in [(&src, 45usize), (&reverse_laws(&src), 0)] {
        let m = project(&dir, program, true, 46, &all);
        assert_eq!(m["theorems"][ordinal]["name"], "receive");
        let bound = format!("c_{ordinal}_capacity_bytes");
        assert!(m["sequence_bounds"].as_array().unwrap().iter().any(|b| {
            b["ordinal"] == ordinal && b["argument"] == 1 && b["word_fit"]["theorem"] == bound
        }));
        let proof = fs::read_to_string(dir.join("pkg/Proofs.lean")).unwrap();
        assert!(proof.contains(&format!("theorem c_{ordinal}_projection :")));
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_changed_caller_or_writer_invalidates_only_dependent_round_trips() {
    let dir = scratch("m3-paired-writer-mutations");
    copy_deflate(&dir);
    let src = paired_roundtrip_source();
    let all = (0..46).collect::<Vec<_>>();
    for (from, to, unaffected, failures) in [
        (
            "inflateSinglePass(writeFrame(xs), n);",
            "inflateSinglePass(writeFrame(xs), n + 1);",
            45,
            &["receive"][..],
        ),
        (
            "frame(xs), 0, 0, adler(xs, 1, 0)",
            "frame(xs), 0, 0, adler(xs, 0, 0)",
            44,
            &["written", "receive"][..],
        ),
    ] {
        assert_eq!(src.matches(from).count(), 1);
        let m = project(&dir, &src.replace(from, to), true, 46, &all[..unaffected]);
        let proof = fs::read_to_string(dir.join("pkg/Proofs.lean")).unwrap();
        for (i, name) in failures.iter().enumerate() {
            assert_eq!(m["not_emitted"][i]["name"], *name);
            assert_eq!(m["not_emitted"][i]["verdict"], "violated");
            assert!(!proof.contains(&format!("theorem c_{} :", unaffected + i)));
        }
    }
    fs::remove_dir_all(dir).unwrap();
}

fn supplied_trailer_source() -> String {
    let program = paired_roundtrip_source();
    let (before, _) = program.split_once("fn main()").unwrap();
    let before = before.replace("adler, wrap, place", "adler, wrap, place, normalized");
    let checksum = deflate_entry("checksum");
    let (_, tail) = checksum.split_once("fn emitStatus(").unwrap();
    let (input, _) = tail.split_once("group inspections").unwrap();
    let input = input
        .replace("reported", "reportInput")
        .replace("weightedTrailer", "inputWeightedTrailer");

    format!(
        r#"{before}fn emitStatus({input}
group suppliedMessages = {{ checkedMessage }};
group withTrailer = {{ readMessage }};
claims {{
    messageBytes: require refines(all suppliedMessages, reportInput);
    messageStatus: require refines(all withTrailer, messageSpec);
}}
fn supplied(xs: Octets, w: Int) -> Octets {{ return wrap(encode(xs), w); }}
fn scalarRead(xs: Octets, n: Int, w: Int) -> Output {{
    return inflate(supplied(xs, w), n);
}}
fn streamingRead(xs: Octets, n: Int, w: Int) -> Output {{
    return inflateSinglePass(supplied(xs, w), n);
}}
fn expectedRead(xs: Octets, n: Int, w: Int) -> Output {{
    return limit(emitStatus(xs, inputWeightedTrailer(xs), w & 4294967295), n);
}}
group receiving = {{ scalarRead, streamingRead }};
claims {{ arbitraryTrailer: require refines(all receiving, expectedRead); }}
fn main() {{
    let x = put(255, Octets {{ }});
    std::test::assert(status(scalarRead(x, 1, 16777472)) == 0, "valid");
    std::test::assert(status(streamingRead(x, 1, 16777473)) == 6, "invalid");
    std::test::assert(totalBytes(streamingRead(x, 1, 16777473)) == 255, "prefix");
    std::test::assert(status(streamingRead(x, 0, 16777473)) == 5, "full");
}}
"#
    )
}

#[test]
fn supplied_trailer_checks_error_precedence_in_both_decoders_and_both_orders() {
    let dir = scratch("m3-supplied-checksum");
    copy_deflate(&dir);
    let src = supplied_trailer_source();
    let all = (0..49).collect::<Vec<_>>();
    for (program, ordinal) in [(&src, 48usize), (&reverse_laws(&src), 0)] {
        let m = project(&dir, program, true, 49, &all);
        assert_eq!(m["theorems"][ordinal]["name"], "arbitraryTrailer");
        assert_eq!(
            m["theorems"][if ordinal == 0 { 1 } else { 47 }]["name"],
            "messageStatus"
        );
        let bound = format!("c_{ordinal}_capacity_bytes");
        assert!(m["sequence_bounds"].as_array().unwrap().iter().any(|b| {
            b["ordinal"] == ordinal && b["argument"] == 1 && b["word_fit"]["theorem"] == bound
        }));
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn supplied_trailer_keeps_the_input_word_and_capacity_distinct() {
    let dir = scratch("m3-supplied-mutations");
    copy_deflate(&dir);
    let src = supplied_trailer_source();
    for (from, to) in [
        (
            "inflateSinglePass(supplied(xs, w), n);",
            "inflateSinglePass(supplied(xs, w ^ 1), n);",
        ),
        (
            "inflate(supplied(xs, w), n);",
            "inflate(supplied(xs, w), n + 1);",
        ),
    ] {
        assert_eq!(src.matches(from).count(), 1);
        let m = project(
            &dir,
            &src.replace(from, to),
            true,
            49,
            &(0..48).collect::<Vec<_>>(),
        );
        assert_eq!(m["not_emitted"][0]["name"], "arbitraryTrailer");
        assert_eq!(m["not_emitted"][0]["verdict"], "violated");
        let proof = fs::read_to_string(dir.join("pkg/Proofs.lean")).unwrap();
        assert!(!proof.contains("theorem c_48 :"));
    }
    fs::remove_dir_all(dir).unwrap();
}

// Use the actual fixed reader and keep the continuation of the plan
// observable, including unread bits and every argument to the next stage.
const FIXED_FIELDS: &str = r#"
import "./deflate" as wire {
    Plan, Action, Tape, bit, eight, parse, distanceBase, distanceExtra, copies, fused, status
};

// The reserved literal/length codes and distance codes must reject
// without inspecting a suffix. The low bit selects either member.
fn badLength(t: Tape, x: Int, last: Int) -> Plan {
    return parse(eight(198 | (x & 1), t), 1, 0, 0, 0, 1, 1, last);
}
fn invalid(t: Tape, x: Int, last: Int) -> Plan { return Plan { node: Action::Reserved }; }
fn five(x: Int, t: Tape) -> Tape {
    return bit(x >> 4, bit(x >> 3, bit(x >> 2, bit(x >> 1, bit(x, t)))));
}
fn badDistance(t: Tape, x: Int, len: Int, last: Int) -> Plan {
    return parse(five(30 | (x & 1), t), 3, 0, 0, len, 1, 1, last);
}
fn invalidDistance(t: Tape, x: Int, len: Int, last: Int) -> Plan {
    return Plan { node: Action::Reserved };
}
group badLengths = { badLength };
group badDistances = { badDistance };
claims {
    reservedLength: require refines(all badLengths, invalid);
    reservedDistance: require refines(all badDistances, invalidDistance);
}
fn readDistance(t: Tape, x: Int, len: Int, last: Int) -> Plan {
    return parse(five(x, t), 3, 0, 0, len, 1, 1, last);
}
fn distance(t: Tape, x: Int, len: Int, last: Int) -> Plan {
    return if (x & 31) < 4 {
        copies(len, (x & 31) + 1, parse(t, 1, 0, 0, 0, 1, 1, last))
    } else { if (x & 31) < 30 {
        parse(t, 4, distanceExtra(x & 31), distanceBase(x & 31), len, 1, 1, last)
    } else { Plan { node: Action::Reserved } } };
}
group distances = { readDistance };
claims {
    offset: require refines(all distances, distance);
}
fn main() {
    let end = Tape { };
    std::test::assert(status(fused(badLength(end, -1, 1), 1)) == 3, "reserved symbol");
    std::test::assert(status(fused(badDistance(end, 0, 3, 0), 1)) == 3, "reserved distance");
}
"#;

#[test]
fn guarded_distance_fields_check_the_whole_plan_and_both_reserved_pairs() {
    let dir = scratch("m3-fixed-fields");
    copy_deflate(&dir);
    project(&dir, FIXED_FIELDS, false, 3, &[0]);
    let proof = check(&dir, FIXED_FIELDS);
    assert!(proof.contains("theorem c_2_projection"));
    audit_clean(&dir, "pkg", "audit", 3);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn guarded_distance_fields_preserve_the_bits_count_and_unread_suffix() {
    let dir = scratch("m3-fixed-fields-negative");
    copy_deflate(&dir);
    for (from, to, remaining, verdict) in [
        ("198 |", "197 |", [1, 2], "violated"),
        ("30 |", "28 |", [0, 2], "violated"),
        ("(x & 31) + 1", "(x & 31) + 2", [0, 1], "violated"),
        (
            "distanceBase(x & 31), len",
            "distanceBase(x & 31), len + 1",
            [0, 1],
            "uncertified",
        ),
        ("parse(t, 4", "parse(Tape { }, 4", [0, 1], "uncertified"),
        ("x >> 4", "x >> 3", [0, 1], "uncertified"),
    ] {
        assert_eq!(FIXED_FIELDS.matches(from).count(), 1);
        let src = FIXED_FIELDS.replace(from, to);
        let m = project(&dir, &src, true, 3, &remaining);
        let missing = &m["not_emitted"][0];
        assert_eq!(missing["verdict"], verdict);
        let ordinal = missing["ordinal"].as_u64().unwrap();
        let proof = fs::read_to_string(dir.join("pkg/Proofs.lean")).unwrap();
        assert!(!proof.contains(&format!("theorem c_{ordinal} :")));
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn guarded_log_delivery_requires_every_argument_of_the_retained_call() {
    let src = r#"
type Log { node: Item = Item::End; }
type Item = enum { End, Error, Event(Int, Log) };
fn retain(n: Int, t: Log) -> Log {
    return if n < 0 { t } else { Log { node: Item::Event(n, t) } };
}
fn batch(n: Int, t: Log) -> Log {
    return retain(n, retain(n, retain(n, retain(n, retain(n, retain(n,
        retain(n, retain(n, retain(n, retain(n, retain(n, retain(n, t))))))))))));
}
fn route(t: Log, n: Int, x: Int) -> Log {
    return if (x & 15) > 14 { Log { node: Item::Error } } else { batch(n, t) };
}
fn expected(t: Log, n: Int, x: Int) -> Log {
    return if (x & 15) == 15 { Log { node: Item::Error } } else { batch(n, t) };
}
group deliveries = { route };
claims { routed: require refines(all deliveries, expected); }
fn main() {}
"#;
    let dir = scratch("m3-log-delivery");
    project(&dir, src, false, 1, &[]);
    check(&dir, src);
    audit_clean(&dir, "pkg", "audit", 1);
    for (from, to) in [
        ("batch(n, t) };", "batch(n + 1, t) };"),
        ("batch(n, t) };", "batch(n, Log { }) };"),
        ("> 14", "> 13"),
    ] {
        let changed = src.replacen(from, to, 1);
        assert_ne!(src, changed);
        project(&dir, &changed, true, 1, &[]);
    }
    fs::remove_dir_all(dir).unwrap();
}

// Each transition quantifies over its input word and the remaining tape.
// Later transitions also cover intermediate registers that an initialized
// reader would not reach.
const FIXED_WIDTHS: &str = r#"
import "./deflate" as wire {
    Plan, Action, Tape, bit, seven, parse, endBody, lengthBase, extra
};

// Compare complete plans, including all unread bits at a boundary.
fn firstSeven(t: Tape, x: Int, last: Int) -> Plan {
    return parse(seven(x, t), 1, 0, 0, 0, 1, 1, last);
}
fn firstSpec(t: Tape, x: Int, last: Int) -> Plan {
    return if (x & 127) == 0 { endBody(Plan { node: Action::Boundary(t) }, last) }
    else { if (x & 127) < 24 { more(t, 256 + (x & 127), last) }
        else { parse(t, 1, 7, x & 127, 0, 1, 1, last) } };
}
fn second(t: Tape, x: Int, last: Int) -> Plan {
    return parse(bit(x, t), 1, 7, (x & 255) >> 1, 0, 1, 1, last);
}
fn secondSpec(t: Tape, x: Int, last: Int) -> Plan {
    return if (x & 255) < 192 {
        Plan { node: Action::Literal((x & 255) - 48, parse(t, 1, 0, 0, 0, 1, 1, last)) }
    } else { if (x & 255) < 198 { more(t, 88 + (x & 255), last) }
        else { if (x & 255) < 200 { Plan { node: Action::Reserved } }
            else { parse(t, 1, 8, x & 255, 0, 1, 1, last) } } };
}
fn finalBit(t: Tape, x: Int, last: Int) -> Plan {
    return parse(bit(x, t), 1, 8, (x & 511) >> 1, 0, 1, 1, last);
}
fn finalSpec(t: Tape, x: Int, last: Int) -> Plan {
    return Plan { node: Action::Literal((x & 511) - 256, parse(t, 1, 0, 0, 0, 1, 1, last)) };
}
fn more(t: Tape, c: Int, last: Int) -> Plan {
    return if c < 265 { parse(t, 3, 0, 0, lengthBase(c), 1, 1, last) }
    else { if c == 285 { parse(t, 3, 0, 0, lengthBase(c), 1, 1, last) }
        else { parse(t, 2, extra(c), 0, lengthBase(c), 1, 1, last) } };
}
group atSeven = { firstSeven };
group atEight = { second };
group atNine = { finalBit };
claims {
    sevenBits: require refines(all atSeven, firstSpec);
    eightBits: require refines(all atEight, secondSpec);
    nineBits: require refines(all atNine, finalSpec);
}
fn main() {}
"#;

#[test]
fn fixed_symbol_widths_replay_each_field_at_its_actual_parser_entry() {
    let dir = scratch("m3-fixed-widths");
    copy_deflate(&dir);
    project(&dir, FIXED_WIDTHS, false, 3, &[]);
    let proof = check(&dir, FIXED_WIDTHS);
    assert!(proof.contains("theorem packed_guarded_entry_"));
    audit_clean(&dir, "pkg", "audit", 3);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn fixed_symbol_widths_check_delimiters_widths_and_the_unconsumed_tape() {
    let dir = scratch("m3-fixed-widths-negative");
    copy_deflate(&dir);
    for (from, to, remaining) in [
        ("x & 127) < 24", "x & 127) < 23", [1, 2]),
        ("Boundary(t)", "Boundary(Tape { })", [1, 2]),
        ("x & 255) - 48", "x & 255) - 49", [0, 2]),
        ("x & 255) < 198", "x & 255) < 199", [0, 2]),
        ("x & 511) - 256", "x & 511) - 255", [0, 1]),
        ("8, (x & 511) >> 1", "8, (x & 511) >> 2", [0, 1]),
    ] {
        assert_eq!(FIXED_WIDTHS.matches(from).count(), 1);
        project(&dir, &FIXED_WIDTHS.replace(from, to), true, 3, &remaining);
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn shifted_queue_fields_check_the_scale_starting_value_and_suffix() {
    let dir = scratch("m3-queue-fields");
    let src = r#"
type Queue { item: Packet = Packet::Empty; }
type Packet = enum { Empty, Held, Continue(Int, Queue) };
fn channel(x: Int) -> Int { return (((0 + ((x >> 6) & 3)) * 4 + ((x >> 4) & 3)) * 4 + ((x >> 2) & 3)) * 4 + (x & 3); }
fn route(q: Queue, x: Int, closed: Int) -> Queue {
    return if channel(x) == 0 { if closed == 0 { q } else { Queue { item: Packet::Held } } }
    else { Queue { item: Packet::Continue(channel(x), q) } };
}
fn direct(q: Queue, x: Int, closed: Int) -> Queue {
    return if (x & 255) == 0 { if closed == 0 { q } else { Queue { item: Packet::Held } } }
    else { Queue { item: Packet::Continue(x & 255, q) } };
}
group routes = { route };
claims { retained: require refines(all routes, direct); }
fn main() {}
"#;
    project(&dir, src, false, 1, &[]);
    let proof = check(&dir, src);
    assert!(proof.contains("theorem packed_guarded_entry_"));
    audit_clean(&dir, "pkg", "audit", 1);
    for (from, to) in [
        ("x >> 6", "x >> 5"),
        (" * 4 + (x & 3)", " * 2 + (x & 3)"),
        ("Continue(channel(x), q)", "Continue(channel(x), Queue { })"),
        ("0 + ((x", "1 + ((x"),
    ] {
        assert_eq!(src.matches(from).count(), 1);
        project(&dir, &src.replace(from, to), true, 1, &[]);
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn masked_lookahead_replays_the_complete_plan_through_the_fixed_reader() {
    let dir = scratch("m3-full-lookahead");
    copy_deflate(&dir);
    let src = fs::read_to_string(repo().join("tests/lean/verification/fixed_lookahead.hl")).unwrap();
    project(&dir, &src, false, 1, &[]);
    let proof = check(&dir, &src);
    assert!(proof.contains("theorem c_0_projection"));
    assert!(proof.contains("HaleIR.Bits.masked"));
    audit_clean(&dir, "pkg", "audit", 1);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn masked_lookahead_retains_the_terminal_flag_and_every_unread_bit() {
    let dir = scratch("m3-full-lookahead-negative");
    copy_deflate(&dir);
    let src = fs::read_to_string(repo().join("tests/lean/verification/fixed_lookahead.hl")).unwrap();
    for (from, to) in [
        (">= 396", ">= 397"),
        ("bit(x >> 1, bit(x, t))) }, last", "bit(x, bit(x, t))) }, last"),
        (">= 4 {", ">= 5 {"),
        ("x & 511) - 256", "x & 511) - 255"),
        ("x & 511) >> 1) - 48", "x & 511) >> 1) - 47"),
        ("bit(x, t))) }, last", "bit(x, t))) }, 1"),
        ("parse(bit(x, t), 1", "parse(t, 1"),
    ] {
        assert_eq!(src.matches(from).count(), 1);
        project(&dir, &src.replace(from, to), true, 1, &[]);
    }
    fs::remove_dir_all(dir).unwrap();
}

const PRIORITY_QUEUE: &str = r#"
type Queue { item: Packet = Packet::Empty; }
type Packet = enum { Empty, Held, Continue(Int, Queue), Fault, Split(Queue), Expired };
fn channel(x: Int) -> Int {
    return (((0 + ((x >> 6) & 3)) * 4 + ((x >> 4) & 3)) * 4 + ((x >> 2) & 3)) * 4 + (x & 3);
}
fn route(q: Queue, x: Int, closed: Int) -> Queue {
    return if channel(x) == 0 { if closed == 0 { q } else { Queue { item: Packet::Held } } }
    else { if channel(x) < 19 { Queue { item: Packet::Split(q) } }
        else { if channel(x) < 70 { Queue { item: Packet::Expired } }
            else { if channel(x) < 251 { Queue { item: Packet::Continue(channel(x), q) } }
                else { Queue { item: Packet::Fault } } } } };
}
fn direct(q: Queue, x: Int, closed: Int) -> Queue {
    return if (x & 255) >= 251 { Queue { item: Packet::Fault } }
    else { if (x & 255) >= 70 { Queue { item: Packet::Continue(x & 255, q) } }
        else { if (x & 255) >= 19 { Queue { item: Packet::Expired } }
            else { if (x & 255) >= 1 { Queue { item: Packet::Split(q) } }
                else { if closed == 0 { q } else { Queue { item: Packet::Held } } } } } };
}
group routes = { route };
claims { order: require refines(all routes, direct); }
fn main() {}
"#;

#[test]
fn masked_queue_rules_prove_reordered_branches_and_reject_an_outside_read() {
    let dir = scratch("m3-range-priority");
    let src = PRIORITY_QUEUE;
    project(&dir, src, false, 1, &[]);
    check(&dir, src);
    audit_clean(&dir, "pkg", "audit", 1);
    for (from, to) in [
        (">= 251", ">= 252"),
        ("x & 255, q", "x & 255, Queue { }"),
        ("closed == 0", "closed == -1"),
    ] {
        project(&dir, &src.replacen(from, to, 1), true, 1, &[]);
    }

    // The original key sees only a byte. Values 0..255 all give
    // the same answer in this mutant, yet 8192 has a different result.
    let outside = src
        .replace(
            "return if (x & 255) >= 251",
            "return if x == 8192 { Queue { item: Packet::Fault } } else { if (x & 255) >= 251",
        )
        .replace("Packet::Held } } } } } };", "Packet::Held } } } } } } };");
    let m = project(&dir, &outside, true, 1, &[]);
    assert_eq!(m["not_emitted"][0]["verdict"], "uncertified");
    let proof = fs::read_to_string(dir.join("pkg/Proofs.lean")).unwrap();
    assert!(!proof.contains("theorem c_0 :"));
    fs::remove_dir_all(dir).unwrap();
}

fn fixed_reader_program() -> String {
    fn definitions(src: &str) -> &str {
        let (_, body) = src.split_once("};").unwrap();
        body.split_once("fn main()").unwrap().0
    }
    let framed = supplied_trailer_source().replacen(
        "    Octets,",
        "    Octets, seven, eight, nine, lengthBase, extra, distanceBase, distanceExtra, copies, fused,",
        1,
    );
    let (base, main) = framed.split_once("fn main()").unwrap();
    let distance = definitions(FIXED_FIELDS).replace("offset:", "checkedDistance:");
    let lookahead =
        fs::read_to_string(repo().join("tests/lean/verification/fixed_lookahead.hl")).unwrap();
    let symbols = definitions(&lookahead)
        .replace("readers", "symbolReaders")
        .replace("prefix:", "symbolPrefix:");
    // The whole reader and the individual stages share the same continuation.
    let widths = definitions(FIXED_WIDTHS).replace("finalBit", "ninthBit");
    let (stages, rest) = widths.split_once("fn more(").unwrap();
    let (_, laws) = rest.split_once("group atSeven").unwrap();
    format!("{base}{distance}{symbols}{stages}group atSeven{laws}fn main(){main}")
}

#[test]
fn fixed_reader_comparisons_coexist_with_both_complete_framed_paths() {
    let dir = scratch("m3-fixed-all-readers");
    copy_deflate(&dir);
    let src = fixed_reader_program();
    let all = (0..56).collect::<Vec<_>>();
    for (program, trailer) in [(&src, 48usize), (&reverse_laws(&src), 7)] {
        let m = project(&dir, program, true, 56, &all);
        assert_eq!(m["theorems"][trailer]["name"], "arbitraryTrailer");
        assert!(m["sequence_bounds"].as_array().unwrap().iter().any(|b| {
            b["ordinal"] == trailer && b["argument"] == 1 && b["word_fit"].is_object()
        }));
    }
    fs::remove_dir_all(dir).unwrap();
}

fn fixed_prefixes(dir: &Path) -> String {
    copy_deflate(dir);
    let base = repo().join("tests/lean/verification");
    fs::copy(
        base.join("fixed_lookahead.hl"),
        dir.join("fixed_lookahead.hl"),
    )
    .unwrap();
    fs::read_to_string(base.join("fixed_prefixes.hl")).unwrap()
}

#[test]
fn supplied_bit_counts_include_an_arbitrary_suffix_and_every_shorter_input() {
    let dir = scratch("m3-supplied-bits");
    let src = fixed_prefixes(&dir);
    project(&dir, &src, false, 2, &[]);
    let proof = check(&dir, &src);
    assert!(proof.contains("theorem c_0_projection"));
    assert!(proof.contains("theorem c_1_projection"));
    assert!(proof.contains("theorem induction_"));
    audit_clean(&dir, "pkg", "audit", 2);
    let (code, out, err) = run(&["run", "--lean-derive", "main.hl"], &dir);
    assert_eq!(code, 0, "{out} {err}");
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn supplied_bit_counts_do_not_let_short_or_reserved_codes_consume_more_input() {
    let dir = scratch("m3-supplied-bits-negative");
    let src = fixed_prefixes(&dir);
    for (from, to) in [
        ("Six(x) -> six(x,", "Six(x) -> seven(x,"),
        ("(x & 127) == 0", "(x & 63) == 0"),
        ("Boundary(bit(x,", "Boundary(bit(x >> 1,"),
        ("(x & 255) < 48", "(x & 255) < 49"),
        (">> 1) == 99", ">> 1) == 98"),
        ("classify(t, x, last)", "classify(t, x, 1)"),
    ] {
        assert_eq!(src.matches(from).count(), 1);
        let m = project(&dir, &src.replace(from, to), true, 2, &[1]);
        assert_eq!(m["not_emitted"][0]["name"], "available");
        assert_eq!(m["theorems"][0]["name"], "symbols::prefix");
        let proof = fs::read_to_string(dir.join("pkg/Proofs.lean")).unwrap();
        assert!(!proof.contains("theorem c_0 :"));
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn masked_queue_jobs_keep_distinct_packed_fields_and_the_original_queue() {
    let dir = scratch("m3-packed-queue-jobs");
    let (routes, main) = PRIORITY_QUEUE.split_once("fn main()").unwrap();
    let jobs = r#"
type Job { task: Change = Change::None; }
type Change = enum { None, Inbound(Int, Int, Queue), Pair(Int, Int, Queue) };
fn update(j: Job) -> Queue {
    return match j.task {
        Change::None -> Queue { item: Packet::Empty },
        Change::Inbound(x, c, q) -> route(q, x, c),
        Change::Pair(x, y, q) -> Queue {
            item: Packet::Continue(channel(x), Queue { item: Packet::Continue(channel(y), q) }),
        },
    };
}
fn expect(j: Job) -> Queue {
    return match j.task {
        Change::None -> Queue { item: Packet::Empty },
        Change::Inbound(x, c, q) -> direct(q, x, c),
        Change::Pair(x, y, q) -> Queue {
            item: Packet::Continue(x & 255, Queue { item: Packet::Continue(y & 255, q) }),
        },
    };
}
group jobs = { update };
claims { orderJobs: require refines(all jobs, expect); }
"#;
    let src = format!("{routes}{jobs}fn main(){main}");
    project(&dir, &src, false, 2, &[]);
    check(&dir, &src);
    audit_clean(&dir, "pkg", "audit", 2);
    for (from, to) in [
        ("y & 255, q", "x & 255, q"),
        ("channel(y), q", "channel(y), Queue { item: Packet::Empty }"),
        ("direct(q, x, c)", "direct(q, x, 1)"),
    ] {
        assert_eq!(src.matches(from).count(), 1);
        project(&dir, &src.replace(from, to), true, 2, &[0]);
    }
    fs::remove_dir_all(dir).unwrap();
}

fn fixed_octets(dir: &Path) -> String {
    fs::write(dir.join("fixed_prefixes.hl"), fixed_prefixes(dir)).unwrap();
    fs::read_to_string(repo().join("tests/lean/verification/fixed_octets.hl")).unwrap()
}

#[test]
fn fixed_octets_recover_the_input_and_compare_both_readers_at_the_symbol_boundary() {
    let dir = scratch("m3-fixed-octets");
    let src = fixed_octets(&dir);
    // Tape reconstruction already works without the opt-in comparison.
    project(&dir, &src, false, 4, &[0]);
    project(&dir, &reverse_laws(&src), true, 4, &[0, 1, 2, 3]);
    let proof = check(&dir, &src);
    assert!(proof.contains("theorem c_0_projection"));
    assert!(proof.contains("theorem c_1_projection"));
    audit_clean(&dir, "pkg", "audit", 4);
    let (code, out, err) = run(&["run", "--lean-derive", "main.hl"], &dir);
    assert_eq!(code, 0, "{out} {err}");
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn fixed_octets_keep_the_ninth_bit_the_seven_remaining_bits_and_the_tail() {
    let dir = scratch("m3-fixed-octets-negative");
    let src = fixed_octets(&dir);
    for (from, to, verdict) in [
        ("((x & 1) << 7)", "((x & 1) << 6)", "violated"),
        (" | (y & 1)", " | ((y >> 1) & 1)", "violated"),
        ("reverseByte(x)) }", "reverseByte(x) + 1) }", "violated"),
        ("bit(y >> 1,", "bit(y >> 2,", "uncertified"),
        (
            "bits(tail)",
            "bits(Octets { node: Item::End })",
            "uncertified",
        ),
    ] {
        assert_eq!(src.matches(from).count(), 1);
        let m = project(&dir, &src.replace(from, to), true, 4, &[2, 3]);
        for row in m["not_emitted"].as_array().unwrap() {
            assert_eq!(row["verdict"], verdict);
        }
    }
    let wrong_flag = src.replace("dispatch(prepare(xs), last)", "dispatch(prepare(xs), 1)");
    let m = project(&dir, &wrong_flag, true, 4, &[0, 2, 3]);
    assert_eq!(m["not_emitted"][0]["name"], "boundary");
    assert_eq!(m["not_emitted"][0]["verdict"], "violated");
    fs::remove_dir_all(dir).unwrap();
}

fn octet_readers() -> String {
    let base = repo().join("tests/lean/verification");
    // Put both callers beside the actual decoder, sharing the very same
    // bits, parser and continuation. Only rename colliding definitions.
    let prefixes = fs::read_to_string(base.join("fixed_prefixes.hl")).unwrap();
    let octets = fs::read_to_string(base.join("fixed_octets.hl")).unwrap();
    let window =
        &prefixes[prefixes.find("type Window").unwrap()..prefixes.find("fn outcome").unwrap()];
    let caller = &octets[octets.find("fn reverseByte").unwrap()..octets.find("fn main()").unwrap()];
    let extra = format!("{window}{caller}")
        .replace("dispatch(", "dispatchWindow(")
        .replace("windows, dispatch)", "windows, dispatchWindow)")
        .replace("five(", "fiveBits(")
        .replace("content:", "windowContent:");
    fixed_reader_program().replace("fn main()", &format!("{extra}fn main()"))
}

fn check_frame_comparisons(dir: &Path, src: &str, count: usize) {
    copy_deflate(dir);
    let all = (0..count).collect::<Vec<_>>();
    for (program, trailer) in [(src, 48usize), (&reverse_laws(src)[..], count - 49)] {
        let m = project(dir, program, true, count, &all);
        assert_eq!(m["theorems"][trailer]["name"], "arbitraryTrailer");
        assert!(m["sequence_bounds"].as_array().unwrap().iter().any(|b| {
            b["ordinal"] == trailer && b["argument"] == 1 && b["word_fit"].is_object()
        }));
    }
}

#[test]
fn a_window_adapter_does_not_displace_the_full_frame_comparisons() {
    let dir = scratch("m3-fixed-window-frames");
    check_frame_comparisons(&dir, &octet_readers(), 59);
    fs::remove_dir_all(dir).unwrap();
}

fn block_readers() -> String {
    let blocks =
        fs::read_to_string(repo().join("tests/lean/verification/fixed_blocks.hl")).unwrap();
    let extra = blocks[blocks.find("fn restOfOctet").unwrap()..blocks.find("fn main()").unwrap()]
        .replace("dispatch(", "dispatchWindow(")
        .replace("readers", "blockReaders")
        .replace("original", "baselineBlock")
        .replace("contents:", "completeTape:");
    octet_readers()
        .replacen("bits, one, finalBit", "bits, highTag, one, finalBit", 1)
        .replace("fn main()", &format!("{extra}fn main()"))
}

#[test]
fn fixed_block_dispatch_does_not_displace_independent_frame_comparisons() {
    let dir = scratch("m3-fixed-block-frames");
    check_frame_comparisons(&dir, &block_readers(), 64);
    fs::remove_dir_all(dir).unwrap();
}

fn resumed_readers() -> String {
    let resumed =
        fs::read_to_string(repo().join("tests/lean/verification/resumed_blocks.hl")).unwrap();
    let extra = resumed[resumed.find("fn resume(").unwrap()..resumed.find("fn main()").unwrap()]
        .replace("original(", "baselineBlock(");
    block_readers().replace("fn main()", &format!("{extra}fn main()"))
}

#[test]
fn resumed_blocks_preserve_the_supplied_trailer_and_capacity_equations() {
    let dir = scratch("m3-resumed-frames");
    check_frame_comparisons(&dir, &resumed_readers(), 67);
    fs::remove_dir_all(dir).unwrap();
}

fn fixed_blocks(dir: &Path) -> String {
    fs::write(dir.join("fixed_octets.hl"), fixed_octets(dir)).unwrap();
    fs::read_to_string(repo().join("tests/lean/verification/fixed_blocks.hl")).unwrap()
}

#[test]
fn fixed_block_dispatch_checks_the_whole_plan_from_the_first_header_bit() {
    let dir = scratch("m3-fixed-blocks");
    let src = fixed_blocks(&dir);
    project(&dir, &src, false, 9, &[0, 3, 7]);
    project(
        &dir,
        &reverse_laws(&src),
        true,
        9,
        &(0..9).collect::<Vec<_>>(),
    );
    let proof = check(&dir, &src);
    assert!(proof.contains("theorem c_2_projection"));
    assert!(proof.contains("theorem c_4_projection"));
    assert!(proof.contains("&&& (6#64)"));
    audit_clean(&dir, "pkg", "audit", 9);
    let (code, out, err) = run(&["run", "--lean-derive", "main.hl"], &dir);
    assert_eq!(code, 0, "{out} {err}");
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn fixed_block_dispatch_preserves_the_test_fallback_and_forwarded_header() {
    let dir = scratch("m3-fixed-blocks-negative");
    let src = fixed_blocks(&dir);
    for (from, to, verdict) in [
        ("(code & 6) == 2", "(code & 6) != 2", "violated"),
        ("(code & 6) == 2", "(code & 6) == 0", "violated"),
        (
            "else { splitAt(payloadBits(xs), code)",
            "else { splitAt(payloadBits(xs), 0)",
            "violated",
        ),
        (
            "classifyPayload(xs, code & 1)",
            "classifyPayload(xs, 1)",
            "uncertified",
        ),
    ] {
        let changed = src.replacen(from, to, 1);
        let m = project(&dir, &changed, true, 9, &[0, 1, 3, 5, 6, 7, 8]);
        for row in m["not_emitted"].as_array().unwrap() {
            assert_eq!(row["verdict"], verdict);
        }
    }
    let changed = src.replace("buffered(xs, headerOf(xs))", "buffered(xs, 3)");
    let m = project(&dir, &changed, true, 9, &[0, 1, 2, 3, 5, 6, 7, 8]);
    assert_eq!(m["not_emitted"][0]["name"], "entire");
    assert_eq!(m["not_emitted"][0]["verdict"], "violated");
    let wrong_bit = src.replace("reverseByte(y) >> 4", "reverseByte(y) >> 5");
    let m = project(&dir, &wrong_bit, true, 9, &[3, 5, 6, 7, 8]);
    assert_eq!(m["not_emitted"][0]["verdict"], "violated");
    let lost_suffix = src.replace("bit(y >> 4,", "bit(y >> 5,");
    project(&dir, &lost_suffix, true, 9, &[3, 5, 6, 7, 8]);
    fs::remove_dir_all(dir).unwrap();
}

// Insert complete declarations without making the fragment responsible
// for the entry point or replacing any part of its signature.
fn before_main(mut program: String, declarations: &str) -> String {
    let index = program.find("fn main()").unwrap();
    program.insert_str(index, declarations);
    program
}

#[test]
fn guarded_history_uses_a_composed_fact_in_the_else_branch_and_through_a_caller() {
    let dir = scratch("m3-guarded-history");
    let base =
        fs::read_to_string(repo().join("tests/lean/verification/packet_formats.hl")).unwrap();
    let src = before_main(
        base,
        r#"fn appendTiny(xs: Feed, oldLog: Feed, enabled: Int) -> Feed {
    return if enabled == 0 { oldLog } else { afterSmall(xs, oldLog) };
}
fn appendWide(xs: Feed, oldLog: Feed, enabled: Int) -> Feed {
    return if enabled == 0 { oldLog } else { afterLarge(xs, oldLog) };
}
fn guarded(xs: Feed, oldLog: Feed) -> Feed {
    return appendTiny(xs, oldLog, digits(xs) & 2);
}
fn reference(xs: Feed, oldLog: Feed) -> Feed {
    return appendWide(xs, oldLog, digits(xs) & 2);
}
group stores = { appendTiny };
group queries = { guarded };
claims {
    historyIf: require refines(all stores, appendWide);
    conditional: require refines(all queries, reference);
}
fn reportSmall(xs: Feed, oldLog: Feed) -> Feed { return join(xs, guarded(xs, oldLog)); }
fn reportWide(xs: Feed, oldLog: Feed) -> Feed { return join(xs, reference(xs, oldLog)); }
group reports = { reportSmall };
claims { checkedHistory: require refines(all reports, reportWide); }
"#,
    );
    project(&dir, &src, false, 7, &[2, 3]);
    project(&dir, &reverse_laws(&src), true, 7, &[0, 1, 2, 3, 4, 5, 6]);
    check(&dir, &src);
    audit_clean(&dir, "pkg", "audit", 7);

    // Same input sorts as the actual guard. Only their resolved
    // dependencies distinguish the irrelevant conditional comparisons.
    let names: Vec<_> = (0..34).map(|i| format!("advance{i}")).collect();
    let definitions = names
        .iter()
        .map(String::as_str)
        .chain(["selectHistory"])
        .map(|name| format!("fn {name}(x: Feed, y: Feed, enabled: Int) -> Feed {{ return if enabled < 0 {{ x }} else {{ y }}; }}"))
        .collect::<Vec<_>>()
        .join("\n");
    let choices = names.join(", ");
    let many = src.replace(
        "fn main()",
        &format!("{definitions}\ngroup choices = {{ {choices} }};\nclaims {{ entry: require refines(all choices, selectHistory); }}\nfn main()"),
    );
    project(&dir, &many, true, 8, &[0, 1, 2, 3, 4, 5, 6, 7]);
    let changed = many.replacen("enabled < 0", "enabled <= 0", 1);
    let m = project(&dir, &changed, true, 8, &[0, 1, 2, 3, 4, 5, 6]);
    assert_eq!(m["not_emitted"][0]["verdict"], "violated");

    for (from, to, keep) in [
        (
            "afterSmall(xs, oldLog)",
            "afterSmall(oldLog, xs)",
            &[0, 1, 2, 3][..],
        ),
        ("enabled == 0", "enabled != 0", &[0, 1, 2, 3]),
        ("{ oldLog } else", "{ xs } else", &[0, 1, 2, 3]),
        ("digits(xs) & 2", "digits(xs) & 1", &[0, 1, 2, 3, 4]),
        (
            "join(xs, guarded(xs, oldLog))",
            "join(oldLog, guarded(xs, oldLog))",
            &[0, 1, 2, 3, 4, 5],
        ),
        (
            "join(xs, guarded(xs, oldLog))",
            "join(xs, guarded(oldLog, xs))",
            &[0, 1, 2, 3, 4, 5],
        ),
        ("join(oldLog, small(xs))", "join(xs, small(xs))", &[1, 2, 3]),
    ] {
        let m = project(&dir, &src.replacen(from, to, 1), true, 7, keep);
        for row in m["not_emitted"].as_array().unwrap() {
            assert_eq!(row["verdict"], "violated");
        }
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn resumed_blocks_keep_the_unaligned_suffix_and_prior_plan() {
    let dir = scratch("m3-resume-blocks");
    fs::write(dir.join("fixed_blocks.hl"), fixed_blocks(&dir)).unwrap();
    let src = fs::read_to_string(repo().join("tests/lean/verification/resumed_blocks.hl")).unwrap();
    project(&dir, &src, false, 12, &[0, 1, 5, 7, 10]);
    project(
        &dir,
        &reverse_laws(&src),
        true,
        12,
        &(0..12).collect::<Vec<_>>(),
    );
    let proof = check(&dir, &src);
    assert!(proof.contains("theorem c_2_projection"));
    audit_clean(&dir, "pkg", "audit", 12);
    let (code, out, err) = run(&["run", "--lean-derive", "main.hl"], &dir);
    assert_eq!(code, 0, "{out} {err}");
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn resumed_blocks_reject_wrong_flags_inputs_and_suffixes_locally() {
    let dir = scratch("m3-resume-blocks-negative");
    fs::write(dir.join("fixed_blocks.hl"), fixed_blocks(&dir)).unwrap();
    let src = fs::read_to_string(repo().join("tests/lean/verification/resumed_blocks.hl")).unwrap();
    for (from, to) in [
        ("blocks(t, suffix(p))", "blocks(t, fuel)"),
        ("blocks(t, suffix(p))", "blocks(fuel, suffix(p))"),
        ("if x == 1 { p }", "if x == 0 { p }"),
    ] {
        let changed = src.replace(from, to);
        let m = project(&dir, &changed, true, 12, &[3, 4, 5, 6, 7, 8, 9, 10, 11]);
        for row in m["not_emitted"].as_array().unwrap() {
            assert_eq!(row["verdict"], "uncertified");
        }
    }
    let empty = src.replace("packed(xs)", "packed(Octets { node: Item::End })");
    let m = project(&dir, &empty, true, 12, &[0, 1, 3, 4, 5, 6, 7, 8, 9, 10, 11]);
    assert_eq!(m["not_emitted"][0]["name"], "fullSequence");
    assert_eq!(m["not_emitted"][0]["verdict"], "violated");
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn dynamic_header_preserves_the_plan_and_both_output_bounds() {
    let dir = scratch("m3-dynamic-header");
    copy_deflate(&dir);
    let src = fs::read_to_string(repo().join("tests/lean/verification/dynamic_header.hl")).unwrap();
    project(&dir, &src, false, 5, &[3]);
    let m = project(&dir, &reverse_laws(&src), true, 5, &[0, 1, 2, 3, 4]);
    for ordinal in [0, 1] {
        assert!(m["sequence_bounds"].as_array().unwrap().iter().any(|b| {
            b["ordinal"] == ordinal && b["argument"] == 1 && b["word_fit"].is_object()
        }));
    }
    let proof = check(&dir, &src);
    assert!(proof.contains("theorem inspect_"));
    assert!(proof.contains("have scaleLeft"));
    audit_clean(&dir, "pkg", "audit", 5);
    let (code, out, err) = run(&["run", "--lean-derive", "main.hl"], &dir);
    assert_eq!(code, 0, "{out} {err}");
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn dynamic_header_checks_short_endings_fields_limit_tail_and_capacity_independently() {
    let dir = scratch("m3-dynamic-header-negative");
    copy_deflate(&dir);
    let src = fs::read_to_string(repo().join("tests/lean/verification/dynamic_header.hl")).unwrap();
    for (from, to, kept) in [
        ("(x & 6) == 4", "(x & 6) == 2", &[3][..]),
        ("Action::Short", "Action::Header", &[3]),
        ("(z & 1) << 3", "(z & 1) << 2", &[3]),
        ("z >> 1", "z >> 2", &[3]),
        ("fields(x, y, z), cap", "fields(y, x, z), cap", &[3]),
        ("fields(x, y, z), cap", "fields(x, y, z), 32", &[1, 3, 4]),
        (
            "bufferedHeader(xs, 32)",
            "bufferedHeader(xs, 30)",
            &[0, 2, 3],
        ),
        (
            "bufferedHeader(xs, 30)",
            "bufferedHeader(xs, 32)",
            &[0, 1, 3, 4],
        ),
        (
            "fused(standard(xs), n)",
            "fused(standard(xs), 0)",
            &[0, 1, 2, 3],
        ),
    ] {
        let m = project(&dir, &src.replacen(from, to, 1), true, 5, kept);
        for row in m["not_emitted"].as_array().unwrap() {
            let refuted = from == "(x & 6) == 4" && row["name"] == "countHeader";
            assert_eq!(
                row["verdict"],
                if refuted { "violated" } else { "uncertified" }
            );
        }
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_two_part_ticket_keeps_the_old_queue_distinct_from_the_unread_tail() {
    let dir = scratch("m3-ticket-parts");
    let src = r#"type Queue { row: Job = Job::Empty; }
type Job = enum { Empty, Ticket(Int, Queue) };

fn add(x: Int, xs: Queue) -> Queue { return Queue { row: Job::Ticket(x, xs) }; }
fn dispatch(xs: Queue, saved: Queue, mode: Int, key: Int) -> Queue {
    return if mode < 0 { add(key, saved) } else { add(mode, add(key, xs)) };
}

fn lastPart(pending: Queue, saved: Queue, mode: Int, low: Int) -> Queue {
    return match pending.row {
        Job::Empty -> saved,
        Job::Ticket(x, rest) -> dispatch(rest, saved, mode, low + 8 * (x & 31)),
    };
}
fn joinParts(pending: Queue, saved: Queue, mode: Int) -> Queue {
    return match pending.row {
        Job::Empty -> saved,
        Job::Ticket(x, rest) -> lastPart(rest, saved, mode, (x & 3) + 4 * ((x >> 2) & 1)),
    };
}
fn complete(pending: Queue, saved: Queue, mode: Int, first: Int) -> Queue {
    return match pending.row {
        Job::Empty -> saved,
        Job::Ticket(y, tail) -> dispatch(tail, saved, mode, (first & 7) | ((y & 31) << 3)),
    };
}
fn explicitKey(pending: Queue, saved: Queue, mode: Int) -> Queue {
    return match pending.row {
        Job::Empty -> saved,
        Job::Ticket(x, rest) -> complete(rest, saved, mode, x),
    };
}
group handlers = { joinParts };
claims { tickets: require refines(all handlers, explicitKey); }
fn main() {}
"#;
    project(&dir, src, false, 1, &[]);
    let proof = check(&dir, src);
    assert!(proof.contains("theorem inspect_"));
    audit_clean(&dir, "pkg", "audit", 1);
    for (from, to) in [
        ("rest, saved, mode, low", "saved, rest, mode, low"),
        ("4 * ((x >> 2)", "2 * ((x >> 2)"),
        ("8 * (x & 31)", "7 * (x & 31)"),
        ("Job::Empty -> saved", "Job::Empty -> pending"),
    ] {
        let m = project(&dir, &src.replacen(from, to, 1), true, 1, &[]);
        assert_eq!(m["not_emitted"][0]["verdict"], "violated");
    }
    fs::remove_dir_all(dir).unwrap();
}

fn mixed_blocks(dir: &Path) -> String {
    fs::write(dir.join("fixed_blocks.hl"), fixed_blocks(dir)).unwrap();
    let base = repo().join("tests/lean/verification");
    for name in ["resumed_blocks.hl", "dynamic_header.hl"] {
        fs::copy(base.join(name), dir.join(name)).unwrap();
    }
    fs::read_to_string(base.join("mixed_blocks.hl")).unwrap()
}

#[test]
fn mixed_blocks_replay_both_guarded_arms_and_their_callers() {
    let dir = scratch("m3-mixed-blocks");
    let src = mixed_blocks(&dir);
    check(&dir, &src);
    audit_clean(&dir, "pkg", "audit", 21);
    fs::remove_dir_all(dir).unwrap();
}

// Order and runtime checks consume only Hale source. Keep the full
// generated package and dependency audit together in the replay test.
#[test]
fn mixed_blocks_keep_the_default_subset_and_run_with_both_arms() {
    let dir = scratch("m3-mixed-blocks-orders");
    let src = mixed_blocks(&dir);
    project(&dir, &src, false, 21, &[6, 8, 11, 16, 18, 19]);
    project(
        &dir,
        &reverse_laws(&src),
        true,
        21,
        &(0..21).collect::<Vec<_>>(),
    );
    fs::write(dir.join("main.hl"), &src).unwrap();
    let (code, out, err) = run(&["run", "--lean-derive", "main.hl"], &dir);
    assert_eq!(code, 0, "{out} {err}");
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn mixed_blocks_keep_the_guard_each_argument_and_the_resumed_plan() {
    let dir = scratch("m3-mixed-negative");
    let src = mixed_blocks(&dir);
    let arms = &[1, 2, 3][..];
    for (from, to, open, verdict) in [
        ("(code & 6) == 4", "(code & 6) == 2", arms, "uncertified"),
        ("sizes(xs, 30)", "sizes(xs, 32)", arms, "uncertified"),
        (
            "sizes(xs, 30), code & 1",
            "sizes(xs, 30), 1",
            arms,
            "uncertified",
        ),
        (
            "sizes(xs, 30)",
            "sizes(Octets { }, 30)",
            arms,
            "uncertified",
        ),
        ("buffered(xs, code)", "buffered(xs, 2)", arms, "violated"),
        (
            "afterKind(t, x, cap)",
            "afterKind(t, x, 32)",
            &[0, 1, 2, 3],
            "uncertified",
        ),
        (
            "mixed(xs, headerOf(xs))",
            "mixed(xs, 0)",
            &[2, 3],
            "violated",
        ),
        ("begin(xs))", "begin(Octets { }))", &[3], "uncertified"),
    ] {
        let kept = (0..21).filter(|n| !open.contains(n)).collect::<Vec<_>>();
        let m = project(&dir, &src.replacen(from, to, 1), true, 21, &kept);
        for row in m["not_emitted"].as_array().unwrap() {
            assert_eq!(row["verdict"], verdict, "{from} -> {to}");
        }
    }
    fs::remove_dir_all(dir).unwrap();
}

fn mixed_history() -> String {
    let base =
        fs::read_to_string(repo().join("tests/lean/verification/packet_formats.hl")).unwrap();
    before_main(
        base,
        r#"fn rotated(xs: Feed, saved: Feed, mode: Int) -> Feed {
    return if mode < 0 { join(small(xs), saved) } else { afterSmall(xs, saved) };
}
fn uncompressed(xs: Feed, saved: Feed, mode: Int) -> Feed {
    return if mode < 0 { join(readings(xs), saved) } else { afterLarge(xs, saved) };
}
group rotations = { rotated };
claims { historyOrder: require refines(all rotations, uncompressed); }
"#,
    )
}

#[test]
fn mixed_history_preserves_each_result_context_with_the_same_guard() {
    let dir = scratch("m3-mixed-history");
    let src = mixed_history();
    project(&dir, &src, false, 5, &[2, 3]);
    project(&dir, &reverse_laws(&src), true, 5, &[0, 1, 2, 3, 4]);
    check(&dir, &src);
    audit_clean(&dir, "pkg", "audit", 5);
    for (from, to, verdict) in [
        ("mode < 0", "mode <= 0", "uncertified"),
        ("small(xs), saved", "small(saved), saved", "violated"),
        ("small(xs), saved", "small(xs), xs", "violated"),
        ("afterSmall(xs, saved)", "afterSmall(saved, xs)", "violated"),
        ("afterSmall(xs, saved)", "join(xs, saved)", "violated"),
    ] {
        let m = project(&dir, &src.replacen(from, to, 1), true, 5, &[0, 1, 2, 3]);
        assert_eq!(m["not_emitted"][0]["verdict"], verdict);
    }
    fs::remove_dir_all(dir).unwrap();
}

fn mixed_frames() -> String {
    let base = repo().join("tests/lean/verification");
    let header = fs::read_to_string(base.join("dynamic_header.hl")).unwrap();
    let mixed = fs::read_to_string(base.join("mixed_blocks.hl")).unwrap();
    let counts = header[header.find("fn remain").unwrap()..header.find("fn main()").unwrap()]
        .replace("fields(", "codeCounts(")
        .replace("buffered(", "fromCounts(")
        .replace("buffered }", "fromCounts }")
        .replace("readers", "countReaders")
        .replace("original:", "originalCounts:")
        .replace("bounded:", "boundedCounts:")
        .replace("baseline", "countBaseline");
    let combined = mixed[mixed.find("fn sizes(").unwrap()..mixed.find("fn main()").unwrap()]
        .replace("original)", "baselineBlock)");
    resumed_readers()
        .replacen(
            "bits, highTag, one",
            "bits, enter, dynBlock, strict, dynDecode, dynScalar, highTag, one",
            1,
        )
        .replace("fn main()", &format!("{counts}{combined}fn main()"))
}

#[test]
fn mixed_frames_preserve_all_independent_reader_and_trailer_equations() {
    let dir = scratch("m3-mixed-frames");
    check_frame_comparisons(&dir, &mixed_frames(), 76);
    fs::remove_dir_all(dir).unwrap();
}

fn nested_packets() -> String {
    before_main(
        mixed_history(),
        r#"fn prepend(xs: Feed, saved: Feed, mode: Int) -> Feed {
    return join(xs, join(saved, rotated(xs, saved, mode)));
}
fn prependReadings(xs: Feed, saved: Feed, mode: Int) -> Feed {
    return join(xs, join(saved, uncompressed(xs, saved, mode)));
}
fn choose(xs: Feed, saved: Feed) -> Feed {
    return prepend(xs, saved, digits(saved));
}
fn original(xs: Feed, saved: Feed) -> Feed {
    return prependReadings(xs, saved, digits(saved));
}
group ready = { prepend };
group chooseFormat = { choose };
claims {
    order: require refines(all ready, prependReadings);
    forwarded: require refines(all chooseFormat, original);
}
"#,
    )
}

#[test]
fn nested_packet_calls_preserve_the_actual_siblings_and_arguments() {
    let dir = scratch("m3-nested-history");
    let src = nested_packets();
    project(&dir, &src, false, 7, &[2, 3]);
    project(&dir, &reverse_laws(&src), true, 7, &[0, 1, 2, 3, 4, 5, 6]);
    check(&dir, &src);
    audit_clean(&dir, "pkg", "audit", 7);
    for (from, to, kept) in [
        ("saved, rotated(", "xs, rotated(", 5),
        ("rotated(xs, saved, mode)", "rotated(saved, xs, mode)", 5),
        ("mode < 0", "mode == 0", 4),
        (
            "prepend(xs, saved, digits(saved))",
            "prepend(xs, saved, digits(xs))",
            6,
        ),
        (
            "join(xs, join(saved, rotated",
            "join(saved, join(saved, rotated",
            5,
        ),
        ("rotated(xs, saved, mode)", "rotated(xs, saved, 0)", 5),
    ] {
        let changed = src.replacen(from, to, 1);
        assert_ne!(src, changed);
        let m = project(&dir, &changed, true, 7, &(0..kept).collect::<Vec<_>>());
        for row in m["not_emitted"].as_array().unwrap() {
            assert_eq!(row["verdict"], "violated");
        }
    }
    fs::remove_dir_all(dir).unwrap();
}

fn mixed_decoder(dir: &Path) -> String {
    fs::write(dir.join("mixed_blocks.hl"), mixed_blocks(dir)).unwrap();
    let base = repo().join("tests/lean/verification");
    fs::copy(
        base.join("sliding_window.hl"),
        dir.join("sliding_window.hl"),
    )
    .unwrap();
    fs::read_to_string(base.join("mixed_decoder.hl")).unwrap()
}

#[test]
fn nested_mixed_decoder_keeps_every_import_and_terminal_observation() {
    let dir = scratch("m3-nested-decoder");
    let src = mixed_decoder(&dir);
    project(
        &dir,
        &src,
        false,
        46,
        &[
            7, 9, 12, 17, 19, 20, 26, 27, 28, 29, 34, 36, 37, 38, 39, 41, 42,
        ],
    );
    let m = project(&dir, &src, true, 46, &(0..46).collect::<Vec<_>>());
    let bounds = m["sequence_bounds"].as_array().unwrap();
    assert_eq!(bounds.len(), 24);
    for ordinal in 1..=4 {
        assert!(bounds
            .iter()
            .any(|b| b["ordinal"] == ordinal && b["argument"] == 1 && b["word_fit"].is_object()));
    }
    let (code, out, err) = run(&["run", "--lean-derive", "main.hl"], &dir);
    assert_eq!(code, 0, "{out} {err}");
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn nested_mixed_decoder_leaves_only_dependent_comparisons_open() {
    let dir = scratch("m3-nested-invalid");
    let src = mixed_decoder(&dir);
    for (from, to, first) in [
        ("allowance(p), trailer(p)", "trailer(p), allowance(p)", 1),
        ("whole(compressed(p))", "whole(Octets { })", 1),
        ("prefix(xs, 0, 0), n", "prefix(xs, 0, 0), n + 1", 2),
        ("n, allowance(p), trailer(p)", "n, allowance(p), 0", 1),
        (
            "return deliver(\n        p,",
            "return deliver(\n        prefix(Octets { }, 0, 0),",
            1,
        ),
    ] {
        let changed = src.replacen(from, to, 1);
        assert_ne!(src, changed);
        let kept = (0..first).chain(5..46).collect::<Vec<_>>();
        let m = project(&dir, &changed, true, 46, &kept);
        for row in m["not_emitted"].as_array().unwrap() {
            assert_eq!(row["verdict"], "uncertified");
        }
    }
    fs::remove_dir_all(dir).unwrap();
}

// As in mixed_decoder.hl, keep the exact delivery and frame claims.
// Here the program also contains the literal writer and an independent
// checksum specification. Its final law exercises both together.
fn mixed_output(reverse: bool) {
    let dir = scratch(if reverse {
        "m3-output-reverse"
    } else {
        "m3-output"
    });
    copy_deflate(&dir);
    let decoder =
        fs::read_to_string(repo().join("tests/lean/verification/mixed_decoder.hl")).unwrap();
    let calls = decoder
        [decoder.find("fn deliverMixed(").unwrap()..decoder.find("// Compare whole").unwrap()]
        .trim_end();
    let delivery = &decoder
        [decoder.find("    deliveryResult:").unwrap()..decoder.find("\n}\n\nfn main()").unwrap()];
    let body = format!(
        r#"{calls}
fn readMixed(xs: Octets, n: Int, w: Int) -> Output {{
    return decodeMixed(supplied(xs, w), n);
}}
group newDelivery = {{ deliverMixed }};
group newFrames = {{ decodeMixed }};
group newReaders = {{ readMixed }};
claims {{
{delivery}
    suppliedResult: require refines(all newReaders, expectedRead);
}}
"#
    );
    let src = before_main(mixed_frames(), &body);
    let program = if reverse { reverse_laws(&src) } else { src };
    let m = project(&dir, &program, true, 81, &(0..81).collect::<Vec<_>>());
    let bounds = m["sequence_bounds"].as_array().unwrap();
    assert_eq!(bounds.len(), 32);
    for i in [48, 76, 77, 78, 79, 80] {
        let ordinal = if reverse { 80 - i } else { i };
        assert!(bounds.iter().any(|b| b["ordinal"] == ordinal
            && b["argument"] == 1
            && b["word_fit"].is_object()
            && b["byte_output"]["conditional"] == true));
    }
    assert_eq!(
        m["theorems"][if reverse { 0 } else { 80 }]["name"],
        "suppliedResult"
    );
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn mixed_output_covers_arbitrary_trailers_and_capacity() {
    mixed_output(false);
}

#[test]
fn mixed_output_preserves_every_bound_with_callers_first() {
    mixed_output(true);
}

fn packed_lengths(dir: &Path) -> String {
    copy_deflate(dir);
    let base = repo().join("tests/lean/verification");
    fs::copy(
        base.join("dynamic_header.hl"),
        dir.join("dynamic_header.hl"),
    )
    .unwrap();
    fs::read_to_string(base.join("packed_lengths.hl")).unwrap()
}

#[test]
fn packed_lengths_keep_the_header_and_bounded_decoder_equations() {
    let dir = scratch("m3-packed-lengths");
    let src = packed_lengths(&dir);
    project(&dir, &src, false, 12, &[10]);
    let m = project(
        &dir,
        &reverse_laws(&src),
        true,
        12,
        &(0..12).collect::<Vec<_>>(),
    );
    let bounds = m["sequence_bounds"].as_array().unwrap();
    assert_eq!(bounds.len(), 3);
    for ordinal in [0, 10, 11] {
        assert!(bounds
            .iter()
            .any(|b| b["ordinal"] == ordinal && b["argument"] == 1 && b["word_fit"].is_object()));
    }
    let (code, out, err) = run(&["run", "--lean-derive", "main.hl"], &dir);
    assert_eq!(code, 0, "{out} {err}");
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn packed_lengths_check_both_fields_the_shared_tail_and_all_terminal_paths() {
    let dir = scratch("m3-packed-lengths-invalid");
    let src = packed_lengths(&dir);
    for (from, to, open) in [
        ("z >> 7", "z >> 6", 0..7),
        ("(z >> 1) & 7", "(z >> 4) & 7", 0..7),
        ("(z >> 4) & 7", "(z >> 4) & 3", 0..7),
        ("2 + (s >> 10)", "3 + (s >> 10)", 0..7),
        ("Action::Header", "Action::Short", 0..7),
        ("broad(xs), n", "broad(xs), n + 1", 6..7),
        ("paired(xs, 30)", "paired(xs, 32)", 5..6),
    ] {
        let changed = src.replacen(from, to, 1);
        assert_ne!(src, changed);
        let kept = (0..12).filter(|i| !open.contains(i)).collect::<Vec<_>>();
        let m = project(&dir, &changed, true, 12, &kept);
        for row in m["not_emitted"].as_array().unwrap() {
            let refuted = from == "Action::Header"
                && matches!(row["name"].as_str(), Some("widths" | "rest" | "after"));
            assert_eq!(
                row["verdict"],
                if refuted { "violated" } else { "uncertified" }
            );
        }
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn packed_lengths_also_align_a_sample_counter_with_a_wrapping_sum() {
    let dir = scratch("m3-packed-measurements");
    let src = r#"type Feed { node: Sample = Sample::End; }
type Sample = enum { End, Next(Int, Feed) };
type Report { reading: Result = Result::Short; }
type Result = enum { Short, Total(Int) };
fn add(v: Int, tail: Feed) -> Feed {
    return Feed { node: Sample::Next(v, tail) };
}
fn measure(xs: Feed, remaining: Int, sum: Int) -> Report {
    return match xs.node {
        Sample::End -> Report { reading: Result::Short },
        Sample::Next(w, t) -> if remaining == 1 { Report { reading: Result::Total(sum + w) } }
        else { measure(t, remaining - 1, sum + w) },
    };
}
fn count(x: Int, y: Int) -> Int {
    return ((x & 63) | ((y & 7) << 6)) >> 6;
}
fn accelerated(xs: Feed, x: Int, y: Int, seed: Int) -> Report {
    return measure(xs, 2 + count(x, y), seed + x + y);
}
fn slow(xs: Feed, x: Int, y: Int, seed: Int) -> Report {
    return measure(add(x, add(y, xs)), 4 + count(x, y), seed);
}
group measurements = { accelerated };
claims { total: require refines(all measurements, slow); }

fn main() {}
"#;
    project(&dir, src, false, 1, &[]);
    let proof = check(&dir, src);
    assert!(proof.contains("Bits.checked inside"));
    assert!(proof.contains("Bits.masked source"));
    audit_clean(&dir, "pkg", "audit", 1);
    // The same argument works in the opposite direction.
    let reverse = src
        .replace("{ accelerated }", "{ slow }")
        .replace("measurements, slow", "measurements, accelerated");
    project(&dir, &reverse, true, 1, &[0]);
    for (from, to, expected) in [
        ("2 + count", "1 + count", "violated"),
        ("seed + x + y", "seed + x + x", "uncertified"),
        ("4 + count", "3 + count", "violated"),
        ("4 + count(x, y)", "4 + count(y, x)", "uncertified"),
        // The original relation still holds for this wider field,
        // but the exhaustive guard table would exceed its budget.
        ("y & 7", "y & 32767", "uncertified"),
    ] {
        let changed = src.replace(from, to);
        assert_ne!(src, changed);
        let m = project(&dir, &changed, true, 1, &[]);
        assert_eq!(m["not_emitted"][0]["verdict"], expected);
    }
    fs::remove_dir_all(dir).unwrap();
}

// Use the two-length reader in the existing dispatch program. Its
// bitwise specification and the fixed and stored paths stay unchanged.
fn packed_dispatch(dir: &Path) -> String {
    let src = mixed_blocks(dir);
    let reader = repo().join("tests/lean/verification/packed_lengths.hl");
    fs::copy(reader, dir.join("packed_lengths.hl")).unwrap();
    src.replace(
        r#"import "./dynamic_header" as counts { afterKind };"#,
        r#"import "./packed_lengths" as groups { second };"#,
    )
    .replace("afterKind(t, x, cap)", "second(t, x, cap)")
}

#[test]
fn packed_dispatch_proves_the_count_before_advancing_past_two_lengths() {
    let dir = scratch("m3-packed-dispatch");
    let src = packed_dispatch(&dir);
    project(&dir, &src, false, 28, &[6, 8, 11, 16, 25, 26]);
    let m = project(
        &dir,
        &reverse_laws(&src),
        true,
        28,
        &(0..28).collect::<Vec<_>>(),
    );
    assert_eq!(m["sequence_bounds"].as_array().unwrap().len(), 3);
    let (code, out, err) = run(&["run", "--lean-derive", "main.hl"], &dir);
    assert_eq!(code, 0, "{out} {err}");
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn an_independent_bill_uses_the_same_rate_in_the_guard_and_every_charge() {
    let dir = scratch("m3-rate");
    let src = r#"type Log { node: Event = Event::End; }
type Event = enum { End, Seen(Int, Log) };
type Bill { status: Outcome = Outcome::Short; }
type Outcome = enum { Short, Denied, Posted(Int) };

fn record(x: Int, rest: Log) -> Log {
    return Log { node: Event::Seen(x, rest) };
}
fn settle(xs: Log, left: Int, amount: Int) -> Bill {
    return match xs.node {
        Event::End -> Bill { status: Outcome::Short },
        Event::Seen(x, rest) -> if left == 1 { Bill { status: Outcome::Posted(amount + x) } }
        else { settle(rest, left - 1, amount + x) },
    };
}
fn batch(xs: Log, a: Int, b: Int, cap: Int) -> Bill {
    return quote(xs, a, b, cap, (a & 15) | ((b & 7) << 4));
}
fn quote(xs: Log, a: Int, b: Int, cap: Int, rate: Int) -> Bill {
    return if rate > cap { Bill { status: Outcome::Denied } }
    else { settle(xs, 1 + (rate >> 4), rate + a + b) };
}
fn each(xs: Log, a: Int, b: Int, cap: Int) -> Bill {
    return post(xs, a, b, cap, (a & 1) + 2 * ((a >> 1) & 1) + 4 * ((a >> 2) & 1)
        + 8 * ((a >> 3) & 1) + 16 * (b & 7));
}
fn post(xs: Log, a: Int, b: Int, cap: Int, rate: Int) -> Bill {
    return if rate > cap { Bill { status: Outcome::Denied } }
    else { settle(record(a, record(b, xs)), 3 + (rate >> 4), rate) };
}
group charges = { batch };
claims { receipt: require refines(all charges, each); }

fn main() {}
"#;
    project(&dir, src, false, 1, &[]);
    let proof = check(&dir, src);
    assert!(proof.contains("congrArg (fun x") && proof.contains(" : BitVec 64 => (if"));
    audit_clean(&dir, "pkg", "audit", 1);
    let reversed = src
        .replace("{ batch }", "{ each }")
        .replace("charges, each", "charges, batch");
    check(&dir, &reversed);
    for (from, to, expected) in [
        ("rate > cap", "rate >= cap", "violated"),
        ("(a & 15)", "(a & 7)", "uncertified"),
        ("rate + a + b", "rate + a + a", "uncertified"),
        ("rate >> 4), rate", "rate >> 4), 0", "uncertified"),
        ("Outcome::Denied", "Outcome::Short", "violated"),
        ("1 + (rate >> 4)", "0 + (rate >> 4)", "violated"),
    ] {
        let changed = src.replacen(from, to, 1);
        assert_ne!(src, changed);
        let m = project(&dir, &changed, true, 1, &[]);
        assert_eq!(m["not_emitted"][0]["verdict"], expected);
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn packed_dispatch_keeps_independent_laws_when_an_operand_changes() {
    let dir = scratch("m3-packed-arguments");
    let src = packed_dispatch(&dir);
    for (call, verdict) in [
        ("second(t, x >> 1, cap)", "uncertified"),
        ("second(t, x, cap + 1)", "uncertified"),
        ("second(xs, x, cap)", "violated"),
    ] {
        let changed = src.replacen("second(t, x, cap)", call, 1);
        assert_ne!(src, changed);
        let m = project(&dir, &changed, true, 28, &(4..28).collect::<Vec<_>>());
        assert_eq!(m["not_emitted"][0]["verdict"], verdict);
        for row in &m["not_emitted"].as_array().unwrap()[1..] {
            assert_eq!(row["verdict"], "uncertified");
        }
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn packed_dispatch_composes_with_the_existing_single_pass_decoder() {
    let dir = scratch("m3-packed-decoder");
    let src = mixed_decoder(&dir);
    fs::write(dir.join("mixed_blocks.hl"), packed_dispatch(&dir)).unwrap();
    let m = project(&dir, &src, true, 53, &(0..53).collect::<Vec<_>>());
    let bounds = m["sequence_bounds"].as_array().unwrap();
    assert_eq!(bounds.len(), 25);
    for ordinal in 0..5 {
        assert!(bounds
            .iter()
            .any(|b| b["ordinal"] == ordinal && b["argument"] == 1 && b["word_fit"].is_object()));
    }
    let (code, out, err) = run(&["run", "--lean-derive", "main.hl"], &dir);
    assert_eq!(code, 0, "{out} {err}");
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn unrelated_packet_producers_cannot_displace_the_selected_history() {
    let dir = scratch("m3-packet-views");
    // Each alternative really does refine pack, which is also used
    // inside both packet readers. None occurs on their call paths.
    let mut alternatives = String::from(
        "fn relay(xs: Feed, w: Int, n: Int, p: Int) -> Log { return pack(xs, w, n, p); }\n",
    );
    let names: Vec<_> = (0..34).map(|i| format!("audit{i}")).collect();
    for name in &names {
        alternatives.push_str(&format!(
            "fn {name}(xs: Feed, w: Int, n: Int, p: Int) -> Log {{ return relay(xs, w, n, p); }}\n"
        ));
    }
    alternatives.push_str(&format!(
        "group calculations = {{ {} }};\nclaims {{ views: require refines(all calculations, pack); }}\n",
        names.join(", ")
    ));
    let base = nested_packets();
    let first = base.replace("group history", &format!("{alternatives}group history"));
    let last = before_main(base, &alternatives);
    project(&dir, &first, true, 8, &(0..8).collect::<Vec<_>>());
    check(&dir, &last);
    audit_clean(&dir, "pkg", "audit", 8);
    for (from, to, kept) in [
        ("pack(xs, 3, 0, 0)", "pack(xs, 3, 1, 0)", vec![3, 7]),
        (
            "prepend(xs, saved, digits(saved))",
            "prepend(xs, saved, digits(xs))",
            vec![0, 1, 2, 3, 4, 5, 7],
        ),
        (
            "return relay(xs, w, n, p);",
            "return relay(xs, w, n, 0);",
            (0..7).collect(),
        ),
    ] {
        let changed = last.replacen(from, to, 1);
        assert_ne!(last, changed);
        let m = project(&dir, &changed, true, 8, &kept);
        for row in m["not_emitted"].as_array().unwrap() {
            assert_eq!(row["verdict"], "violated");
        }
    }
    fs::remove_dir_all(dir).unwrap();
}

// Upgrade only the continuation in the packed-pair reader. Keep all
// its comparisons with the bit reader and the two bounded decoders.
fn grouped_widths(dir: &Path) -> String {
    let original = packed_lengths(dir);
    fs::copy(
        repo().join("tests/lean/verification/width_groups.hl"),
        dir.join("width_groups.hl"),
    )
    .unwrap();
    let reader = original
        .replace("enter, outer, put", "enter, put")
        .replace("else { outer(bit(", "else { direct(bit(")
        .replace("Item::End })), 0, 0) };", "Item::End }))) };");
    format!("import \"./width_groups\" as groups {{ direct }};\n{reader}")
}

#[test]
fn grouped_widths_carry_counts_and_prior_lengths_through_both_decoder_limits() {
    let dir = scratch("m3-grouped-widths");
    let src = grouped_widths(&dir);
    project(&dir, &src, false, 13, &[11]);
    let m = project(&dir, &src, true, 13, &(0..13).collect::<Vec<_>>());
    assert_eq!(m["theorems"][7]["name"], "groups::remaining");
    let bounds = m["sequence_bounds"].as_array().unwrap();
    assert_eq!(bounds.len(), 3);
    for ordinal in [6, 11, 12] {
        assert!(bounds
            .iter()
            .any(|b| b["ordinal"] == ordinal && b["argument"] == 1 && b["word_fit"].is_object()));
    }
    if lake().is_some() {
        let (code, out, err) = run(
            &["verify", "main.hl", "--lean-derive", "--check-lean", "pkg"],
            &dir,
        );
        assert_eq!(code, 0, "{out} {err}");
        audit_clean(&dir, "pkg", "audit", 13);
    }
    let (code, out, err) = run(&["run", "--lean-derive", "main.hl"], &dir);
    assert_eq!(code, 0, "{out} {err}");
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn grouped_widths_require_the_exact_reader_equation_and_all_its_operands() {
    let dir = scratch("m3-grouped-widths-invalid");
    let src = grouped_widths(&dir);
    let path = dir.join("width_groups.hl");
    let reader = fs::read_to_string(&path).unwrap();
    for (from, to) in [
        ("Action::Short", "Action::Header"),
        ("p + x * 2", "p + x * 3"),
        ("count - 1", "count - 2"),
        ("count == 1", "count == 0"),
        (
            "put(p + 4 * x, rev), 3",
            "put(p + 4 * x, Octets { node: Item::End }), 3",
        ),
        (")), nl, nd)", ")), nd, nl)"),
        ("rev, 3, 0);", "rev, 2, 0);"),
    ] {
        let changed = reader.replacen(from, to, 1);
        assert_ne!(reader, changed);
        fs::write(&path, changed).unwrap();
        project(&dir, &src, true, 13, &[8, 9, 10, 11, 12]);
    }
    fs::write(&path, reader).unwrap();
    for (from, to) in [("z >> 7", "z >> 6"), ("2 + (s >> 10)", "3 + (s >> 10)")] {
        let changed = src.replacen(from, to, 1);
        assert_ne!(src, changed);
        project(&dir, &changed, true, 13, &[7, 8, 9, 10, 11, 12]);
    }
    fs::remove_dir_all(dir).unwrap();
}

const GROUPED_JOURNAL: &str = r#"type Feed { row: Entry = Entry::End; }
type Entry = enum { End, Suspend, Post(Int, Feed) };
fn post(x: Int, t: Feed) -> Feed { return Feed { row: Entry::Post(x, t) }; }
fn net(xs: Feed, old: Feed, n: Int, phase: Int, a: Int) -> Feed {
    return match xs.row {
        Entry::End -> post(n, old),
        Entry::Suspend -> old,
        Entry::Post(x, t) -> if phase == 0 { net(t, old, n, 1, x) }
        else { net(t, post(a - x, old), n + 1, 0, 0) },
    };
}
fn journal(xs: Feed, old: Feed, n: Int, left: Int, a: Int) -> Feed {
    return match xs.row {
        Entry::End -> post(n, old),
        Entry::Suspend -> old,
        Entry::Post(x, t) -> if left == 1 {
            journal(t, post(a - x, old), n + 1, 2, 0)
        } else { journal(t, old, n, 1, x) },
    };
}
fn ledger(xs: Feed, old: Feed, n: Int) -> Feed { return journal(xs, old, n, 2, 0); }
fn books(xs: Feed, old: Feed, n: Int) -> Feed { return net(xs, old, n, 0, 0); }
group batches = { ledger };
claims { allEntries: require refines(all batches, books); }

fn posted(xs: Feed, old: Feed, n: Int, a: Int, b: Int) -> Feed {
    return ledger(xs, post(a - b, old), n + 1);
}
fn received(xs: Feed, old: Feed, n: Int, a: Int, b: Int) -> Feed {
    return books(Feed { row: Entry::Post(a, Feed { row: Entry::Post(b, xs) }) }, old, n);
}
group statements = { posted };
claims { latest: require refines(all statements, received); }

fn main() {}
"#;

#[test]
fn grouped_journal_generalizes_the_prior_feed_and_checks_both_short_endings() {
    let dir = scratch("m3-grouped-journal");
    let src = GROUPED_JOURNAL;
    project(&dir, src, false, 2, &[]);
    let proof = check(&dir, &reverse_laws(src));
    assert!(proof.contains(".step_rule") && proof.contains("termination_by structural x0"));
    audit_clean(&dir, "pkg", "audit", 2);
    for (from, to, independent) in [
        ("n + 1, 2, 0", "n + 2, 2, 0", false),
        ("journal(t, old, n, 1, x)", "journal(t, t, n, 1, x)", false),
        (
            "journal(t, old, n, 1, x)",
            "journal(t, old, n, 1, x + 1)",
            false,
        ),
        (
            "Entry::Suspend -> old,",
            "Entry::Suspend -> post(n, old),",
            false,
        ),
        (
            "journal(t, old, n, 1, x)",
            "journal(t, old, n + 1, 1, x)",
            false,
        ),
        ("post(a - b, old)", "post(b - a, old)", true),
        ("post(a - b, old), n + 1", "post(a - b, old), n", true),
        ("return ledger(xs,", "return ledger(old,", true),
    ] {
        let changed = src.replacen(from, to, 1);
        assert_ne!(changed, src);
        project(
            &dir,
            &changed,
            true,
            2,
            if independent { &[0] } else { &[] },
        );
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn packet_adapters_reading_another_input_do_not_displace_the_history() {
    let dir = scratch("m3-packet-inputs");
    // These adapters directly call the producer in the reader's dependency
    // set, but their source is the second Feed. Each remains a real claim.
    let names: Vec<_> = (0..34).map(|i| format!("audit{i}")).collect();
    let mut adapters = String::new();
    for name in std::iter::once("archive").chain(names.iter().map(String::as_str)) {
        adapters.push_str(&format!(
            "fn {name}(xs: Feed, saved: Feed, n: Int, p: Int) -> Log {{ return pack(saved, 3, n, p); }}\n"
        ));
    }
    adapters.push_str(&format!(
        "group calculations = {{ {} }};\nclaims {{ views: require refines(all calculations, archive); }}\n",
        names.join(", ")
    ));
    let base = nested_packets();
    let first = base.replace("group history", &format!("{adapters}group history"));
    let last = before_main(base, &adapters);
    project(&dir, &first, true, 8, &(0..8).collect::<Vec<_>>());
    check(&dir, &last);
    audit_clean(&dir, "pkg", "audit", 8);
    for (from, to, kept) in [
        (
            "pack(saved, 3, n, p)",
            "pack(xs, 3, n, p)",
            (0..7).collect(),
        ),
        ("pack(xs, 3, 0, 0)", "pack(xs, 3, 1, 0)", vec![3, 7]),
        (
            "prepend(xs, saved, digits(saved))",
            "prepend(xs, saved, digits(xs))",
            vec![0, 1, 2, 3, 4, 5, 7],
        ),
    ] {
        let changed = last.replacen(from, to, 1);
        assert_ne!(last, changed);
        let m = project(&dir, &changed, true, 8, &kept);
        for row in m["not_emitted"].as_array().unwrap() {
            assert_eq!(row["verdict"], "violated");
        }
    }
    fs::remove_dir_all(dir).unwrap();
}

fn unaligned_widths(dir: &Path) -> String {
    copy_deflate(dir);
    let base = repo().join("tests/lean/verification");
    fs::copy(base.join("width_groups.hl"), dir.join("width_groups.hl")).unwrap();
    fs::read_to_string(base.join("unaligned_widths.hl")).unwrap()
}

#[test]
fn unaligned_widths_reach_the_next_block_and_the_capacity_limited_result() {
    let dir = scratch("m3-unaligned");
    let src = unaligned_widths(&dir);
    project(&dir, &src, false, 9, &[]);
    let m = project(&dir, &src, true, 9, &(0..9).collect::<Vec<_>>());
    let bounds = m["sequence_bounds"].as_array().unwrap();
    assert_eq!(bounds.len(), 1);
    assert_eq!(bounds[0]["ordinal"], 7);
    assert_eq!(bounds[0]["argument"], 1);
    assert!(bounds[0]["word_fit"].is_object());
    let proof = check(&dir, &reverse_laws(&src));
    assert!(proof.contains("Aligned_") && proof.contains(".step_rule"));
    audit_clean(&dir, "pkg", "audit", 9);
    fs::write(dir.join("main.hl"), src).unwrap();
    let (code, out, err) = run(&["run", "--lean-derive", "main.hl"], &dir);
    assert_eq!(code, 0, "{out} {err}");
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn unaligned_widths_keep_the_exact_suffix_guard_and_output_limit() {
    let dir = scratch("m3-unaligned-changed");
    let src = unaligned_widths(&dir);
    // Each change loses its own equation and later callers. The
    // imported reader is still checked and retained at ordinal 8.
    for (from, to, preceding) in [
        ("cap) == 0", "cap) == 1", 0),
        ("4 + (s >> 10)", "5 + (s >> 10)", 0),
        ("n == 2", "n == 3", 1),
        ("w * 2, cap", "w * 2, 30", 1),
        ("0, 8, 30", "0, 8, 32", 2),
        ("high(t, x, last)", "high(t, last, x)", 3),
        ("low(t, x)", "low(t, 1)", 4),
        ("suffix(block(xs))", "xs", 5),
        ("finalBit(xs) == 1", "finalBit(xs) == 0", 5),
        (
            "rest(bits(xs), bits(xs))",
            "rest(bits(xs), Tape { node: Bit::End })",
            6,
        ),
        ("fused(readAll(xs), n)", "fused(readAll(xs), 1)", 7),
    ] {
        let changed = src.replacen(from, to, 1);
        assert_ne!(src, changed);
        let kept: Vec<_> = (0..preceding).chain([8]).collect();
        project(&dir, &changed, true, 9, &kept);
    }
    fs::remove_dir_all(dir).unwrap();
}

fn guarded_journal() -> String {
    let (workers, _) = GROUPED_JOURNAL.split_once("group batches").unwrap();
    let callers = r#"fn live(xs: Feed, old: Feed, n: Int) -> Feed {
    return if n < 0 { old } else { ledger(xs, old, n) };
}
fn checked(xs: Feed, old: Feed, n: Int) -> Feed {
    return if n < 0 { old } else { books(xs, old, n) };
}
fn reconcile(xs: Feed, old: Feed, n: Int) -> Feed {
    return match xs.row {
        Entry::End -> old,
        Entry::Suspend -> post(n, old),
        Entry::Post(x, t) -> reconcile(t, live(t, old, x), n + 1),
    };
}
fn account(xs: Feed, old: Feed, n: Int) -> Feed {
    return match xs.row {
        Entry::End -> old,
        Entry::Suspend -> post(n, old),
        Entry::Post(x, t) -> account(t, checked(t, old, x), n + 1),
    };
}
group batches = { ledger };
group routes = { live };
group runs = { reconcile };
claims {
    integrated: require refines(all runs, account);
    interim: require refines(all routes, checked);
    allEntries: require refines(all batches, books);
}
"#;
    format!("{workers}{callers}fn main() {{}}\n")
}

#[test]
fn journal_reuses_the_checked_guard_inside_a_recursive_argument() {
    let dir = scratch("m3-journal-argument");
    let src = guarded_journal();
    project(&dir, &src, false, 3, &[]);
    let proof = check(&dir, &src);
    assert!(proof.contains("Aligned_"));
    audit_clean(&dir, "pkg", "audit", 3);
    project(&dir, &reverse_laws(&src), true, 3, &[0, 1, 2]);
    for (from, to, kept) in [
        ("n < 0", "n < 1", vec![2]),
        ("live(t, old, x)", "live(xs, old, x)", vec![1, 2]),
        ("live(t, old, x)", "live(old, t, x)", vec![1, 2]),
        (
            "live(t, old, x), n + 1",
            "live(t, old, x), n + 2",
            vec![1, 2],
        ),
        (
            "post(a - x, old), n + 1, 2",
            "post(a + x, old), n + 1, 2",
            vec![],
        ),
        (
            "Entry::Suspend -> post(n, old)",
            "Entry::Suspend -> old",
            vec![1, 2],
        ),
    ] {
        let changed = src.replacen(from, to, 1);
        assert_ne!(src, changed);
        project(&dir, &changed, true, 3, &kept);
    }
    let missing = src.replace("    interim: require refines(all routes, checked);", "");
    let m = project(&dir, &missing, true, 2, &[1]);
    assert_eq!(m["not_emitted"][0]["verdict"], "uncertified");
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn journal_checks_the_consumer_and_the_changed_operand_in_both_orders() {
    let dir = scratch("m3-journal-consumer");
    let src = before_main(
        guarded_journal(),
        r#"
fn compact(xs: Feed, saved: Feed, n: Int) -> Feed {
    return reconcile(xs, live(xs, saved, n), n);
}
fn sequence(xs: Feed, saved: Feed, n: Int) -> Feed {
    return account(xs, checked(xs, saved, n), n);
}
group totals = { compact };
claims { history: require refines(all totals, sequence); }
"#,
    );
    // The four related comparisons must also work in a larger program.
    // Keep the 34 others in a different family to exercise selection.
    let names: Vec<_> = (0..34).map(|i| format!("archive{i}")).collect();
    let mut counters = String::from(
        "type Counter { digit: Digit = Digit::Stop; }\ntype Digit = enum { Stop, Tick(Counter) };\nfn observed(xs: Counter) -> Counter { return xs; }\n"
    );
    for name in &names {
        counters.push_str(&format!(
            "fn {name}(xs: Counter) -> Counter {{ return observed(xs); }}\n"
        ));
    }
    counters.push_str(&format!(
        "group alternatives = {{ {} }};\nclaims {{ archive: require refines(all alternatives, observed); }}\n",
        names.join(", ")
    ));
    let first = format!("{counters}{src}");
    let last = before_main(reverse_laws(&src), &counters);
    project(&dir, &first, true, 5, &[0, 1, 2, 3, 4]);
    check(&dir, &last);
    audit_clean(&dir, "pkg", "audit", 5);
    for replacement in [
        "reconcile(saved, live(xs, saved, n), n)",
        "reconcile(xs, live(saved, xs, n), n)",
        "reconcile(xs, live(xs, saved, n), n + 1)",
        "reconcile(xs, live(xs, saved, n + 1), n)",
    ] {
        let changed = src.replace("reconcile(xs, live(xs, saved, n), n)", replacement);
        assert_ne!(src, changed);
        let m = project(&dir, &changed, true, 4, &[0, 1, 2]);
        assert_eq!(m["not_emitted"][0]["verdict"], "violated");
    }
    for (law, kept) in [
        (
            "integrated: require refines(all runs, account);",
            vec![0, 1],
        ),
        ("interim: require refines(all routes, checked);", vec![1]),
    ] {
        let changed = src.replace(law, "");
        let m = project(&dir, &changed, true, 3, &kept);
        for row in m["not_emitted"].as_array().unwrap() {
            assert_eq!(row["verdict"], "uncertified");
        }
    }
    fs::remove_dir_all(dir).unwrap();
}

fn symbol_reader(dir: &Path) -> String {
    copy_deflate(dir);
    fs::read_to_string(repo().join("tests/lean/verification/symbol_reader.hl")).unwrap()
}

#[test]
fn symbol_reader_replays_the_initialized_lookup_in_both_alphabets() {
    let dir = scratch("m3-symbol-reader");
    let src = symbol_reader(&dir);
    project(&dir, &src, false, 10, &[2]);
    let proof = check(&dir, &reverse_laws(&src));
    assert!(proof.contains("Aligned_") && proof.contains(".step_rule"));
    audit_clean(&dir, "pkg", "audit", 10);
    project(&dir, &src, true, 10, &(0..10).collect::<Vec<_>>());
    let (code, out, err) = run(&["run", "--lean-derive", "main.hl"], &dir);
    assert_eq!(code, 0, "{out} {err}");
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn symbol_reader_requires_the_actual_symbol_and_both_codebooks() {
    let dir = scratch("m3-symbol-arguments");
    let src = symbol_reader(&dir);
    for (from, to, kept) in [
        // A match can itself carry the invalid value. A preceding
        // wider entry changes that answer even on this path.
        ("choose(c, missing)", "c", vec![2, 3]),
        ("step(d, n, p, x)", "step(l, n, p, x)", (0..4).collect()),
        ("canonical(dist)", "canonical(lit)", (0..5).collect()),
        (
            "step(book, n, p, x)",
            "step(book, n, p, n)",
            (0..8).collect(),
        ),
    ] {
        let changed = src.replace(from, to);
        assert_ne!(src, changed);
        let m = project(&dir, &changed, true, 10, &kept);
        for row in m["not_emitted"].as_array().unwrap() {
            assert_eq!(row["verdict"], "uncertified");
        }
    }
    fs::remove_dir_all(dir).unwrap();
}

// The seed precedes the key. The two updates disagree with one
// another and the recursive consumer changes calls in a guard as
// well as in the arithmetic around its recursive result.
fn route_prices() -> String {
    let definitions = r#"type Routes { node: Row = Row::End; }
type Row = enum { End, Backup(Routes), Offer(Int, Int, Routes), Reroute(Routes) };

fn replaceMissing(cost: Int, other: Int) -> Int {
    return if cost == 17 { other } else { cost };
}
fn quote(xs: Routes, key: Int) -> Int {
    return match xs.node {
        Row::End -> 17,
        Row::Backup(t) -> replaceMissing(quote(t, key), 29),
        Row::Offer(zone, fee, t) -> if zone == key { fee } else { quote(t, key) },
        Row::Reroute(t) -> replaceMissing(quote(t, key), 4),
    };
}
fn visit(xs: Routes, next: Int, key: Int) -> Int {
    return match xs.node {
        Row::End -> next,
        Row::Backup(t) -> visit(t, 29, key),
        Row::Offer(zone, fee, t) -> if zone == key { replaceMissing(fee, next) }
            else { visit(t, next, key) },
        Row::Reroute(t) -> visit(t, 4, key),
    };
}
fn cost(xs: Routes, key: Int) -> Int { return visit(xs, 17, key); }
fn charge(xs: Routes, key: Int) -> Int { return quote(xs, key) + 1; }
fn price(xs: Routes, key: Int) -> Int { return cost(xs, key) + 1; }
fn ledger(xs: Routes, key: Int) -> Int {
    return match xs.node {
        Row::End -> 0,
        Row::Backup(t) -> charge(t, key) + ledger(t, key),
        Row::Offer(zone, fee, t) -> if quote(t, key) == fee { ledger(t, zone) }
            else { charge(t, zone) + ledger(t, key) },
        Row::Reroute(t) -> ledger(t, key),
    };
}
fn invoice(xs: Routes, key: Int) -> Int {
    return match xs.node {
        Row::End -> 0,
        Row::Backup(t) -> price(t, key) + invoice(t, key),
        Row::Offer(zone, fee, t) -> if cost(t, key) == fee { invoice(t, zone) }
            else { price(t, zone) + invoice(t, key) },
        Row::Reroute(t) -> invoice(t, key),
    };
}
group providers = { cost };
group charges = { price };
group totals = { invoice };
claims {
    batch: require refines(all totals, ledger);
    surcharge: require refines(all charges, charge);
    prices: require refines(all providers, quote);
}
"#;
    format!("{definitions}fn main() {{}}\n")
}

#[test]
fn route_prices_keep_independent_replacements_in_the_guard_and_the_body() {
    let dir = scratch("m3-route-prices");
    let src = route_prices();
    project(&dir, &src, false, 3, &[]);
    check(&dir, &src);
    audit_clean(&dir, "pkg", "audit", 3);
    check(&dir, &reverse_laws(&src));
    for (from, to, kept) in [
        ("visit(t, 29, key)", "visit(t, 4, key)", vec![]),
        ("price(t, zone)", "price(t, key)", vec![1, 2]),
        ("cost(t, key) == fee", "cost(t, zone) == fee", vec![1, 2]),
    ] {
        let changed = src.replace(from, to);
        assert_ne!(src, changed);
        let m = project(&dir, &changed, true, 3, &kept);
        for row in m["not_emitted"].as_array().unwrap() {
            assert_eq!(row["verdict"], "violated");
        }
    }
    fs::remove_dir_all(dir).unwrap();
}

fn symbol_widths(dir: &Path) -> String {
    let driver = unaligned_widths(dir);
    let table = dir.join("width_groups.hl");
    let widths = fs::read_to_string(&table).unwrap();
    fs::rename(&table, dir.join("old_widths.hl")).unwrap();
    fs::copy(
        repo().join("tests/lean/verification/symbol_reader.hl"),
        dir.join("symbol_reader.hl"),
    )
    .unwrap();
    let (reader, rest) = widths.split_once("fn scalar(").unwrap();
    let (_, claims) = rest.split_once("group parsers").unwrap();
    let reader = reader
        .replace("put, start, reorder", "put, reorder")
        .replace("start(t,", "openCodes(t,");
    fs::write(
        table,
        format!(
            r#"import "./old_widths" as old {{ scalar, direct as previous, readWidths as originalWidths }};
import "./symbol_reader" as alphabet {{ openCodes }};
{reader}group loops = {{ readWidths }};
group initialized = {{ direct }};
claims {{
    grouped: require refines(all loops, originalWidths);
    complete: require refines(all initialized, previous);
}}
group parsers{claims}"#
        ),
    )
    .unwrap();
    driver
}

// Compare the guarded entry directly with the original scalar reader.
// No prior driver, alternate caller or change to the claims is required.
#[test]
fn unaligned_widths_use_the_composed_reader_at_the_initialized_operands() {
    let dir = scratch("m3-composed-widths");
    let src = symbol_widths(&dir);
    let m = project(&dir, &src, true, 22, &(0..22).collect::<Vec<_>>());
    assert_eq!(m["theorems"][0]["name"], "lengths");
    assert_eq!(m["theorems"][7]["name"], "result");
    let proof = fs::read_to_string(dir.join("pkg/Proofs.lean")).unwrap();
    assert!(proof.contains("namespace Reader_"));
    let kept = (8..22).collect::<Vec<_>>();
    for (from, to, verdict) in [
        ("4 + (s >> 10)", "5 + (s >> 10)", "uncertified"),
        (
            "available(s, cap) == 0",
            "available(s, cap) == 1",
            "violated",
        ),
        (
            "Octets { node: Item::End })",
            "put(0, Octets { node: Item::End }))",
            "uncertified",
        ),
    ] {
        let changed = src.replacen(from, to, 1);
        assert_ne!(src, changed);
        let m = project(&dir, &changed, true, 22, &kept);
        assert_eq!(m["not_emitted"][0]["name"], "lengths");
        assert_eq!(m["not_emitted"][0]["verdict"], verdict);
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_guarded_journal_reuses_only_the_proved_initial_state() {
    let dir = scratch("m3-guarded-ledger");
    let src = guarded_journal();
    let (workers, _) = src.split_once("group batches").unwrap();
    let entries = r#"fn displayed(xs: Feed, n: Int) -> Feed { return account(xs, Feed { row: Entry::End }, n); }
fn actual(xs: Feed, n: Int) -> Feed { return reconcile(xs, Feed { row: Entry::End }, n); }
fn estimate(xs: Feed, n: Int) -> Feed {
    return if n < 0 { xs } else { actual(xs, n) };
}
fn published(xs: Feed, n: Int) -> Feed {
    return if n < 0 { xs } else { account(xs, Feed { row: Entry::End }, n) };
}
group summaries = { estimate };
group runs = { reconcile };
group bills = { actual };
group batches = { ledger };
group routes = { live };
claims {
    full: require refines(all summaries, published);
    charges: require refines(all bills, displayed);
    account: require refines(all runs, account);
    interim: require refines(all routes, checked);
    allEntries: require refines(all batches, books);
}
"#;
    let src = format!("{workers}{entries}fn main() {{}}\n");
    project(&dir, &src, false, 5, &[]);
    for input in [&src, &reverse_laws(&src)] {
        let proof = check(&dir, input);
        assert!(proof.contains("namespace Reader_"));
        assert!(proof.contains("Aligned_"));
        audit_clean(&dir, "pkg", "audit", 5);
    }
    for (from, to) in [
        ("actual(xs, n)", "actual(xs, n + 1)"),
        ("n < 0 { xs } else { actual", "n <= 0 { xs } else { actual"),
        (
            "n < 0 { xs } else { actual",
            "n < 0 { post(0, xs) } else { actual",
        ),
        (
            "else { account(xs, Feed { row: Entry::End",
            "else { account(xs, Feed { row: Entry::Suspend",
        ),
    ] {
        let changed = src.replace(from, to);
        assert_ne!(changed, src);
        let m = project(&dir, &changed, true, 5, &[1, 2, 3, 4]);
        assert_eq!(m["not_emitted"][0]["verdict"], "violated");
    }
    let missing = src.replace("charges: require refines(all bills, displayed);", "");
    let m = project(&dir, &missing, true, 4, &[1, 2, 3]);
    assert_eq!(m["not_emitted"][0]["verdict"], "uncertified");
    let hidden = src.replace("live(t, old, x)", "live(t, old, x + 1)");
    let m = project(&dir, &hidden, true, 5, &[3, 4]);
    for row in m["not_emitted"].as_array().unwrap() {
        assert_eq!(row["verdict"], "violated");
    }
    fs::remove_dir_all(dir).unwrap();
}

// There are two uses of the same established comparison in opposite
// directions. The intermediate wrappers bring their original proof
// to 65 uses. The recursive calls must keep their own inductions.
fn batched_journal() -> String {
    use std::fmt::Write;
    let src = guarded_journal();
    let (workers, _) = src.split_once("group batches").unwrap();
    let mut s = workers.to_string();
    s.push_str(r#"fn displayed(xs: Feed, n: Int) -> Feed { return account(xs, Feed { row: Entry::End }, n); }
fn actual(xs: Feed, n: Int) -> Feed { return reconcile(xs, Feed { row: Entry::End }, n); }
"#);
    let mut pairs = [
        ("ledger", "books"),
        ("live", "checked"),
        ("reconcile", "account"),
        ("actual", "displayed"),
    ]
    .map(|(a, b)| (a.to_owned(), b.to_owned()))
    .to_vec();
    for i in 0..15 {
        let (prev, other) = pairs.last().unwrap();
        for (name, child) in [("record", prev), ("due", other)] {
            let body = match i % 3 {
                0 => {
                    let skip = if i == 12 {
                        format!("{name}8(xs, n)")
                    } else {
                        "xs".to_string()
                    };
                    format!("if n == {i} {{ {skip} }} else {{ {child}(xs, n + 1) }}")
                }
                kind => {
                    let call = if kind == 1 {
                        format!("{child}(t, n + x)")
                    } else {
                        format!("{child}({name}{i}(t, n + x), x)")
                    };
                    format!("match xs.row {{ Entry::End -> xs, Entry::Suspend -> post(n, xs), Entry::Post(x, t) -> {call}, }}")
                }
            };
            writeln!(
                s,
                "fn {name}{i}(xs: Feed, n: Int) -> Feed {{ return {body}; }}"
            )
            .unwrap();
        }
        pairs.push((format!("record{i}"), format!("due{i}")));
    }
    s.push_str("fn report(xs: Feed, n: Int) -> Feed { return record14(due14(xs, n), n); }\n");
    s.push_str("fn expected(xs: Feed, n: Int) -> Feed { return due14(record14(xs, n), n); }\n");
    pairs.push(("report".to_owned(), "expected".to_owned()));
    let mut claims = String::new();
    for (i, (a, b)) in pairs.iter().rev().enumerate() {
        writeln!(s, "group g{i} = {{ {a} }};").unwrap();
        writeln!(claims, "    match{i}: require refines(all g{i}, {b});").unwrap();
    }
    format!("{s}claims {{\n{claims}}}\nfn main() {{}}\n")
}

#[test]
fn paired_calls_can_unfold_their_acyclic_wrappers_without_losing_guards() {
    let dir = scratch("m3-batched-journal");
    let src = batched_journal();
    for input in [&src, &reverse_laws(&src)] {
        let proof = check(&dir, input);
        assert!(proof.contains(".eq_def"));
        assert!(proof.contains("Eq.symm (Cut_"));
        audit_clean(&dir, "pkg", "audit", 20);
    }
    for (from, to, kept_from, verdict) in [
        ("record8(xs, n)", "record8(xs, n + 1)", 4, "uncertified"),
        ("n == 12 { record8", "n == 11 { record8", 4, "uncertified"),
        (
            "record13(record14(t, n + x), x)",
            "record13(record14(t, n), x)",
            2,
            "violated",
        ),
        (
            "record14(due14(xs, n), n)",
            "record14(due14(xs, n + 1), n)",
            1,
            "violated",
        ),
        (
            "record14(due14(xs, n), n)",
            "record14(due14(xs, n), n + 1)",
            1,
            "violated",
        ),
    ] {
        let bad = src.replace(from, to);
        assert_ne!(bad, src);
        let m = project(&dir, &bad, true, 20, &(kept_from..20).collect::<Vec<_>>());
        for gap in m["not_emitted"].as_array().unwrap() {
            assert_eq!(gap["verdict"], verdict);
        }
    }
    let missing = src.replace("match1: require refines(all g1, due14);", "");
    let m = project(&dir, &missing, true, 19, &(1..19).collect::<Vec<_>>());
    assert_eq!(m["not_emitted"][0]["verdict"], "uncertified");
    fs::remove_dir_all(dir).unwrap();
}

fn unaligned_symbol_reader(dir: &Path) -> String {
    let driver = symbol_widths(dir);
    fs::write(
        dir.join("old_driver.hl"),
        driver.replace("./width_groups", "./old_widths"),
    )
    .unwrap();
    let (implementation, rest) = driver.split_once("fn original(").unwrap();
    let (_, claims) = rest.split_once("group streams").unwrap();
    let mut src = format!("{implementation}group streams{claims}");
    let mut imports = vec![];
    for (spec, peer) in [
        ("enter", "fromCounts"),
        ("header", "fromTape"),
        ("highTag", "high"),
        ("choose", "low"),
        ("one", "block"),
        ("blocks", "rest"),
        ("framedBlock", "readAll"),
        ("original", "decode"),
    ] {
        imports.push(format!("{peer} as prior{peer}"));
        src = src.replace(&format!(", {spec});"), &format!(", prior{peer});"));
    }
    let src = src.replace(
        "    result:",
        "    originalResult: require refines(all streams, original);\n    result:",
    );
    format!(
        "import \"./old_driver\" as prior {{ {}, original }};\n{src}",
        imports.join(", ")
    )
}

// Compare with the grouped reader and also with its original scalar
// specification. Preserve all the old claims in the imported modules.
#[test]
fn symbol_lookup_composes_through_unaligned_blocks_and_both_decoder_comparisons() {
    let dir = scratch("m3-symbol-frames");
    let src = unaligned_symbol_reader(&dir);
    let m = project(&dir, &src, true, 31, &(0..31).collect::<Vec<_>>());
    assert_eq!(m["theorems"][7]["name"], "originalResult");
    let bounds = m["sequence_bounds"].as_array().unwrap();
    for ordinal in [7, 8, 17] {
        assert!(bounds
            .iter()
            .any(|b| b["ordinal"] == ordinal && b["argument"] == 1));
    }
    fs::remove_dir_all(dir).unwrap();
}

fn full_symbol_reader(dir: &Path) -> String {
    mixed_decoder(dir);
    fs::write(dir.join("transitive.hl"), unaligned_symbol_reader(dir)).unwrap();
    let source =
        fs::read_to_string(repo().join("tests/lean/verification/unaligned_decoder.hl")).unwrap();
    fs::write(
        dir.join("before.hl"),
        source.replace("./unaligned_widths", "./old_driver"),
    )
    .unwrap();
    let after = source.replace("./unaligned_widths", "./transitive").replace(
        "    continuation:",
        "    changedTail: require refines(all continuations, prior);\n    changedBlocks: require refines(all plans, priorPlan);\n    changedEnvelope: require refines(all deliveries, priorDelivery);\n    changedStream: require refines(all frames, priorDecoder);\n    continuation:",
    );
    format!(
        "import \"./before\" as grouped {{ continued as prior, complete as priorPlan, readEnvelope as priorDelivery, unaligned as priorDecoder }};\n{after}"
    )
}

#[test]
fn full_symbol_readers_compare_both_implementations_and_the_scalar_specification() {
    let dir = scratch("m3-symbol-envelopes");
    let src = full_symbol_reader(&dir);
    let m = project(&dir, &src, true, 90, &(0..90).collect::<Vec<_>>());
    for (i, name) in [
        (2, "changedEnvelope"),
        (3, "changedStream"),
        (8, "window"),
        (9, "scalarResult"),
    ] {
        assert_eq!(m["theorems"][i]["name"], name);
        let bound = m["sequence_bounds"]
            .as_array()
            .unwrap()
            .iter()
            .find(|b| b["ordinal"] == i && b["argument"] == 1)
            .unwrap();
        assert_eq!(
            bound["word_fit"]["theorem"],
            format!("c_{i}_capacity_bytes")
        );
        assert!(bound.get("conditional_word_fit").is_none());
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn offset_bins_require_an_exact_lower_guard_and_a_byte_sized_difference() {
    let dir = scratch("offset-bins");
    let source = r#"type Samples { node: Reading = Reading::Done; }
type Reading = enum { Done, Next(Int, Samples) };
fn classify(xs: Samples, n: Int) -> Samples {
    return match xs.node {
        Reading::Done -> Samples { node: Reading::Done },
        Reading::Next(x, rest) -> if n == 0 { Samples { node: Reading::Done } }
        else { if 160 <= (1023 & x) {
            Samples { node: Reading::Next(((1023 & x) >> 2) - 40, classify(rest, n - 1)) }
        } else { Samples { node: Reading::Next(0, classify(rest, n - 1)) } } },
    };
}
fn read(xs: Samples, n: Int) -> Samples { return classify(xs, n); }
group recorders = { read };
claims {
    bins: require refines(all recorders, classify);
}
fn main() {}
"#;
    let proof = check(&dir, source);
    assert!(proof.contains("theorem c_0_capacity_bytes"));
    audit_clean(&dir, "pkg", "audit", 1);
    let original = "160 <= (1023 & x)";
    let reversed = source.replace(original, "(1023 & x) >= 160");
    assert!(check(&dir, &reversed).contains("theorem c_0_capacity_bytes"));

    // At 159 the shifted word is 39, so subtracting 40 wraps.
    // A mask of 2047 allows 511 before subtraction. A guard on the
    // capacity, even with the same mask, says nothing about the sample.
    for bad in [
        source.replace(original, "159 <= (1023 & x)"),
        source.replace("1023", "2047"),
        source.replace(original, "160 <= (1023 & n)"),
        source.replace(original, "-1 <= (1023 & x)"),
        source.replace(original, "(1023 & x) < 160"),
        source.replace(">> 2", ">> 3"),
    ] {
        assert_ne!(bad, source);
        let m = project(&dir, &bad, true, 1, &[0]);
        let row = &m["sequence_bounds"][0];
        assert_eq!(row["argument"], 1);
        assert!(row.get("word_fit").is_none());
        assert!(row.get("conditional_word_fit").is_none());
    }
    fs::remove_dir_all(dir).unwrap();
}

fn transfer_source(dir: &Path, room: &str) {
    fs::write(dir.join("main.hl"), full_symbol_reader(dir)).unwrap();
    fs::write(dir.join("octet_writer.hl"), octet_writer::source(dir)).unwrap();
    let driver = format!(
        r#"import "./main" as decoder {{ unaligned }};
import "./octet_writer" as writer {{ framed, bounded }};
import "./deflate" as wire {{ Octets, Output, put, status, totalBytes, observed, exchange }};

fn transfer(xs: Octets, n: Int) -> Output {{
    return unaligned(framed(xs), {room});
}}

group direct = {{ transfer }};
claims {{
    decoders: require refines(all direct, bounded);
    encoders: require refines(all direct, exchange);
    result: require refines(all direct, observed);
}}

fn main() {{
    let xs = put(143, put(144, put(-1, put(256, Octets {{ }}))));
    std::test::assert(totalBytes(transfer(xs, 3)) == 542, "first three octets");
    std::test::assert(status(transfer(xs, 3)) == 5, "no room for the fourth octet");
    std::test::assert(status(transfer(xs, 4)) == 0, "fits exactly");
}}
"#
    );
    fs::write(dir.join("driver.hl"), driver).unwrap();
}

#[test]
fn direct_frame_and_unaligned_reader_preserve_every_imported_comparison() {
    let dir = scratch("m3-direct-exchange");
    transfer_source(&dir, "n");
    let m = project_entry(&dir, "driver.hl", true, 118, &(0..118).collect::<Vec<_>>());
    assert_eq!(m["sequence_bounds"].as_array().unwrap().len(), 48);
    for (i, name) in ["decoders", "encoders", "result"].iter().enumerate() {
        assert_eq!(m["theorems"][i]["name"], *name);
        let bound = m["sequence_bounds"]
            .as_array()
            .unwrap()
            .iter()
            .find(|b| b["ordinal"] == i && b["argument"] == 1)
            .unwrap();
        assert_eq!(bound["word_fit"]["proves"], "each_word_fits_one_byte");
        assert_eq!(bound["byte_output"]["conditional"], true);
    }
    // Each comparison fits the traversal limit. Their union crosses
    // Lean's tag bound. Compile the actual data and request declarations
    // here so an oversized inductive fails even before the full replay.
    let proof = fs::read_to_string(dir.join("pkg/Proofs.lean")).unwrap();
    let (_, result) = proof.split_once("namespace HaleIR.Equations2\n").unwrap();
    let (types, _) = result.split_once("\ndef f").unwrap();
    let (_, requests) = result.split_once("inductive RequestPart0").unwrap();
    let (requests, _) = requests.split_once("def source : Bodies Request").unwrap();
    assert!(requests.contains("inductive RequestPart1"));
    let projection = m["structural_projections"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["ordinal"] == 2)
        .unwrap();
    let functions = projection["functions"].as_array().unwrap();
    assert!(functions.len() > 244);
    assert_eq!(requests.matches("def Request.r").count(), functions.len());
    // The source's local options end with its namespace. The projection
    // must still elaborate the conjunction over the entire family.
    let (before, projection) = result.split_once("theorem c_2_projection : ").unwrap();
    let (_, scope) = before.rsplit_once("end HaleIR.Equations2\n").unwrap();
    assert!(scope.contains("set_option maxRecDepth 4096 in"));
    assert_eq!(
        projection
            .lines()
            .next()
            .unwrap()
            .matches("Projects source ")
            .count(),
        functions.len()
    );
    if let Some(lake) = lake() {
        let declarations = format!("{types}\ninductive RequestPart0{requests}");
        fs::write(dir.join("Requests.lean"), declarations).unwrap();
        let result = Command::new(lake)
            .current_dir(dir.join("pkg"))
            .args(["env", "lean", "../Requests.lean"])
            .output()
            .unwrap();
        assert!(result.status.success(), "{result:?}");
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn extra_room_invalidates_only_the_three_direct_comparisons() {
    let dir = scratch("m3-wrong-room");
    transfer_source(&dir, "n + 1");
    project_entry(&dir, "driver.hl", true, 118, &(3..118).collect::<Vec<_>>());
    fs::remove_dir_all(dir).unwrap();
}

// Compare the invoice to an intermediate computation and then to
// the ledger. There is deliberately no direct price-to-charge claim.
// Other methods on the very same types fill the initial selection.
fn monthly_billing() -> String {
    use std::fmt::Write;
    let mut src = String::new();
    for i in 0..35 {
        writeln!(src, "fn aaa{i}(x: Routes, n: Int) -> Int {{ return n; }}").unwrap();
    }
    let members = (0..34)
        .map(|i| format!("aaa{i}"))
        .collect::<Vec<_>>()
        .join(", ");
    writeln!(src, "group unrelated = {{ {members} }};").unwrap();
    let old = route_prices();
    let (definitions, _) = old.split_once("group providers").unwrap();
    let (_, bill) = definitions.split_once("fn invoice(").unwrap();
    let monthly = bill
        .replace("invoice(", "month(")
        .replace("price(", "estimate(");
    format!(
        r#"{src}{definitions}fn estimate(xs: Routes, key: Int) -> Int {{ return quote(xs, key) + 1; }}
fn month({monthly}
group reports = {{ month }};
group providers = {{ cost }};
group estimates = {{ estimate }};
group charges = {{ price }};
group totals = {{ invoice }};
claims {{
    other: require refines(all unrelated, aaa34);
    months: require refines(all reports, ledger);
    receipts: require refines(all totals, month);
    batch: require refines(all totals, ledger);
    surcharge: require refines(all charges, estimate);
    matchPrice: require refines(all estimates, charge);
    prices: require refines(all providers, quote);
}}
fn main() {{}}
"#
    )
}

#[test]
fn invoices_reprove_both_links_in_either_order_without_circular_support() {
    let dir = scratch("m3-invoice-links");
    let src = monthly_billing();
    check(&dir, &src);
    audit_clean(&dir, "pkg", "audit", 7);
    check(&dir, &reverse_laws(&src));
    let missing = src.replace("    receipts: require refines(all totals, month);\n", "");
    let m = project(&dir, &missing, true, 6, &[0, 1, 3, 4, 5]);
    assert_eq!(m["not_emitted"][0]["name"], "batch");
    // Declaring the converse of the first link creates a cycle but
    // supplies no comparison to the ledger. Keep checking the ledger.
    let cycle = src.replace(
        "refines(all reports, ledger)",
        "refines(all reports, invoice)",
    );
    let m = project(&dir, &cycle, true, 7, &[0, 2, 4, 5, 6]);
    assert_eq!(m["not_emitted"][1]["name"], "batch");
    assert_eq!(m["not_emitted"][1]["verdict"], "uncertified");
    let extra = cycle.replace(
        "charge(t, zone) + ledger(t, key)",
        "charge(t, zone) + ledger(t, key) + 2",
    );
    let m = project(&dir, &extra, true, 7, &[0, 2, 4, 5, 6]);
    assert_eq!(m["not_emitted"][1]["name"], "batch");
    assert_eq!(m["not_emitted"][1]["verdict"], "violated");
    let wrong = src.replace("invoice(t, zone)", "invoice(t, key)");
    project(&dir, &wrong, true, 7, &[0, 1, 4, 5, 6]);
    let fee = src.replace("return cost(xs, key) + 1;", "return cost(xs, key) + 2;");
    let m = project(&dir, &fee, true, 7, &[0, 1, 5, 6]);
    for row in m["not_emitted"].as_array().unwrap() {
        assert_eq!(row["verdict"], "violated");
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_caller_reuses_both_invoice_links_at_the_forwarded_key() {
    let dir = scratch("m3-forward-billing");
    let source = monthly_billing()
        .replace(
            "group reports =",
            concat!(
                "fn customer(xs: Routes, key: Int) -> Int { return invoice(xs, key + 5); }\n",
                "fn statement(xs: Routes, key: Int) -> Int { return ledger(xs, key + 5); }\n",
                "group customers = { customer };\n",
                "group reports ="
            ),
        )
        .replace(
            "    months:",
            "    checkout: require refines(all customers, statement);\n    months:",
        );
    check(&dir, &source);
    audit_clean(&dir, "pkg", "audit", 8);
    check(&dir, &reverse_laws(&source));
    let wrong = source.replace("invoice(xs, key + 5)", "invoice(xs, key + 6)");
    let m = project(&dir, &wrong, true, 8, &[0, 2, 3, 4, 5, 6, 7]);
    assert_eq!(m["not_emitted"][0]["name"], "checkout");
    let gap = source.replace("    receipts: require refines(all totals, month);\n", "");
    let m = project(&dir, &gap, true, 7, &[0, 2, 4, 5, 6]);
    assert_eq!(m["not_emitted"][0]["name"], "checkout");
    assert_eq!(m["not_emitted"][1]["name"], "batch");
    fs::remove_dir_all(dir).unwrap();
}

fn invoice_routes(last: usize) -> String {
    use std::fmt::Write;
    let mut definitions = String::new();
    let mut rows = String::new();
    for i in 1..=4 {
        for (prefix, leaf) in [("base", "ledger"), ("rate", "invoice")] {
            let branch = |j: usize| {
                if j == 0 {
                    leaf.into()
                } else {
                    format!("{prefix}{j}")
                }
            };
            let yes = branch(i - 1);
            let no = branch(if i == 4 { last } else { i - 1 });
            writeln!(
                definitions,
                "fn {prefix}{i}(xs: Routes, k: Int) -> Int {{ return if k == {i} {{ {yes}(xs, k + 1) }} else {{ {no}(xs, k - 1) }}; }}"
            )
            .unwrap();
        }
        writeln!(definitions, "group sites{i} = {{ rate{i} }};").unwrap();
        rows = format!("    branch{i}: require refines(all sites{i}, base{i});\n{rows}");
    }
    monthly_billing()
        .replace("group reports =", &format!("{definitions}group reports ="))
        .replace("    months:", &format!("{rows}    months:"))
}

#[test]
fn compose_invoice_calls_under_unequal_branches_and_count_every_occurrence() {
    let dir = scratch("m3-route-invoices");
    // The top test selects eight or two call sites. Expanding the
    // intermediate equations at those arguments fits the replay limit.
    let source = invoice_routes(1);
    check(&dir, &source);
    audit_clean(&dir, "pkg", "audit", 11);
    check(&dir, &reverse_laws(&source));
    let keep = [0, 2, 3, 4, 5, 6, 7, 8, 9, 10];
    let wrong = source.replace(
        "rate1(xs, k - 1) }; }\ngroup sites4",
        "rate1(xs, k + 1) }; }\ngroup sites4",
    );
    assert_ne!(wrong, source);
    project(&dir, &wrong, true, 11, &keep);
    // Four sites in the second branch no longer fit. Each occurrence
    // needs its own substitution even when the lemma is the same.
    let larger = invoice_routes(2);
    let m = project(&dir, &larger, true, 11, &keep);
    assert_eq!(m["not_emitted"][0]["name"], "branch4");
    assert_eq!(m["not_emitted"][0]["verdict"], "uncertified");
    fs::remove_dir_all(dir).unwrap();
}
