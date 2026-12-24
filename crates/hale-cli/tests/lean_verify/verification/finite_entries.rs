//! Entries whose value is a choice over a few input bits, on Linux
//! x86-64 and macOS ARM64. `tariff.hl` masks a difference to six bits
//! and chooses on it with an early return. The compiler opens a scratch
//! subregion around such a block, works in 32-bit registers and tests
//! the unsigned order, so the entry and its source body share no shape
//! to rewrite along. They are compared on every value of the input
//! bits they read, in the kernel. A changed bound in the linked
//! function is refused.
use super::*;

#[cfg(any(
    all(target_os = "linux", target_arch = "x86_64"),
    all(target_os = "macos", target_arch = "aarch64")
))]
#[test]
fn choices_over_a_few_input_bits_are_compared_on_every_value() {
    if lake().is_none() {
        return;
    }
    let arm = cfg!(target_arch = "aarch64");
    let dir = fixture("tariff.hl", "finite-entries");
    let mut build = vec!["build", "main.hl", "-o", "app"];
    if !arm {
        build.extend(["--target-cpu", "portable"]);
    }
    let (code, out, err) = run(&build, &dir);
    assert_eq!(code, 0, "{out} {err}");
    let check = || {
        run(
            &[
                "verify",
                "main.hl",
                "--lean",
                "pkg",
                "--lean-derive",
                "--lean-artifact",
                "app",
                "--check-lean",
                "pkg",
            ],
            &dir,
        )
    };
    let (code, out, err) = check();
    assert_eq!(code, 0, "{out} {err}");
    let m = manifest(&dir);
    let a = &m["artifact"];
    // Both claims are bound, each to the entry of its group.
    assert_eq!(a["coverage"]["model_only_ordinals"], serde_json::json!([]), "{a}");
    let bound = |claim: &str| {
        let n = m["theorems"]
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["name"] == claim)
            .unwrap_or_else(|| panic!("no theorem `{claim}`: {m}"))["ordinal"]
            .clone();
        let mut symbols: Vec<_> = a["bindings"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|b| b["ordinal"] == n)
            .map(|b| b["symbol"].as_str().unwrap().to_owned())
            .collect();
        symbols.sort();
        symbols
    };
    assert_eq!(bound("capped"), ["charge"], "{a}");
    assert_eq!(bound("shift"), ["invert"], "{a}");
    // The model marks neither function as working in a scratch
    // subregion. The linked code of each opens one, so each is read as
    // a scratch entry and owes the two region calls.
    let entry = |symbol: &str| {
        a["entries"]
            .as_array()
            .unwrap()
            .iter()
            .find(|e| e["symbol"] == symbol)
            .unwrap_or_else(|| panic!("no entry for `{symbol}`: {a}"))
            .clone()
    };
    for symbol in ["charge", "invert"] {
        let e = entry(symbol);
        let scratch = format!("scratch_{}", e["function"]);
        assert_eq!(e["regions"]["execution"], scratch.as_str(), "{e}");
    }
    // Each entry is proved by the comparison on every value.
    let artifact = fs::read_to_string(dir.join("pkg/Artifact.lean")).unwrap();
    assert_eq!(
        artifact
            .matches("      have agreed := HaleWord.finite_agree (code := linked_")
            .count(),
        2,
        "{artifact}"
    );
    // Both trace readers on the compiled forms of these functions, the
    // comparison's negative cases, and what the readers refuse.
    check_examples(&dir, "word-finite");

    // The bound `charge` compares with is changed from 23 to 22 in the
    // linked code. The source is as it was, and the artifact is
    // refused, by the comparison and not by a search that gave up.
    let charge = entry("charge");
    let at = charge["offset"].as_u64().unwrap() as usize;
    let window = charge["window"].as_u64().unwrap() as usize;
    let path = dir.join("app");
    let mut bytes = fs::read(&path).unwrap();
    let code = &mut bytes[at..at + window];
    let edited = if arm {
        // cmp x8, #0x17
        (0..window / 4).find_map(|i| {
            (code[4 * i..4 * i + 4] == [0x1f, 0x5d, 0x00, 0xf1]).then(|| code[4 * i + 1] = 0x59)
        })
    } else {
        // cmp r14d, 0x17
        (0..window - 4).find_map(|i| {
            (code[i..i + 4] == [0x41, 0x83, 0xfe, 0x17]).then(|| code[i + 3] = 0x16)
        })
    };
    assert!(edited.is_some(), "the bound is not in `charge`: {charge}");
    fs::write(&path, &bytes).unwrap();
    let (code, out, err) = check();
    assert_ne!(code, 0, "{out} {err}");
    assert!(
        format!("{out}{err}").contains("differs from the body on some value of the input bits"),
        "{out} {err}"
    );
    fs::remove_dir_all(dir).unwrap();
}

/// A choice the compiler removes. `marker` in `scalar_choice.hl` is one
/// where a bit is clear and zero where it is set, shifted left by one,
/// and both compilers build it as a complement and a mask, with no
/// test in it. `pick` nests two choices in a sum and returns early in
/// the function it refines, so it is read as a scratch entry. Both
/// claims are bound on both native targets.
#[cfg(any(
    all(target_os = "linux", target_arch = "x86_64"),
    all(target_os = "macos", target_arch = "aarch64")
))]
#[test]
fn a_choice_the_compiler_removes_is_compared_with_its_body() {
    if lake().is_none() {
        return;
    }
    let arm = cfg!(target_arch = "aarch64");
    let dir = fixture("scalar_choice.hl", "finite-choice");
    let mut build = vec!["build", "main.hl", "-o", "app"];
    if !arm {
        build.extend(["--target-cpu", "portable"]);
    }
    let (code, out, err) = run(&build, &dir);
    assert_eq!(code, 0, "{out} {err}");
    let (code, out, err) = run(
        &[
            "verify",
            "main.hl",
            "--lean",
            "pkg",
            "--lean-derive",
            "--lean-artifact",
            "app",
            "--check-lean",
            "pkg",
        ],
        &dir,
    );
    assert_eq!(code, 0, "{out} {err}");
    let m = manifest(&dir);
    let a = &m["artifact"];
    assert_eq!(a["coverage"]["model_only_ordinals"], serde_json::json!([]), "{a}");
    let entry = |symbol: &str| {
        a["entries"]
            .as_array()
            .unwrap()
            .iter()
            .find(|e| e["symbol"] == symbol)
            .unwrap_or_else(|| panic!("no entry for `{symbol}`: {a}"))
            .clone()
    };
    // `pick` opens a subregion in its linked code and `marker` does not.
    let pick = entry("pick");
    assert_eq!(
        pick["regions"]["execution"],
        format!("scratch_{}", pick["function"]).as_str(),
        "{pick}"
    );
    assert!(entry("marker")["regions"].is_null(), "{a}");
    fs::remove_dir_all(dir).unwrap();
}
