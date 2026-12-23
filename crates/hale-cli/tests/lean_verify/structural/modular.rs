use super::{check, deflate_entry, deflate_library, fs, lake, refuse, repo, run, scratch, Command};

#[test]
fn signed_remainders_agree_with_independent_suffix_weights() {
    let dir = scratch("modular-weights");
    let source = format!("{}\n{}", deflate_library(), deflate_entry("checksum"));
    let proof = check(&dir, &source);
    let (code, out, err) = run(&["run", "main.hl"], &dir);
    assert_eq!(code, 0, "{out} {err}");
    assert!(proof.contains("private theorem invariantOn"));
    assert!(proof.contains("Residue.same"));
    let inventory: serde_json::Value =
        serde_json::from_slice(&fs::read(dir.join("pkg/MANIFEST.json")).unwrap()).unwrap();
    let row = &inventory["structural_projections"][0];
    assert_eq!(row["theorem"], "c_0_projection");
    let functions = row["functions"].as_array().unwrap();
    for name in [
        "aStep",
        "bStep",
        "adler",
        "digest",
        "lengthResidue",
        "octetSum",
        "weightedSum",
        "combined",
    ] {
        assert!(functions.iter().any(|f| f["name"] == name), "{name}");
    }
    let writer = &inventory["structural_projections"][2];
    assert_eq!(writer["theorem"], "c_3_projection");
    let written = writer["functions"].as_array().unwrap();
    for name in ["compress", "wrap", "encode", "adler", "weightedTrailer"] {
        assert!(written.iter().any(|f| f["name"] == name), "{name}");
    }
    let reader = &inventory["structural_projections"][4];
    assert_eq!(reader["theorem"], "c_5_projection");
    let selected = reader["functions"].as_array().unwrap();
    for name in [
        "readMessage",
        "inspect",
        "normalized",
        "emitStatus",
        "weightedTrailer",
        "weightedSum",
    ] {
        assert!(selected.iter().any(|f| f["name"] == name), "{name}");
    }
    assert_eq!(proof.matches("private theorem invariantOn").count(), 3);
    assert!(proof.contains("(congrArg (fun x1 : BitVec 64 => (D"));
    if let Some(lake) = lake() {
        // The proof must independently reject a stale dependency, even
        // when the package's normal freshness check is bypassed.
        let original = "(BitVec.srem (x0 + (x1 &&& (255#64))) (65521#64))";
        assert!(proof.contains(original));
        let changed = proof.replacen(original, &original.replace("65521", "65519"), 1);
        fs::write(dir.join("Changed.lean"), changed).unwrap();
        let output = Command::new(lake)
            .args(["env", "lean", "../Changed.lean"])
            .current_dir(dir.join("pkg"))
            .output()
            .unwrap();
        let log = String::from_utf8_lossy(&output.stdout);
        assert!(!output.status.success() && log.contains("error"), "{log}");
    }
    // Both the writer and the reader have adopted the wrong divisor.
    // They still agree. Only the independent reference can detect it.
    let shared = source.replacen("% 65521;", "% 65519;", 2);
    assert_eq!(shared.matches("% 65519;").count(), 2);
    refuse(&dir, &shared, "uncertified", &[1, 2, 4]);
    let changed: serde_json::Value =
        serde_json::from_slice(&fs::read(dir.join("pkg/MANIFEST.json")).unwrap()).unwrap();
    assert_eq!(changed["not_emitted"][1]["ordinal"], 3);
    assert_eq!(changed["not_emitted"][1]["verdict"], "uncertified");
    assert_eq!(changed["not_emitted"][2]["ordinal"], 5);
    assert_eq!(changed["not_emitted"][2]["verdict"], "uncertified");
    for (from, to) in [
        ("1 + lengthResidue(t)) *", "2 + lengthResidue(t)) *"),
        ("return adler(xs, 1, 0);", "return adler(xs, 7, 0);"),
    ] {
        refuse(&dir, &source.replacen(from, to, 1), "violated", &[1, 2, 4]);
    }
    // The modular law must be applied at the writer's actual seed.
    refuse(
        &dir,
        &source.replacen(
            "wrap(encode(xs), adler(xs, 1, 0))",
            "wrap(encode(xs), adler(xs, 0, 0))",
            1,
        ),
        "violated",
        &[0, 1, 2, 4, 5],
    );
    // Packing is checked independently of the two residues.
    refuse(
        &dir,
        &source.replacen("b << 16", "b << 15", 1),
        "violated",
        &[0, 2, 3, 4, 5],
    );
    // A different seed in readMessage breaks just the specialized read.
    refuse(
        &dir,
        &source.replacen(
            "checkedMessage(xs, w, 1, 0)",
            "checkedMessage(xs, w, 0, 0)",
            1,
        ),
        "violated",
        &[0, 1, 2, 3, 4],
    );
    // Inverting the condition also rejects good checksums.
    refuse(
        &dir,
        &source.replacen("if digest(a, b) == w", "if digest(a, b) != w", 1),
        "violated",
        &[0, 1, 3],
    );
    // A reader accepting every trailer or reporting an unrelated error
    // still accepts its own output. The arbitrary-trailer laws catch it.
    for (from, to) in [
        ("if digest(a, b) == w", "if digest(a, b) == digest(a, b)"),
        (
            "else { Output { node: ResultCode::Checksum } }",
            "else { Output { node: ResultCode::Short } }",
        ),
        ("emitStatus(t, sum, w)", "emitStatus(t, sum, sum)"),
    ] {
        refuse(
            &dir,
            &source.replacen(from, to, 1),
            "violated",
            &[0, 1, 2, 3],
        );
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn one_accumulator_with_a_product_and_distinct_recursive_constructors() {
    let dir = scratch("modular-ledger");
    let source =
        fs::read_to_string(repo().join("tests/lean/verification/points_ledger.hl")).unwrap();
    let proof = check(&dir, &source);
    assert!(proof.contains("private theorem invariantOn"));
    let (code, out, err) = run(&["run", "main.hl"], &dir);
    assert_eq!(code, 0, "{out} {err}");
    // The same call in two constructor fields must justify both positions.
    assert_eq!(proof.matches("private theorem invariantOn").count(), 2);
    refuse(
        &dir,
        &source.replacen("credited(xs), credited(xs)", "credited(xs), 0", 1),
        "violated",
        &[0],
    );
    // Big masks overflow before reduction. An arbitrary signed word
    // can make the remainder negative. Leave both proofs open even
    // though the polynomials agree after dropping all the remainders.
    for bad in [
        source.replace("& 31", "& 4294967295"),
        source.replace("(p & 31)", "p"),
        source.replace("credit + (p & 31)", "credit + (p & 15)"),
    ] {
        refuse(&dir, &bad, "uncertified", &[]);
    }
    let bad = source
        .replace("balance(xs, 17)", "balance(xs, 98)")
        .replace("total(xs, 17)", "total(xs, 98)");
    refuse(&dir, &bad, "violated", &[]);
    fs::remove_dir_all(dir).unwrap();
}

// Keep the two module imports in this test. Both frame comparisons must
// reach the same resolved summary and the same encoder as the standalone
// checksum proof. Neither reader's proof depends on the other.
#[test]
fn independent_trailer_outcomes_through_scalar_and_fused_frames() {
    let dir = scratch("modular-frames");
    let root = repo().join("tests/lean/verification");
    fs::create_dir(dir.join("deflate")).unwrap();
    for entry in fs::read_dir(root.join("deflate")).unwrap() {
        let file = entry.unwrap().path();
        if file.extension().is_some_and(|ext| ext == "hl") {
            fs::copy(&file, dir.join("deflate").join(file.file_name().unwrap())).unwrap();
        }
    }
    fs::copy(root.join("checksum.hl"), dir.join("checksum.hl")).unwrap();
    let source = fs::read_to_string(root.join("trailer.hl")).unwrap();
    fs::write(dir.join("main.hl"), &source).unwrap();
    let (code, out, err) = run(
        &["verify", "main.hl", "--lean", "pkg", "--lean-derive"],
        &dir,
    );
    assert_eq!(code, 0, "{out} {err}");
    let (code, out, err) = run(&["run", "main.hl"], &dir);
    assert_eq!(code, 0, "{out} {err}");
    let inventory: serde_json::Value =
        serde_json::from_slice(&fs::read(dir.join("pkg/MANIFEST.json")).unwrap()).unwrap();
    let proofs: Vec<u32> = (0..14).collect();
    assert_eq!(inventory["term_proofs"], serde_json::json!(proofs));
    for (i, member, reader) in [
        (6, "withTrailer", "baseline"),
        (7, "fastTrailer", "inflate"),
    ] {
        let row = inventory["structural_projections"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["ordinal"] == i)
            .unwrap();
        assert_eq!(row["theorem"], format!("c_{i}_projection"));
        let functions = row["functions"].as_array().unwrap();
        for name in [
            member,
            reader,
            "wrap",
            "encode",
            "inspect",
            "adler",
            "emitStatus",
            "weightedSum",
            "expectedReceipt",
        ] {
            assert!(
                functions
                    .iter()
                    .any(|f| f["name"].as_str().unwrap().rsplit('_').next() == Some(name)),
                "{name}"
            );
        }
        let bound = inventory["sequence_bounds"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["ordinal"] == i)
            .unwrap();
        assert_eq!(bound["argument"], 2);
        assert_eq!(bound["byte_output"]["conditional"], true);
        assert_eq!(
            bound["word_fit"]["theorem"],
            format!("c_{i}_capacity_arg2_bytes")
        );
        let change = source.replacen(
            &format!("{reader}(wrap(encode(xs), w), n)"),
            &format!("{reader}(wrap(encode(xs), w ^ 1), n)"),
            1,
        );
        let rest: Vec<_> = proofs.iter().copied().filter(|&j| j != i).collect();
        refuse(&dir, &change, "violated", &rest);
    }
    let change = source.replacen(
        "inflate(wrap(encode(xs), w), n)",
        "inflate(wrap(encode(xs), w), n + 1)",
        1,
    );
    let rest: Vec<_> = proofs.iter().copied().filter(|&j| j != 7).collect();
    refuse(&dir, &change, "violated", &rest);
    let change = source.replace("w & 4294967295", "w & 65535");
    let rest: Vec<_> = proofs.into_iter().filter(|j| ![6, 7].contains(j)).collect();
    refuse(&dir, &change, "uncertified", &rest);
    fs::remove_dir_all(dir).unwrap();
}
