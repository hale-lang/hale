//! Keep the compilation proof and its dependencies unchanged. Mutate
//! the imported proposition and refresh its digest before each audit.
use super::{fs, lake, repo, run, scratch};
use serde_json::Value;

#[test]
fn package_checks_the_closed_outcomes_and_the_ordered_print_contract() {
    if lake().is_none() {
        return;
    }
    let dir = scratch("command-coverage");
    fs::copy(
        repo().join("tests/lean/verification/expression.hl"),
        dir.join("main.hl"),
    )
    .unwrap();
    let (code, out, err) = run(
        &["verify", "main.hl", "--lean", "pkg", "--lean-derive"],
        &dir,
    );
    assert_eq!(code, 0, "{out} {err}");
    let ingest = |dst| {
        run(
            &[
                "ingest-lean",
                "--fold-imports",
                "--package",
                "pkg",
                "-o",
                dst,
            ],
            &dir,
        )
    };
    let (code, out, err) = ingest("graph");
    assert_eq!(code, 0, "{out} {err}");
    let read = |file| serde_json::from_slice::<Value>(&fs::read(dir.join(file)).unwrap()).unwrap();
    let report = read("graph/coverage.json");
    let row = &report["package"]["claim_rows"][0]["structural_projection"];
    assert_eq!(row["command"], "c_0_command");
    assert_eq!(row["outcome"], "c_0_outcome");
    assert_eq!(row["word_transfers"][0]["conditional"], true);
    assert_eq!(report["package"]["linked_claims"], 0);

    let manifest = read("pkg/MANIFEST.json");
    let proof = fs::read_to_string(dir.join("pkg/Proofs.lean")).unwrap();
    let reject = |dst, changed: String, mut m: Value| {
        assert_ne!(proof, changed);
        let digest: String = openssl::sha::sha256(changed.as_bytes())
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        m["files"]["Proofs.lean"] = Value::String(digest);
        fs::write(dir.join("pkg/Proofs.lean"), changed).unwrap();
        fs::write(dir.join("pkg/MANIFEST.json"), m.to_string()).unwrap();
        let (code, out, err) = ingest(dst);
        assert_ne!(code, 0);
        assert!(
            err.contains("could not confirm structural observations"),
            "{out} {err}"
        );
        assert!(!dir.join(dst).join("coverage.json").exists());
    };

    reject(
        "conditional-outcome",
        proof.replace("theorem c_0_outcome :", "theorem c_0_outcome (_ : False) :"),
        manifest.clone(),
    );

    // The two genuine premises are both present. Their slots matter.
    let result = proof
        .lines()
        .find(|s| s.starts_with("    (result : ∀ h, pre h → Runs source "))
        .unwrap();
    let printed = proof
        .lines()
        .find(|s| s.starts_with("    (printed : HaleIR.PrintsWord "))
        .unwrap();
    let printed = printed.strip_suffix(" :").unwrap();
    reject(
        "reordered",
        proof.replace(
            &format!("{result}\n{printed} :"),
            &format!("{printed}\n{result} :"),
        ),
        manifest.clone(),
    );

    // Strengthening the target's burden changes the adapter contract,
    // even with exactly the same number of hypotheses.
    reject(
        "all-hosts",
        proof
            .replace(result, &result.replace("pre h →", "True →"))
            .replace("result h ready", "result h True.intro"),
        manifest.clone(),
    );

    // Omit the optional outcome to exercise the command check alone.
    // Leave the extra declaration buildable by forwarding the premise.
    let mut command = manifest;
    command["structural_projections"][0]
        .as_object_mut()
        .unwrap()
        .remove("outcome");
    reject(
        "conditional-command",
        proof
            .replace("theorem c_0_command :", "theorem c_0_command (_ : False) :")
            .replace("theorem c_0_outcome :", "theorem c_0_outcome (h : False) :")
            .replace(
                "Command.Projects.transport c_0_command",
                "Command.Projects.transport (c_0_command h)",
            ),
        command,
    );
    fs::remove_dir_all(dir).unwrap();
}
