//! A method with a model step is held to that step on its linked body,
//! on Linux x86-64 and macOS ARM64: the state every run leaves and the
//! word it returns are what the model's `method_N` gives. A method the
//! linked check does not read keeps its model evidence and is listed
//! as open. Where the model proves the step idempotent, the linked
//! method is proved to repeat. An edit of a linked method is refused.
//! A claim about one invocation of such a method is bound to its
//! linked body: every run stands in the claim's relation.
use super::*;

#[cfg(any(
    all(target_os = "linux", target_arch = "x86_64"),
    all(target_os = "macos", target_arch = "aarch64")
))]
#[test]
fn a_method_with_a_model_step_is_held_to_it_on_its_linked_body() {
    if lake().is_none() {
        return;
    }
    let arm = cfg!(target_arch = "aarch64");
    let dir = fixture("store.hl", "method-steps");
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
    let a = manifest(&dir)["artifact"].clone();
    let rows = a["methods"].as_array().unwrap();
    let entries = a["entries"].as_array().unwrap();
    let row = |name: &str| {
        rows.iter()
            .find(|r| r["method"] == name)
            .unwrap_or_else(|| panic!("no row for `{name}`: {a}"))
    };
    let entry = |name: &str| {
        let f = &row(name)["function"];
        entries
            .iter()
            .find(|e| e["function"] == *f)
            .unwrap_or_else(|| panic!("no entry for `{name}`: {a}"))
    };
    // Five methods are read. The theorem of each is stated against the
    // model's own step, and a unit method owes its state alone.
    for (name, reply) in [
        ("Store::set", false),
        ("Store::swap", true),
        ("Store::raise", false),
        ("Store::clamp", true),
        ("Store::rekey", true),
    ] {
        let r = row(name);
        let f = r["function"].as_u64().unwrap();
        assert_eq!(r["status"], "linked", "{r}");
        assert_eq!(r["reply"], reply, "{r}");
        assert_eq!(r["theorem"], format!("handles_{f}"), "{r}");
        let e = entry(name);
        assert_eq!(e["abi"], "hale-method", "{e}");
        assert_eq!(e["model"], format!("method_{f}"), "{e}");
        assert_eq!(e["execution"], r["theorem"], "{e}");
        // Four words of the receiver's own.
        let cells = e["cells"].as_array().unwrap();
        assert_eq!(cells.len(), 4, "{e}");
        assert!(cells.iter().all(|c| c.as_array().unwrap().len() == 1), "{e}");
        // The model proves each of these steps idempotent, and the
        // linked method inherits the law.
        assert_eq!(r["repetition"], format!("repeats_{f}"), "{r}");
        assert_eq!(e["repetition"], r["repetition"], "{e}");
    }
    // A method that replies a record is not read yet. It keeps its
    // model evidence and nothing is refused on its account.
    for name in ["Store::create", "Store::put"] {
        let r = row(name);
        assert_eq!(r["status"], "open", "{r}");
        assert!(r["reason"].as_str().unwrap().contains("record reply"), "{r}");
        assert!(entries.iter().all(|e| e["function"] != r["function"]), "{a}");
    }
    // `remove` can fail and replies nothing. It returns whether it
    // failed and writes the error's number, four bytes, through the
    // pointer after its argument. On ARM64 it is held to the model's
    // guarded step. On x86-64 the flag comes back in a byte register,
    // which that reader does not follow yet, so it is open there.
    let remove = row("Store::remove");
    if arm {
        assert_eq!(remove["status"], "linked", "{remove}");
        assert_eq!(remove["fails"], true, "{remove}");
        let e = entry("Store::remove");
        assert_eq!(e["slots"], serde_json::json!([[2, 4]]), "{e}");
        assert_eq!(e["errors"], serde_json::json!([["Fault::Missing", 0]]), "{e}");
    } else {
        assert_eq!(remove["status"], "open", "{remove}");
        assert!(remove["reason"].as_str().unwrap().contains("can fail"), "{remove}");
    }
    // `lower` can fail and replies a word, so it has two slots: the
    // reply's, eight bytes, then the error's.
    let lower = row("Store::lower");
    if arm {
        assert_eq!(lower["status"], "linked", "{lower}");
        let e = entry("Store::lower");
        assert_eq!(e["slots"], serde_json::json!([[2, 8], [3, 4]]), "{e}");
        assert_eq!(e["errors"], serde_json::json!([["Fault::Taken", 1]]), "{e}");
    } else {
        assert_eq!(lower["status"], "open", "{lower}");
        assert!(lower["reason"].as_str().unwrap().contains("can fail"), "{lower}");
    }
    // `get` asserts no `@idempotent`, so the model gives it no step.
    assert!(rows.iter().all(|r| r["method"] != "Store::get"), "{a}");
    assert_eq!(rows.len(), 9, "{a}");
    let artifact = fs::read_to_string(dir.join("pkg/Artifact.lean")).unwrap();
    assert_eq!(artifact.matches("    HaleTrace.Answers .eight ").count(), 5);
    assert_eq!(artifact.matches("HaleTrace.Reply.ofOption (method_").count(), 3);
    assert_eq!(artifact.matches("    HaleTrace.Repeats .eight ").count(), 5);
    assert_eq!(
        artifact.matches("    HaleTrace.Sends .eight ").count(),
        if arm { 2 } else { 0 }
    );
    // What the analysis reads and refuses, on trees built by hand.
    check_examples(&dir, "method-steps");

    // Two edits of linked methods, each refused. `swap` replies the
    // word of another field in place of the old level, and `set`
    // stores its argument in another field.
    let path = dir.join("app");
    let original = fs::read(&path).unwrap();
    for (name, load) in [("Store::swap", true), ("Store::set", false)] {
        let e = entry(name);
        let at = e["offset"].as_u64().unwrap() as usize;
        let window = e["window"].as_u64().unwrap() as usize;
        let mut bytes = original.clone();
        let code = &mut bytes[at..at + window];
        let edited = if arm {
            // ldr/str x_, [x0, #8]: the offset is bits 10..22, in words,
            // and the low five bits name the register.
            let op: u32 = if load { 0xf940_0400 } else { 0xf900_0400 };
            (0..window / 4).find_map(|i| {
                let word = u32::from_le_bytes(code[4 * i..4 * i + 4].try_into().unwrap());
                (word & 0xffff_ffe0 == op).then(|| {
                    let other = (word & !0x003f_fc00) | (2 << 10);
                    code[4 * i..4 * i + 4].copy_from_slice(&other.to_le_bytes());
                })
            })
        } else {
            // mov rax, [rdi+8] or mov [rdi+8], rsi: the last byte is the offset.
            let op: [u8; 3] = if load {
                [0x48, 0x8b, 0x47]
            } else {
                [0x48, 0x89, 0x77]
            };
            (0..window - 3).find_map(|i| {
                (code[i..i + 3] == op).then(|| {
                    code[i + 3] = if code[i + 3] == 0x10 { 0x18 } else { 0x10 };
                })
            })
        };
        assert!(edited.is_some(), "no instruction to edit in `{name}`: {e}");
        fs::write(&path, &bytes).unwrap();
        let (code, out, err) = check();
        assert_ne!(code, 0, "{name}: {out} {err}");
        assert!(format!("{out}{err}").contains("Artifact.lean"), "{out} {err}");
    }
    // A third, where `remove` is linked: it is made to return 0 where
    // it fails.
    if arm {
        let e = entry("Store::remove");
        let at = e["offset"].as_u64().unwrap() as usize;
        let window = e["window"].as_u64().unwrap() as usize;
        let mut bytes = original.clone();
        let code = &mut bytes[at..at + window];
        // mov w_, #1
        let edited = (0..window / 4).find_map(|i| {
            let word = u32::from_le_bytes(code[4 * i..4 * i + 4].try_into().unwrap());
            (word & 0xffff_ffe0 == 0x5280_0020).then(|| {
                let other = (word & 0x1f) | 0x5280_0000;
                code[4 * i..4 * i + 4].copy_from_slice(&other.to_le_bytes());
            })
        });
        assert!(edited.is_some(), "no failure flag in `remove`: {e}");
        fs::write(&path, &bytes).unwrap();
        let (code, out, err) = check();
        assert_ne!(code, 0, "{out} {err}");
        assert!(format!("{out}{err}").contains("Artifact.lean"), "{out} {err}");
    }
    fs::remove_dir_all(dir).unwrap();
}

/// The model composes a step for a caller that adapts a request, makes
/// one call to a method with a step and adapts the reply. `settings.hl`
/// has the method (`Register::install`), a seam into it from a parent
/// (`Panel::commit`) and an API handler over the seam (`Panel::apply`),
/// which takes its request as a record and replies with one. Each is
/// held to its step on its linked body, and each repeats.
#[cfg(any(
    all(target_os = "linux", target_arch = "x86_64"),
    all(target_os = "macos", target_arch = "aarch64")
))]
#[test]
fn a_handler_over_a_repository_is_held_to_its_composed_step() {
    if lake().is_none() {
        return;
    }
    let arm = cfg!(target_arch = "aarch64");
    let dir = fixture("settings.hl", "composed-steps");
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
    let a = manifest(&dir)["artifact"].clone();
    let rows = a["methods"].as_array().unwrap();
    let entries = a["entries"].as_array().unwrap();
    let entry = |name: &str| {
        let r = rows
            .iter()
            .find(|r| r["method"] == name)
            .unwrap_or_else(|| panic!("no row for `{name}`: {a}"));
        let f = r["function"].as_u64().unwrap();
        assert_eq!(r["status"], "linked", "{r}");
        assert_eq!(r["theorem"], format!("handles_{f}"), "{r}");
        assert_eq!(r["repetition"], format!("repeats_{f}"), "{r}");
        entries
            .iter()
            .find(|e| e["function"] == f)
            .unwrap_or_else(|| panic!("no entry for `{name}`: {a}"))
    };
    // The method's state is three words of its own. Its callers' state
    // is the same three words, behind the parent's pointer to the child.
    let own = entry("Register::install")["cells"].as_array().unwrap().clone();
    assert!(own.iter().all(|c| c.as_array().unwrap().len() == 1), "{a}");
    for name in ["Panel::commit", "Panel::apply"] {
        let behind = entry(name)["cells"].as_array().unwrap().clone();
        assert_eq!(behind.len(), 3, "{a}");
        for (c, o) in behind.iter().zip(&own) {
            assert_eq!(c[0], 8, "{a}");
            assert_eq!(c[1], o[0], "{a}");
        }
    }
    // The two methods that reply a record stay with the model, and
    // `remove`, which can fail, is linked where its flag is followed.
    for name in ["Register::create", "Register::put"] {
        let r = rows.iter().find(|r| r["method"] == name).unwrap();
        assert_eq!(r["status"], "open", "{r}");
    }
    let remove = rows.iter().find(|r| r["method"] == "Register::remove").unwrap();
    assert_eq!(remove["status"], if arm { "linked" } else { "open" }, "{remove}");
    let artifact = fs::read_to_string(dir.join("pkg/Artifact.lean")).unwrap();
    assert_eq!(artifact.matches("    HaleTrace.Answers .eight ").count(), 3);
    assert_eq!(artifact.matches("    HaleTrace.Repeats .eight ").count(), 3);
    // The handler's request record is a given word, and its reply a
    // record of the one word the model replies.
    assert!(artifact.contains("HaleTrace.Reply.ofRecord (method_"), "{artifact}");

    // An edit of the handler is refused: `install` stores the key 7, and
    // the handler, which has it inlined, is made to store 6.
    let apply = entry("Panel::apply");
    let at = apply["offset"].as_u64().unwrap() as usize;
    let window = apply["window"].as_u64().unwrap() as usize;
    let path = dir.join("app");
    let mut bytes = fs::read(&path).unwrap();
    let code = &mut bytes[at..at + window];
    let edited = if arm {
        // mov w_, #7
        (0..window / 4).find_map(|i| {
            let word = u32::from_le_bytes(code[4 * i..4 * i + 4].try_into().unwrap());
            (word & 0xffff_ffe0 == 0x5280_00e0).then(|| {
                let other = (word & 0x1f) | 0x5280_00c0;
                code[4 * i..4 * i + 4].copy_from_slice(&other.to_le_bytes());
            })
        })
    } else {
        // mov qword ptr [r_+0x18], 7: the key's offset, then the value.
        (0..window - 5)
            .find_map(|i| (code[i..i + 5] == [0x18, 7, 0, 0, 0]).then(|| code[i + 1] = 6))
    };
    assert!(edited.is_some(), "no store of the key in the handler: {apply}");
    fs::write(&path, &bytes).unwrap();
    let (code, out, err) = check();
    assert_ne!(code, 0, "{out} {err}");
    assert!(format!("{out}{err}").contains("Artifact.lean"), "{out} {err}");
    fs::remove_dir_all(dir).unwrap();
}

/// A caller of another shape than the reference program's, to hold the
/// check to more than one example. `desk.hl` has a method with two
/// arguments, and a caller that keeps a field of its own beside the
/// child, takes a request record of two words, calls the child's
/// method directly and replies a word it computes from the result.
#[cfg(any(
    all(target_os = "linux", target_arch = "x86_64"),
    all(target_os = "macos", target_arch = "aarch64")
))]
#[test]
fn a_caller_with_a_kept_field_and_a_two_word_request_is_held_to_its_step() {
    if lake().is_none() {
        return;
    }
    let arm = cfg!(target_arch = "aarch64");
    let dir = fixture("desk.hl", "composed-desk");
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
    let a = manifest(&dir)["artifact"].clone();
    let rows = a["methods"].as_array().unwrap();
    let entries = a["entries"].as_array().unwrap();
    let entry = |name: &str| {
        let r = rows
            .iter()
            .find(|r| r["method"] == name)
            .unwrap_or_else(|| panic!("no row for `{name}`: {a}"));
        let f = r["function"].as_u64().unwrap();
        assert_eq!(r["status"], "linked", "{r}");
        assert_eq!(r["repetition"], format!("repeats_{f}"), "{r}");
        entries
            .iter()
            .find(|e| e["function"] == f)
            .unwrap_or_else(|| panic!("no entry for `{name}`: {a}"))
    };
    let hold = entry("Shelf::hold");
    assert_eq!(hold["arity"], 2, "{hold}");
    // The caller's state is the field it keeps, one of its own words,
    // then the child's three, behind its pointer to the child.
    let place = entry("Desk::place");
    assert_eq!(place["arity"], 2, "{place}");
    let cells = place["cells"].as_array().unwrap();
    assert_eq!(cells.len(), 4, "{place}");
    assert_eq!(cells[0].as_array().unwrap().len(), 1, "{place}");
    let at = cells[1][0].clone();
    for (c, own) in cells[1..].iter().zip(hold["cells"].as_array().unwrap()) {
        assert_eq!(c[0], at, "{place}");
        assert_eq!(c[1], own[0], "{place}");
    }
    // Both words of the request are given words of one pointer.
    let artifact = fs::read_to_string(dir.join("pkg/Artifact.lean")).unwrap();
    let given = if arm { "[(1, 0), (1, 8)]" } else { "[(6, 0), (6, 8)]" };
    assert!(
        artifact.contains(&format!("hscope_{} [] {given} htree_", place["function"])),
        "{artifact}"
    );

    // An edit of the caller is refused: the child's method marks the
    // shelf filled with 1, and the caller, which has it inlined, is
    // made to store 2.
    let offset = place["offset"].as_u64().unwrap() as usize;
    let window = place["window"].as_u64().unwrap() as usize;
    let path = dir.join("app");
    let mut bytes = fs::read(&path).unwrap();
    let code = &mut bytes[offset..offset + window];
    let edited = if arm {
        // mov w_, #1
        (0..window / 4).find_map(|i| {
            let word = u32::from_le_bytes(code[4 * i..4 * i + 4].try_into().unwrap());
            (word & 0xffff_ffe0 == 0x5280_0020).then(|| {
                let other = (word & 0x1f) | 0x5280_0040;
                code[4 * i..4 * i + 4].copy_from_slice(&other.to_le_bytes());
            })
        })
    } else {
        // mov qword ptr [r_+0x8], 1: the field's offset, then the value.
        (0..window - 5).find_map(|i| (code[i..i + 5] == [0x08, 1, 0, 0, 0]).then(|| code[i + 1] = 2))
    };
    assert!(edited.is_some(), "no store of the mark in the caller: {place}");
    fs::write(&path, &bytes).unwrap();
    let (code, out, err) = check();
    assert_ne!(code, 0, "{out} {err}");
    assert!(format!("{out}{err}").contains("Artifact.lean"), "{out} {err}");
    fs::remove_dir_all(dir).unwrap();
}

/// An open row says the linked file does not define the method. It
/// must not be what a file that is no linked artifact of the target
/// turns into: that would write a package with every method open and
/// nothing checked. Such a file is refused. And where every method is
/// open for a real reason, with no claim bound either, there is no
/// artifact proof to write.
#[cfg(any(
    all(target_os = "linux", target_arch = "x86_64"),
    all(target_os = "macos", target_arch = "aarch64")
))]
#[test]
fn a_file_that_is_no_artifact_is_refused_and_open_methods_alone_write_no_proof() {
    let arm = cfg!(target_arch = "aarch64");
    let dir = fixture("store.hl", "method-artifacts");
    let mut build = vec!["build", "main.hl", "-o", "app"];
    if !arm {
        build.extend(["--target-cpu", "portable"]);
    }
    let (code, out, err) = run(&build, &dir);
    assert_eq!(code, 0, "{out} {err}");
    let against = |file: &str| {
        let _ = fs::remove_dir_all(dir.join("pkg"));
        let (code, out, err) = run(
            &["verify", "main.hl", "--lean", "pkg", "--lean-artifact", file],
            &dir,
        );
        (code, format!("{out}{err}"), dir.join("pkg/Artifact.lean").exists())
    };
    // The real artifact: an artifact proof is written.
    let (code, said, wrote) = against("app");
    assert_eq!(code, 0, "{said}");
    assert!(wrote, "{said}");

    // An empty file.
    fs::write(dir.join("empty"), []).unwrap();
    let (code, said, wrote) = against("empty");
    assert_ne!(code, 0, "{said}");
    assert!(said.contains("cannot read native artifact"), "{said}");
    assert!(!wrote, "{said}");

    // A well-formed object of the other target: an ELF x86-64 header on
    // macOS ARM64, a Mach-O ARM64 header on Linux x86-64.
    let other: Vec<u8> = if arm {
        let mut h = vec![0x7f, b'E', b'L', b'F', 2, 1, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0];
        h.extend(2u16.to_le_bytes()); // executable
        h.extend(0x3eu16.to_le_bytes()); // x86-64
        h.extend(1u32.to_le_bytes());
        h.extend([0u8; 24]); // entry, program headers, section headers
        h.extend(0u32.to_le_bytes());
        h.extend(64u16.to_le_bytes());
        h.extend(56u16.to_le_bytes());
        h.extend(0u16.to_le_bytes());
        h.extend(64u16.to_le_bytes());
        h.extend(0u16.to_le_bytes());
        h.extend(0u16.to_le_bytes());
        h
    } else {
        let mut h = vec![];
        h.extend(0xfeed_facfu32.to_le_bytes());
        h.extend(0x0100_000cu32.to_le_bytes()); // ARM64
        h.extend(0u32.to_le_bytes());
        h.extend(2u32.to_le_bytes()); // executable
        h.extend([0u8; 16]); // no load commands
        h
    };
    fs::write(dir.join("other"), other).unwrap();
    let (code, said, wrote) = against("other");
    assert_ne!(code, 0, "{said}");
    assert!(said.contains("does not match the effective target"), "{said}");
    assert!(!wrote, "{said}");

    // Every method open for a real reason: seven methods no longer
    // assert `@idempotent`, so the model gives them no step, and the two
    // left reply a record. Nothing is linked and no claim is bound,
    // so no artifact proof is written, as for a program with no such
    // method.
    let source = fs::read_to_string(dir.join("main.hl")).unwrap();
    let plain = "@effects(is: { mutates(Reading) }) @idempotent";
    assert_eq!(source.matches(plain).count(), 6);
    // `remove` can fail and replies nothing, which is read on ARM64, so
    // it gives up its step as well. `create` and `put` reply a record.
    let removes = "@effects(is: { deletes(Reading) }) @idempotent";
    assert_eq!(source.matches(removes).count(), 1);
    let open = source
        .replace(plain, "@effects(is: { mutates(Reading) }) @not_idempotent")
        .replace(removes, "@effects(is: { deletes(Reading) }) @not_idempotent");
    fs::write(dir.join("main.hl"), open).unwrap();
    let (code, out, err) = run(&build, &dir);
    assert_eq!(code, 0, "{out} {err}");
    let (code, said, wrote) = against("app");
    assert_ne!(code, 0, "{said}");
    assert!(said.contains("no artifact proof profile"), "{said}");
    assert!(!wrote, "{said}");
    fs::remove_dir_all(dir).unwrap();
}

/// `settings.hl` makes four claims about one invocation: `prior` holds
/// the seam `Panel::commit` to a reference, and `receipt`, `stored`
/// and `value` relate the handler `Panel::apply`'s reply and the state
/// it leaves to the state and request it started with. The model
/// proves each from the method's step. Each is bound to the linked
/// method, which is held to that step, on both native targets.
#[cfg(any(
    all(target_os = "linux", target_arch = "x86_64"),
    all(target_os = "macos", target_arch = "aarch64")
))]
#[test]
fn claims_about_one_invocation_are_bound_to_the_linked_methods() {
    if lake().is_none() {
        return;
    }
    let arm = cfg!(target_arch = "aarch64");
    let dir = fixture("settings.hl", "method-claims");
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
    let function = |method: &str| {
        a["methods"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["method"] == method)
            .unwrap_or_else(|| panic!("no row for `{method}`: {a}"))["function"]
            .as_u64()
            .unwrap()
    };
    let bindings = a["bindings"].as_array().unwrap();
    assert_eq!(bindings.len(), 4, "{a}");
    // The seam returns a word, the handler a record of one.
    for (claim, method, symbol, observation) in [
        ("prior", "Panel::commit", "Panel.commit", "method-commit-and-word"),
        ("receipt", "Panel::apply", "Panel.apply", "method-commit-and-receipt"),
        ("stored", "Panel::apply", "Panel.apply", "method-commit-and-receipt"),
        ("value", "Panel::apply", "Panel.apply", "method-commit-and-receipt"),
    ] {
        let (n, f) = (ordinal(claim), function(method));
        let b = bindings
            .iter()
            .find(|b| b["ordinal"] == n)
            .unwrap_or_else(|| panic!("`{claim}` is not bound: {a}"));
        assert_eq!(b["function"], f, "{b}");
        assert_eq!(b["symbol"], symbol, "{b}");
        assert_eq!(b["observation"], observation, "{b}");
        assert_eq!(b["theorem"], format!("c_{n}_method_{f}_linked"), "{b}");
        assert_eq!(b["execution"], format!("handles_{f}"), "{b}");
    }
    // The two reachability claims are about no one method's run.
    assert_eq!(
        a["coverage"]["model_only_ordinals"],
        serde_json::json!([ordinal("no_removal"), ordinal("no_insert")]),
        "{a}"
    );
    assert!(!a["coverage"]["whole_program"].as_bool().unwrap(), "{a}");
    let artifact = fs::read_to_string(dir.join("pkg/Artifact.lean")).unwrap();
    assert_eq!(artifact.matches("    HaleTrace.Upholds .eight ").count(), 4);
    // `prior` says as well that the reply is the reference's value.
    let prior = format!(
        "def hclaim_{}_{}",
        ordinal("prior"),
        function("Panel::commit")
    );
    let stated = artifact.split_once(&prior).unwrap().1;
    let stated = stated.split_once("| _, _, _ => False").unwrap().0;
    assert!(stated.contains("= HaleIR.eval (fun i : Fin 4 =>"), "{stated}");
    check_examples(&dir, "method-claims");
    // The audit takes each binding as a root of its own.
    let (code, out, err) = run(
        &[
            "ingest-lean",
            "--fold-imports",
            "--package",
            "pkg",
            "--artifact",
            "app",
            "-o",
            "audit",
        ],
        &dir,
    );
    assert_eq!(code, 0, "{out} {err}");

    // The same declarations over a different receipt. The artifact is
    // built from a program whose `install` returns the request, not
    // the level it replaced, with claims to match so that it builds.
    // Against the source and the claims as they were, it is refused.
    let path = dir.join("main.hl");
    let source = fs::read_to_string(&path).unwrap();
    let mut other = source.clone();
    for (from, to) in [
        ("        return previous;\n", "        return level;\n"),
        ("    return value;\n", "    return request;\n"),
        (
            "result.previous == old(store.level)",
            "result.previous == change.level",
        ),
    ] {
        assert!(other.contains(from), "{from}: {source}");
        other = other.replace(from, to);
    }
    fs::write(&path, other).unwrap();
    let (code, out, err) = run(&build, &dir);
    assert_eq!(code, 0, "{out} {err}");
    fs::write(&path, &source).unwrap();
    let (code, out, err) = check();
    assert_ne!(code, 0, "{out} {err}");
    assert!(format!("{out}{err}").contains("Artifact.lean"), "{out} {err}");

    // A claim the step does not satisfy never reaches a binding: the
    // receipt is not the key, and the program does not build.
    fs::write(
        &path,
        source.replace(
            "result.previous == old(store.level)",
            "result.previous == old(store.key)",
        ),
    )
    .unwrap();
    let (code, out, err) = run(&build, &dir);
    assert_ne!(code, 0, "{out} {err}");
    assert!(err.contains("claim `receipt` violated"), "{err}");
    fs::remove_dir_all(dir).unwrap();
}

/// The dial service, which has no repository and no annotation, built
/// for the host. `tag` names the scratch directory.
#[cfg(any(
    all(target_os = "linux", target_arch = "x86_64"),
    all(target_os = "macos", target_arch = "aarch64")
))]
fn dial(tag: &str, edits: &[(&str, &str)]) -> (PathBuf, String) {
    program("tests/lean/regressions/wasm-dial.hl", tag, edits)
}

/// A program of the repository with `edits` made to it, built for the
/// host in a scratch directory. Returns the source as it is in the
/// repository as well.
#[cfg(any(
    all(target_os = "linux", target_arch = "x86_64"),
    all(target_os = "macos", target_arch = "aarch64")
))]
fn program(path: &str, tag: &str, edits: &[(&str, &str)]) -> (PathBuf, String) {
    let dir = scratch(tag);
    let source = fs::read_to_string(repo().join(path)).unwrap();
    let mut edited = source.clone();
    for (from, to) in edits {
        assert!(edited.contains(from), "{from}: {source}");
        edited = edited.replace(from, to);
    }
    fs::write(dir.join("main.hl"), &edited).unwrap();
    let mut build = vec!["build", "main.hl", "-o", "app"];
    if !cfg!(target_arch = "aarch64") {
        build.extend(["--target-cpu", "portable"]);
    }
    let (code, out, err) = run(&build, &dir);
    assert_eq!(code, 0, "{out} {err}");
    (dir, source)
}

#[cfg(any(
    all(target_os = "linux", target_arch = "x86_64"),
    all(target_os = "macos", target_arch = "aarch64")
))]
fn check_linked(dir: &Path) -> (i32, String, String) {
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

/// A service needs no annotation to be held to its step. The model
/// finds the step of `Dial::choose` and composes `Relay::rotate`'s
/// from it, as it does for the Wasm target, and the two claims about
/// one invocation of `Relay::rotate` are bound to its linked body.
#[cfg(any(
    all(target_os = "linux", target_arch = "x86_64"),
    all(target_os = "macos", target_arch = "aarch64")
))]
#[test]
fn an_unannotated_service_is_held_to_its_step_and_its_claims_are_bound() {
    if lake().is_none() {
        return;
    }
    let (dir, source) = dial("native-dial", &[]);
    let (code, out, err) = check_linked(&dir);
    assert_eq!(code, 0, "{out} {err}");
    let m = manifest(&dir);
    let a = &m["artifact"];
    let rows = a["methods"].as_array().unwrap();
    assert_eq!(rows.len(), 2, "{a}");
    for r in rows {
        let f = r["function"].as_u64().unwrap();
        assert_eq!(r["status"], "linked", "{r}");
        assert_eq!(r["theorem"], format!("handles_{f}"), "{r}");
        assert_eq!(r["repetition"], format!("repeats_{f}"), "{r}");
    }
    let rotate = rows.iter().find(|r| r["method"] == "Relay::rotate").unwrap()["function"].clone();
    let bindings = a["bindings"].as_array().unwrap();
    assert_eq!(bindings.len(), 2, "{a}");
    for b in bindings {
        assert_eq!(b["function"], rotate, "{b}");
        assert_eq!(b["symbol"], "Relay.rotate", "{b}");
        assert_eq!(b["observation"], "method-commit-and-receipt", "{b}");
    }
    // The reachability claim is about no one method's run.
    assert_eq!(a["coverage"]["model_only_ordinals"], serde_json::json!([0]), "{a}");

    // The same declarations over a different receipt: the artifact is
    // built from a program that replies the earlier reading plus three,
    // with claims to match. Against the source as it was, it is refused.
    let (other, _) = dial(
        "native-dial-relinked",
        &[
            ("prior + 1", "prior + 3"),
            (
                "first.before == 11 && next.before == 7",
                "first.before == 13 && next.before == 9",
            ),
            ("old(dial.reading) + 1", "old(dial.reading) + 3"),
        ],
    );
    fs::copy(other.join("app"), dir.join("app")).unwrap();
    assert_eq!(fs::read_to_string(dir.join("main.hl")).unwrap(), source);
    let (code, out, err) = check_linked(&dir);
    assert_ne!(code, 0, "{out} {err}");
    assert!(format!("{out}{err}").contains("Artifact.lean"), "{out} {err}");
    fs::remove_dir_all(other).unwrap();
    fs::remove_dir_all(dir).unwrap();
}

/// A claim about one invocation does not need the method to repeat.
/// Here the dial adds, so its step does not repeat and the model
/// composes no `method_N` for the caller. Both methods are held to
/// the model's `Functional.method_N` instead, which the claims are
/// stated over, and all three claims are bound: the two about the
/// caller, and one about the dial's own method, for which the model
/// has no theorem tying its invocation to `method_N`. No repetition
/// is claimed.
#[cfg(any(
    all(target_os = "linux", target_arch = "x86_64"),
    all(target_os = "macos", target_arch = "aarch64")
))]
#[test]
fn claims_are_bound_where_the_callee_does_not_repeat() {
    if lake().is_none() {
        return;
    }
    let (dir, _) = dial(
        "native-dial-add",
        &[
            ("self.reading = d", "self.reading += d"),
            (
                "dial.reading == shift.desired + 2",
                "dial.reading == old(dial.reading) + (shift.desired + 2)",
            ),
            ("next.before == 7", "next.before == 17"),
            (
                "group operations = { Relay::rotate };",
                "group operations = { Relay::rotate };\ngroup choices = { Dial::choose };",
            ),
            (
                "        ack: require",
                "        prior: require ensures(all choices, result == old(reading));\n        ack: require",
            ),
        ],
    );
    let (code, out, err) = check_linked(&dir);
    assert_eq!(code, 0, "{out} {err}");
    let m = manifest(&dir);
    assert!(
        m["inferred_repetition"]
            .as_array()
            .unwrap()
            .iter()
            .any(|r| r["status"] == "refuted"),
        "{m}"
    );
    let a = &m["artifact"];
    let rows = a["methods"].as_array().unwrap();
    assert_eq!(rows.len(), 2, "{a}");
    for r in rows {
        assert_eq!(r["status"], "linked", "{r}");
        assert!(r.get("repetition").is_none(), "{r}");
    }
    let rotate = rows.iter().find(|r| r["method"] == "Relay::rotate").unwrap()["function"]
        .as_u64()
        .unwrap();
    let entry = a["entries"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["function"] == rotate)
        .unwrap();
    assert_eq!(entry["model"], format!("Functional.method_{rotate}"), "{entry}");
    let choose = rows.iter().find(|r| r["method"] == "Dial::choose").unwrap()["function"]
        .as_u64()
        .unwrap();
    let leaf = a["entries"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["function"] == choose)
        .unwrap();
    assert_eq!(leaf["model"], format!("Functional.method_{choose}"), "{leaf}");
    let bindings = a["bindings"].as_array().unwrap();
    assert_eq!(bindings.len(), 3, "{a}");
    let bound = |name: &str| {
        let n = m["theorems"]
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["name"] == name)
            .unwrap()["ordinal"]
            .clone();
        bindings
            .iter()
            .find(|b| b["ordinal"] == n)
            .unwrap_or_else(|| panic!("`{name}` is not bound: {a}"))
    };
    for name in ["ack", "written"] {
        assert_eq!(bound(name)["function"], rotate, "{a}");
        assert_eq!(bound(name)["observation"], "method-commit-and-receipt", "{a}");
    }
    // The dial's own method returns a word.
    assert_eq!(bound("prior")["function"], choose, "{a}");
    assert_eq!(bound("prior")["observation"], "method-commit-and-word", "{a}");
    let artifact = fs::read_to_string(dir.join("pkg/Artifact.lean")).unwrap();
    assert_eq!(artifact.matches("    HaleTrace.Upholds .eight ").count(), 3);
    assert_eq!(artifact.matches("    HaleTrace.Repeats .eight ").count(), 0);
    // The model proves `functional_retry_N` only for a method whose
    // step repeats. There is none here, and nothing cites one.
    let proofs = fs::read_to_string(dir.join("pkg/Proofs.lean")).unwrap();
    assert!(!proofs.contains("theorem functional_retry_"), "{proofs}");
    assert!(!artifact.contains("functional_retry_"), "{artifact}");

    // An edit of the caller is refused: it adds two to the request
    // before the call, and is made to add three.
    let at = entry["offset"].as_u64().unwrap() as usize;
    let window = entry["window"].as_u64().unwrap() as usize;
    let path = dir.join("app");
    let mut bytes = fs::read(&path).unwrap();
    let code = &mut bytes[at..at + window];
    let edited = if cfg!(target_arch = "aarch64") {
        // add x_, x_, #2
        (0..window / 4).find_map(|i| {
            let word = u32::from_le_bytes(code[4 * i..4 * i + 4].try_into().unwrap());
            (word & 0xffff_fc00 == 0x9100_0800).then(|| {
                let other = (word & !0x003f_fc00) | (3 << 10);
                code[4 * i..4 * i + 4].copy_from_slice(&other.to_le_bytes());
            })
        })
    } else {
        // add r_, 2, or lea r_, [r_ + 2]: an eight-bit immediate of two
        // after an add or a displacement byte.
        (1..window - 1).find_map(|i| {
            let add = code[i - 1] == 0x83 && code[i] & 0xf8 == 0xc0 && code[i + 1] == 2;
            let lea = i >= 2 && code[i - 2] == 0x8d && code[i - 1] & 0xc0 == 0x40 && code[i] == 2;
            if add {
                code[i + 1] = 3;
                Some(())
            } else if lea {
                code[i] = 3;
                Some(())
            } else {
                None
            }
        })
    };
    assert!(edited.is_some(), "no add of two in the caller: {entry}");
    fs::write(&path, &bytes).unwrap();
    let (code, out, err) = check_linked(&dir);
    assert_ne!(code, 0, "{out} {err}");
    assert!(format!("{out}{err}").contains("Artifact.lean"), "{out} {err}");
    fs::remove_dir_all(dir).unwrap();
}

/// The claim each binding is for, by the claim's name.
#[cfg(any(
    all(target_os = "linux", target_arch = "x86_64"),
    all(target_os = "macos", target_arch = "aarch64")
))]
fn bound_symbols(m: &serde_json::Value, claim: &str) -> Vec<String> {
    observed_symbols(m, claim, "method-commit-and-word")
}

#[cfg(any(
    all(target_os = "linux", target_arch = "x86_64"),
    all(target_os = "macos", target_arch = "aarch64")
))]
fn observed_symbols(m: &serde_json::Value, claim: &str, observation: &str) -> Vec<String> {
    let n = m["theorems"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["name"] == claim)
        .unwrap_or_else(|| panic!("no theorem `{claim}`: {m}"))["ordinal"]
        .clone();
    let mut symbols: Vec<_> = m["artifact"]["bindings"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|b| b["ordinal"] == n)
        .map(|b| {
            assert_eq!(b["observation"], observation, "{b}");
            b["symbol"].as_str().unwrap().to_owned()
        })
        .collect();
    symbols.sort();
    symbols
}

/// A state-only step still has an exact response in the model. Binding
/// its postcondition must neither require nor advertise a returned word.
#[cfg(any(
    all(target_os = "linux", target_arch = "x86_64"),
    all(target_os = "macos", target_arch = "aarch64")
))]
#[test]
fn state_only_methods_bind_the_commit_without_a_reply() {
    if lake().is_none() {
        return;
    }
    let (dir, _) = program("tests/lean/verification/bin_stock.hl", "state-only-methods", &[]);
    let (code, out, err) = check_linked(&dir);
    assert_eq!(code, 0, "{out} {err}");
    let mut m = manifest(&dir);
    for claim in ["stock", "fixed"] {
        assert_eq!(
            observed_symbols(&m, claim, "method-commit"),
            ["Bin.ship", "Bin.unload"]
        );
    }

    let (code, out, err) = audit_methods(&dir, "app", &m, "valid");
    assert_eq!(code, 0, "{out} {err}");
    m["artifact"]["bindings"][0]["observation"] = "method-commit-and-word".into();
    let f = m["artifact"]["bindings"][0]["function"].clone();
    let methods = m["artifact"]["methods"].as_array_mut().unwrap();
    methods.iter_mut().find(|r| r["function"] == f).unwrap()["reply"] = true.into();
    let (code, out, err) = audit_methods(&dir, "app", &m, "word");
    assert_ne!(code, 0, "{out} {err}");
    assert!(err.contains("method observation mismatch"), "{out} {err}");
    assert!(!dir.join("word/coverage.json").exists());
    fs::remove_dir_all(dir).unwrap();
}

/// A service that returns a word, held to a reference. Nothing in
/// `wasm-knob.hl` is annotated and no claim names a locus, so the
/// native build keeps the three methods only because claims about
/// their invocations select them. Each claim is bound to every method
/// it is about: the handler alone, the handler and the method it
/// calls, and the handler and a method that calls its own receiver.
#[cfg(any(
    all(target_os = "linux", target_arch = "x86_64"),
    all(target_os = "macos", target_arch = "aarch64")
))]
#[test]
fn a_scalar_service_is_bound_against_its_reference_member_by_member() {
    if lake().is_none() {
        return;
    }
    let knob = "tests/lean/regressions/wasm-knob.hl";
    let (dir, source) = program(knob, "native-knob", &[]);
    let (code, out, err) = check_linked(&dir);
    assert_eq!(code, 0, "{out} {err}");
    let m = manifest(&dir);
    let a = &m["artifact"];
    let rows = a["methods"].as_array().unwrap();
    assert_eq!(rows.len(), 3, "{a}");
    for r in rows {
        let f = r["function"].as_u64().unwrap();
        assert_eq!(r["status"], "linked", "{r}");
        assert_eq!(r["repetition"], format!("repeats_{f}"), "{r}");
    }
    assert_eq!(bound_symbols(&m, "calibrated_return"), ["Board.tune"]);
    assert_eq!(bound_symbols(&m, "assigned"), ["Board.tune"]);
    assert_eq!(bound_symbols(&m, "calibration"), ["Board.tune", "Knob.replace"]);
    assert_eq!(bound_symbols(&m, "additional"), ["Board.tune", "Knob.alternate"]);
    assert_eq!(a["coverage"]["model_only_ordinals"], serde_json::json!([]), "{a}");
    // The reference is the third piece of evidence of the first claim,
    // after the invocation and the projection of the reference's body.
    let artifact = fs::read_to_string(dir.join("pkg/Artifact.lean")).unwrap();
    assert!(artifact.contains("HaleReference.member c_0.2.2 0 (by decide)"), "{artifact}");

    audit_method_group(&dir, "app");
    // The same store with a different returned word, checked against
    // the reference as it was: refused.
    let (other, _) = program(
        knob,
        "native-knob-relinked",
        &[
            ("return before + 2", "return before + 5"),
            ("previous + 2", "previous + 5"),
            ("a == 12 && b == 6", "a == 15 && b == 9"),
        ],
    );
    fs::copy(other.join("app"), dir.join("app")).unwrap();
    assert_eq!(fs::read_to_string(dir.join("main.hl")).unwrap(), source);
    let (code, out, err) = check_linked(&dir);
    assert_ne!(code, 0, "{out} {err}");
    assert!(format!("{out}{err}").contains("Artifact.lean"), "{out} {err}");
    fs::remove_dir_all(other).unwrap();
    fs::remove_dir_all(dir).unwrap();
}

/// A method that claims name directly, with no annotation and no
/// caller above it. The model has its step as `Functional.method_N`
/// alone, the linked method is held to that, and the four claims about
/// its invocation are bound: its reply against a reference, the field
/// it updates, the word it returns and the field it leaves.
#[cfg(any(
    all(target_os = "linux", target_arch = "x86_64"),
    all(target_os = "macos", target_arch = "aarch64")
))]
#[test]
fn a_method_claims_name_directly_is_held_to_its_step() {
    if lake().is_none() {
        return;
    }
    let ledger = "tests/lean/verification/methods.hl";
    let (dir, source) = program(ledger, "native-direct-method", &[]);
    let (code, out, err) = check_linked(&dir);
    assert_eq!(code, 0, "{out} {err}");
    let m = manifest(&dir);
    let a = &m["artifact"];
    let rows = a["methods"].as_array().unwrap();
    assert_eq!(rows.len(), 1, "{a}");
    assert_eq!(rows[0]["method"], "Ledger::apply", "{a}");
    assert_eq!(rows[0]["status"], "linked", "{a}");
    assert!(rows[0].get("repetition").is_none(), "{a}");
    let f = rows[0]["function"].as_u64().unwrap();
    let entry = a["entries"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["function"] == f)
        .unwrap();
    assert_eq!(entry["model"], format!("Functional.method_{f}"), "{entry}");
    for claim in ["previous_value", "balance_updated", "prior_reply", "frame"] {
        assert_eq!(bound_symbols(&m, claim), ["Ledger.apply"], "{a}");
    }
    assert_eq!(a["bindings"].as_array().unwrap().len(), 4, "{a}");
    // The reachability claim is about no one method's run.
    let quiet = m["theorems"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["name"] == "quiet")
        .unwrap()["ordinal"]
        .clone();
    assert_eq!(a["coverage"]["model_only_ordinals"], serde_json::json!([quiet]), "{a}");
    let artifact = fs::read_to_string(dir.join("pkg/Artifact.lean")).unwrap();
    assert_eq!(artifact.matches("    HaleTrace.Upholds .eight ").count(), 4);
    // The reference takes the two fields and the argument.
    assert!(artifact.contains("= HaleIR.eval (fun i : Fin 3 =>"), "{artifact}");

    // The same declarations over a method that adds one more: refused.
    let (other, _) = program(
        ledger,
        "native-direct-method-relinked",
        &[
            ("self.balance = self.balance + n;", "self.balance = self.balance + n + 1;"),
            ("balance == old(balance) + n", "balance == old(balance) + n + 1"),
            ("ledger.balance == 13", "ledger.balance == 14"),
        ],
    );
    fs::copy(other.join("app"), dir.join("app")).unwrap();
    assert_eq!(fs::read_to_string(dir.join("main.hl")).unwrap(), source);
    let (code, out, err) = check_linked(&dir);
    assert_ne!(code, 0, "{out} {err}");
    assert!(format!("{out}{err}").contains("Artifact.lean"), "{out} {err}");
    fs::remove_dir_all(other).unwrap();
    fs::remove_dir_all(dir).unwrap();
}

/// The number a failing method stores for an error is the
/// constructor's place in its enum's declaration, and the linked check
/// holds the stored number to that place. With the declaration
/// reordered in the source and the artifact as it was built before,
/// the model still names the same rejections and proves what it
/// proved, and the artifact is refused. On x86-64 a method that can
/// fail is open, so nothing reads the number there.
#[cfg(any(
    all(target_os = "linux", target_arch = "x86_64"),
    all(target_os = "macos", target_arch = "aarch64")
))]
#[test]
fn an_error_number_is_held_to_its_place_in_the_declaration() {
    if lake().is_none() {
        return;
    }
    let arm = cfg!(target_arch = "aarch64");
    let (dir, source) = program("tests/lean/verification/store.hl", "error-numbers", &[]);
    let (code, out, err) = check_linked(&dir);
    assert_eq!(code, 0, "{out} {err}");
    let rows = |m: &serde_json::Value| -> Vec<(String, String, String)> {
        m["idempotency"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| {
                (
                    r["method"].as_str().unwrap().to_owned(),
                    r["status"].as_str().unwrap().to_owned(),
                    r["rejections"].to_string(),
                )
            })
            .collect()
    };
    let before = rows(&manifest(&dir));
    assert!(
        before.iter().any(|(method, _, rejections)| method == "Store::remove"
            && rejections.contains("Fault::Missing")),
        "{before:?}"
    );

    let declared = "type Fault = enum { @not_found Missing, @conflict Taken };";
    assert!(source.contains(declared), "{source}");
    let reordered = source.replace(
        declared,
        "type Fault = enum { @conflict Taken, @not_found Missing };",
    );
    fs::write(dir.join("main.hl"), reordered).unwrap();
    // The model is as it was: the same rejections by name, and the
    // same verdict for every method.
    let (code, out, err) = run(
        &["verify", "main.hl", "--lean", "model", "--lean-derive"],
        &dir,
    );
    assert_eq!(code, 0, "{out} {err}");
    let model: serde_json::Value =
        serde_json::from_slice(&fs::read(dir.join("model/MANIFEST.json")).unwrap()).unwrap();
    assert_eq!(rows(&model), before);
    // The artifact still stores 0 for `Missing`, which is now second.
    let (code, out, err) = check_linked(&dir);
    if arm {
        assert_ne!(code, 0, "{out} {err}");
        assert!(format!("{out}{err}").contains("Artifact.lean"), "{out} {err}");
    } else {
        assert_eq!(code, 0, "{out} {err}");
    }
    fs::remove_dir_all(dir).unwrap();
}

/// An error type with a variant that carries a payload. The compiler
/// hands every error of such a type over as an object it allocates,
/// the constructors without a payload included, so nothing stores a
/// number and a method that fails with one is open on every target.
/// That is decided by the source's declaration, whatever the linked
/// file was built from: with the payload variant appended in the
/// source after the build, the two rejections keep their places and
/// the old file still stores those numbers, and neither method gets a
/// linked result from it.
#[cfg(any(
    all(target_os = "linux", target_arch = "x86_64"),
    all(target_os = "macos", target_arch = "aarch64")
))]
#[test]
fn an_error_type_with_a_payload_variant_leaves_its_methods_open() {
    if lake().is_none() {
        return;
    }
    let arm = cfg!(target_arch = "aarch64");
    let declared = "type Fault = enum { @not_found Missing, @conflict Taken };";
    let open = |dir: &Path| {
        let (code, out, err) = check_linked(dir);
        assert_eq!(code, 0, "{out} {err}");
        let a = manifest(dir)["artifact"].clone();
        for name in ["Store::remove", "Store::lower"] {
            let r = a["methods"]
                .as_array()
                .unwrap()
                .iter()
                .find(|r| r["method"] == name)
                .unwrap_or_else(|| panic!("no row for `{name}`: {a}"))
                .clone();
            assert_eq!(r["status"], "open", "{r}");
            let reason = r["reason"].as_str().unwrap();
            if arm {
                assert!(reason.contains("handed over as an object"), "{r}");
            } else {
                assert!(reason.contains("can fail"), "{r}");
            }
            // No entry is read for it, so no number and no slot is
            // claimed of the linked file.
            assert!(
                a["entries"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .all(|e| e["function"] != r["function"] && e["errors"].is_null()),
                "{a}"
            );
        }
    };
    // Built with the payload variant first.
    let (dir, _) = program(
        "tests/lean/verification/store.hl",
        "error-payload",
        &[(
            declared,
            "type Fault = enum { Detail(Int), @not_found Missing, @conflict Taken };",
        )],
    );
    open(&dir);
    fs::remove_dir_all(dir).unwrap();

    // Built without a payload variant, then one is appended in the
    // source alone. `Missing` and `Taken` are still first and second,
    // and the file still stores 0 and 1 through a four-byte slot,
    // where a build of this source would store a pointer.
    let (dir, source) = program("tests/lean/verification/store.hl", "error-appended", &[]);
    let (code, out, err) = check_linked(&dir);
    assert_eq!(code, 0, "{out} {err}");
    if arm {
        let a = manifest(&dir)["artifact"].clone();
        assert!(
            a["methods"]
                .as_array()
                .unwrap()
                .iter()
                .any(|r| r["method"] == "Store::remove" && r["status"] == "linked"),
            "{a}"
        );
    }
    assert!(source.contains(declared), "{source}");
    let appended = source.replace(
        declared,
        "type Fault = enum { @not_found Missing, @conflict Taken, Detail(Int) };",
    );
    fs::write(dir.join("main.hl"), appended).unwrap();
    open(&dir);
    fs::remove_dir_all(dir).unwrap();
}
