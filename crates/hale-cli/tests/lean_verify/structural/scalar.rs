use super::{check, deflate_entry, deflate_library, fs, refuse, run, scratch};
use serde_json::Value;

#[test]
fn literal_writers_round_trip_through_the_scalar_decoders_independently() {
    let dir = scratch("scalar-roundtrip");
    let source = format!(
        "{}\n{}",
        deflate_library(),
        deflate_entry("scalar_roundtrip")
    );
    let proof = check(&dir, &source);
    assert_eq!(proof.matches("namespace Cut_").count(), 8);
    let manifest = || -> Value {
        serde_json::from_slice(&fs::read(dir.join("pkg/MANIFEST.json")).unwrap()).unwrap()
    };
    let roots = manifest();
    for (ordinal, reader) in [(5, "scalar"), (6, "baseline")] {
        for suffix in ["projection", "capacity"] {
            assert!(proof.contains(&format!("theorem c_{ordinal}_{suffix} ")));
        }
        let row = &roots["structural_projections"][ordinal];
        assert_eq!(row["ordinal"], ordinal);
        let calls = row["functions"].as_array().unwrap();
        for name in [
            reader,
            "encode",
            "pack",
            "parse",
            "expand",
            "limit",
            "normalized",
        ] {
            assert!(calls.iter().any(|f| f["name"] == name), "{name}");
        }
        for name in ["decode", "stream", "fused", "inflate", "windowed"] {
            assert!(!calls.iter().any(|f| f["name"] == name), "{name}");
        }
    }

    // A broken fused reader must leave both scalar projections intact.
    let wrong = source.replacen(
        "ResultCode::Byte(x, stream(t, room - 1",
        "ResultCode::Byte(x + 1, stream(t, room - 1",
        1,
    );
    assert_ne!(wrong, source);
    fs::write(dir.join("main.hl"), wrong).unwrap();
    // Compare like-for-like. Only derivation requests the optional
    // word-fit evidence, and the unrelated edit must preserve that too.
    let (code, out, err) = run(
        &["verify", "main.hl", "--lean", "pkg", "--lean-derive"],
        &dir,
    );
    assert_eq!(code, 0, "{out} {err}");
    let surviving = manifest();
    for (index, ordinal) in [5, 6].into_iter().enumerate() {
        assert_eq!(
            surviving["sequence_bounds"][index]["word_fit"]["theorem"],
            format!("c_{ordinal}_capacity_bytes")
        );
    }
    for key in ["term_proofs", "structural_projections", "sequence_bounds"] {
        assert_eq!(surviving[key], roots[key], "{key}");
    }

    let raw = &[0, 1, 2, 3, 4, 5][..];
    let framed = &[0, 1, 2, 3, 4, 6][..];
    for (from, to, verdict, keep) in [
        (
            "scalar(encode(xs), n)",
            "scalar(encode(xs), n - 1)",
            "violated",
            framed,
        ),
        (
            "baseline(compress(xs), n)",
            "baseline(compress(xs), n + 1)",
            "violated",
            raw,
        ),
        (
            "wrap(encode(xs), adler(xs, 1, 0))",
            "wrap(encode(xs), adler(xs, 0, 0))",
            "violated",
            raw,
        ),
        (
            "pack(frame(xs), 0, 0)",
            "pack(frame(xs), 0, 1)",
            "uncertified",
            &[0, 1, 2, 3, 4],
        ),
    ] {
        let wrong = source.replacen(from, to, 1);
        assert_ne!(wrong, source);
        refuse(&dir, &wrong, verdict, keep);
        let bound = manifest()["sequence_bounds"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|r| r["ordinal"].as_u64().unwrap() as u32)
            .collect::<Vec<_>>();
        assert_eq!(bound, &keep[5..], "{from}");
    }
    fs::remove_dir_all(dir).unwrap();
}
