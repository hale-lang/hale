use super::{check, deflate_entry, deflate_library, fs, lake, repo, run, scratch, Command, Path};

fn manifest(dir: &Path) -> serde_json::Value {
    serde_json::from_slice(&fs::read(dir.join("pkg/MANIFEST.json")).unwrap()).unwrap()
}

fn withhold(dir: &Path, source: &str, ordinal: usize, old: &str, new: &str) {
    let altered = source.replace(old, new);
    assert_ne!(altered, source);
    fs::write(dir.join("main.hl"), altered).unwrap();
    let (code, out, err) = run(
        &["verify", "main.hl", "--lean", "pkg", "--lean-derive"],
        dir,
    );
    assert_eq!(code, 0, "{old} => {new}\n{out} {err}");
    let m = manifest(dir);
    let row = &m["sequence_bounds"][ordinal];
    assert_eq!(row["theorem"], format!("c_{ordinal}_capacity"));
    assert_eq!(row["byte_output"]["conditional"], true);
    assert!(row.get("word_fit").is_none(), "{old} => {new}\n{row}");
    let proof = fs::read_to_string(dir.join("pkg/Proofs.lean")).unwrap();
    assert!(!proof.contains(&format!("theorem c_{ordinal}_capacity_bytes :")));
}

fn execute(dir: &Path) {
    let (code, out, err) = run(&["run", "main.hl"], dir);
    assert_eq!(code, 0, "{out} {err}");
}

#[test]
fn fixed_decoder_establishes_both_literal_intervals() {
    let dir = scratch("fixed-ranges");
    let main = deflate_entry("fixed_block");
    // Only the arbitrary wire claim. No encoder laws in scope.
    let claim = main.split_once("group wires =").unwrap().0;
    let source = format!("{}\n{claim}", deflate_library());
    let proof = check(&dir, &source);
    assert!(proof.contains("Band x3 24 127"));
    assert!(proof.contains("Band x3 200 255"));
    assert!(proof.contains("Band.ge "));
    assert!(proof.contains("Band.sub "));
    assert!(proof.contains("theorem c_0_capacity_bytes :"));
    assert_eq!(
        manifest(&dir)["sequence_bounds"][0]["word_fit"]["theorem"],
        "c_0_capacity_bytes"
    );

    // Change the common reader, keeping both implementations equal.
    // The first change can subtract 48 from 46. The second enters
    // the nine-bit arm with an empty prefix instead of a long code.
    for (old, new) in [
        ("(p * 2 + x) < 24", "(p * 2 + x) < 23"),
        (
            "parse(bits(xs), 0, 0, 0, 0, 1, 0, 1)",
            "parse(bits(xs), 1, 8, 0, 0, 1, 0, 1)",
        ),
        ("Bit::Next(x & 1, t)", "Bit::Next(x & 3, t)"),
        ("(p * 2 + x) - 256", "(p * 2 + x) - 255"),
    ] {
        withhold(&dir, &source, 0, old, new);
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn stored_payload_resets_and_alignment_are_checked_separately() {
    let dir = scratch("stored-ranges");
    // Exercise the original nine laws without any of the later
    // dispatcher facts in scope. The full group is tested separately.
    let entry = deflate_entry("stored_ranges");
    let (base, extra) = entry.rsplit_once("claims {").unwrap();
    assert!(extra.contains("flagRead:"));
    let source = format!("{}\n{base}", deflate_library());
    fs::write(dir.join("main.hl"), &source).unwrap();
    let (code, out, err) = run(&["verify", "main.hl", "--lean", "pkg"], &dir);
    assert_eq!(code, 1, "{out} {err}");
    let plain = manifest(&dir);
    assert_eq!(plain["term_proofs"], serde_json::json!([0, 1, 4, 5]));
    assert_eq!(plain["not_emitted"][0]["ordinal"], 2);
    assert_eq!(plain["not_emitted"][1]["ordinal"], 3);
    assert_eq!(plain["not_emitted"][2]["ordinal"], 6);
    assert_eq!(plain["not_emitted"][3]["ordinal"], 7);
    assert_eq!(plain["not_emitted"][4]["ordinal"], 8);
    let proof = check(&dir, &source);
    let (code, out, err) = run(&["run", "--lean-derive", "main.hl"], &dir);
    assert_eq!(code, 0, "{out} {err}");
    let m = manifest(&dir);
    assert!(proof.contains("HaleIR.Structural.Certified.complement "));
    assert!(proof.contains("HaleIR.Structural.Certified.join "));
    assert!(proof.contains("theorem c_2_projection"));
    assert!(proof.contains("theorem c_3_projection"));
    assert!(proof.contains("theorem packed_guarded_prefix_"));
    for i in [3, 7] {
        let section = proof
            .split_once(&format!("namespace HaleIR.Equations{i}\n"))
            .unwrap()
            .1;
        let section = section
            .split_once(&format!("end HaleIR.Equations{i}\n"))
            .unwrap()
            .0;
        assert_eq!(section.matches("theorem prefix_").count(), 5);
        assert!(section.contains("theorem induction_aux_"));
        assert!(section.contains("by_cases h : x1 = (0#64)"));
    }
    let chain = proof
        .lines()
        .find(|line| line.contains("refine (Eq.trans"))
        .unwrap();
    assert_eq!(chain.matches("congrArg").count(), 2);
    assert!(proof.contains("theorem c_6_projection"));
    assert!(proof.contains("theorem c_7_projection"));
    assert!(proof.contains("theorem c_8_projection"));
    let composed = m["structural_projections"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["ordinal"] == 7)
        .unwrap();
    assert_eq!(composed["closure"][0]["round"], 1);
    assert!(m["sequence_bounds"][0].get("word_fit").is_none());
    assert_eq!(
        m["sequence_bounds"][1]["word_fit"]["theorem"],
        "c_1_capacity_bytes"
    );
    assert!(proof.contains("Band x3 0 127"));
    assert!(proof.contains("Band x4 128 128"));
    assert!(proof.contains("theorem c_1_capacity_bytes :"));
    // Both bounded consumers call the same reader. Corrupting it
    // preserves their agreement, while the independent comparison fails.
    for (old, new) in [
        ("x << 15) != 65535", "x << 14) != 65535"),
        ("p >> 16) + (x << 15)", "p >> 15) + (x << 15)"),
        ("x << 15) != 65535", "x << 15) != 65534"),
    ] {
        let altered = source.replacen(old, new, 1);
        assert_ne!(altered, source);
        super::missing_comparisons(&dir, &altered, &[2, 3, 7], &[0, 1, 4, 5, 6, 8]);
    }
    for (old, new) in [
        ("field >> 16) & 65535", "field >> 16) & 32767"),
        ("(field & 65535)) } };", "(field & 32767)) } };"),
        (
            "Action::Boundary(t) } }\n        else { storedBlock(t, 0, 0, 0, 1, (field",
            "Action::Boundary(bit(0, t)) } }\n        else { storedBlock(t, 0, 0, 0, 1, (field",
        ),
    ] {
        let altered = source.replacen(old, new, 1);
        assert_ne!(altered, source);
        super::missing_comparisons(&dir, &altered, &[2], &[0, 1, 3, 4, 5, 6, 7, 8]);
    }
    // Changes before the last bit cannot be caught by the final
    // transition alone. The complete aligned reader sees those too.
    for (old, new) in [
        (
            "refines(all payloadReaders, counted)",
            "refines(all payloadReaders, payloadBits)",
        ),
        ("separate(rest, a, b, c, d)", "separate(rest, a, b, d, c)"),
        (
            "Action::Boundary(bits(xs))",
            "Action::Boundary(bits(put(0, xs)))",
        ),
        (
            "Action::Short },\n        Item::More(d, rest)",
            "Action::Length },\n        Item::More(d, rest)",
        ),
    ] {
        let altered = source.replacen(old, new, 1);
        assert_ne!(altered, source);
        super::missing_comparisons(&dir, &altered, &[3, 7], &[0, 1, 2, 4, 5, 6, 8]);
    }
    // Claim 8 also checks count zero, when the same machine starts
    // reading the length. Errors here leave output bounds intact.
    for (old, new) in [
        ("w * 2, 0) }", "w * 3, 0) }"),
        ("count - 1", "count - 2"),
        ("count == 1", "count == 2"),
        ("x & 255, 256, 0", "x & 127, 256, 0"),
        (
            "Action::Literal(x & 255, if count",
            "Action::Literal(x & 127, if count",
        ),
    ] {
        let altered = source.replacen(old, new, 1);
        assert_ne!(altered, source);
        super::missing_comparisons(&dir, &altered, &[3, 7, 8], &[0, 1, 2, 4, 5, 6]);
        assert_eq!(
            manifest(&dir)["sequence_bounds"][1]["word_fit"]["theorem"],
            "c_1_capacity_bytes"
        );
    }
    for (old, new) in [
        ("if n < 7 { storedBlock", "if n < 8 { storedBlock"),
        ("w * 2, left)", "w * 3, left)"),
        (
            "storedBlock(t, 0, 0, 0, 1, left - 1)",
            "storedBlock(t, 0, 0, 1, 1, left - 1)",
        ),
    ] {
        let altered = source.replacen(old, new, 1);
        assert_ne!(altered, source);
        super::missing_comparisons(&dir, &altered, &[3, 7, 8], &[0, 1, 2, 4, 5, 6]);
        let m = manifest(&dir);
        let row = &m["sequence_bounds"][1];
        assert_eq!(row["theorem"], "c_1_capacity");
        assert_eq!(row["byte_output"]["conditional"], true);
        assert!(row.get("word_fit").is_none());
        let changed = fs::read_to_string(dir.join("pkg/Proofs.lean")).unwrap();
        assert!(!changed.contains("theorem c_1_capacity_bytes :"));
    }
    dispatcher_checks(&dir, &source);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn counter_discovery_respects_order_initial_values_and_overflow() {
    let dir = scratch("pulse-width");
    let source =
        fs::read_to_string(repo().join("tests/lean/verification/packed_fields.hl")).unwrap();
    let proof = check(&dir, &source);
    execute(&dir);
    assert!(proof.contains("Band x1 32 32"));
    assert!(proof.contains("Band x3 0 31"));
    assert!(proof.contains("theorem c_0_capacity_bytes :"));
    if let Some(lake) = lake() {
        let narrower = proof.replacen("Band x3 0 31", "Band x3 0 30", 1);
        assert_ne!(proof, narrower);
        fs::write(dir.join("Narrower.lean"), narrower).unwrap();
        let result = Command::new(lake)
            .args(["env", "lean", "../Narrower.lean"])
            .current_dir(dir.join("pkg"))
            .output()
            .unwrap();
        let log = String::from_utf8_lossy(&result.stdout);
        assert!(!result.status.success() && log.contains("decide"), "{log}");
    }
    for (old, new) in [
        ("scale * 2", "scale * 4611686018427387904"),
        ("i < 5", "i < 8"),
        ("1 & v", "3 & v"),
    ] {
        withhold(&dir, &source, 0, old, new);
    }
    // Each pulse may carry a bit extracted from elsewhere in the word.
    // This controls the payload range separately from the room argument.
    for extract in ["(32 & v) >> 5", "(v & 4095) >> 11", "v >> 63"] {
        let shifted = source.replace("1 & v", extract);
        assert_ne!(source, shifted);
        assert!(check(&dir, &shifted).contains("theorem c_0_capacity_bytes :"));
    }
    withhold(&dir, &source, 0, "1 & v", "(96 & v) >> 5");
    withhold(&dir, &source, 0, "1 & v", "v >> 62");
    // The internal reset is still valid. Both public calls start
    // elsewhere, so the arithmetic premise cannot be discharged.
    let changed = source.replace("sample(low(xs), 1, 0, 0)", "sample(low(xs), 1, 0, 256)");
    withhold(
        &dir,
        &changed,
        0,
        "send(low(xs), n, 1, 0, 0)",
        "send(low(xs), n, 1, 0, 256)",
    );
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn sparse_gate_preserves_the_identity_of_both_inputs() {
    let dir = scratch("partial-marks");
    let program =
        fs::read_to_string(repo().join("tests/lean/verification/ticket_marks.hl")).unwrap();
    let source = program.as_str();
    let proof = check(&dir, source);
    assert!(proof.contains("HaleIR.Structural.Certified.join "));
    assert!(proof.contains("HaleIR.Structural.Certified.complement "));
    let (code, out, err) = run(&["run", "--lean-derive", "main.hl"], &dir);
    assert_eq!(code, 0, "{out} {err}");
    if let Some(lake) = lake() {
        // Tamper only with the routing proof, retaining the claim,
        // program, and proposed sum. The altered fields now overlap.
        let bad = proof.replacen("(.lit (80 : BitVec 64))", "(.lit (81 : BitVec 64))", 1);
        assert_ne!(proof, bad);
        fs::write(dir.join("Overlap.lean"), bad).unwrap();
        let check = Command::new(lake)
            .args(["env", "lean", "../Overlap.lean"])
            .current_dir(dir.join("pkg"))
            .output()
            .unwrap();
        let log = String::from_utf8_lossy(&check.stdout);
        assert!(!check.status.success() && log.contains("decide"), "{log}");
    }
    for (a, b) in [
        ("gate & 80", "gate & 81"),
        ("gate & 5", "gate & 4"),
        ("id & 85", "gate & 85"),
        ("& 5) == 85", "& 5) == 84"),
        ("& 5) == 85", "& 5) < 85"),
        ("scan(t, gate))", "scan(t, gate + 1))"),
    ] {
        let changed = source.replacen(a, b, 1);
        assert_ne!(changed, source);
        super::loses_comparison(&dir, &changed, &[]);
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn scaled_fields_require_disjoint_masks_and_exact_operands() {
    let dir = scratch("scaled-rows");
    let source =
        fs::read_to_string(repo().join("tests/lean/verification/category_rows.hl")).unwrap();
    let proof = check(&dir, &source);
    assert!(proof.contains("theorem packed_guarded_"));
    let (code, out, err) = run(&["run", "--lean-derive", "main.hl"], &dir);
    assert_eq!(code, 0, "{out} {err}");
    if let Some(lake) = lake() {
        let changed = proof.replacen("sum (scale 1 (low ", "sum (scale 2 (low ", 1);
        assert_ne!(changed, proof);
        fs::write(dir.join("Collision.lean"), changed).unwrap();
        let output = Command::new(lake)
            .args(["env", "lean", "../Collision.lean"])
            .current_dir(dir.join("pkg"))
            .output()
            .unwrap();
        let log = String::from_utf8_lossy(&output.stdout);
        assert!(!output.status.success() && log.contains("decide"), "{log}");
    }
    for (old, new) in [
        ("* 2", "* 3"),
        ("* 4", "* 2"),
        ("id >> 5", "category >> 5"),
        ("id >> 4", "id >> 3"),
        ("id & 56", "id & 48"),
        ("Row::Next(id, filtered", "Row::Next(id + 1, filtered"),
    ] {
        let altered = source.replacen(old, new, 1);
        assert_ne!(altered, source);
        super::loses_comparison(&dir, &altered, &[]);
    }
    fs::remove_dir_all(dir).unwrap();
}

// Check the dispatcher and transitive comparison separately from the
// aligned reader. Both comparisons depend on the actual skip count.
fn dispatcher_checks(dir: &Path, source: &str) {
    for (a, b) in [
        ("skip - 1, 0, 0, 1, 0", "skip - 2, 0, 0, 1, 0"),
        ("storedBlock(t, offset(t)", "storedBlock(t, offset(t) + 1"),
        (
            "return storedBlock(bits(xs), 0, 0, 0, 1, 0);",
            "return storedBlock(bits(xs), 1, 0, 0, 1, 0);",
        ),
        ("tag & 248", "tag & 250"),
        // The identity law is valid but gives no alignment evidence.
        (
            "refines(all offsets, boundary)",
            "refines(all offsets, bitOffset)",
        ),
    ] {
        let changed = source.replacen(a, b, 1);
        assert_ne!(changed, source);
        super::missing_comparisons(dir, &changed, &[6, 7], &[0, 1, 2, 3, 4, 5, 8]);
    }
    let changed = source.replacen("tag >> 4", "tag >> 5", 1);
    assert_ne!(changed, source);
    super::missing_comparisons(dir, &changed, &[4, 6, 7], &[0, 1, 2, 3, 5, 8]);
    let changed = source.replace("return checked(xs);", "return checked(put(tag, xs));");
    assert_ne!(changed, source);
    super::missing_comparisons(dir, &changed, &[7], &[0, 1, 2, 3, 4, 5, 6, 8]);
}

#[test]
fn channel_parity_rewrites_inside_the_actual_counter() {
    let dir = scratch("channel-count");
    let source =
        fs::read_to_string(repo().join("tests/lean/verification/channel_pairs.hl")).unwrap();
    super::refuse(&dir, &source, "uncertified", &[1]);
    let proof = check(&dir, &source);
    let chain = proof
        .lines()
        .find(|line| line.contains("refine (Eq.trans"))
        .unwrap();
    assert!(chain.contains("congrArg"));
    let (code, out, err) = run(&["run", "--lean-derive", "main.hl"], &dir);
    assert_eq!(code, 0, "{out} {err}");
    if let Some(lake) = lake() {
        // Keep the parity lemma and its input. Change only the
        // surrounding word operation in the congruence certificate.
        let bad = chain.replacen("+ (1#64)", "+ (2#64)", 1);
        assert_ne!(bad, chain);
        fs::write(dir.join("WrongCount.lean"), proof.replacen(chain, &bad, 1)).unwrap();
        let output = Command::new(lake)
            .args(["env", "lean", "../WrongCount.lean"])
            .current_dir(dir.join("pkg"))
            .output()
            .unwrap();
        let log = String::from_utf8_lossy(&output.stdout);
        assert!(!output.status.success() && log.contains("error:"), "{log}");
    }
    for (a, b) in [
        ("if n == 1", "if n == 0"),
        ("parity(push(marker, pairs(xs)))", "parity(pairs(xs))"),
        ("n == 1 { rest }", "n == 1 { push(v, rest) }"),
        (
            "refines(all counters, even)",
            "refines(all counters, measured)",
        ),
    ] {
        let changed = source.replacen(a, b, 1);
        assert_ne!(changed, source);
        super::missing_comparisons(&dir, &changed, &[0, 2], &[1]);
    }
    let changed = source.replace("push(v, push(v, pairs(rest)))", "push(v, pairs(rest))");
    assert_ne!(source, changed);
    super::missing_comparisons(&dir, &changed, &[0, 1, 2], &[]);
    // The conditional consumer must retain the exact flag and its
    // resolved call. Neither change affects the underlying receiver.
    for (from, to) in [
        (
            "limit(receive(xs, marker), marker)",
            "limit(receive(xs, marker), marker + 1)",
        ),
        ("limit(samples(xs, marker), marker)", "samples(xs, marker)"),
    ] {
        let changed = source.replacen(from, to, 1);
        assert_ne!(source, changed);
        super::missing_comparisons(&dir, &changed, &[2], &[0, 1]);
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn split_mode_is_local_to_one_constructor_and_keeps_both_outcomes() {
    let dir = scratch("playback");
    let source = fs::read_to_string(repo().join("tests/lean/verification/playback.hl")).unwrap();
    super::refuse(&dir, &source, "uncertified", &[]);
    let proof = check(&dir, &source);
    assert_eq!(proof.matches("by_cases h : x1 = (23#64)").count(), 2);
    assert!(proof.contains("theorem induction_aux_"));
    let (code, out, err) = run(&["run", "--lean-derive", "main.hl"], &dir);
    assert_eq!(code, 0, "{out} {err}");
    if let Some(lake) = lake() {
        let bad = proof.replacen("by_cases h : x1 = (23#64)", "by_cases h : x1 = (22#64)", 1);
        assert_ne!(bad, proof);
        fs::write(dir.join("WrongMode.lean"), bad).unwrap();
        let output = Command::new(lake)
            .args(["env", "lean", "../WrongMode.lean"])
            .current_dir(dir.join("pkg"))
            .output()
            .unwrap();
        let log = String::from_utf8_lossy(&output.stdout);
        assert!(!output.status.success() && log.contains("error:"), "{log}");
    }
    // The implementation and specification spell the same signed
    // comparison in opposite directions. Both occur in the induction.
    let signed = source
        .replacen("mode == 23", "-13 == mode", 1)
        .replace("mode == 23", "mode == -13")
        .replace("prepend(23, xs)", "prepend(-13, xs)");
    assert!(signed.contains("-13 == mode") && signed.contains("mode == -13"));
    let again = check(&dir, &signed);
    let test = format!("by_cases h : x1 = ({}#64)", -13i64 as u64);
    assert_eq!(again.matches(test.as_str()).count(), 2);
    for (a, b) in [
        ("mode == 23", "mode == 24"),
        (
            "prepend(0, pick(rest, mode))",
            "prepend(n, pick(rest, mode))",
        ),
        (
            "prepend(n, pick(rest, mode))",
            "prepend(n, pick(rest, mode + 1))",
        ),
        (
            "ticks(0, active(rest, mode))",
            "ticks(1, active(rest, mode))",
        ),
    ] {
        let changed = source.replacen(a, b, 1);
        assert_ne!(changed, source);
        super::missing_comparisons(&dir, &changed, &[0, 1], &[]);
    }
    for (a, b) in [
        (
            "pick(data(xs), header(xs))",
            "pick(data(xs), header(xs) + 1)",
        ),
        (
            "refines(all collectors, active)",
            "refines(all collectors, collect)",
        ),
    ] {
        let changed = source.replacen(a, b, 1);
        assert_ne!(changed, source);
        super::missing_comparisons(&dir, &changed, &[1], &[0]);
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn structural_reports_keep_local_hypotheses_and_actual_limits() {
    use serde_json::{json, Value};
    let dir = scratch("constructor-report");
    let source = fs::read_to_string(repo().join("tests/lean/verification/playback.hl")).unwrap();
    let message = super::refuse(&dir, &source, "uncertified", &[]);
    let m = manifest(&dir);
    let proof = &m["not_emitted"][0]["proof"];
    assert_eq!(proof["ordinal"], 0);
    assert_eq!(proof["kind"], "exhausted");
    assert!(proof["obligation"]
        .as_str()
        .unwrap()
        .contains("pick(grouped(Row::Next(x2, x3)), x1)"));
    assert_eq!(
        proof["assumptions"],
        json!(["for all x1, pick(grouped(x3), x1) == active(x3, x1)"])
    );
    assert_eq!(
        proof["budgets"],
        json!([{
            "name":"structural_normalization","configured":131072,"consumed":131072,
            "requested":131073,"exhausted":true
        }])
    );
    assert_eq!(proof["unsupported"], json!([]));
    assert!(
        message.contains("Used 131072 of 131072 structural normalization"),
        "{message}"
    );
    assert!(
        message.contains("Assuming for all x1, pick(grouped(x3), x1)"),
        "{message}"
    );
    let open = &m["not_emitted"][1]["proof"];
    assert_eq!(open["kind"], "unresolved");
    assert_eq!(
        open["assumptions"],
        json!(["pick(data(x2), header(x2)) == view(x2)"])
    );
    assert_eq!(open["budgets"], json!([]));
    let (code, out, err) = run(&["verify", "main.hl", "--json"], &dir);
    assert_eq!(code, 1, "{out} {err}");
    let rows: Vec<Value> = out
        .lines()
        .chain(err.lines())
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .filter_map(|v| v.get("proof").cloned())
        .collect();
    assert_eq!(json!(rows), json!([proof, open]));

    let bad = source.replacen("mode == 23", "(mode % mode) == 23", 1);
    super::refuse(&dir, &bad, "uncertified", &[]);
    let m = manifest(&dir);
    for row in m["not_emitted"].as_array().unwrap() {
        let reason = &row["proof"];
        assert_eq!(reason["kind"], "unsupported", "{row}");
        assert_eq!(reason["obligation"], "project pick");
        assert_eq!(
            reason["unsupported"],
            json!(["signed remainder needs a positive literal modulus"])
        );
        assert_eq!(reason["budgets"], json!([]));
        assert_eq!(reason["assumptions"], json!([]));
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn stored_dispatch_uses_every_offset_and_the_independent_final_policy() {
    let dir = scratch("stored-dispatch");
    let source = format!("{}\n{}", deflate_library(), deflate_entry("stored_ranges"));
    super::refuse(&dir, &source, "uncertified", &[0, 1, 4, 5, 11, 13]);
    let proof = check(&dir, &source);
    assert!(proof.contains("theorem c_10_projection"));
    let m = manifest(&dir);
    let rows = m["structural_projections"].as_array().unwrap();
    assert_eq!(rows.len(), 17);
    let members = rows.iter().find(|r| r["ordinal"] == 10).unwrap()["closure"]
        .as_array()
        .unwrap();
    assert_eq!(members.len(), 8);
    assert!(members.iter().all(|row| row["round"] == 3), "{members:?}");
    let (code, out, err) = run(&["run", "--lean-derive", "main.hl"], &dir);
    assert_eq!(code, 0, "{out} {err}");
    let mutate = |old: &str, new: &str, lost: &[u32]| {
        let changed = source.replacen(old, new, 1);
        assert_ne!(changed, source);
        let retained = (0..17).filter(|i| !lost.contains(i)).collect::<Vec<_>>();
        super::missing_comparisons(&dir, &changed, lost, &retained);
    };
    mutate(
        "bit(tag, bit(0, bit(0, t)))",
        "bit(0, bit(0, bit(0, t)))",
        &[9, 10],
    );
    mutate(
        "skip - 1, 0, 0, 1, 0",
        "skip - 2, 0, 0, 1, 0",
        &[6, 7, 9, 10],
    );
    mutate(
        "if last == 0 { next } else { paddingEnd(t, 7)",
        "if last == 0 { next } else { paddingEnd(t, 8)",
        &[10, 13, 14, 15, 16],
    );
    mutate(
        "ending(checked(xs), tag & 1)",
        "ending(checked(xs), tag & 2)",
        &[10, 15, 16],
    );
    // A shared terminator is insufficient. Its separate law must
    // observe the failure on a full octet past the boundary.
    mutate(
        "if room == 0 { Plan { node: Action::Trailing } }",
        "if room == 0 { Plan { node: Action::End } }",
        &[11],
    );
    mutate(
        "if last == 0 { p }",
        "if last == 1 { p }",
        &[6, 7, 10, 14, 15, 16],
    );
    let m = manifest(&dir);
    assert!(m["not_emitted"]
        .as_array()
        .unwrap()
        .iter()
        .any(|r| r["ordinal"] == 14 && r["verdict"] == "violated"));
    fs::remove_dir_all(dir).unwrap();
}

// Each comparison packs a two-input field next to its specialization.
// The two field orders must select the same local equalities in Lean.
fn check_packed_specializations(nested: bool) {
    use std::fmt::Write;
    let dir = scratch(if nested {
        "nested-fields"
    } else {
        "flat-fields"
    });
    let mut src = String::from("type Log { item: Entry = Entry::Empty; }\n");
    let (extra, observed) = if nested {
        // This third field requires the nested assembly pass, preserving
        // the zero seeds of the first two fields through conversion.
        src += "type Entry = enum { Empty, Pair(Int, Int, Int, Log) };\n";
        (
            ", ((0 + ((x >> 4) & 3)) * 4 + ((x >> 2) & 3)) * 4 + (x & 3)",
            ", x & 63",
        )
    } else {
        src += "type Entry = enum { Empty, Pair(Int, Int, Log) };\n";
        ("", "")
    };
    let high = if nested {
        "(0 + (x & 15)) * 16"
    } else {
        "(x & 12) * 16 + (x & 3) * 16"
    };
    let upper = if nested {
        "(0 + (x & 240))"
    } else {
        "(x & 192) + (x & 48)"
    };
    for (kind, first, specific, ref_first) in [
        (
            "shift",
            high,
            high.replace("x &", "(x >> 4) &"),
            "((x & 15) << 4) | (y & 15)",
        ),
        ("share", upper, upper.to_owned(), "(x & 240) | (y & 15)"),
    ] {
        for i in 0..2 {
            let name = format!("{kind}{i}");
            let pair = |a: &str, b: &str| {
                if i == 0 {
                    format!("{a}, {b}")
                } else {
                    format!("{b}, {a}")
                }
            };
            let sums = pair(
                &format!("{first} + (y & 15)"),
                &format!("{specific} + (x & 15)"),
            );
            let masks = pair(ref_first, "x & 255");
            writeln!(
                src,
                "fn {name}(q: Log, x: Int, y: Int) -> Log {{ return Log {{ item: Entry::Pair({sums}{extra}, q) }}; }}
fn {name}Ref(q: Log, x: Int, y: Int) -> Log {{ return Log {{ item: Entry::Pair({masks}{observed}, q) }}; }}
group {name}Rows = {{ {name} }};
claims {{ {name}Law: require refines(all {name}Rows, {name}Ref); }}"
            )
            .unwrap();
        }
    }
    src += "fn main() {}\n";
    let proof = check(&dir, &src);
    assert!(proof.contains("theorem packed_guarded_"));
    assert_eq!(
        manifest(&dir)["term_proofs"],
        serde_json::json!([0, 1, 2, 3])
    );
    // The loss of one bit on either specialized path is observable.
    for (i, start) in [(0, "fn shift0Ref"), (2, "fn share0Ref")] {
        let (head, tail) = src.split_once(start).unwrap();
        let bad = format!("{head}{start}{}", tail.replacen("x & 255", "x & 254", 1));
        let rest = (0..4).filter(|&j| j != i).collect::<Vec<_>>();
        super::missing_comparisons(&dir, &bad, &[i], &rest);
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn packed_specializations_preserve_merged_masks_through_nested_fields() {
    check_packed_specializations(true);
}

#[test]
fn packed_specializations_preserve_merged_masks_through_flat_fields() {
    check_packed_specializations(false);
}
