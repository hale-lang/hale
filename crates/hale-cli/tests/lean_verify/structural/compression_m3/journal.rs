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

fn issued_statement() -> String {
    // Keep the recursive reference visible instead of expanding it at xs.
    statement_program()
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
        )
}

#[test]
fn a_guarded_statement_preserves_every_arm_and_the_original_amount() {
    let dir = scratch("m3-guarded-statement");
    let src = issued_statement();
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

#[test]
fn a_saved_statement_reuses_only_the_proved_guarded_equation() {
    let dir = scratch("m3-saved-statement");
    let src = issued_statement()
        .replace(
            "group sent =",
            r#"fn store(xs: Feed, n: Int) -> Packet { return save(issue(xs, n)); }
fn listed(xs: Feed, n: Int) -> Packet { return save(confirm(xs, n)); }
group records = { store };
group sent ="#,
        )
        .replace(
            "    issued:",
            "    stored: require refines(all records, listed);\n    issued:",
        );
    for input in [&src, &reverse_laws(&src)] {
        check(&dir, input);
        audit_clean(&dir, "pkg", "audit", 8);
    }
    let wrong = src.replace("save(confirm(xs, n))", "save(confirm(xs, n + 1))");
    let m = project(&dir, &wrong, true, 8, &[1, 2, 3, 4, 5, 6, 7]);
    assert_eq!(m["not_emitted"][0]["verdict"], "violated");
    let missing = src.replace("issued: require refines(all sent, confirm);", "");
    let m = project(&dir, &missing, true, 7, &[1, 2, 3, 4, 5, 6]);
    assert_eq!(m["not_emitted"][0]["verdict"], "uncertified");
    let circular = src.replace(
        "actualStatement: require refines(all calls, total);",
        "same: require refines(all sent, issue);",
    );
    let m = project(&dir, &circular, true, 8, &[2, 3, 4, 5, 6, 7]);
    for row in m["not_emitted"].as_array().unwrap() {
        assert_eq!(row["verdict"], "uncertified");
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_constructor_arm_can_use_a_guarded_statement_at_the_actual_charge() {
    let dir = scratch("m3-guarded-record");
    let src = issued_statement()
        .replace(
            "group sent =",
            r#"fn posted(xs: Packet, n: Int) -> Feed {
    return match xs.line {
        Record::Close -> Feed { row: Entry::End },
        Record::Pause -> Feed { row: Entry::Suspend },
        Record::Line(x, t) -> issue(restore(t), n + x),
    };
}
fn recorded(xs: Packet, n: Int) -> Feed {
    return match xs.line {
        Record::Close -> Feed { row: Entry::End },
        Record::Pause -> Feed { row: Entry::Suspend },
        Record::Line(x, t) -> confirm(restore(t), n + x),
    };
}
group messages = { posted };
group sent ="#,
        )
        .replace(
            "    issued:",
            "    statements: require refines(all messages, recorded);\n    issued:",
        );
    for input in [&src, &reverse_laws(&src)] {
        check(&dir, input);
        audit_clean(&dir, "pkg", "audit", 8);
    }
    for (from, to) in [
        ("confirm(restore(t), n + x)", "confirm(restore(t), n - x)"),
        (
            "Record::Pause -> Feed { row: Entry::Suspend },\n        Record::Line(x, t) -> issue",
            "Record::Pause -> Feed { row: Entry::End },\n        Record::Line(x, t) -> issue",
        ),
    ] {
        let changed = src.replace(from, to);
        assert_ne!(src, changed);
        let m = project(&dir, &changed, true, 8, &[1, 2, 3, 4, 5, 6, 7]);
        assert_eq!(m["not_emitted"][0]["verdict"], "violated");
    }
    let missing = src.replace("issued: require refines(all sent, confirm);", "");
    let m = project(&dir, &missing, true, 7, &[1, 2, 3, 4, 5, 6]);
    assert_eq!(m["not_emitted"][0]["verdict"], "uncertified");
    let circular = src.replace(
        "actualStatement: require refines(all calls, total);",
        "reflexive: require refines(all sent, issue);",
    );
    let m = project(&dir, &circular, true, 8, &[2, 3, 4, 5, 6, 7]);
    for row in m["not_emitted"].as_array().unwrap() {
        assert_eq!(row["verdict"], "uncertified");
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_conditional_fee_decision_covers_pause_and_every_remaining_budget() {
    let dir = scratch("m3-charge-guard");
    let body = r#"type Ledger { next: Entry = Entry::Closed; }
type Entry = enum { Closed, Pause, Charge(Int, Ledger) };
type Report { state: Posting = Posting::Declined; }
type Posting = enum { Declined, Accepted(Ledger) };
fn attach(result: Report, amount: Int) -> Report {
    return match result.state {
        Posting::Declined -> Report { state: Posting::Declined },
        Posting::Accepted(t) -> Report {
            state: Posting::Accepted(Ledger { next: Entry::Charge(amount + 4, t) }),
        },
    };
}
fn commit(xs: Ledger, budget: Int) -> Report {
    return match xs.next {
        Entry::Closed -> Report { state: Posting::Accepted(Ledger { next: Entry::Closed }) },
        Entry::Pause -> Report { state: Posting::Declined },
        Entry::Charge(a, t) -> if budget < 2 { Report { state: Posting::Declined } }
        else { attach(commit(t, budget - 2), a) },
    };
}
fn due(xs: Ledger) -> Ledger {
    return match xs.next {
        Entry::Closed -> Ledger { next: Entry::Closed },
        Entry::Pause -> Ledger { next: Entry::Pause },
        Entry::Charge(a, t) -> Ledger { next: Entry::Charge(a + 4, due(t)) },
    };
}
fn rate(xs: Ledger, budget: Int) -> Int {
    return match xs.next {
        Entry::Closed -> 9,
        Entry::Pause -> 2,
        Entry::Charge(a,t) -> if budget < 2 { 0 } else { rate(t, budget - 2) },
    };
}
fn expected(xs: Ledger, budget: Int) -> Report {
    return if rate(xs,budget) == 9 { Report { state: Posting::Accepted(due(xs)) } }
    else { Report { state: Posting::Declined } };
}
group payments = { commit };
claims { charges: require refines(all payments, expected); }
"#;
    let src = format!("{body}fn main() {{}}\n");
    let proof = check(&dir, &src);
    assert!(proof.contains("ite_lift_"));
    audit_clean(&dir, "pkg", "audit", 1);
    for (from, to, verdict) in [
        ("rate(t, budget - 2)", "rate(t, budget - 1)", "uncertified"),
        ("Entry::Pause -> 2", "Entry::Pause -> 9", "violated"),
        ("amount + 4", "amount + 3", "uncertified"),
    ] {
        let other = src.replace(from, to);
        assert_ne!(src, other);
        let m = project(&dir, &other, true, 1, &[]);
        assert_eq!(m["not_emitted"][0]["verdict"], verdict);
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn nested_posting_requires_the_complete_invoice_and_the_exact_charge() {
    let dir = scratch("m3-nested-posting");
    let body = r#"type Events { next: Event = Event::End; }
type Event = enum { End, Pause, Credit(Int, Events) };
type Receipt { row: Result = Result::Empty; }
type Result = enum { Empty, Last(Int), More(Events, Int) };

fn add(xs: Events, x: Int) -> Events { return Events { next: Event::Credit(x, xs) }; }
fn trim(xs: Events) -> Events {
    return match xs.next {
        Event::End -> Events { next: Event::End },
        Event::Pause -> Events { next: Event::Pause },
        Event::Credit(x, t) -> add(trim(t), x + 7),
    };
}
fn adjust(r: Receipt) -> Receipt {
    return match r.row {
        Result::Empty -> Receipt { row: Result::Empty },
        Result::Last(n) -> Receipt { row: Result::Last(n + 7) },
        Result::More(rest,n) -> Receipt { row: Result::More(trim(rest), n + 7) },
    };
}
fn append(r: Receipt, x: Int) -> Receipt {
    return match r.row {
        Result::Empty -> Receipt { row: Result::Last(x) },
        Result::Last(n) -> Receipt { row: Result::More(add(Events { next: Event::End }, x), n) },
        Result::More(t,n) -> Receipt { row: Result::More(add(t,x), n) },
    };
}
fn collect(xs: Events) -> Receipt {
    return match xs.next {
        Event::End -> Receipt { row: Result::Empty },
        Event::Pause -> Receipt { row: Result::Empty },
        Event::Credit(x,t) -> append(collect(t),x),
    };
}
fn posted(xs: Events, skip: Int) -> Receipt {
    return match xs.next {
        Event::End -> Receipt { row: Result::Empty },
        Event::Pause -> Receipt { row: Result::Empty },
        Event::Credit(x,t) -> if skip == 0 {collect(t)} else {posted(t,skip-1)},
    };
}
fn both(r: Receipt, x: Int) -> Receipt { return append(adjust(r), x + 7); }
fn revised(r: Receipt, x: Int) -> Receipt { return adjust(append(r, x)); }
fn received(xs: Events) -> Receipt { return collect(trim(xs)); }
fn revisedBatch(xs: Events) -> Receipt { return adjust(collect(xs)); }
fn sent(xs: Events, k:Int) -> Receipt { return posted(trim(xs),k); }
fn expected(xs: Events, k:Int) -> Receipt { return adjust(posted(xs,k)); }
group records = { both };
group batches = { received };
group entries = { sent };
claims {
    delivery: require refines(all entries, expected);
    invoice: require refines(all batches, revisedBatch);
    amount: require refines(all records, revised);
}
"#;
    let src = format!("{body}fn main() {{}}\n");
    for input in [&src, &reverse_laws(&src)] {
        check(&dir, input);
        audit_clean(&dir, "pkg", "audit", 3);
    }
    let rate = src.replace("append(adjust(r), x + 7)", "append(adjust(r), x + 8)");
    let m = project(&dir, &rate, true, 3, &[]);
    assert_eq!(m["not_emitted"][0]["name"], "delivery");
    assert_eq!(m["not_emitted"][0]["verdict"], "uncertified");
    assert_eq!(m["not_emitted"][1]["verdict"], "uncertified");
    assert_eq!(m["not_emitted"][2]["verdict"], "violated");
    let changed = src.replace("adjust(posted(xs,k))", "adjust(posted(xs,k+1))");
    let m = project(&dir, &changed, true, 3, &[1, 2]);
    assert_eq!(m["not_emitted"][0]["verdict"], "violated");
    let missing = src.replace("invoice: require refines(all batches, revisedBatch);", "");
    let m = project(&dir, &missing, true, 2, &[1]);
    assert_eq!(m["not_emitted"][0]["verdict"], "uncertified");
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_guarded_page_limit_uses_only_the_actual_quota_slot() {
    let dir = scratch("m3-page-quota");
    let body = r#"type Pages { item: Row = Row::End; }
type Row = enum { End, Locked, Page(Int, Pages) };

fn page(w: Int, rest: Pages) -> Pages { return Pages { item: Row::Page(w, rest) }; }
fn read(xs: Pages, available: Int) -> Pages {
    return match xs.item {
        Row::End -> Pages { item: Row::End },
        Row::Locked -> Pages { item: Row::Locked },
        Row::Page(w, t) -> if available == 0 { Pages { item: Row::Locked } }
            else { page(w & 255, read(t, available - 1)) },
    };
}
fn allowed(xs: Pages, key: Int, quota: Int) -> Pages {
    return if key == 0 { Pages { item: Row::Locked } } else { read(xs, quota) };
}
fn denied(xs: Pages, key: Int, quota: Int) -> Pages {
    return if key == 0 { read(xs, quota) } else { Pages { item: Row::Locked } };
}
fn publicView(xs: Pages, key: Int, quota: Int) -> Pages { return allowed(xs, key, quota); }
fn privateView(xs: Pages, key: Int, quota: Int) -> Pages { return denied(xs, key, quota); }
group known = { publicView };
group unknown = { privateView };
claims {
    permitted: require refines(all known, allowed);
    blocked: require refines(all unknown, denied);
}
"#;
    let src = format!("{body}fn main() {{}}\n");
    for (input, slot) in [
        (src.clone(), 2),
        (src.replace("read(xs, quota)", "read(xs, key)"), 1),
    ] {
        let proof = check(&dir, &input);
        let m: serde_json::Value =
            serde_json::from_slice(&fs::read(dir.join("pkg/MANIFEST.json")).unwrap()).unwrap();
        let bounds = m["sequence_bounds"].as_array().unwrap();
        assert_eq!(bounds.len(), 2);
        for (i, b) in bounds.iter().enumerate() {
            assert_eq!(b["ordinal"], i);
            assert_eq!(b["argument"], slot);
            assert!(b["word_fit"].is_object());
            assert!(proof.contains(b["theorem"].as_str().unwrap()));
        }
        audit_clean(&dir, "pkg", "audit", 2);
    }
    // Both implementations still agree, but the original word no
    // longer limits the result. Retain both equalities.
    let (worker, entries) = src.split_once("fn allowed").unwrap();
    let emits = entries.replace("{ Pages { item: Row::Locked } }", "{ page(0, xs) }");
    for changed in [
        src.replace("read(xs, quota)", "read(xs, quota + 1)"),
        format!("{worker}fn allowed{emits}"),
    ] {
        assert_ne!(src, changed);
        let m = project(&dir, &changed, true, 2, &[0, 1]);
        assert!(m
            .get("sequence_bounds")
            .is_none_or(|rows| rows.as_array().unwrap().is_empty()));
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_matched_page_limit_follows_the_actual_word_through_the_caller() {
    let dir = scratch("m3-matched-pages");
    let src = r#"type Pages { item: Row = Row::End; }
type Row = enum { End, Locked, Page(Int, Pages) };

type Request { access: Access = Access::Closed; }
type Access = enum { Closed, Open(Pages, Int), Missing(Int) };

fn read(xs: Pages, n: Int) -> Pages {
    return match xs.item {
        Row::End -> Pages { item: Row::End },
        Row::Locked -> Pages { item: Row::Locked },
        Row::Page(x, t) -> if n == 0 { Pages { item: Row::Locked } }
            else { Pages { item: Row::Page(x & 255, read(t, n - 1)) } },
    };
}
fn visible(r: Request, xs: Pages) -> Pages {
    return match r.access {
        Access::Closed -> Pages { item: Row::Locked },
        Access::Open(p, charge) -> xs,
        Access::Missing(k) -> Pages { item: Row::End },
    };
}
fn filtered(xs: Pages, n: Int, r: Request) -> Pages { return visible(r, read(xs, n)); }
fn pages(r: Request, quota: Int) -> Pages {
    return match r.access {
        Access::Closed -> Pages { item: Row::Locked },
        Access::Open(p, charge) -> filtered(p, quota, r),
        Access::Missing(k) -> Pages { item: Row::End },
    };
}
fn copy(r: Request, quota: Int) -> Pages { return pages(r, quota); }
fn browse(r: Request, key: Int, allowance: Int) -> Pages { return pages(r, allowance); }
fn search(r: Request, key: Int, allowance: Int) -> Pages { return copy(r, allowance); }
group requests = { copy };
group readers = { search };
claims {
    copied: require refines(all requests, pages);
    results: require refines(all readers, browse);
}
fn main() {}
"#;
    for (input, slot) in [
        (src.to_string(), 2),
        (src.replace("r, allowance)", "r, key)"), 1),
        (src.replace("filtered(p, quota, r)", "read(p, quota)"), 2),
    ] {
        let lean = check(&dir, &input);
        let m: serde_json::Value =
            serde_json::from_slice(&fs::read(dir.join("pkg/MANIFEST.json")).unwrap()).unwrap();
        let bounds = m["sequence_bounds"].as_array().unwrap();
        assert_eq!(bounds.len(), 2);
        for (i, argument) in [1, slot].into_iter().enumerate() {
            assert_eq!(bounds[i]["ordinal"], i);
            assert_eq!(bounds[i]["argument"], argument);
            assert!(lean.contains(bounds[i]["theorem"].as_str().unwrap()));
        }
        if input == src {
            assert!(lean.contains("refine Nat.le_trans (shorter0"));
            audit_clean(&dir, "pkg", "audit", 2);
        }
    }
    // Changing the caller leaves the match itself bounded. Its new
    // allowance may be larger than either of the public words.
    let changed = src.replace("r, allowance)", "r, allowance + 1)");
    let m = project(&dir, &changed, true, 2, &[0, 1]);
    let remaining = m["sequence_bounds"].as_array().unwrap();
    assert_eq!(remaining.len(), 1);
    assert_eq!(remaining[0]["ordinal"], 0);
    // Both sides still agree. A stored word, a changed allowance or
    // an extra emitted page prevents both quota inferences.
    for changed in [
        src.replace("filtered(p, quota, r)", "filtered(p, charge, r)"),
        src.replace("filtered(p, quota, r)", "filtered(p, quota + 1, r)"),
        src.replace(
            "Access::Missing(k) -> Pages { item: Row::End },",
            "Access::Missing(k) -> Pages { item: Row::Page(k, Pages { item: Row::End }) },",
        ),
    ] {
        assert_ne!(src, changed);
        let m = project(&dir, &changed, true, 2, &[0, 1]);
        assert!(m
            .get("sequence_bounds")
            .is_none_or(|rows| rows.as_array().unwrap().is_empty()));
    }
    fs::remove_dir_all(dir).unwrap();
}

// Neither caller names the other's input constructor or helper. Check
// the same actual posting under both orientations of the reader law.
#[test]
fn forwarding_keeps_the_account_balance_and_opening_posting() {
    let dir = scratch("m3-posted-opening");
    let journal = guarded_journal();
    let (workers, _) = journal.split_once("group batches").unwrap();
    let callers = r#"fn opening(xs: Feed, held: Int) -> Feed { return post(held + 1, xs); }
fn apply(xs: Feed, base: Feed, units: Int, day: Int) -> Feed {
    return reconcile(xs, post(units, base), day);
}
fn scheduled(xs: Feed, old: Feed, day: Int, held: Int) -> Feed {
    return apply(xs, old, held + 1, day);
}
fn manual(xs: Feed, old: Feed, day: Int, held: Int) -> Feed {
    return account(xs, opening(old, held), day);
}
group automated = { scheduled };
group invoices = { manual };
group batches = { ledger };
group routes = { live };
group runs = { reconcile };
claims {
    settled: require refines(all invoices, scheduled);
    back: require refines(all automated, manual);
    integrated: require refines(all runs, account);
    interim: require refines(all routes, checked);
    allEntries: require refines(all batches, books);
}
"#;
    let src = format!("{workers}{callers}fn main() {{}}\n");
    for input in [&src, &reverse_laws(&src)] {
        let proof = check(&dir, input);
        assert!(proof.contains("Aligned_"));
        audit_clean(&dir, "pkg", "audit", 5);
    }
    for (arg, replacement) in [
        ("held + 1, day", "day, held + 1"),
        ("opening(old, held)", "opening(old, held + 2)"),
    ] {
        let changed = src.replace(arg, replacement);
        assert_ne!(changed, src);
        let m = project(&dir, &changed, true, 5, &[2, 3, 4]);
        for row in m["not_emitted"].as_array().unwrap() {
            assert_eq!(row["verdict"], "violated");
        }
    }
    // The two orientations are mutually dependent without the
    // underlying equation. Neither declaration can certify the other.
    let missing = src.replace("integrated: require refines(all runs, account);", "");
    let m = project(&dir, &missing, true, 4, &[2, 3]);
    for row in m["not_emitted"].as_array().unwrap() {
        assert_eq!(row["verdict"], "uncertified");
    }
    fs::remove_dir_all(dir).unwrap();
}

// The producer swaps two fields of the same type for credits.
// Each consumer arm uses a different fact and a different charge.
#[test]
fn invoices_preserve_the_selected_accounts_and_both_charges() {
    let dir = scratch("m3-invoice");
    let src = guarded_journal();
    let (workers, _) = src.split_once("group batches").unwrap();
    let callers = r#"type Invoice { mode: Route = Route::Unassigned; }
type Route = enum { Unassigned, Credit(Feed, Feed), Settlement(Feed, Feed) };

fn refund(xs: Feed, old: Feed) -> Invoice {
    return Invoice { mode: Route::Credit(old, xs) };
}
fn route(xs: Feed, old: Feed, price: Int) -> Invoice {
    return if price < 0 { refund(xs, old) }
    else { Invoice { mode: Route::Settlement(xs, old) } };
}
fn expectedRoute(xs: Feed, old: Feed, price: Int) -> Invoice {
    return if price < 0 { Invoice { mode: Route::Credit(old, xs) } }
    else { Invoice { mode: Route::Settlement(xs, old) } };
}
fn charge(r: Invoice, n: Int, fee: Int) -> Feed {
    return match r.mode {
        Route::Unassigned -> Feed { row: Entry::Suspend },
        Route::Credit(t, s) -> ledger(s, t, n - fee),
        Route::Settlement(s, t) -> reconcile(s, t, n + fee),
    };
}
fn invoice(xs: Feed, old: Feed, n: Int, fee: Int) -> Feed {
    return charge(route(xs, old, fee), n, fee);
}
fn balance(xs: Feed, old: Feed, n: Int, fee: Int) -> Feed {
    return if fee < 0 { books(xs, old, n - fee) } else { account(xs, old, n + fee) };
}
group invoices = { invoice };
group orders = { route };
group batches = { ledger };
group routes = { live };
group runs = { reconcile };
claims {
    amount: require refines(all invoices, balance);
    destination: require refines(all orders, expectedRoute);
    integrated: require refines(all runs, account);
    interim: require refines(all routes, checked);
    allEntries: require refines(all batches, books);
}
"#;
    let src = format!("{workers}{callers}fn main() {{}}\n");
    let default = project(&dir, &src, false, 5, &[1]);
    assert_eq!(default["not_emitted"][0]["verdict"], "uncertified");
    for input in [&src, &reverse_laws(&src)] {
        let proof = check(&dir, input);
        assert!(proof.contains("apply_ite "));
        audit_clean(&dir, "pkg", "audit", 5);
        // Change only the condition used by apply_ite. Even with both
        // genuine arm proofs Lean must reject this composition.
        if input == &src {
            if let Some(lake) = super::lake() {
                let (prefix, call) = proof.split_once("apply_ite ").unwrap();
                let changed = call.replacen(".toInt < ", ".toInt ≤ ", 1);
                assert_ne!(call, changed);
                let altered = format!("{prefix}apply_ite {changed}");
                fs::write(dir.join("Altered.lean"), altered).unwrap();
                let result = super::Command::new(lake)
                    .current_dir(dir.join("pkg"))
                    .args(["env", "lean", "../Altered.lean"])
                    .output()
                    .unwrap();
                assert!(!result.status.success(), "mismatched guard replayed");
                assert!(
                    String::from_utf8_lossy(&result.stdout).contains("type mismatch"),
                    "{result:?}"
                );
            }
        }
    }
    for (from, to, verdict) in [
        ("fee < 0", "fee <= 0", "violated"),
        ("n - fee)", "n + fee)", "violated"),
        (
            "account(xs, old, n + fee)",
            "account(old, xs, n + fee)",
            "violated",
        ),
        (
            "route(xs, old, fee), n, fee",
            "route(xs, old, n), fee, n",
            "uncertified",
        ),
    ] {
        let changed = src.replacen(from, to, 1);
        assert_ne!(src, changed);
        let m = project(&dir, &changed, true, 5, &[1, 2, 3, 4]);
        assert_eq!(m["not_emitted"][0]["verdict"], verdict);
    }
    for dependency in [
        "destination: require refines(all orders, expectedRoute);",
        "integrated: require refines(all runs, account);",
    ] {
        let m = project(&dir, &src.replace(dependency, ""), true, 4, &[1, 2, 3]);
        assert_eq!(m["not_emitted"][0]["verdict"], "uncertified");
    }
    // Without the settlement comparison, adding the reverse goal
    // must not let either orientation justify the other.
    let cycle = src
        .replace(
            "group invoices =",
            "group finalAccounts = { balance };\ngroup invoices =",
        )
        .replace(
            "integrated: require refines(all runs, account);",
            "back: require refines(all finalAccounts, invoice);",
        );
    let m = project(&dir, &cycle, true, 5, &[1, 3, 4]);
    for row in m["not_emitted"].as_array().unwrap() {
        assert_eq!(row["verdict"], "uncertified");
    }
    fs::remove_dir_all(dir).unwrap();
}

// The caller has five inputs. On approval it invokes a three-argument
// worker on a new pending entry and an incremented line number. The two
// workers meet only through their common result, in opposite directions.
fn reviewed_entries() -> String {
    let (workers, rest) = super::GROUPED_JOURNAL.split_once("group batches").unwrap();
    let (_, rest) = rest.split_once("fn posted").unwrap();
    let (statements, _) = rest.split_once("group statements").unwrap();
    let callers = r#"fn audit(xs: Feed, old: Feed, n: Int, index: Int, prior: Int) -> Feed {
    return match xs.row {
        Entry::End -> post(n, old),
        Entry::Suspend -> old,
        Entry::Post(x, t) -> if index == 5 {
            audit(t, old, n, 9, x)
        } else { audit(t, post(prior - x, old), n + 1, 5, 0) },
    };
}
fn rolled(xs: Feed, old: Feed, n: Int) -> Feed { return audit(xs, old, n, 5, 0); }

type Review { state: Ruling = Ruling::Empty; }
type Ruling = enum { Empty, Hold(Feed), Ready(Feed, Feed, Int) };
fn cleared(xs: Feed, last: Feed, line: Int) -> Review {
    return Review { state: Ruling::Ready(xs, last, line) };
}
fn prepare(xs: Feed, old: Feed, n: Int, a: Int, b: Int) -> Review {
    return if n < 0 { Review { state: Ruling::Hold(old) } }
    else { cleared(xs, post(a - b, old), n + 1) };
}
fn assigned(xs: Feed, old: Feed, n: Int, a: Int, b: Int) -> Review {
    return if n < 0 { Review { state: Ruling::Hold(old) } }
    else { Review { state: Ruling::Ready(xs, post(a - b, old), n + 1) } };
}
fn settle(r: Review) -> Feed {
    return match r.state {
        Ruling::Empty -> Feed { row: Entry::Suspend },
        Ruling::Hold(prior) -> prior,
        Ruling::Ready(xs, last, line) -> rolled(xs, last, line),
    };
}
fn applyBatch(xs: Feed, old: Feed, n: Int, a: Int, b: Int) -> Feed {
    return settle(prepare(xs, old, n, a, b));
}
fn total(xs: Feed, old: Feed, n: Int, a: Int, b: Int) -> Feed {
    return if n < 0 { old } else { received(xs, old, n, a, b) };
}
group statements = { posted };
group batches = { ledger, rolled };
group decisions = { prepare };
group approved = { applyBatch };
claims {
    settlement: require refines(all approved, total);
    authorized: require refines(all decisions, assigned);
    latest: require refines(all statements, received);
    allEntries: require refines(all batches, books);
}
fn main() { }
"#;
    format!("{workers}\nfn posted{statements}{callers}")
}

#[test]
fn approval_preserves_every_operand_when_reusing_a_nested_comparison() {
    let dir = scratch("m3-approval");
    let source = reviewed_entries();
    project(&dir, &source, false, 4, &[1]);
    for src in [&source, &reverse_laws(&source)] {
        let proof = check(&dir, src);
        let (_, chain) = proof.split_once("apply_ite ").unwrap();
        assert!(chain.lines().next().unwrap().contains("Eq.symm"));
        audit_clean(&dir, "pkg", "audit", 4);
    }
    // Change the operands of just one equality in the checked proof.
    // The two endpoints still have the right types, but no longer meet.
    if let Some(lake) = super::lake() {
        let proof = fs::read_to_string(dir.join("pkg/Proofs.lean")).unwrap();
        let (prefix, rest) = proof.split_once("apply_ite ").unwrap();
        let (before, step) = rest.split_once("Eq.symm ").unwrap();
        let changed = step.replacen("x3 - x4", "x4 - x3", 1);
        assert_ne!(step, changed);
        fs::write(
            dir.join("Altered.lean"),
            format!("{prefix}apply_ite {before}Eq.symm {changed}"),
        )
        .unwrap();
        let result = super::Command::new(lake)
            .current_dir(dir.join("pkg"))
            .args(["env", "lean", "../Altered.lean"])
            .output()
            .unwrap();
        assert!(!result.status.success(), "swapped charges replayed");
        assert!(
            String::from_utf8_lossy(&result.stdout).contains("type mismatch"),
            "{result:?}"
        );
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn approval_refuses_a_changed_argument_or_missing_support() {
    let dir = scratch("m3-approval-controls");
    let source = reviewed_entries();
    for (from, to) in [
        ("rolled(xs, last, line)", "rolled(last, xs, line)"),
        ("n, a, b) };", "n, b, a) };"),
        ("rolled(xs, last, line)", "rolled(xs, last, line + 1)"),
        ("return if n < 0 { old }", "return if n <= 0 { old }"),
        ("return if n < 0 { old }", "return if n < 0 { xs }"),
    ] {
        assert_eq!(source.matches(from).count(), 1);
        let m = project(&dir, &source.replace(from, to), true, 4, &[1, 2, 3]);
        assert_eq!(m["not_emitted"][0]["name"], "settlement");
    }
    let broken = source.replace("prior - x", "prior + x");
    project(&dir, &broken, true, 4, &[1, 2]);
    let latest = "latest: require refines(all statements, received);";
    let m = project(&dir, &source.replace(latest, ""), true, 3, &[1, 2]);
    assert_eq!(m["not_emitted"][0]["verdict"], "uncertified");
    let cycle = source
        .replace("claims {", "group totals = { total };\nclaims {")
        .replace(latest, "backward: require refines(all totals, applyBatch);");
    let m = project(&dir, &cycle, true, 4, &[1, 3]);
    assert!(m["not_emitted"]
        .as_array()
        .unwrap()
        .iter()
        .all(|row| row["verdict"] == "uncertified"));
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn approval_counts_inner_and_outer_equations_against_one_pair_limit() {
    let dir = scratch("m3-approval-limit");
    // posted = received, ledger = books and rolled = books take three
    // slots. Every other implementation is also a real peer of books.
    for count in [29, 30] {
        let mut definitions = String::new();
        let mut members = String::from("ledger, rolled");
        for i in 0..count {
            definitions.push_str(&format!(
                "fn extra{i}(xs: Feed, old: Feed, n: Int) -> Feed {{ return books(xs, old, n); }}\n"
            ));
            members.push_str(&format!(", extra{i}"));
        }
        let source = reviewed_entries()
            .replace(
                "group statements",
                &format!("{definitions}group statements"),
            )
            .replace("ledger, rolled", &members);
        for (src, keep) in [(&source, [1, 2, 3]), (&reverse_laws(&source), [0, 1, 2])] {
            if count == 29 {
                project(&dir, src, true, 4, &[0, 1, 2, 3]);
                continue;
            }
            let m = project(&dir, src, true, 4, &keep);
            let open = &m["not_emitted"][0];
            assert_eq!(open["name"], "settlement");
            assert_eq!(open["verdict"], "uncertified");
            let proof = &open["proof"];
            assert_eq!(proof["kind"], "exhausted");
            let budget = &proof["budgets"][0];
            assert_eq!(budget["name"], "closure_pairs");
            assert_eq!(budget["configured"], 32);
            assert_eq!(budget["consumed"], 32);
            assert_eq!(budget["requested"], 33);
        }
    }
    fs::remove_dir_all(dir).unwrap();
}
