use super::{check, comparisons_generalizing, fs, refuse, repo, run, scratch};

#[test]
fn induction_keeps_changing_prices_and_positions_separate_from_the_seed() {
    let dir = scratch("scan-invariants");
    let source =
        fs::read_to_string(repo().join("tests/lean/verification/weighted_scan.hl")).unwrap();
    let proof = check(&dir, &source);
    assert_eq!(comparisons_generalizing(&proof, "x1 x2 x3 x4"), 1);
    assert_eq!(comparisons_generalizing(&proof, "x1 x2 <;>"), 1);
    let (code, out, err) = run(&["run", "main.hl"], &dir);
    assert_eq!(code, 0, "{out} {err}");

    // Neither specializing a different seed nor omitting the position
    // is justified by the induction hypothesis.
    let wrong = source.replace("price, 0, fee", "price, 1, fee");
    refuse(&dir, &wrong, "violated", &[1]);
    let wrong = source.replace("fold(xs, 1, offset)", "fold(xs, 0, offset)");
    refuse(&dir, &wrong, "violated", &[0]);
    let wrong = source.replace("total + n * price + position", "total + n * price");
    refuse(&dir, &wrong, "violated", &[1]);
    fs::remove_dir_all(dir).unwrap();
}
