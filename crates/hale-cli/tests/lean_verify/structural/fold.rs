//! A case equation must be re-proved before it can be used in a fold.
use super::{check, fs, lake, repo, run, scratch, Command, Path};
use serde_json::{json, Value};

fn project(dir: &Path, src: &str, derive: bool, count: usize, proved: &[usize]) -> Value {
    fs::write(dir.join("main.hl"), src).unwrap();
    let mut args = vec!["verify", "main.hl", "--lean", "pkg"];
    if derive {
        args.push("--lean-derive");
    }
    let (status, out, err) = run(&args, dir);
    assert_eq!(status, i32::from(proved.len() != count), "{out} {err}");
    let m: Value =
        serde_json::from_slice(&fs::read(dir.join("pkg/MANIFEST.json")).unwrap()).unwrap();
    assert_eq!(
        m.get("term_proofs").cloned().unwrap_or(json!([])),
        json!(proved)
    );
    assert_eq!(
        m["not_emitted"].as_array().map_or(0, Vec::len),
        count - proved.len()
    );
    m
}

fn reversed(s: &str) -> String {
    let (head, block) = s.split_once("claims {\n").unwrap();
    let (claims, tail) = block.split_once("}\n").unwrap();
    let rows = claims.lines().rev().collect::<Vec<_>>().join("\n");
    format!("{head}claims {{\n{rows}\n}}\n{tail}")
}

#[test]
fn batch_fold_proves_the_actual_insert_before_reusing_it() {
    let dir = scratch("journal-fold");
    let src = fs::read_to_string(repo().join("tests/lean/verification/journal_fold.hl")).unwrap();
    project(&dir, &src, false, 4, &[2]);
    project(&dir, &reversed(&src), true, 4, &[0, 1, 2, 3]);
    let proof = check(&dir, &src);
    assert_eq!(proof.matches("theorem induction_helper_").count(), 3);
    if let Some(lake) = lake() {
        let row = proof
            .lines()
            .find(|s| s.starts_with("theorem induction_helper_"))
            .unwrap();
        let (before, after) = row.split_once(" = ").unwrap();
        let forged = format!("{before} = {}", after.replacen(" x1 ", " 0 ", 1));
        assert_ne!(row, forged);
        fs::write(dir.join("Changed.lean"), proof.replacen(row, &forged, 1)).unwrap();
        let output = Command::new(lake)
            .current_dir(dir.join("pkg"))
            .args(["env", "lean", "../Changed.lean"])
            .output()
            .unwrap();
        let err = String::from_utf8_lossy(&output.stdout);
        assert!(
            !output.status.success() && err.contains("unsolved goals"),
            "{err}"
        );
    }
    let wrong = src.replace("bill(j, price),", "bill(j, price + 1),");
    assert_ne!(wrong, src);
    project(&dir, &wrong, true, 4, &[0, 1, 2]);
    // Without the independently checked insertion there is no support
    // for the consumers, even if they can refer to each other.
    let missing = src.replace("insert: require refines(all inserts, record);", "");
    let rows = project(&dir, &missing, true, 3, &[]);
    for r in rows["not_emitted"].as_array().unwrap() {
        assert_eq!(r["verdict"], "uncertified");
    }
    let swapped = src.replace("write(n, write(m, t))", "write(m, write(n, t))");
    let rows = project(&dir, &swapped, true, 4, &[]);
    assert_eq!(rows["not_emitted"][2]["verdict"], "violated");
    let shifted = src.replace("charges(commit(xs), rate)", "charges(commit(xs), rate + 1)");
    project(&dir, &shifted, true, 4, &[1, 2]);
    let unrelated = src.replace("close(append(p, n))", "close(append(p, 0))");
    let rows = project(&dir, &unrelated, true, 4, &[]);
    assert_eq!(rows["not_emitted"][0]["verdict"], "uncertified");
    assert_eq!(rows["not_emitted"][2]["verdict"], "violated");
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn distance_writer_checks_every_stage_and_keeps_independent_guarantees() {
    let dir = scratch("distance-writer");
    let base = repo().join("tests/lean/verification");
    let src = fs::read_to_string(base.join("distance_writer.hl")).unwrap();
    fs::create_dir(dir.join("deflate")).unwrap();
    for entry in fs::read_dir(base.join("deflate")).unwrap() {
        let file = entry.unwrap();
        fs::copy(file.path(), dir.join("deflate").join(file.file_name())).unwrap();
    }
    let all = (0..18).collect::<Vec<_>>();
    let retained = |except: &[usize]| {
        all.iter()
            .copied()
            .filter(|i| !except.contains(i))
            .collect::<Vec<_>>()
    };
    project(&dir, &src, false, all.len(), &retained(&[1, 14]));
    let m = project(&dir, &src, true, all.len(), &all);
    let reference = |ordinal: usize| {
        let row = &m["structural_projections"][ordinal];
        assert_eq!(row["ordinal"], ordinal);
        let bound = m["sequence_bounds"]
            .as_array()
            .unwrap()
            .iter()
            .find(|b| b["ordinal"] == ordinal)
            .unwrap();
        assert_eq!(bound["argument"], 1);
        assert_eq!(bound["interpretation"], "unsigned");
        assert_eq!(
            bound["word_fit"]["theorem"],
            format!("c_{ordinal}_capacity_bytes")
        );
        row["functions"]
            .as_array()
            .unwrap()
            .iter()
            .find(|f| f["name"].as_str().unwrap().ends_with("__observed"))
            .unwrap()["index"]
            .as_u64()
            .unwrap()
    };
    assert_eq!(reference(14), reference(17));
    project(&dir, &reversed(&src), true, all.len(), &all);
    for (from, to, missing, violated) in [
        (
            "copies(3, 1,",
            "copies(3, 2,",
            &[3, 4, 11, 12, 13, 14][..],
            3,
        ),
        ("seven(1, bit", "seven(2, bit", &[3, 11, 12, 13, 14][..], 3),
        (
            "Batch::Four(x, t) })",
            "Batch::One(x, t) })",
            &[0, 1, 14][..],
            0,
        ),
        (
            "inflate(compact(xs), n)",
            "inflate(compact(xs), n + 1)",
            &[14][..],
            14,
        ),
    ] {
        let changed = src.replace(from, to);
        assert_ne!(src, changed);
        let m = project(&dir, &changed, true, all.len(), &retained(missing));
        assert!(
            m["not_emitted"]
                .as_array()
                .unwrap()
                .iter()
                .any(|r| r["ordinal"] == violated && r["verdict"] == "violated"),
            "{from}"
        );
    }
    // Moving a single reader's capacity affects only its group.
    // Moving the common observation invalidates both groups, while
    // leaving all intermediate claims intact.
    for (file, from, to, missing) in [
        (
            "envelope.hl",
            "inflate(compress(xs), n)",
            "inflate(compress(xs), n + 1)",
            &[17][..],
        ),
        (
            "fixed.hl",
            "limit(normalized(xs), n);",
            "limit(normalized(xs), n - 1);",
            &[14, 17][..],
        ),
    ] {
        let path = dir.join("deflate").join(file);
        let original = fs::read_to_string(&path).unwrap();
        assert_eq!(original.matches(from).count(), 1);
        fs::write(&path, original.replace(from, to)).unwrap();
        let m = project(&dir, &src, true, all.len(), &retained(missing));
        assert!(m["not_emitted"]
            .as_array()
            .unwrap()
            .iter()
            .all(|r| r["verdict"] == "violated"));
        fs::write(path, original).unwrap();
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn block_handoff_keeps_the_exact_cursor_and_earlier_failure() {
    let dir = scratch("block-handoff");
    let src = format!(
        "{}\n{}",
        super::deflate_library(),
        super::deflate_entry("block_sequence")
    );
    project(&dir, &src, false, 5, &[2, 3, 4]);
    let proof = check(&dir, &src);
    assert_eq!(proof.matches("theorem induction_helper_").count(), 2);
    let (code, out, err) = run(&["run", "--lean-derive", "main.hl"], &dir);
    assert_eq!(code, 0, "{out} {err}");
    project(&dir, &reversed(&src), true, 5, &[0, 1, 2, 3, 4]);
    for (a, b) in [
        ("suffix(one(xs))", "xs"),
        (
            "joinBlocks(one(xs), blocks(t, suffix(one(xs))), 0)",
            "joinBlocks(one(xs), blocks(t, suffix(one(xs))), 1)",
        ),
        ("if finalBit(xs) == 1", "if finalBit(xs) == 0"),
        (
            "refines(all combined, append)",
            "refines(all combined, followed)",
        ),
    ] {
        let changed = src.replacen(a, b, 1);
        assert_ne!(src, changed);
        project(&dir, &changed, true, 5, &[2, 3, 4]);
    }
    // Both readers consult the same suffix extractor and flag.
    // Independent observations are needed to detect these mutations.
    let changed = src.replacen(
        "Action::Boundary(t) -> t,",
        "Action::Boundary(t) -> Tape { node: Bit::End },",
        1,
    );
    project(&dir, &changed, true, 5, &[0, 1, 2, 4]);
    let (before, flag) = src.split_once("fn finalBit(").unwrap();
    let wrong = flag.replacen("Bit::Next(x, t) -> x,", "Bit::Next(x, t) -> 0,", 1);
    assert_ne!(flag, wrong);
    let changed = format!("{before}fn finalBit({wrong}");
    let m = project(&dir, &changed, true, 5, &[0, 1, 2, 3]);
    assert_eq!(m["not_emitted"][0]["verdict"], "violated");
    let changed = src.replacen(
        "if last == 0 { next }",
        "if last == 0 { Plan { node: Action::End } }",
        1,
    );
    let m = project(&dir, &changed, true, 5, &[4]);
    assert_eq!(m["not_emitted"][2]["verdict"], "violated");
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn print_queue_reuses_only_the_independently_checked_report() {
    let dir = scratch("print-queue");
    let src = fs::read_to_string(repo().join("tests/lean/verification/print_queue.hl")).unwrap();
    project(&dir, &src, false, 2, &[1]);
    let proof = check(&dir, &src);
    let (code, out, err) = run(&["run", "--lean-derive", "main.hl"], &dir);
    assert_eq!(code, 0, "{out} {err}");
    project(&dir, &reversed(&src), true, 2, &[0, 1]);
    if let Some(lake) = lake() {
        let helper = proof
            .lines()
            .find(|line| line.starts_with("theorem induction_helper_"))
            .unwrap();
        let bad = helper.replace("(0#64)", "(1#64)");
        assert_ne!(bad, helper);
        fs::write(dir.join("WrongStop.lean"), proof.replacen(helper, &bad, 1)).unwrap();
        let result = Command::new(lake)
            .args(["env", "lean", "../WrongStop.lean"])
            .current_dir(dir.join("pkg"))
            .output()
            .unwrap();
        let log = String::from_utf8_lossy(&result.stdout);
        assert!(!result.status.success() && log.contains("error:"), "{log}");
    }
    for (a, b) in [
        ("if stop == 1", "if stop == 0"),
        ("deliver(p, spool(t), 0)", "deliver(p, spool(t), 1)"),
        (
            "refines(all reports, pages)",
            "refines(all reports, followed)",
        ),
    ] {
        let changed = src.replacen(a, b, 1);
        assert_ne!(changed, src);
        project(&dir, &changed, true, 2, &[1]);
    }
    for (a, b) in [
        (
            "Event::Jam -> Report { node: Event::Jam }",
            "Event::Jam -> rest",
        ),
        (
            "Event::Page(x, deliver(t, rest, stop))",
            "Event::Page(x + 1, deliver(t, rest, stop))",
        ),
    ] {
        let changed = src.replacen(a, b, 1);
        let m = project(&dir, &changed, true, 2, &[]);
        assert_eq!(m["not_emitted"][1]["verdict"], "violated");
    }
    fs::remove_dir_all(dir).unwrap();
}

// The header is concrete but the remaining tape is arbitrary. Unfolding
// each recursive decoder on the tail before comparison exhausts the budget.
#[test]
fn packed_dispatch_keeps_the_exact_continuation_and_short_headers() {
    let dir = scratch("packed-dispatch");
    let src = format!(
        "{}\n{}",
        super::deflate_library(),
        super::deflate_entry("block_choices")
    );
    project(&dir, &src, false, 3, &[1, 2]);
    let proof = check(&dir, &src);
    assert!(proof.contains("theorem guarded_entry_"));
    assert!(proof.contains("theorem route_guarded_entry_"));
    for (old, new) in [
        ("code >> 2", "code >> 1"),
        ("bit(code >> 2, t)", "bit(code >> 2, bit(0, t))"),
        ("(code & 6) == 2", "(code & 6) == 4"),
        (
            "parse(t, 1, 0, 0, 0, 1, 1, code & 1)",
            "parse(t, 1, 0, 0, 0, 1, 1, 0)",
        ),
        (
            "header(t, 3, 0, 8, 30), code",
            "header(t, 3, 0, 8, 31), code",
        ),
        ("(code & 6) == 0", "(code & 1030) == 0"),
    ] {
        let changed = src.replacen(old, new, 1);
        assert_ne!(src, changed);
        project(&dir, &changed, true, 3, &[1, 2]);
    }
    let changed = src.replacen("one(fragment(t))", "one(bit(0, fragment(t)))", 1);
    project(&dir, &changed, true, 3, &[0, 2]);
    let changed = src.replacen("seen >= 7", "seen >= 8", 1);
    project(&dir, &changed, true, 3, &[0, 1]);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn sparse_policy_rechecks_masks_and_every_result_argument() {
    let dir = scratch("report-policy");
    let src = fs::read_to_string(repo().join("tests/lean/verification/report_policy.hl")).unwrap();
    project(&dir, &src, false, 1, &[]);
    let proof = check(&dir, &src);
    assert!(proof.contains("theorem guarded_entry_"));
    if let Some(lake) = lake() {
        // The table only ranges over low bits. Mutating the projection
        // back to the original word must invalidate its certificate.
        let route = proof
            .lines()
            .find(|s| s.starts_with("theorem route_guarded_entry_") && s.contains(">>> (2 : Nat)"))
            .unwrap();
        let forged = route.replacen("(7#64)", "(3#64)", 1);
        assert_ne!(forged, route);
        fs::write(dir.join("LostBit.lean"), proof.replacen(route, &forged, 1)).unwrap();
        let result = Command::new(lake)
            .args(["env", "lean", "../LostBit.lean"])
            .current_dir(dir.join("pkg"))
            .output()
            .unwrap();
        let log = String::from_utf8_lossy(&result.stdout);
        assert!(
            !result.status.success() && log.contains("error:") && !log.contains("timeout"),
            "{log}"
        );
    }
    for (old, new) in [
        ("mode >> 2", "mode >> 1"),
        ("filter(xs, 37)", "filter(xs, 12)"),
        ("(mode & 5) == 4", "(mode & 5) == 5"),
        ("(mode & 1) == 0", "(mode & 3) == 0"),
    ] {
        let changed = src.replacen(old, new, 1);
        assert_ne!(changed, src);
        project(&dir, &changed, true, 1, &[]);
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn fixed_ending_passes_through_nested_copy_builders() {
    let dir = scratch("fixed-ending");
    let src = format!(
        "{}\n{}",
        super::deflate_library(),
        super::deflate_entry("fixed_end")
    );
    project(&dir, &src, false, 1, &[]);
    let proof = check(&dir, &src);
    // The same payload and continuation must cross every builder.
    assert!(proof.matches("private theorem through_").count() >= 3);
    for (old, new) in [
        (
            "Action::Copy(d, joinBlocks(t, next, last))",
            "Action::Copy(d + 1, joinBlocks(t, next, last))",
        ),
        (
            "Action::Literal(x, joinBlocks(t, next, last))",
            "Action::Literal(x, joinBlocks(t, next, 0))",
        ),
        (
            "endBody(parse(t, stage, n, p, len, weight, 1, 0), 1)",
            "endBody(parse(t, stage, n, p, len, weight, 1, 0), 0)",
        ),
        (
            "copies(len, p + x * weight,",
            "copies(len + last, p + x * weight,",
        ),
    ] {
        let changed = src.replacen(old, new, 1);
        assert_ne!(changed, src);
        project(&dir, &changed, true, 1, &[]);
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn batch_footer_rechecks_builders_with_a_leading_tail() {
    let dir = scratch("printed-labels");
    let src = fs::read_to_string(repo().join("tests/lean/verification/labels.hl")).unwrap();
    project(&dir, &src, false, 1, &[]);
    let proof = check(&dir, &src);
    assert_eq!(proof.matches("private theorem through_").count(), 3);
    if let Some(lake) = lake() {
        let law = proof
            .lines()
            .find(|x| x.starts_with("private theorem through_"))
            .unwrap();
        let (left, right) = law.split_once(" = ").unwrap();
        let forged = format!("{left} = {}", right.replacen(" x4)", " x1)", 1));
        assert_ne!(law, forged);
        fs::write(dir.join("WrongBatch.lean"), proof.replacen(law, &forged, 1)).unwrap();
        let output = Command::new(lake)
            .args(["env", "lean", "../WrongBatch.lean"])
            .current_dir(dir.join("pkg"))
            .output()
            .unwrap();
        let err = String::from_utf8_lossy(&output.stdout);
        assert!(
            !output.status.success() && err.contains("unsolved goals"),
            "{err}"
        );
    }
    for (old, new) in [
        ("finish(t, batch), x, place", "finish(t, batch), place, x"),
        (
            "finish(t, batch), x, place",
            "finish(t, batch + 1), x, place",
        ),
        ("Line::Tear(finish(t, batch))", "Line::Tear(t)"),
        ("(mask & place) == 0", "(mask & place) == amount(t)"),
        ("}, x, place) } };", "}, x + amount(t), place) } };"),
        ("== 0 { t }", "== 0 { Sheet { line: Line::Open } }"),
        ("printLabels(xs, n, 0), n", "printLabels(xs, n, 0), n + 1"),
    ] {
        let changed = src.replacen(old, new, 1);
        assert_ne!(changed, src);
        project(&dir, &changed, true, 1, &[]);
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn the_input_spine_suffices_for_all_frame_iterations() {
    let dir = scratch("block-budget");
    let src = format!(
        "{}\n{}",
        super::deflate_library(),
        super::deflate_entry("block_budget")
    );
    project(&dir, &src, false, 1, &[]);
    let proof = check(&dir, &src);
    assert!(proof.contains("theorem sufficient"));
    assert!(proof.contains("have decrease"));
    for (from, to) in [
        ("blocks(t, suffix(one(xs)))", "blocks(t, xs)"),
        (
            "Action::Boundary(t) -> t,",
            "Action::Boundary(t) -> bit(0, bit(0, bit(0, t))),",
        ),
        ("if finalBit(xs) == 1", "if finalBit(xs) == x"),
        (
            "extend(bits(xs), more), bits(xs)",
            "extend(bits(xs), more), more",
        ),
        ("Bit::Next(x, extend(t, more))", "Bit::Next(x, more)"),
        (
            "Bit::End -> Plan { node: Action::Short },\n        Bit::Next(x, t) -> if finalBit",
            "Bit::End -> Plan { node: Action::End },\n        Bit::Next(x, t) -> if finalBit",
        ),
    ] {
        let changed = src.replacen(from, to, 1);
        assert_ne!(src, changed);
        project(&dir, &changed, true, 1, &[]);
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_run_counter_may_skip_inputs_but_cannot_reuse_its_cursor() {
    let dir = scratch("trace-budget");
    let src = fs::read_to_string(repo().join("tests/lean/verification/trace_budget.hl")).unwrap();
    project(&dir, &src, false, 1, &[]);
    let proof = check(&dir, &src);
    assert!(proof.contains("theorem sufficient"));
    if let Some(lake) = lake() {
        // The certificate has to establish the bound on the tail,
        // even though a bound on the entire previous input is easier.
        let line = proof
            .lines()
            .find(|s| s.contains("have decrease :"))
            .unwrap();
        let (left, right) = line.split_once(" ≤ ").unwrap();
        let forged = format!(
            "{left} ≤ Nat.succ ({}) := by",
            right.trim_end_matches(" := by")
        );
        fs::write(dir.join("OldLength.lean"), proof.replacen(line, &forged, 1)).unwrap();
        let output = Command::new(lake)
            .args(["env", "lean", "../OldLength.lean"])
            .current_dir(dir.join("pkg"))
            .output()
            .unwrap();
        let err = String::from_utf8_lossy(&output.stdout);
        assert!(
            !output.status.success() && err.contains("error:") && !err.contains("timeout"),
            "{err}"
        );
    }
    for (from, to) in [
        ("skip(t, v)", "skip(xs, v)"),
        ("transitions(t, rest(xs))", "transitions(t, xs)"),
        (
            "else { xs }",
            "else { Trace { row: Row::Reading(xs, value) } }",
        ),
        ("1 + transitions", "n + transitions"),
        ("plus(xs, spare), xs", "plus(spare, xs), xs"),
        ("if current(xs) == 0 { 0 }", "if current(xs) == 0 { 1 }"),
    ] {
        let changed = src.replacen(from, to, 1);
        assert_ne!(src, changed);
        project(&dir, &changed, true, 1, &[]);
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn replay_counts_auxiliary_equations_even_inside_one_fold() {
    let dir = scratch("fold-work");
    let src = fs::read_to_string(repo().join("tests/lean/verification/trace_budget.hl")).unwrap();
    let wrapped = |count| {
        let mut body = "xs".to_owned();
        let mut helpers = String::new();
        for i in 0..count {
            helpers.push_str(&format!(
                "fn forward{i}(xs: Trace) -> Trace {{ return xs; }}\n"
            ));
            body = format!("forward{i}({body})");
        }
        let changed = src.replacen("else { xs }", &format!("else {{ {body} }}"), 1);
        format!("{changed}\n{helpers}")
    };
    // One comparison, the extension, the empty case, the bound on
    // skip and sixty independently proved non-increasing functions.
    let proof = check(&dir, &wrapped(60));
    assert_eq!(proof.matches("private theorem bound").count(), 61);
    let m = project(&dir, &wrapped(61), true, 1, &[]);
    let refusal = &m["not_emitted"][0];
    assert_eq!(refusal["verdict"], "uncertified");
    assert_eq!(refusal["proof"]["kind"], "exhausted");
    assert!(
        refusal["proof"]["budgets"]
            .as_array()
            .unwrap()
            .contains(&json!({
                "name":"closure_replay_uses","configured":64,"consumed":64,
                "requested":65,"exhausted":true
            })),
        "{refusal}"
    );
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn recursive_outputs_replay_both_the_prefix_and_the_join() {
    let dir = scratch("switch-jobs");
    let src = fs::read_to_string(repo().join("tests/lean/verification/switch_jobs.hl")).unwrap();
    let proof = check(&dir, &src);
    assert!(proof.contains("theorem step_rule"));
    project(&dir, &reversed(&src), true, 3, &[0, 1, 2]);
    // An inner case can change even if the first closed job is unaffected.
    for (old, new, keep) in [
        (
            "mark(36) } else { mark(21)",
            "mark(35) } else { mark(21)",
            &[1][..],
        ),
        ("merge(a, b, 0)", "merge(a, b, 1)", &[2]),
        (
            "merge(read(j), spool(t), 0)",
            "merge(read(j), spool(t), 1)",
            &[1, 2],
        ),
    ] {
        let changed = src.replace(old, new);
        assert_ne!(src, changed);
        project(&dir, &changed, true, 3, keep);
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn retained_heads_do_not_chain_into_a_looping_simp_set() {
    let dir = scratch("fold-peel");
    // The two true equations would let simp grow the argument forever:
    // adjust(add(double(x))) -> adjust(batch(x))
    //                        -> adjust(add(double(duplicate(x)))) -> ...
    // One ordered pass finishes, so checking just that pass is insufficient.
    let src = r#"type Log { row: Row = Row::End; }
type Row = enum { End, More(Int, Log) };
type Input { item: Request = Request::Empty; }
type Request = enum { Empty, Edit(Log), Inspect(Log), Next(Input) };
fn line(x: Int, xs: Log) -> Log { return Log { row: Row::More(x, xs) }; }
fn duplicate(xs: Log) -> Log {
    return match xs.row {
        Row::End -> Log { row: Row::End },
        Row::More(x, t) -> line(x, duplicate(t)),
    };
}
fn add(xs: Log) -> Log {
    return match xs.row {
        Row::End -> Log { row: Row::End },
        Row::More(x, t) -> line(x + 1, add(t)),
    };
}
fn double(xs: Log) -> Log {
    return match xs.row {
        Row::End -> Log { row: Row::End },
        Row::More(x, t) -> line(x * 2, double(t)),
    };
}
fn adjust(xs: Log) -> Log {
    return match xs.row {
        Row::End -> Log { row: Row::End },
        Row::More(x, t) -> line(x - 3, adjust(t)),
    };
}
fn batch(xs: Log) -> Log {
    return match xs.row {
        Row::End -> Log { row: Row::End },
        Row::More(x, t) -> line(x * 2 + 1, batch(t)),
    };
}
fn applyBoth(xs: Log) -> Log { return adjust(add(double(xs))); }
fn joined(xs: Log) -> Log { return adjust(batch(xs)); }
fn original(xs: Log) -> Log { return add(double(duplicate(xs))); }
fn handle(r: Input) -> Log {
    return match r.item {
        Request::Empty -> Log { row: Row::End },
        Request::Edit(xs) -> applyBoth(xs),
        Request::Inspect(xs) -> batch(xs),
        Request::Next(t) -> handle(t),
    };
}
fn report(r: Input) -> Log {
    return match r.item {
        Request::Empty -> Log { row: Row::End },
        Request::Edit(xs) -> joined(xs),
        Request::Inspect(xs) -> original(xs),
        Request::Next(t) -> report(t),
    };
}
group edits = { applyBoth };
group merged = { batch };
group jobs = { handle };
claims {
    edited: require refines(all edits, joined);
    originalView: require refines(all merged, original);
    result: require refines(all jobs, report);
}
fn main() {}
"#;
    for recursive in [false, true] {
        let src = if recursive {
            src.to_owned()
        } else {
            src.replace(", Next(Input)", "")
                .replace("        Request::Next(t) -> handle(t),\n", "")
                .replace("        Request::Next(t) -> report(t),\n", "")
        };
        for input in [&src, &reversed(&src)] {
            // With both calls intact, the two equations are about disjoint
            // heads. Replay them without unfolding joined or original.
            let proof = check(&dir, input);
            assert_eq!(proof.matches("namespace Aligned_").count(), 2);
            assert_eq!(proof.matches("theorem step_rule").count(), 2);

            let helper_rows: &[usize] = if input == &src { &[0, 1] } else { &[1, 2] };
            let wrong = input.replace(
                "Request::Inspect(xs) -> original(xs)",
                "Request::Inspect(xs) -> original(line(7, xs))",
            );
            let m = project(&dir, &wrong, true, 3, helper_rows);
            assert_eq!(m["not_emitted"][0]["name"], "result");
            assert_eq!(m["not_emitted"][0]["verdict"], "violated");

            // Inline just the body of joined at the call site. The named
            // equations no longer align, leaving the same looping rewrite
            // set described above. Both helpers must still replay.
            let exposed = input.replace(
                "Request::Edit(xs) -> joined(xs)",
                "Request::Edit(xs) -> adjust(batch(xs))",
            );
            let m = project(&dir, &exposed, true, 3, helper_rows);
            assert_eq!(m["not_emitted"][0]["name"], "result");
            assert_eq!(m["not_emitted"][0]["verdict"], "uncertified");
            let proof = fs::read_to_string(dir.join("pkg/Proofs.lean")).unwrap();
            assert!(!proof.contains("theorem step_rule"));
        }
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
            assert_eq!(code, 1, "{out} {err}");
            assert!(
                format!("{out} {err}").contains("Lean checked 2 theorem(s)"),
                "{out} {err}"
            );
        }
        // Keeping the head while peeling just one argument is still safe alone.
        let single = src.replace(
            "Request::Inspect(xs) -> original(xs)",
            "Request::Inspect(xs) -> batch(xs)",
        );
        let proof = check(&dir, &single);
        assert_eq!(proof.matches("theorem step_rule").count(), 1);

        // Both replacements now eliminate their own heads. Only the
        // nonrecursive input may use the exposed intermediate call.
        let chain = src
            .replace("x - 3, adjust(t)", "x, adjust(t)")
            .replace("return adjust(batch(xs));", "return batch(xs);")
            .replace(
                "Request::Edit(xs) -> joined(xs)",
                "Request::Edit(xs) -> original(xs)",
            );
        if recursive {
            let m = project(&dir, &chain, true, 3, &[0, 1]);
            assert_eq!(m["not_emitted"][0]["name"], "result");
        } else {
            let proof = check(&dir, &chain);
            assert_eq!(proof.matches("theorem step_rule").count(), 2);
        }
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn recursive_case_rules_require_disjoint_calls_even_on_self_edges() {
    let dir = scratch("fold-disjoint");
    let src = r#"type Log { row: Row = Row::End; }
type Row = enum { End, More(Int, Log) };
type Input { item: Request = Request::Empty; }
type Request = enum { Empty, Edit(Log), Inspect(Log), Next(Input) };
fn line(x: Int, xs: Log) -> Log { return Log { row: Row::More(x, xs) }; }
fn combine(xs: Log, mode: Int) -> Log {
    return match xs.row {
        Row::End -> Log { row: Row::End },
        Row::More(x, t) -> line(x + 1, combine(t, mode)),
    };
}
fn legacy(xs: Log) -> Log {
    return match xs.row {
        Row::End -> Log { row: Row::End },
        Row::More(x, t) -> line(x + 1, combine(t, 1)),
    };
}
fn revised(xs: Log) -> Log {
    return match xs.row {
        Row::End -> Log { row: Row::End },
        Row::More(x, t) -> line(x + 1, combine(t, 1)),
    };
}
fn updated(xs: Log) -> Log {
    return match xs.row {
        Row::End -> Log { row: Row::End },
        Row::More(x, t) -> line(x + 1, updated(t)),
    };
}
fn before(xs: Log) -> Log { return combine(xs, 0); }
fn handle(r: Input) -> Log {
    return match r.item {
        Request::Empty -> Log { row: Row::End },
        Request::Edit(xs) -> legacy(xs),
        Request::Inspect(xs) -> combine(xs, 0),
        Request::Next(t) -> handle(t),
    };
}
fn report(r: Input) -> Log {
    return match r.item {
        Request::Empty -> Log { row: Row::End },
        Request::Edit(xs) -> revised(xs),
        Request::Inspect(xs) -> updated(xs),
        Request::Next(t) -> report(t),
    };
}
group edits = { legacy };
group merged = { before };
group jobs = { handle };
claims {
    edited: require refines(all edits, revised);
    originalView: require refines(all merged, updated);
    result: require refines(all jobs, report);
}
fn main() {}
"#;
    // The first rule can only reach combine(_, 1). The second rule
    // requires combine(_, 0) and applies at a separate original site.
    let proof = check(&dir, src);
    assert_eq!(proof.matches("theorem step_rule").count(), 2);
    for (from, to) in [
        ("combine(t, 1)", "combine(t, 0)"),
        ("combine(t, 1)", "combine(t, x)"),
        ("combine(t, mode)", "combine(t, 0)"),
    ] {
        let changed = src.replace(from, to);
        assert_ne!(changed, src);
        let m = project(&dir, &changed, true, 3, &[0, 1]);
        assert_eq!(m["not_emitted"][0]["name"], "result");
        assert_eq!(m["not_emitted"][0]["verdict"], "uncertified");
    }
    fs::remove_dir_all(dir).unwrap();
}
