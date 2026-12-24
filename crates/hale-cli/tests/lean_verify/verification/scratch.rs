//! An entry that works in a scratch subregion is read as a tree of
//! events on Linux x86-64 and macOS ARM64: the two region calls and
//! the word it returns. A `refines` claim is bound to each member's
//! linked entry against the reference's model body. An edit of a
//! linked entry is refused.
use super::*;

/// The place each use of the model's theorem for ordinal `n` names in
/// that theorem's list of entries. The theorem is `c_n`, or the
/// conjunct of it that states the group's agreement with its reference.
fn places_of(artifact: &str, n: usize) -> Vec<String> {
    let law = format!("HaleReference.member c_{n}");
    artifact
        .match_indices(&law)
        .filter_map(|(i, _)| {
            let mut words = artifact[i + law.len()..].split(' ');
            let conjunct = words.next()?;
            let place = words.next()?;
            let whole = conjunct.chars().all(|c| matches!(c, '.' | '1' | '2'));
            (whole && artifact[i + law.len()..].contains("(by decide)")).then(|| place.to_owned())
        })
        .collect()
}

#[cfg(any(
    all(target_os = "linux", target_arch = "x86_64"),
    all(target_os = "macos", target_arch = "aarch64")
))]
fn built(source: &str, tag: &str) -> PathBuf {
    let dir = fixture(source, tag);
    let mut build = vec!["build", "main.hl", "-o", "app"];
    if !cfg!(target_arch = "aarch64") {
        build.extend(["--target-cpu", "portable"]);
    }
    let (code, out, err) = run(&build, &dir);
    assert_eq!(code, 0, "{out} {err}");
    dir
}

#[cfg(any(
    all(target_os = "linux", target_arch = "x86_64"),
    all(target_os = "macos", target_arch = "aarch64")
))]
fn verify(dir: &Path) -> (i32, String, String) {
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
        dir,
    )
}

#[cfg(any(
    all(target_os = "linux", target_arch = "x86_64"),
    all(target_os = "macos", target_arch = "aarch64")
))]
#[test]
fn scratch_entries_are_followed_against_their_references_on_native_targets() {
    if lake().is_none() {
        return;
    }
    let arm = cfg!(target_arch = "aarch64");
    let dir = built("folds.hl", "scratch-trace");
    let (code, out, err) = verify(&dir);
    assert_eq!(code, 0, "{out} {err}");
    let a = manifest(&dir)["artifact"].clone();
    assert_eq!(a["coverage"]["model_only_ordinals"], serde_json::json!([]));
    assert_eq!(a["coverage"]["whole_program"], false);
    let bindings = a["bindings"].as_array().unwrap();
    assert_eq!(bindings.len(), 4, "{a}");
    let pairs = [
        ("fivefold", "five"),
        ("spread", "lean_to"),
        ("gap", "thrice_apart"),
        ("floor_sum", "doubled_floor"),
    ];
    for (ordinal, (member, reference)) in pairs.iter().enumerate() {
        let b = &bindings[ordinal];
        assert_eq!(b["ordinal"], ordinal);
        assert_eq!(b["symbol"], *member);
        assert_eq!(b["reference_symbol"], *reference);
        assert_eq!(b["theorem"], format!("c_{ordinal}_bytes"));
    }
    // Each member opens a subregion, and none of the references is
    // linked at all: only its model body is read.
    let entries = a["entries"].as_array().unwrap();
    assert_eq!(entries.len(), 4, "{a}");
    for e in entries {
        let f = e["function"].as_u64().unwrap();
        assert_eq!(e["evidence"], "instruction-semantics");
        assert_eq!(e["regions"]["execution"], format!("scratch_{f}"));
        assert_eq!(e["regions"]["theorem"], format!("scope_{f}"));
        let targets = &e["regions"]["targets"];
        assert!(targets["lotus_arena_create_subregion"].is_u64(), "{e}");
        assert!(targets["lotus_arena_destroy"].is_u64(), "{e}");
        let first = if arm { 1 } else { 6 };
        assert_eq!(e["registers"][0], first, "{e}");
    }
    let artifact = fs::read_to_string(dir.join("pkg/Artifact.lean")).unwrap();
    // The obligations name the runs and the reference, and no instruction.
    assert_eq!(artifact.matches("    HaleTrace.Scratch ").count(), 4, "{artifact}");
    assert_eq!(
        artifact
            .matches("_bytes : HaleReference.Computes (run linked_")
            .count(),
        4
    );
    assert!(!artifact.contains("HaleSession"), "the session protocol is not part of it");
    // Both targets' entries and their edits, whichever host runs this.
    check_examples(&dir, "scratch-trace");

    let path = dir.join("app");
    let original = fs::read(&path).unwrap();
    let five = entries.iter().find(|e| e["symbol"] == "fivefold").unwrap();
    let at = five["offset"].as_u64().unwrap() as usize;
    let refused = |bytes: &[u8]| {
        fs::write(&path, bytes).unwrap();
        let (code, out, err) = verify(&dir);
        assert_ne!(code, 0, "{out} {err}");
        assert!(
            format!("{out}{err}").contains("Artifact.lean"),
            "{out} {err}"
        );
    };
    // Three times the argument in place of five.
    let mut bytes = original.clone();
    if arm {
        assert_eq!(&original[at + 16..at + 20], &0x8b130a73u32.to_le_bytes());
        bytes[at + 17] = 0x06;
    } else {
        assert_eq!(&original[at + 9..at + 13], &[0x48, 0x8d, 0x1c, 0x9b]);
        bytes[at + 12] = 0x5b;
    }
    refused(&bytes);
    // The subregion is never released.
    let mut bytes = original.clone();
    if arm {
        assert_eq!(original[at + 23], 0x94);
        bytes[at + 20..at + 24].copy_from_slice(&0xd503201fu32.to_le_bytes());
    } else {
        assert_eq!(original[at + 16], 0xe8);
        bytes[at + 16..at + 21].fill(0x90);
    }
    refused(&bytes);
    // The release is given something other than the subregion.
    let mut bytes = original;
    if arm {
        // mov x0, x19 moved ahead of the release.
        assert_eq!(&bytes[at + 24..at + 28], &0xaa1303e0u32.to_le_bytes());
        let call = u32::from_le_bytes(bytes[at + 20..at + 24].try_into().unwrap());
        bytes[at + 20..at + 24].copy_from_slice(&0xaa1303e0u32.to_le_bytes());
        // The call is one instruction later, so its offset is one less.
        bytes[at + 24..at + 28].copy_from_slice(&(call - 1).to_le_bytes());
    } else {
        // mov rdi, rax becomes mov rdi, rbx.
        assert_eq!(&bytes[at + 13..at + 16], &[0x48, 0x89, 0xc7]);
        bytes[at + 15] = 0xdf;
    }
    refused(&bytes);
    fs::remove_dir_all(dir).unwrap();
}

/// The first fixture with `refines` claims: one member is a counted
/// loop, the others straight-line. Every member is now linked.
#[cfg(any(
    all(target_os = "linux", target_arch = "x86_64"),
    all(target_os = "macos", target_arch = "aarch64")
))]
#[test]
fn refinement_claims_are_bound_to_every_member_on_native_targets() {
    if lake().is_none() {
        return;
    }
    let dir = built("refinement.hl", "refinement-linked");
    let (code, out, err) = verify(&dir);
    assert_eq!(code, 0, "{out} {err}");
    let a = manifest(&dir)["artifact"].clone();
    assert_eq!(a["coverage"]["model_only_ordinals"], serde_json::json!([]));
    let bindings = a["bindings"].as_array().unwrap();
    let bound: Vec<_> = bindings
        .iter()
        .map(|b| {
            (
                b["ordinal"].as_u64().unwrap(),
                b["symbol"].as_str().unwrap().to_owned(),
                b["reference_symbol"].as_str().unwrap().to_owned(),
            )
        })
        .collect();
    let named = |o, m: &str, r: &str| (o, m.to_owned(), r.to_owned());
    for expected in [
        named(0, "folded", "triple"),
        named(0, "scale", "triple"),
        named(1, "clamp", "floor_at"),
    ] {
        assert!(bound.contains(&expected), "{bound:?}");
    }
    assert_eq!(bound.len(), 3);
    // The loop is the one that opens a subregion.
    let entries = a["entries"].as_array().unwrap();
    let scoped: Vec<_> = entries
        .iter()
        .filter(|e| e["regions"]["execution"].is_string())
        .map(|e| e["symbol"].as_str().unwrap())
        .collect();
    assert_eq!(scoped, ["folded"]);
    let artifact = fs::read_to_string(dir.join("pkg/Artifact.lean")).unwrap();
    // One model theorem serves both members of the first claim.
    assert_eq!(places_of(&artifact, 0).len(), 2, "{artifact}");
    assert_eq!(places_of(&artifact, 1), ["0"], "{artifact}");

    // The root set, ordinal and reference stay fixed when these member
    // proofs trade places. An audit of the union alone would still pass.
    let audit = |out| {
        run(
            &[
                "ingest-lean",
                "--package",
                "pkg",
                "--artifact",
                "app",
                "-o",
                out,
            ],
            &dir,
        )
    };
    let (code, out, err) = audit("valid");
    assert_eq!(code, 0, "{out} {err}");
    let mut m = manifest(&dir);
    let rows = m["artifact"]["bindings"].as_array_mut().unwrap();
    let mut pair = rows.iter_mut().filter(|b| b["ordinal"] == 0);
    let (one, two) = (pair.next().unwrap(), pair.next().unwrap());
    std::mem::swap(&mut one["theorem"], &mut two["theorem"]);
    fs::write(dir.join("pkg/MANIFEST.json"), m.to_string()).unwrap();
    let (code, out, err) = audit("swapped");
    assert_ne!(code, 0, "{out} {err}");
    assert!(err.contains("linked reference mismatch"), "{out} {err}");
    assert!(!dir.join("swapped/coverage.json").exists());

    // Invocation alone establishes no agreement with the specification.
    for row in m["artifact"]["bindings"].as_array_mut().unwrap() {
        let fields = row.as_object_mut().unwrap();
        fields.remove("reference_function");
        fields.remove("reference_symbol");
        row["theorem"] = format!("invoke_{}", row["function"]).into();
    }
    fs::write(dir.join("pkg/MANIFEST.json"), m.to_string()).unwrap();
    let (code, out, err) = audit("invocations");
    assert_ne!(code, 0, "{out} {err}");
    assert!(err.contains("missing reference function"), "{out} {err}");
    assert!(!dir.join("invocations/coverage.json").exists());
    fs::remove_dir_all(dir).unwrap();
}

/// A group of four under one reference. One model theorem serves all
/// four, and each member's agreement is read out of it by its place in
/// the theorem's list.
#[cfg(any(
    all(target_os = "linux", target_arch = "x86_64"),
    all(target_os = "macos", target_arch = "aarch64")
))]
#[test]
fn a_group_of_several_members_is_bound_member_by_member() {
    if lake().is_none() {
        return;
    }
    let dir = built("several.hl", "refinement-several");
    let (code, out, err) = verify(&dir);
    assert_eq!(code, 0, "{out} {err}");
    let a = manifest(&dir)["artifact"].clone();
    assert_eq!(a["coverage"]["model_only_ordinals"], serde_json::json!([]));
    let bindings = a["bindings"].as_array().unwrap();
    let mut members: Vec<_> = bindings
        .iter()
        .map(|b| {
            assert_eq!(b["ordinal"], 0);
            assert_eq!(b["reference_symbol"], "triple");
            b["symbol"].as_str().unwrap().to_owned()
        })
        .collect();
    members.sort();
    assert_eq!(members, ["apart", "folded", "scale", "spare"]);
    let artifact = fs::read_to_string(dir.join("pkg/Artifact.lean")).unwrap();
    // Each member names its own place in the model theorem's list.
    let mut places = places_of(&artifact, 0);
    places.sort();
    assert_eq!(places, ["0", "1", "2", "3"], "{artifact}");
    fs::remove_dir_all(dir).unwrap();
}

/// A `refines` group can hold a method beside a free function. The
/// model proves each member its own way, and there is no linked
/// binding for the method, so the claim keeps its model theorem whole.
/// That is no reason to refuse the rest of the package: an unrelated
/// claim over a free function is still bound.
#[cfg(any(
    all(target_os = "linux", target_arch = "x86_64"),
    all(target_os = "macos", target_arch = "aarch64")
))]
#[test]
fn a_refines_group_with_a_method_is_left_to_the_model_and_the_rest_is_bound() {
    if lake().is_none() {
        return;
    }
    let dir = fixture("methods.hl", "refinement-mixed");
    let path = dir.join("main.hl");
    let methods = fs::read_to_string(&path).unwrap();
    // The fixture's method and its reference, a free function that
    // agrees with both, and one independent claim over a free function.
    let group = "group handlers = { Ledger::apply };\n";
    let claims = "claims {\n";
    assert!(methods.contains(group) && methods.contains(claims));
    let mixed = methods
        .replace(
            group,
            &format!(
                "{group}fn prior(a: Int, b: Int, n: Int) -> Int {{ return a; }}\n\
                 group mixed = {{ Ledger::apply, prior }};\n\
                 fn quote(x: Int) -> Int {{ return x + x; }}\n\
                 group quotes = {{ quote }};\n"
            ),
        )
        .replace(
            claims,
            &format!(
                "{claims}    together: require refines(all mixed, previous);\n    \
                 doubled: require ensures(all quotes, result == x * 2);\n"
            ),
        );
    fs::write(&path, mixed).unwrap();
    let mut build = vec!["build", "main.hl", "-o", "app"];
    if !cfg!(target_arch = "aarch64") {
        build.extend(["--target-cpu", "portable"]);
    }
    let (code, out, err) = run(&build, &dir);
    assert_eq!(code, 0, "{out} {err}");
    let (code, out, err) = verify(&dir);
    assert_eq!(code, 0, "{out} {err}");
    let m = manifest(&dir);
    let ordinal = |name: &str| {
        m["theorems"]
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["name"] == name)
            .unwrap_or_else(|| panic!("no theorem `{name}`: {m}"))["ordinal"]
            .as_u64()
            .unwrap()
    };
    let (together, doubled) = (ordinal("together"), ordinal("doubled"));
    let a = &m["artifact"];
    let open: Vec<u64> = a["coverage"]["model_only_ordinals"]
        .as_array()
        .unwrap()
        .iter()
        .map(|o| o.as_u64().unwrap())
        .collect();
    assert!(open.contains(&together), "{a}");
    assert!(!open.contains(&doubled), "{a}");
    let bindings = a["bindings"].as_array().unwrap();
    // No member of the mixed group is bound, the free one included.
    assert!(bindings.iter().all(|b| b["ordinal"] != together), "{a}");
    assert!(bindings.iter().all(|b| b["symbol"] != "prior"), "{a}");
    assert!(
        bindings
            .iter()
            .any(|b| b["ordinal"] == doubled && b["symbol"] == "quote"),
        "{a}"
    );
    fs::remove_dir_all(dir).unwrap();
}
