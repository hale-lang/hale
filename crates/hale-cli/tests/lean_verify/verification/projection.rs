use super::{fixture, fs, lake, run};

#[test]
fn only_explicit_returns_escape_statement_arms() {
    let dir = fixture("fallthrough.hl", "routine-fallthrough");
    let (code, out, err) = run(
        &["verify", "main.hl", "--lean", "pkg", "--lean-derive"],
        &dir,
    );
    assert_eq!(code, 0, "{out} {err}");
    let proof = fs::read_to_string(dir.join("pkg/Proofs.lean")).unwrap();
    assert_eq!(proof.matches("theorem replaces_").count(), 3);
    assert!(proof.contains("(.save (.arg "));
    if lake().is_some() {
        let (code, out, err) = run(
            &["verify", "main.hl", "--check-lean", "pkg", "--lean-derive"],
            &dir,
        );
        assert_eq!(code, 0, "{out} {err}");
    }
    let src = dir.join("main.hl");
    let changed = fs::read_to_string(&src)
        .unwrap()
        .replace("{ x }", "{ return x; }");
    fs::write(src, changed).unwrap();
    let (code, out, err) = run(&["verify", "main.hl", "--lean", "bad"], &dir);
    assert_ne!(code, 0, "{out} {err}");
    assert!(format!("{out}{err}").contains("falsifies"), "{out} {err}");
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn checked_program_substitution_preserves_calls_guards_and_saved_values() {
    let dir = fixture("routines.hl", "sequential-projection");
    let (code, out, err) = run(
        &["verify", "main.hl", "--lean", "pkg", "--lean-derive"],
        &dir,
    );
    assert_eq!(code, 0, "{out} {err}");
    let pkg = dir.join("pkg");
    let proof = fs::read_to_string(pkg.join("Proofs.lean")).unwrap();
    assert_eq!(proof.matches("theorem execution_").count(), 3);
    assert_eq!(proof.matches("theorem projection_").count(), 9);
    assert!(proof.contains("HaleIR.Projects.transfer"));
    assert_eq!(proof.matches("theorem substitution_").count(), 9);
    assert_eq!(proof.matches("theorem replaces_").count(), 3);
    assert_eq!(proof.matches("theorem unique_declarations").count(), 2);
    assert!(proof.contains("HaleIR.Substitutable.replaces"));
    if let Some(lake) = lake() {
        let (code, out, err) = run(
            &["verify", "main.hl", "--check-lean", "pkg", "--lean-derive"],
            &dir,
        );
        assert_eq!(code, 0, "{out} {err}");
        let rejects = |changed: String, reason: &str| {
            fs::write(dir.join("Changed.lean"), changed).unwrap();
            let output = std::process::Command::new(&lake)
                .args(["env", "lean", "../Changed.lean"])
                .current_dir(&pkg)
                .output()
                .unwrap();
            let log = String::from_utf8_lossy(&output.stdout);
            assert!(
                !output.status.success() && log.contains("error") && log.contains(reason),
                "expected a failed {reason} check, got {log}"
            );
        };
        for (from, to) in [
            (
                "[(.arg ⟨1, by decide⟩), (.arg ⟨0, by decide⟩)]",
                "[(.arg ⟨0, by decide⟩), (.arg ⟨1, by decide⟩)]",
            ),
            (
                "(.save (.arg ⟨2, by decide⟩)",
                "(.save (.arg ⟨0, by decide⟩)",
            ),
            ("(.branch (.lt ", "(.branch (.le "),
        ] {
            let changed = proof.replacen(from, to, 1);
            assert_ne!(changed, proof, "{from}");
            rejects(changed, "rfl");
        }
        // apply_pair ignores its first reply. Changing the target, the
        // embedded body, or both preserves the old return projection.
        // The derivation of the selected binding must reject each.
        let ignored = proof
            .lines()
            .find(|line| {
                line.starts_with("def r")
                    && line.matches("(.call ").count() == 2
                    && !line.contains("(.branch")
            })
            .unwrap();
        let mut sites = ignored
            .split("(.call ")
            .skip(1)
            .map(|s| s.split_once(" (fun i").unwrap().0);
        let first = sites.next().unwrap();
        let second = sites.next().unwrap();
        let (target, body) = first.split_once(' ').unwrap();
        let (_, other) = second.split_once(' ').unwrap();
        for forged in [
            format!("999999 {body}"),
            format!("{target} {other}"),
            second.to_owned(),
        ] {
            let changed = proof.replacen(ignored, &ignored.replacen(first, &forged, 1), 1);
            assert_ne!(changed, proof, "{forged}");
            rejects(changed, "Resolved");
        }
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn binding_preserves_nested_calls_of_different_arities_and_both_arms() {
    let dir = fixture("callee_binding.hl", "resolved-callees");
    let (code, out, err) = run(
        &["verify", "main.hl", "--lean", "pkg", "--lean-derive"],
        &dir,
    );
    assert_eq!(code, 0, "{out} {err}");
    let proof = fs::read_to_string(dir.join("pkg/Proofs.lean")).unwrap();
    assert_eq!(proof.matches("theorem substitution_").count(), 6);
    assert_eq!(proof.matches("theorem replaces_").count(), 2);
    assert!(proof.contains("HaleIR.Routine 0"));
    assert!(proof.contains("HaleIR.Routine 2"));
    assert!(proof.contains("(.branch "));
    assert_eq!(proof.matches("theorem calls_").count(), 6);
    assert!(proof.contains("import Lower\n"));
    assert!(proof.contains("HaleIR.CallsChecked lower full"));
    if let Some(lake) = lake() {
        let (code, out, err) = run(
            &["verify", "main.hl", "--check-lean", "pkg", "--lean-derive"],
            &dir,
        );
        assert_eq!(code, 0, "{out} {err}");
        for altered in [
            "HaleIR.CallsChecked { lower with carried := lower.callSites, callSites := [] } full",
            "HaleIR.CallsChecked lower { full with edges := [] }",
        ] {
            let changed = proof.replace("HaleIR.CallsChecked lower full", altered);
            fs::write(dir.join("Unbound.lean"), changed).unwrap();
            let output = std::process::Command::new(&lake)
                .args(["env", "lean", "../Unbound.lean"])
                .current_dir(dir.join("pkg"))
                .output()
                .unwrap();
            let log = String::from_utf8_lossy(&output.stdout);
            assert!(
                !output.status.success() && log.contains("error") && log.contains("decide"),
                "{altered}: {log}"
            );
        }
    }
    // Disabling or skipping the lower derivation leaves the complete
    // sequenced projection and substitution proof available.
    for (name, options) in [
        ("plain", vec![]),
        (
            "limited",
            vec!["--lean-derive", "--lean-derive-budget", "0"],
        ),
    ] {
        let mut args = vec!["verify", "main.hl", "--lean", name];
        args.extend(options);
        let (code, out, err) = run(&args, &dir);
        assert_eq!(code, 0, "{out} {err}");
        let smaller = fs::read_to_string(dir.join(name).join("Proofs.lean")).unwrap();
        assert!(!smaller.contains("import Lower\n"));
        assert!(!smaller.contains("theorem calls_"));
        assert_eq!(smaller.matches("theorem substitution_").count(), 6);
        assert_eq!(smaller.matches("theorem replaces_").count(), 2);
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn imported_calls_are_bound_by_scoped_alias_and_declared_function() {
    let dir = super::scratch("qualified-calls");
    let source = super::repo().join("tests/lean/verification/qualified_calls");
    for file in [
        "main.hl",
        "east/lib.hl",
        "east/inner/lib.hl",
        "south/lib.hl",
        "south/inner/lib.hl",
        "west/lib.hl",
    ] {
        let dest = dir.join(file);
        fs::create_dir_all(dest.parent().unwrap()).unwrap();
        fs::copy(source.join(file), dest).unwrap();
    }
    let emit = |name| {
        run(
            &["verify", "main.hl", "--lean", name, "--lean-derive"],
            &dir,
        )
    };
    let (code, out, err) = emit("pkg");
    assert_eq!(code, 0, "{out} {err}");
    let proof = fs::read_to_string(dir.join("pkg/Proofs.lean")).unwrap();
    assert_eq!(proof.matches("theorem calls_").count(), 6);
    assert_eq!(proof.matches("theorem replaces_").count(), 2);
    if lake().is_some() {
        let (code, out, err) = run(
            &["verify", "main.hl", "--check-lean", "pkg", "--lean-derive"],
            &dir,
        );
        assert_eq!(code, 0, "{out} {err}");
    }
    let original = fs::read_to_string(dir.join("main.hl")).unwrap();
    // Both libraries call math::translate with the same signature but
    // in different seeds. Swapping them must yield the real counterexample.
    let swapped = original.replace("east::adjust(v)", "south::adjust(v)");
    let receiver = original
        .replace(
            "fn distance",
            "locus Meter { fn adjust(x: Int) -> Int { return x + 3; } }\nfn distance",
        )
        .replace(
            "return west::adjust(east::adjust(v),",
            "let m = Meter {}; return west::adjust(m.adjust(v),",
        );
    for (name, src, reason) in [
        ("wrong_scope", swapped, "on [0] returns 3, expected 2"),
        ("receiver", receiver, "claim `separated` uncertified"),
    ] {
        fs::write(dir.join("main.hl"), src).unwrap();
        let (code, out, err) = emit(name);
        assert_ne!(code, 0, "{out} {err}");
        assert!(format!("{out} {err}").contains(reason), "{out} {err}");
        let proof = fs::read_to_string(dir.join(name).join("Proofs.lean")).unwrap();
        assert!(!proof.contains("theorem c_0 :"));
        assert!(proof.contains("theorem c_1 :"));
        assert!(!proof.contains("theorem calls_"));
        assert!(!proof.contains("import Lower\n"));
    }
    for (name, target) in [("arity", "west::adjust(v)"), ("missing", "east::absent(v)")] {
        fs::write(
            dir.join("main.hl"),
            original.replace("east::adjust(v)", target),
        )
        .unwrap();
        let (code, out, err) = emit(name);
        assert_ne!(code, 0, "{out} {err}");
        assert!(
            format!("{out} {err}").contains("does not typecheck"),
            "{out} {err}"
        );
        assert!(!dir.join(name).join("Proofs.lean").exists());
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn imported_effect_restrictions_preserve_word_choices() {
    let dir = super::scratch("checked-word-calls");
    fs::create_dir_all(dir.join("sensor")).unwrap();
    let library = dir.join("sensor/lib.hl");
    let body = r#"@deterministic @no_syscall @no_block @no_ffi @no_publish @no_spawn @no_recursion
fn direction(x: Int, cap: Int) -> Int {
    let mut code = 4;
    if x > cap { code = 7; }
    return code;
}

@effects(none: {syscall, block})
fn clamp(enabled: Int, x: Int, cap: Int) -> Int {
    let code = direction(x, cap);
    let mut reading = x;
    if 7 == code { reading = cap; }
    if enabled == 0 { reading = 0; }
    return reading;
}
"#;
    fs::write(&library, body).unwrap();
    fs::write(
        dir.join("main.hl"),
        r#"import "./sensor" as sensor;

fn limit(x: Int, cap: Int) -> Int { return sensor::clamp(1, x, cap); }
fn echo(x: Int) -> Int { return x; }

fn compare(x: Int, a: Int, b: Int, c: Int, d: Int) -> Int {
    return limit(limit(limit(limit(x, a), b), c), d)
        - limit(limit(limit(limit(x, d), c), b), a);
}

group passes = { compare };
group readings = { limit };
group raw = { echo };
claims {
    clipped: require ensures(all readings, result <= cap);
    untouched: require ensures(all raw, result == x);
    reorders: require ensures(all passes, result == 0);
}

fn main() {
    std::test::assert(compare(17, 10, 11, 12, 13) == 0, "cap order");
    std::test::assert(limit(17, 9) == 9 && echo(17) == 17, "sensor readings");
}
"#,
    )
    .unwrap();
    let emit = |name| {
        run(
            &["verify", "main.hl", "--lean", name, "--lean-derive"],
            &dir,
        )
    };
    let (code, out, err) = emit("pkg");
    assert_eq!(code, 0, "{out} {err}");
    let lower = fs::read_to_string(dir.join("pkg/Lower.lean")).unwrap();
    assert!(lower.lines().any(|edge| {
        edge.contains("(sensor::clamp) calls") && edge.ends_with("(sensor::direction)")
    }));
    let main = fs::read_to_string(dir.join("pkg/Main.lean")).unwrap();
    assert!(main.contains("HaleFunctions.limit"));
    assert!(main.contains(".reorders :"));
    assert!(main.contains("7 : BitVec 64") && main.contains("4 : BitVec 64"));
    if lake().is_some() {
        let (code, out, err) = run(
            &[
                "verify",
                "main.hl",
                "--lean-derive",
                "--lean-check",
                "pkg",
                "--check-lean",
                "pkg",
            ],
            &dir,
        );
        assert_eq!(code, 0, "{out} {err}");
    }

    for (name, source, reason) in [
        (
            "recursive",
            body.replace("return code;", "return direction(code, cap);"),
            "recursion",
        ),
        ("inverted", body.replace("x > cap", "x < cap"), "falsifies"),
        (
            "mixed",
            body.replace("@no_spawn", "@no_spawn @unbounded"),
            "uncertified",
        ),
        (
            "unmodeled",
            body.replace("reading = 0", "reading = x / 2"),
            "uncertified",
        ),
    ] {
        fs::write(&library, source).unwrap();
        let (code, out, err) = emit(name);
        assert_ne!(code, 0, "{out} {err}");
        assert!(format!("{out} {err}").contains(reason), "{out} {err}");
        let proof = fs::read_to_string(dir.join(name).join("Proofs.lean")).unwrap();
        assert!(!proof.contains("theorem c_0 :"));
        assert!(proof.contains("theorem c_1 :"));
        // Reversing the comparison still selects an extreme in
        // either order. A missing body blocks both dependent laws.
        assert_eq!(proof.contains("theorem c_2 :"), name == "inverted");
    }

    fs::remove_dir_all(dir).unwrap();
}
