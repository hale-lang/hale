use super::{fixture, fs, lake, manifest, run};
use serde_json::json;

#[test]
fn ordered_call_targets_are_checked_even_for_discarded_and_pure_results() {
    let dir = fixture("buffer_calls.hl", "buffer-call-sites");
    let (code, out, err) = run(
        &["verify", "main.hl", "--lean", "pkg", "--lean-derive"],
        &dir,
    );
    assert_eq!(code, 0, "{out} {err}");
    let pkg = dir.join("pkg");
    let m = manifest(&dir);
    assert_eq!(m["term_proofs"], json!([0, 1]));
    let proved = &m["buffers"][0];
    let partial = &m["buffers"][1];
    assert_eq!(proved["execution"]["calls"]["status"], "proved");
    assert_eq!(partial["execution"]["status"], "open");
    assert!(partial["execution"]["reason"]
        .as_str()
        .unwrap()
        .contains("readback"));
    assert!(partial["execution"].get("calls").is_none());
    assert_eq!(partial["bounds"], "proved");
    assert!(partial["store"]["theorem"].is_string());

    let proof = fs::read_to_string(pkg.join("Proofs.lean")).unwrap();
    assert_eq!(proof.matches("theorem buffer_calls_").count(), 1);
    assert_eq!(proof.matches("inductive Program.Calls ").count(), 1);
    assert!(proof.contains("HaleIR.CallsChecked lower full"));
    let lower = fs::read_to_string(pkg.join("Lower.lean")).unwrap();
    let id = |name: &str| {
        lower
            .split("L_fn_")
            .find_map(|s| {
                let (id, rest) = s.split_once(' ')?;
                rest.starts_with(&format!("({name})"))
                    .then(|| id.parse::<usize>().unwrap())
            })
            .unwrap()
    };
    let (root, x, y, f, g) = (
        id("combine"),
        id("project"),
        id("other"),
        id("finish"),
        id("identity"),
    );
    assert!(proof.contains(&format!(
        "Source.Bound lower full {root} [⟨{root}, {x}⟩, ⟨{root}, {x}⟩, ⟨{root}, {y}⟩, ⟨{root}, {f}⟩, ⟨{f}, {g}⟩] source_{root}"
    )));
    if let Some(lake) = lake() {
        let (code, out, err) = run(
            &["verify", "main.hl", "--check-lean", "pkg", "--lean-derive"],
            &dir,
        );
        assert_eq!(code, 0, "{out} {err}");
        // Reuse the checked prelude and the other functions. Replay just
        // the affected source, its execution and the typed binding so
        // an error in an unrelated declaration cannot satisfy a control.
        let block = |name: &str, end: &str| {
            let start = proof.find(name).unwrap();
            proof[start..].split_once(end).unwrap().0
        };
        let source = block(&format!("def source_{root} :"), "\n\n");
        let binding = block(&format!("theorem buffer_calls_{root} :"), "\ntheorem c_");
        let proof = format!("import Proofs\nopen HaleCore\n{source}\n{binding}\n")
            .replace("source_", "candidate_")
            .replace("execution_", "candidate_execution_")
            .replace("buffer_calls_", "candidate_calls_");
        let forged = proof.replacen(
            &format!("(.call (k := 1) {g} "),
            "(.call (k := 1) 99999 ",
            1,
        );
        // The sibling is also an admitted target. Only the ordered list
        // distinguishes it when the result of the first call is unused.
        let sibling = proof.replacen(
            &format!("(.call (k := 0) {x} "),
            &format!("(.call (k := 0) {y} "),
            1,
        );
        // Forging the stated list as well still needs an actual typed site.
        let both = forged.replacen(
            &format!("⟨{f}, {g}⟩] candidate_"),
            &format!("⟨{f}, 99999⟩] candidate_"),
            1,
        );
        assert_ne!(both, forged);
        let carried = proof.replace(
            "Source.Bound lower full",
            "Source.Bound { lower with carried := lower.callSites, callSites := [] } full",
        );
        let missing = proof.replace(
            "Source.Bound lower full",
            "Source.Bound lower { full with edges := [] }",
        );
        for (changed, marker) in [
            (sibling, "rfl"),
            (forged, "rfl"),
            (both, "decide"),
            (carried, "decide"),
            (missing, "decide"),
        ] {
            assert_ne!(proof, changed);
            fs::write(dir.join("Unbound.lean"), changed).unwrap();
            let output = std::process::Command::new(&lake)
                .args(["env", "lean", "../Unbound.lean"])
                .current_dir(&pkg)
                .output()
                .unwrap();
            let log = String::from_utf8_lossy(&output.stdout);
            assert!(
                !output.status.success()
                    && log.matches("error").count() == 1
                    && log.contains(marker),
                "{marker}: {log}"
            );
        }
    }
    for options in [vec![], vec!["--lean-derive", "--lean-derive-budget", "0"]] {
        let mut args = vec!["verify", "main.hl", "--lean", "pkg"];
        args.extend(options);
        let (code, out, err) = run(&args, &dir);
        assert_eq!(code, 0, "{out} {err}");
        let smaller = fs::read_to_string(pkg.join("Proofs.lean")).unwrap();
        assert!(!smaller.contains("import Lower\n"));
        assert!(!smaller.contains("inductive Program.Calls"));
        assert!(!smaller.contains("theorem buffer_calls_"));
        let m = manifest(&dir);
        assert_eq!(m["term_proofs"], json!([0, 1]));
        let row = &m["buffers"][0];
        assert!(row["execution"].get("calls").is_none());
        assert_eq!(row["execution"]["theorem"], proved["execution"]["theorem"]);
        assert_eq!(row["store"], proved["store"]);
        assert_eq!(row["bounds"], proved["bounds"]);
    }
    fs::remove_dir_all(dir).unwrap();
}
