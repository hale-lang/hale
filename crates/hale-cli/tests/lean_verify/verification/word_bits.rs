//! Bit operations on linked entries, on Linux x86-64 and macOS ARM64.
//! `lengths.hl` packs a sixteen-bit length with its complement, as a
//! stored block does, in functions that are all masks, shifts, ors and
//! exclusive ors. The compiler reshapes each of them freely, so the
//! decoded expression and the source body are compared on their 64
//! output wires, in the kernel. A changed constant in a linked
//! function is refused.
use super::*;

#[cfg(any(
    all(target_os = "linux", target_arch = "x86_64"),
    all(target_os = "macos", target_arch = "aarch64")
))]
#[test]
fn bit_entries_are_compared_with_their_bodies_wire_by_wire() {
    if lake().is_none() {
        return;
    }
    let arm = cfg!(target_arch = "aarch64");
    let dir = fixture("lengths.hl", "word-bits");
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
    // Every claim is bound, each to the entries of its group.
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
    assert_eq!(bound("layout"), ["bytes", "packed"], "{a}");
    assert_eq!(bound("malformed"), ["check_bytes"], "{a}");
    assert_eq!(bound("recovered"), ["unpack"], "{a}");
    assert_eq!(bound("consistent"), ["check_write"], "{a}");
    // The five entries are each proved by the comparison of wires.
    let artifact = fs::read_to_string(dir.join("pkg/Artifact.lean")).unwrap();
    assert_eq!(
        artifact
            .matches("    | exact HaleWord.bits_agree (code := linked_")
            .count(),
        5,
        "{artifact}"
    );
    // Both readers on the compiled forms of these functions, the
    // comparison's negative cases, and what the readers refuse.
    check_examples(&dir, "word-bits");

    // One bit of a constant in the linked `packed` is changed: the
    // mask it complements under becomes 0x7fff0000 on ARM64 and
    // 0xfffe0000 on x86-64. The source is as it was, and the artifact
    // is refused.
    let packed = a["entries"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["symbol"] == "packed")
        .unwrap_or_else(|| panic!("no entry for `packed`: {a}"));
    let at = packed["offset"].as_u64().unwrap() as usize;
    let window = packed["window"].as_u64().unwrap() as usize;
    let path = dir.join("app");
    let mut bytes = fs::read(&path).unwrap();
    let code = &mut bytes[at..at + window];
    let edited = if arm {
        // eor x0, x8, #0xffff0000
        (0..window / 4).find_map(|i| {
            (code[4 * i..4 * i + 4] == [0x00, 0x3d, 0x70, 0xd2]).then(|| code[4 * i + 1] = 0x39)
        })
    } else {
        // mov eax, 0xffff0000
        (0..window - 5).find_map(|i| {
            (code[i..i + 5] == [0xb8, 0x00, 0x00, 0xff, 0xff]).then(|| code[i + 3] = 0xfe)
        })
    };
    assert!(edited.is_some(), "the constant is not in `packed`: {packed}");
    fs::write(&path, &bytes).unwrap();
    let (code, out, err) = check();
    assert_ne!(code, 0, "{out} {err}");
    assert!(format!("{out}{err}").contains("Artifact.lean"), "{out} {err}");
    fs::remove_dir_all(dir).unwrap();
}
