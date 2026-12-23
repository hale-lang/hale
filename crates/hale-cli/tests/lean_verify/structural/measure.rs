use super::{check, fs, lake, refuse, repo, run, scratch, Command};
use serde_json::Value;

#[test]
fn additive_observations_follow_the_actual_helpers_and_original_tail() {
    let dir = scratch("additive-observations");
    let source =
        fs::read_to_string(repo().join("tests/lean/verification/additive_events.hl")).unwrap();
    let proof = check(&dir, &source);
    let (code, out, err) = run(&["run", "main.hl"], &dir);
    assert_eq!(code, 0, "{out} {err}");
    assert_eq!(proof.matches("private theorem increment_").count(), 12);
    assert!(proof.contains("theorem route_observed_"));
    let inventory: Value =
        serde_json::from_slice(&fs::read(dir.join("pkg/MANIFEST.json")).unwrap()).unwrap();
    let rows = inventory["structural_projections"].as_array().unwrap();
    assert_eq!(rows.len(), 3);
    let selected = rows[2]["functions"].as_array().unwrap();
    for name in ["priced", "double", "debit"] {
        assert!(selected.iter().any(|f| f["name"] == name), "{name}");
    }
    for (row, observer) in rows.iter().zip(["amount", "size"]) {
        let functions = row["functions"].as_array().unwrap();
        for name in [observer, "double", "debit", "mark"] {
            assert!(functions.iter().any(|f| f["name"] == name), "{name}");
        }
    }
    if let Some(lake) = lake() {
        // Change just the early helper in the equations. The application
        // claim, its statement and the ordered execution stay unchanged.
        let functions = rows[0]["functions"].as_array().unwrap();
        let index = |name: &str| {
            functions.iter().find(|f| f["name"] == name).unwrap()["index"]
                .as_u64()
                .unwrap()
        };
        let h = index("debit");
        let helper = index("double");
        let original = format!(":= (f{h} x1 (f{h} x1 x0))");
        let short = format!(":= (f{h} x1 x0)");
        assert!(proof
            .lines()
            .any(|line| line.starts_with(&format!("def f{helper} ")) && line.ends_with(&original)));
        let bad = proof.replacen(&original, &short, 1);
        fs::write(dir.join("Changed.lean"), bad).unwrap();
        let res = Command::new(lake)
            .args(["env", "lean", "../Changed.lean"])
            .current_dir(dir.join("pkg"))
            .output()
            .unwrap();
        let log = String::from_utf8_lossy(&res.stdout);
        assert!(
            !res.status.success() && log.contains("unsolved goals") && log.contains("Runs source"),
            "{log}"
        );
    }
    // Reordering the two helpers preserves the observations.
    check(
        &dir,
        &source.replace("mark(double(xs, n))", "double(mark(xs), n)"),
    );

    let bad = source.replace("debit(n, debit(n, xs))", "debit(n, xs)");
    refuse(&dir, &bad, "violated", &[]);
    let bad = source.replace("k & 2", "k & 1");
    refuse(&dir, &bad, "violated", &[0, 2]);
    let bad = source.replace("size(t) + 1", "size(t) + 2");
    refuse(&dir, &bad, "violated", &[0, 2]);
    let bad = source.replace("amount(t) + n", "amount(t) + (n + 1)");
    refuse(&dir, &bad, "violated", &[1, 2]);
    // The additive update needs the original accumulator. Even if a
    // discarded tail happens to be empty on some inputs, refuse the law.
    let bad = source.replace("mark(double(xs, n))", "mark(double(History { }, n))");
    refuse(&dir, &bad, "uncertified", &[1, 2]);
    // Preserve the query on the original tail and every recursive
    // call. Changing the posted value can leave the size untouched.
    for (from, to) in [
        ("double(xs, cents & 15)", "double(xs, cents & 7)"),
        ("priced(t, price)", "priced(t, price + 1)"),
        ("if n == price", "if n == price + 1"),
    ] {
        let bad = source.replacen(from, to, 1);
        refuse(&dir, &bad, "violated", &[0, 1]);
    }
    let bad = source.replace("priced(xs, cents & 15) + 2", "priced(xs, cents & 7) + 2");
    refuse(&dir, &bad, "uncertified", &[0, 1]);
    fs::remove_dir_all(dir).unwrap();
}
