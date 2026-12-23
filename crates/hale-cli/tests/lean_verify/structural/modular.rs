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
    assert_eq!(proof.matches("private theorem invariantOn").count(), 2);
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
    refuse(&dir, &shared, "uncertified", &[1, 2]);
    let changed: serde_json::Value =
        serde_json::from_slice(&fs::read(dir.join("pkg/MANIFEST.json")).unwrap()).unwrap();
    assert_eq!(changed["not_emitted"][1]["ordinal"], 3);
    assert_eq!(changed["not_emitted"][1]["verdict"], "uncertified");
    for (from, to) in [
        ("1 + lengthResidue(t)) *", "2 + lengthResidue(t)) *"),
        ("return adler(xs, 1, 0);", "return adler(xs, 7, 0);"),
    ] {
        refuse(&dir, &source.replacen(from, to, 1), "violated", &[1, 2]);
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
        &[0, 1, 2],
    );
    // Packing is checked independently of the two residues.
    refuse(
        &dir,
        &source.replacen("b << 16", "b << 15", 1),
        "violated",
        &[0, 2, 3],
    );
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
