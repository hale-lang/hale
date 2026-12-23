use super::{fixture, fs, lake, run};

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
    if let Some(lake) = lake() {
        let (code, out, err) = run(
            &["verify", "main.hl", "--check-lean", "pkg", "--lean-derive"],
            &dir,
        );
        assert_eq!(code, 0, "{out} {err}");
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
            fs::write(dir.join("Changed.lean"), changed).unwrap();
            let output = std::process::Command::new(&lake)
                .args(["env", "lean", "../Changed.lean"])
                .current_dir(&pkg)
                .output()
                .unwrap();
            let log = String::from_utf8_lossy(&output.stdout);
            assert!(
                !output.status.success() && log.contains("error") && log.contains("rfl"),
                "{log}"
            );
        }
    }
    fs::remove_dir_all(dir).unwrap();
}
