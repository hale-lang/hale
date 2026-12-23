use super::{check, fs, lake, refuse, repo, run, scratch, Command};

#[test]
fn compose_long_emissions_around_the_exact_recursive_tail() {
    let dir = scratch("staged-stream");
    let src = fs::read_to_string(repo().join("tests/lean/verification/staged_stream.hl")).unwrap();
    let proof = check(&dir, &src);
    let (code, out, err) = run(&["run", "main.hl"], &dir);
    assert_eq!(code, 0, "{out} {err}");

    // Stop, a held sample, and a quiet interval. The two emitting
    // arms instantiate the same sample lemma on different suffixes.
    assert_eq!(proof.matches("private theorem stage_").count(), 3);
    let arm = proof
        .lines()
        .find(|line| line.starts_with("  | c2 ") && line.contains("exact (stage_"))
        .unwrap();
    assert_eq!(arm.matches("(stage_").count(), 2);
    if let Some(lake) = lake() {
        // Change just the join. Both local lemmas and the original
        // declarations still agree, but the supplied suffix is wrong.
        let wrong = arm.replacen("(0#64)", "(1#64)", 1);
        assert_ne!(arm, wrong);
        fs::write(dir.join("Changed.lean"), proof.replacen(arm, &wrong, 1)).unwrap();
        let res = Command::new(lake)
            .args(["env", "lean", "../Changed.lean"])
            .current_dir(dir.join("pkg"))
            .output()
            .unwrap();
        let log = String::from_utf8_lossy(&res.stdout);
        assert!(!res.status.success() && log.contains("mismatch"), "{log}");
    }

    for (from, to) in [
        ("hold(0, pulses(rest))", "hold(1, pulses(rest))"),
        ("hold(0, pulses(rest))", "sixteen(0, pulses(rest))"),
        (
            "hold(x, hold(0, pulses(rest)))",
            "hold(0, hold(x, pulses(rest)))",
        ),
        (
            "run32(pattern(rest), 0)",
            "run32(Trace { item: Entry::Stop }, 0)",
        ),
        ("hold(0, pulses(rest))", "hold(0, pulses(s))"),
        (
            "run32(pattern(rest), 0), x & 31",
            "run32(pattern(rest), 0), x & 63",
        ),
    ] {
        let bad = src.replace(from, to);
        assert_ne!(bad, src, "{from}");
        refuse(&dir, &bad, "uncertified", &[]);
    }
    fs::remove_dir_all(dir).unwrap();
}
