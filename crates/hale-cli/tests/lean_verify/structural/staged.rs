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

// Both orientations of the same measurement are used in one
// comparison. Its two uncompressed derivations require 65 uses.
// Shift the recursive child across the readings in every batch size.
#[test]
fn a_shared_sample_equation_keeps_the_field_and_the_suffix() {
    let dir = scratch("staged-samples");
    let mut variants = vec![];
    let mut pulses = String::new();
    let mut trace = String::new();
    for n in 2..=5 {
        for before in [false, true] {
            let label = if before { "Before" } else { "After" };
            let row = |mut fields: Vec<String>, tail: &str| {
                fields.insert(if before { 0 } else { n }, tail.to_owned());
                format!("{label}{n}({})", fields.join(", "))
            };
            variants.push(row(vec![String::from("Int"); n], "Samples"));
            let fields = (0..n).map(|i| format!("v{i}")).collect();
            let case = row(fields, "rest");
            let mut held = String::from("pulses(rest)");
            let mut run = String::from("pattern(rest)");
            for i in (0..n).rev() {
                held = format!("hold(v{i}, {held})");
                run = format!("run32({run}, v{i} & 31)");
            }
            pulses.push_str(&format!("Reading::{case} -> {held},\n        "));
            trace.push_str(&format!("Reading::{case} -> {run},\n        "));
        }
    }
    let src = fs::read_to_string(repo().join("tests/lean/verification/staged_stream.hl"))
        .unwrap()
        .replace(
            "Level(Int, Samples) };",
            &format!("Level(Int, Samples), {} }};", variants.join(", ")),
        )
        .replace("Reading::Stop -> Pulses", &format!("{pulses}Reading::Stop -> Pulses"))
        .replace("Reading::Stop -> Trace", &format!("{trace}Reading::Stop -> Trace"))
        .replace(
            "group monitors =",
            r#"fn logger(s: Samples, n: Int) -> Trace {
    return if n == 0 { measured(s) } else { pattern(Samples { item: Reading::Live(n, s) }) };
}
fn ideal(s: Samples, n: Int) -> Trace {
    return if n == 0 { pattern(s) } else { measured(Samples { item: Reading::Live(n, s) }) };
}
group monitors ="#,
        )
        .replace("claims { levels:", "group callers = { logger };\nclaims { complete: require refines(all callers, ideal); levels:");
    let proof = check(&dir, &src);
    let (caller, other) = proof.split_once("end HaleIR.Equations0").unwrap();
    assert_eq!(caller.matches("private theorem stage_").count(), 3);
    assert_eq!(other.matches("private theorem stage_").count(), 31);
    let arm = caller
        .lines()
        .find(|l| l.starts_with("  | c4 ") && l.contains("exact (stage_"))
        .unwrap();
    // The child is at x1. Swap the first reading for another of
    // exactly the same type, leaving both continuations unchanged.
    let wrong = arm.replacen(" x2 x1 (", " x3 x1 (", 1);
    assert_ne!(arm, wrong);
    if let Some(lake) = lake() {
        fs::write(dir.join("Changed.lean"), proof.replacen(arm, &wrong, 1)).unwrap();
        let output = Command::new(lake)
            .args(["env", "lean", "../Changed.lean"])
            .current_dir(dir.join("pkg"))
            .output()
            .unwrap();
        let log = String::from_utf8_lossy(&output.stdout);
        assert!(
            !output.status.success() && log.contains("mismatch"),
            "{log}"
        );
    }
    fs::remove_dir_all(dir).unwrap();
}
