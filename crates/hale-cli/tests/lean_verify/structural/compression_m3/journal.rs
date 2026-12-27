//! Independent controls for initialized calls and structural composition.
use super::{audit_clean, check, fs, guarded_journal, project, reverse_laws, scratch};

fn initialized_journal() -> String {
    let src = guarded_journal();
    let (workers, _) = src.split_once("group batches").unwrap();
    let entries = r#"fn displayed(xs: Feed, n: Int) -> Feed { return account(xs, Feed { row: Entry::End }, n); }
fn actual(xs: Feed, n: Int) -> Feed { return reconcile(xs, Feed { row: Entry::End }, n); }
"#;
    format!("{workers}{entries}")
}

#[test]
fn a_guarded_journal_reuses_only_the_proved_initial_state() {
    let dir = scratch("m3-guarded-ledger");
    let workers = initialized_journal();
    let entries = r#"fn estimate(xs: Feed, n: Int) -> Feed {
    return if n < 0 { xs } else { actual(xs, n) };
}
fn published(xs: Feed, n: Int) -> Feed {
    return if n < 0 { xs } else { account(xs, Feed { row: Entry::End }, n) };
}
group summaries = { estimate };
group runs = { reconcile };
group bills = { actual };
group batches = { ledger };
group routes = { live };
claims {
    full: require refines(all summaries, published);
    charges: require refines(all bills, displayed);
    account: require refines(all runs, account);
    interim: require refines(all routes, checked);
    allEntries: require refines(all batches, books);
}
"#;
    let src = format!("{workers}{entries}fn main() {{}}\n");
    project(&dir, &src, false, 5, &[]);
    for input in [&src, &reverse_laws(&src)] {
        let proof = check(&dir, input);
        assert!(proof.contains("namespace Reader_"));
        assert!(proof.contains("Aligned_"));
        audit_clean(&dir, "pkg", "audit", 5);
    }
    for (from, to) in [
        ("actual(xs, n)", "actual(xs, n + 1)"),
        ("n < 0 { xs } else { actual", "n <= 0 { xs } else { actual"),
        (
            "n < 0 { xs } else { actual",
            "n < 0 { post(0, xs) } else { actual",
        ),
        (
            "else { account(xs, Feed { row: Entry::End",
            "else { account(xs, Feed { row: Entry::Suspend",
        ),
    ] {
        let changed = src.replace(from, to);
        assert_ne!(changed, src);
        let m = project(&dir, &changed, true, 5, &[1, 2, 3, 4]);
        assert_eq!(m["not_emitted"][0]["verdict"], "violated");
    }
    let missing = src.replace("charges: require refines(all bills, displayed);", "");
    let m = project(&dir, &missing, true, 4, &[1, 2, 3]);
    assert_eq!(m["not_emitted"][0]["verdict"], "uncertified");
    let hidden = src.replace("live(t, old, x)", "live(t, old, x + 1)");
    let m = project(&dir, &hidden, true, 5, &[3, 4]);
    for row in m["not_emitted"].as_array().unwrap() {
        assert_eq!(row["verdict"], "violated");
    }
    fs::remove_dir_all(dir).unwrap();
}

// There are two uses of the same established comparison in opposite
// directions. The intermediate wrappers bring their original proof
// to 65 uses. The recursive calls must keep their own inductions.
fn batched_journal() -> String {
    let pairs = [
        ("ledger", "books"),
        ("live", "checked"),
        ("reconcile", "account"),
        ("actual", "displayed"),
    ]
    .map(|(a, b)| (a.to_owned(), b.to_owned()))
    .to_vec();
    journal_reports(initialized_journal(), pairs, 0..15, false)
}

fn journal_reports(
    mut s: String,
    mut pairs: Vec<(String, String)>,
    layers: std::ops::Range<usize>,
    twice: bool,
) -> String {
    use std::fmt::Write;
    for i in layers {
        let (prev, other) = pairs.last().unwrap();
        for (name, child) in [("record", prev), ("due", other)] {
            let body = match i % 3 {
                0 => {
                    let skip = if i == 12 {
                        format!("{name}8(xs, n)")
                    } else {
                        "xs".to_string()
                    };
                    format!("if n == {i} {{ {skip} }} else {{ {child}(xs, n + 1) }}")
                }
                kind => {
                    let call = if kind == 1 {
                        format!("{child}(t, n + x)")
                    } else {
                        format!("{child}({name}{i}(t, n + x), x)")
                    };
                    format!("match xs.row {{ Entry::End -> xs, Entry::Suspend -> post(n, xs), Entry::Post(x, t) -> {call}, }}")
                }
            };
            writeln!(
                s,
                "fn {name}{i}(xs: Feed, n: Int) -> Feed {{ return {body}; }}"
            )
            .unwrap();
        }
        pairs.push((format!("record{i}"), format!("due{i}")));
    }
    let (a, b) = pairs.last().unwrap();
    writeln!(
        s,
        "fn report(xs: Feed, n: Int) -> Feed {{ return {a}({b}(xs, n), n); }}"
    )
    .unwrap();
    writeln!(
        s,
        "fn expected(xs: Feed, n: Int) -> Feed {{ return {b}({a}(xs, n), n); }}"
    )
    .unwrap();
    pairs.push(("report".to_owned(), "expected".to_owned()));
    if twice {
        s.push_str("fn total(xs: Feed, n: Int) -> Feed { return report(report(xs, n), n); }\n");
        s.push_str(
            "fn estimate(xs: Feed, n: Int) -> Feed { return expected(expected(xs, n), n); }\n",
        );
        pairs.push(("total".to_owned(), "estimate".to_owned()));
    }
    let mut claims = String::new();
    for (i, (a, b)) in pairs.iter().rev().enumerate() {
        writeln!(s, "group g{i} = {{ {a} }};").unwrap();
        writeln!(claims, "    match{i}: require refines(all g{i}, {b});").unwrap();
    }
    format!("{s}claims {{\n{claims}}}\nfn main() {{}}\n")
}

#[test]
fn paired_calls_can_unfold_their_acyclic_wrappers_without_losing_guards() {
    let dir = scratch("m3-batched-journal");
    let src = batched_journal();
    for input in [&src, &reverse_laws(&src)] {
        let proof = check(&dir, input);
        assert!(proof.contains(".eq_def"));
        assert!(proof.contains("Eq.symm (Cut_"));
        audit_clean(&dir, "pkg", "audit", 20);
    }
    for (from, to, kept_from, verdict) in [
        ("record8(xs, n)", "record8(xs, n + 1)", 4, "uncertified"),
        ("n == 12 { record8", "n == 11 { record8", 4, "uncertified"),
        (
            "record13(record14(t, n + x), x)",
            "record13(record14(t, n), x)",
            2,
            "violated",
        ),
        (
            "record14(due14(xs, n), n)",
            "record14(due14(xs, n + 1), n)",
            1,
            "violated",
        ),
        (
            "record14(due14(xs, n), n)",
            "record14(due14(xs, n), n + 1)",
            1,
            "violated",
        ),
    ] {
        let bad = src.replace(from, to);
        assert_ne!(bad, src);
        let m = project(&dir, &bad, true, 20, &(kept_from..20).collect::<Vec<_>>());
        for gap in m["not_emitted"].as_array().unwrap() {
            assert_eq!(gap["verdict"], verdict);
        }
    }
    let missing = src.replace("match1: require refines(all g1, due14);", "");
    let m = project(&dir, &missing, true, 19, &(1..19).collect::<Vec<_>>());
    assert_eq!(m["not_emitted"][0]["verdict"], "uncertified");
    fs::remove_dir_all(dir).unwrap();
}

// At the second report, composing the chains alone takes 65 uses.
// Both folds start with the original input in two argument positions.
// Their declared comparison runs in the opposite direction.
#[test]
fn repeating_a_report_keeps_the_initial_feed_and_charge() {
    let dir = scratch("m3-repeat-report");
    let mut entries = guarded_journal()
        .split_once("fn net(")
        .unwrap()
        .0
        .to_owned();
    entries.push_str(
        r#"fn filter(x: Int, n: Int, rest: Feed) -> Feed {
    return if x == 0 { rest } else { post(n + x, rest) };
}
fn itemized(xs: Feed, old: Feed, n: Int) -> Feed {
    return match xs.row {
        Entry::End -> old,
        Entry::Suspend -> post(n, old),
        Entry::Post(x, t) -> filter(x, n, itemized(t, post(x, old), n + 1)),
    };
}
fn journal(xs: Feed, old: Feed, n: Int) -> Feed {
    return match xs.row {
        Entry::End -> old,
        Entry::Suspend -> post(n, old),
        Entry::Post(x, t) -> if x == 0 { journal(t, post(x, old), n + 1) }
            else { post(n + x, journal(t, post(x, old), n + 1)) },
    };
}
fn record0(xs: Feed, n: Int) -> Feed { return itemized(xs, xs, n); }
fn due0(xs: Feed, n: Int) -> Feed { return journal(xs, xs, n); }
"#,
    );
    let pairs = vec![
        ("journal".to_owned(), "itemized".to_owned()),
        ("record0".to_owned(), "due0".to_owned()),
    ];
    let src = journal_reports(entries, pairs, 1..26, true);
    for input in [&src, &reverse_laws(&src)] {
        let proof = check(&dir, input);
        assert!(proof.contains(".eq_def"));
        audit_clean(&dir, "pkg", "audit", 29);
    }
    let shifted = src.replace("report(report(xs, n), n)", "report(report(xs, n + 1), n)");
    let m = project(&dir, &shifted, true, 29, &(1..29).collect::<Vec<_>>());
    assert_eq!(m["not_emitted"][0]["verdict"], "violated");
    let changed = src.replace("itemized(xs, xs, n)", "itemized(xs, xs, n + 1)");
    project(&dir, &changed, true, 29, &[28]);
    fs::remove_dir_all(dir).unwrap();
}

fn statement_program() -> String {
    let source = guarded_journal();
    let (workers, _) = source.split_once("group batches").unwrap();
    let entries = r#"type Packet { line: Record = Record::Close; }
type Record = enum { Close, Pause, Line(Int, Packet) };
fn save(xs: Feed) -> Packet {
    return match xs.row {
        Entry::End -> Packet { line: Record::Close },
        Entry::Suspend -> Packet { line: Record::Pause },
        Entry::Post(x, t) -> Packet { line: Record::Line(x, save(t)) },
    };
}
fn restore(xs: Packet) -> Feed {
    return match xs.line {
        Record::Close -> Feed { row: Entry::End },
        Record::Pause -> Feed { row: Entry::Suspend },
        Record::Line(x, t) -> post(x, restore(t)),
    };
}
fn prepared(xs: Feed) -> Feed { return restore(save(xs)); }
fn original(xs: Feed) -> Feed { return xs; }
fn charge(xs: Packet, n: Int) -> Feed {
    return reconcile(restore(xs), Feed { row: Entry::End }, n);
}
fn audit(xs: Packet, n: Int) -> Feed {
    return account(restore(xs), Feed { row: Entry::End }, n);
}
fn statement(xs: Feed, n: Int) -> Feed { return charge(save(xs), n); }
fn total(xs: Feed, n: Int) -> Feed { return account(xs, Feed { row: Entry::End }, n); }
group calls = { statement };
group charged = { charge };
group entries = { prepared };
group batches = { ledger };
group routes = { live };
group runs = { reconcile };
claims {
    actualStatement: require refines(all calls, total);
    billed: require refines(all charged, audit);
    whole: require refines(all entries, original);
    integrated: require refines(all runs, account);
    interim: require refines(all routes, checked);
    allEntries: require refines(all batches, books);
}
"#;
    format!("{workers}{entries}fn main() {{}}\n")
}

#[test]
fn a_statement_can_recover_the_original_input_inside_the_proved_result() {
    let dir = scratch("m3-statement");
    let src = statement_program();
    project(&dir, &src, false, 6, &[2]);
    for input in [&src, &reverse_laws(&src)] {
        let proof = check(&dir, input);
        assert!(proof.contains("Eq.trans"));
        audit_clean(&dir, "pkg", "audit", 6);
    }
    for (from, to, kept) in [
        (
            "charge(save(xs), n)",
            "charge(save(xs), n + 1)",
            vec![1, 2, 3, 4, 5],
        ),
        (
            "return account(xs, Feed { row: Entry::End }, n);",
            "return account(xs, Feed { row: Entry::End }, n + 1);",
            vec![1, 2, 3, 4, 5],
        ),
        (
            "post(x, restore(t))",
            "post(x + 1, restore(t))",
            vec![1, 3, 4, 5],
        ),
    ] {
        let changed = src.replace(from, to);
        assert_ne!(src, changed);
        let m = project(&dir, &changed, true, 6, &kept);
        for miss in m["not_emitted"].as_array().unwrap() {
            assert_eq!(miss["verdict"], "violated");
        }
    }
    for supporting in [
        "billed: require refines(all charged, audit);",
        "whole: require refines(all entries, original);",
    ] {
        let m = project(&dir, &src.replace(supporting, ""), true, 5, &[1, 2, 3, 4]);
        assert_eq!(m["not_emitted"][0]["name"], "actualStatement");
        assert_eq!(m["not_emitted"][0]["verdict"], "uncertified");
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_guarded_statement_preserves_every_arm_and_the_original_amount() {
    let dir = scratch("m3-guarded-statement");
    // Keep the recursive reference visible instead of expanding it at xs.
    let src = statement_program()
        .replace(
            "return account(xs, Feed { row: Entry::End }, n);",
            "return account(original(xs), Feed { row: Entry::End }, n);",
        )
        .replace(
            "fn original(xs: Feed) -> Feed { return xs; }",
            r#"fn original(xs: Feed) -> Feed {
    return match xs.row {
        Entry::End -> Feed { row: Entry::End },
        Entry::Suspend -> Feed { row: Entry::Suspend },
        Entry::Post(x, t) -> post(x, original(t)),
    };
}"#,
        )
        .replace(
            "group calls =",
            r#"fn issue(xs: Feed, n: Int) -> Feed {
    return if n == 0 { Feed { row: Entry::Suspend } } else {
        post(n, if n == 1 { xs } else { statement(post(4, xs), n - 1) })
    };
}
fn detail(xs: Feed, n: Int) -> Feed {
    return if n == 1 { xs } else { total(post(4, xs), n - 1) };
}
fn confirm(xs: Feed, n: Int) -> Feed {
    return if n == 0 { Feed { row: Entry::Suspend } } else { post(n, detail(xs, n)) };
}
group sent = { issue };
group calls ="#,
        )
        .replace(
            "    actualStatement:",
            "    issued: require refines(all sent, confirm);\n    actualStatement:",
        );
    for input in [&src, &reverse_laws(&src)] {
        let proof = check(&dir, input);
        assert!(proof.contains("congrArg"));
        audit_clean(&dir, "pkg", "audit", 7);
    }
    for (from, to) in [
        ("statement(post(4, xs)", "statement(post(5, xs)"),
        ("post(n, detail(xs, n))", "post(n + 1, detail(xs, n))"),
        (
            "if n == 1 { xs } else { total",
            "if n == 1 { post(3, xs) } else { total",
        ),
        (
            "if n == 1 { xs } else { total",
            "if n == 2 { xs } else { total",
        ),
        ("total(post(4, xs), n - 1)", "total(post(4, xs), n + 1)"),
    ] {
        let changed = src.replace(from, to);
        assert_ne!(src, changed);
        let m = project(&dir, &changed, true, 7, &[1, 2, 3, 4, 5, 6]);
        assert_eq!(m["not_emitted"][0]["name"], "issued");
        assert_eq!(m["not_emitted"][0]["verdict"], "violated");
    }
    let missing = src.replace("actualStatement: require refines(all calls, total);", "");
    let m = project(&dir, &missing, true, 6, &[1, 2, 3, 4, 5]);
    assert_eq!(m["not_emitted"][0]["verdict"], "uncertified");
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn repeated_word_calculations_preserve_the_actual_argument() {
    let dir = scratch("m3-repeated-rebates");
    let src = guarded_journal();
    let (types, _) = src.split_once("fn net(").unwrap();
    // Each call uses its argument twice. Full expansion exhausts the
    // ordinary normalization budget even though both sides agree.
    let amount = (0..11).fold("x".to_string(), |x, _| format!("rebate({x})"));
    let body = r#"fn rebate(x: Int) -> Int { return (x & 65535) * 3 + ((x >> 16) & 65535); }
fn amount(x: Int) -> Int { return AMOUNT; }
fn billed(xs: Feed, n: Int) -> Feed {
    return match xs.row {
        Entry::End -> post(n, xs),
        Entry::Suspend -> xs,
        Entry::Post(x, t) -> post(amount(x), billed(t, n + amount(x))),
    };
}
fn stated(xs: Feed, n: Int) -> Feed {
    return match xs.row {
        Entry::End -> post(n, xs),
        Entry::Suspend -> xs,
        Entry::Post(x, t) -> Feed { row: Entry::Post(amount(x), stated(t, n + amount(x))) },
    };
}
group plans = { billed };
claims {
    balances: require refines(all plans, stated);
}
"#
    .replace("AMOUNT", &amount);
    let input = format!("{types}{body}fn main() {{}}\n");
    let default = project(&dir, &input, false, 1, &[]);
    assert_eq!(default["not_emitted"][0]["verdict"], "uncertified");
    check(&dir, &input);
    audit_clean(&dir, "pkg", "audit", 1);
    let changed = input.replace("stated(t, n + amount(x))", "stated(t, n + amount(x + 1))");
    let m = project(&dir, &changed, true, 1, &[]);
    assert_eq!(m["not_emitted"][0]["verdict"], "violated");
    fs::remove_dir_all(dir).unwrap();
}
