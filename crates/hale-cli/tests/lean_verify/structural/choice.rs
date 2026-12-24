use super::{check, fs, refuse, repo, run, scratch};

#[test]
fn value_choices_preserve_the_selected_word_and_refuse_unconditional_actions() {
    let dir = scratch("pure-scalar-choice");
    let source =
        fs::read_to_string(repo().join("tests/lean/verification/scalar_choice.hl")).unwrap();
    let proof = check(&dir, &source);
    assert!(proof.contains("theorem c_0 "));
    let (code, out, err) = run(&["run", "main.hl"], &dir);
    assert_eq!(code, 0, "{out} {err}");

    // An unselected action cannot be recorded as an unconditional step.
    for (from, to, reason) in [
        ("x < y", "untouched(x) < y", "pure local operands"),
        ("{ x }", "{ untouched(x) }", "pure local operands"),
        ("{ 0 }", "{ untouched(0) }", "pure local operands"),
        ("{ x }", "{ let copy = x; copy }", "only a value"),
    ] {
        let changed = source.replacen(from, to, 1);
        assert_ne!(changed, source);
        let report = refuse(&dir, &changed, "uncertified", &[1]);
        assert!(report.contains(reason), "{report}");
    }
    let changed = source.replacen("x == y { 0 }", "x == y { 1 }", 1);
    refuse(&dir, &changed, "violated", &[1]);
    fs::remove_dir_all(dir).unwrap();
}
