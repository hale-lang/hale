//! Simultaneous induction over positions reached by an initialized traversal.
use super::{
    audit_clean, check, copy_deflate, fs, project, repo, reverse_laws, run, scratch, Path,
};

pub(super) fn source(dir: &Path) -> String {
    copy_deflate(dir);
    let base = repo().join("tests/lean/verification");
    for module in ["zlib.hl", "scalar_roundtrip.hl"] {
        fs::copy(base.join(module), dir.join(module)).unwrap();
    }
    fs::read_to_string(base.join("octet_writer.hl")).unwrap()
}

fn writer(src: &str) -> String {
    // Check just the raw bytes and the frame in the mutation matrix.
    let body = src.split_once("fn plain(").unwrap().0;
    let start = body.find("import \"./deflate\"").unwrap();
    format!("{}fn main() {{}}\n", &body[start..])
}

#[test]
fn direct_octets_replay_the_exact_payload_and_frame() {
    let dir = scratch("m3-packed-frame");
    let src = writer(&source(&dir));
    project(&dir, &src, false, 2, &[]);
    let proof = check(&dir, &reverse_laws(&src));
    assert!(proof.contains("theorem states_"));
    // Frame comes first in this order, so the first set of word
    // lemmas lives in a nested proof namespace. Both inductions
    // remain present when the raw comparison reuses the word facts.
    assert_eq!(proof.matches("theorem states_").count(), 2);
    assert_eq!(
        proof
            .lines()
            .filter(|line| line.starts_with("theorem route_states_") && line.contains("_0 ("))
            .count(),
        1
    );
    audit_clean(&dir, "pkg", "audit", 2);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn direct_octets_preserve_both_bounded_round_trips() {
    let dir = scratch("m3-packed-round-trips");
    let src = source(&dir);
    let m = project(&dir, &src, true, 25, &(0..25).collect::<Vec<_>>());
    assert_eq!(m["theorems"][4]["name"], "roundtrip");
    let (code, out, err) = run(&["run", "--lean-derive", "main.hl"], &dir);
    assert_eq!(code, 0, "{out} {err}");
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn direct_octets_refuse_wrong_bits_spills_final_cells_and_checksums() {
    let dir = scratch("m3-packed-mutations");
    let src = writer(&source(&dir));
    for (from, to, kept, outcome) in [
        ("emit(xs, 3, 3)", "emit(xs, 3, 2)", vec![], "violated"),
        ("85) << 1", "85) << 2", vec![], "violated"),
        ("n == 4 { x >> 4", "n == 4 { x >> 3", vec![], "violated"),
        ("emit(t, 0, 0)", "emit(t, 0, 1)", vec![], "uncertified"),
        ("n < 2 {", "n < 3 {", vec![], "uncertified"),
        ("adler(xs, 1, 0)", "adler(xs, 0, 0)", vec![0], "violated"),
    ] {
        let changed = src.replace(from, to);
        assert_ne!(src, changed);
        let m = project(&dir, &changed, true, 2, &kept);
        for row in m["not_emitted"].as_array().unwrap() {
            assert_eq!(row["verdict"], outcome);
        }
    }
    fs::remove_dir_all(dir).unwrap();
}

// A running total carries over between reports. The batch size is a
// property of the traversal, independent of the number of orders.
fn statements(last: usize) -> String {
    let definitions = r#"type Orders { node: Line = Line::End; }
type Line = enum { End, Add(Int, Orders) };
type Report { node: Row = Row::End; }
type Row = enum { End, Due(Int, Report) };

fn cost(xs: Orders) -> Orders {
    return match xs.node {
        Line::End -> Orders { node: Line::End },
        Line::Add(v, t) -> Orders { node: Line::Add(v + 7, cost(t)) },
    };
}

fn settle(xs: Orders, sum: Int, count: Int) -> Report {
    return match xs.node {
        Line::End -> if count == 0 { Report { node: Row::End } }
        else { Report { node: Row::Due(sum, Report { node: Row::End }) } },
        Line::Add(v, t) -> if count == 2 {
            Report { node: Row::Due(sum + v, settle(t, sum + v, 0)) }
        } else { settle(t, sum + v, count + 1) },
    };
}

fn bill(xs: Orders, sum: Int, count: Int) -> Report {
    return match xs.node {
        Line::End -> if count < 1 { Report { node: Row::End } }
        else { Report { node: Row::Due(sum, Report { node: Row::End }) } },
        Line::Add(v, t) -> if count < 2 { bill(t, sum + (v + 7), count + 1) }
        else { Report { node: Row::Due(sum + (v + 7), bill(t, sum + (v + 7), 0)) } },
    };
}

fn reference(xs: Orders) -> Report { return settle(cost(xs), 0, 0); }
fn grouped(xs: Orders) -> Report { return bill(xs, 0, 0); }
group reports = { grouped };
claims { invoices: require refines(all reports, reference); }
"#;
    let definitions = definitions
        .replace("count == 2", &format!("count == {last}"))
        .replace("count < 2", &format!("count < {last}"));
    format!("{definitions}fn main() {{}}\n")
}

#[test]
fn cumulative_invoices_keep_the_balance_when_the_position_resets() {
    let dir = scratch("m3-running-invoices");
    let src = statements(2);
    project(&dir, &src, false, 1, &[]);
    let proof = check(&dir, &src);
    assert!(proof.contains("theorem states_"));
    audit_clean(&dir, "pkg", "audit", 1);
    for wrong in ["bill(t, sum, 0)", "bill(t, sum + (v + 7), 1)"] {
        let changed = src.replace("bill(t, sum + (v + 7), 0)", wrong);
        assert_ne!(src, changed);
        project(&dir, &changed, true, 1, &[]);
    }
    let proof = check(&dir, &statements(15));
    assert!(proof.contains("theorem states_"));
    let m = project(&dir, &statements(16), true, 1, &[]);
    let row = &m["not_emitted"][0];
    assert_eq!(row["verdict"], "uncertified");
    let diagnostic = &row["proof"];
    assert_eq!(diagnostic["kind"], "exhausted");
    assert!(!diagnostic["assumptions"].as_array().unwrap().is_empty());
    let budget = &diagnostic["budgets"][0];
    assert_eq!(budget["name"], "structural_phases");
    assert_eq!(budget["configured"], 16);
    assert_eq!(budget["consumed"], 16);
    assert_eq!(budget["requested"], 17);
    fs::remove_dir_all(dir).unwrap();
}

// Both equations take two words. Replaying a route solely by arity or
// phase number would incorrectly use the six-bit mask in both cases.
#[test]
fn equal_arity_does_not_identify_different_bit_routes() {
    let dir = scratch("m3-word-route-identity");
    let base = statements(2);
    let (definitions, _) = base.split_once("group reports").unwrap();
    let (types, body) = definitions.split_once("fn cost(").unwrap();
    let select = |suffix: &str, mask: usize, shift: usize| {
        let mut functions = format!("fn cost({body}")
            .replace("sum + v", "sum | v")
            .replace(
                "sum + (v + 7)",
                &format!("sum | ((v << {shift}) >> {shift})"),
            )
            .replace("v + 7", &format!("v & {mask}"));
        for name in ["cost", "settle", "bill", "reference", "grouped"] {
            functions = functions.replace(&format!("{name}("), &format!("{name}{suffix}("));
        }
        functions
    };
    let narrow = select("", 63, 58);
    let wide = select("Wide", 255, 56);
    let src = format!(
        r#"{types}{narrow}{wide}
group narrow = {{ grouped }};
group wide = {{ groupedWide }};
claims {{
    low: require refines(all narrow, reference);
    high: require refines(all wide, referenceWide);
}}
fn main() {{}}
"#
    );
    let proof = check(&dir, &src);
    assert_eq!(proof.matches("theorem route_states_").count(), 2);
    let changed = src.replace("<< 56", "<< 55");
    let m = project(&dir, &changed, true, 2, &[0]);
    assert_eq!(m["not_emitted"][0]["verdict"], "violated");
    fs::remove_dir_all(dir).unwrap();
}

fn packed_matches() -> String {
    fs::read_to_string(repo().join("tests/lean/verification/packed_matches.hl")).unwrap()
}

#[test]
fn packed_matches_keep_every_bit_across_both_octet_boundaries() {
    let dir = scratch("m3-packed-codewords");
    // Isolate the arbitrary symbol stream from the choice of matches.
    // Use the writer's real helpers without the other frame comparisons.
    let writer = source(&dir);
    let helpers = writer.split_once("fn emit(").unwrap().0;
    let start = helpers.find("import \"./deflate\"").unwrap();
    fs::write(
        dir.join("octet_writer.hl"),
        format!("{}fn main() {{}}\n", &helpers[start..]),
    )
    .unwrap();
    let program = packed_matches();
    let imports = program.split_once("import \"./overlap_codec\"").unwrap().0;
    let symbols = program.split_once("fn literal(").unwrap().0;
    let src = format!(
        "{imports}{}fn main() {{}}\n",
        &symbols[symbols.find("type Symbols").unwrap()..]
    );
    project(&dir, &src, false, 1, &[]);
    let proof = check(&dir, &src);
    assert!(proof.contains("theorem states_"));
    audit_clean(&dir, "pkg", "audit", 1);
    for (from, to, verdict) in [
        ("spill(n, x & 4095)", "spill(n, x & 8191)", "violated"),
        ("spill(n, x & 8191)", "spill(n, x & 4095)", "uncertified"),
        ("n >= 4", "n >= 5", "uncertified"),
        ("n - 3", "n - 2", "uncertified"),
        ("n + 5", "n + 4", "uncertified"),
        ("bit(x >> 12", "bit(x >> 11", "uncertified"),
        ("place(n, x)", "place(n, p)", "violated"),
    ] {
        let changed = src.replace(from, to);
        assert_ne!(src, changed);
        let m = project(&dir, &changed, true, 1, &[]);
        assert_eq!(m["not_emitted"][0]["verdict"], verdict, "{from} → {to}");
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn packed_matches_preserve_the_whole_frame_and_both_decoders() {
    let dir = scratch("m3-packed-overlap");
    fs::write(dir.join("octet_writer.hl"), source(&dir)).unwrap();
    fs::copy(
        repo().join("tests/lean/verification/overlap_codec.hl"),
        dir.join("overlap_codec.hl"),
    )
    .unwrap();
    let src = packed_matches();
    let m = project(&dir, &src, true, 54, &(0..54).collect::<Vec<_>>());
    for (i, name) in [
        (0, "packedBits"),
        (3, "payload"),
        (4, "framed"),
        (5, "exact"),
        (6, "scalar"),
        (7, "streaming"),
        (8, "roundTrip"),
    ] {
        assert_eq!(m["theorems"][i]["name"], name);
    }
    let (code, out, err) = run(&["run", "--lean-derive", "main.hl"], &dir);
    assert_eq!(code, 0, "{out} {err}");
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn journal_reuses_the_consumer_and_operand_in_opposite_directions() {
    let dir = scratch("m3-reverse-journal");
    let src = super::before_main(
        super::guarded_journal(),
        r#"
fn compact(xs: Feed, saved: Feed, n: Int) -> Feed {
    return account(xs, live(xs, saved, n), n);
}
fn sequence(xs: Feed, saved: Feed, n: Int) -> Feed {
    return reconcile(xs, checked(xs, saved, n), n);
}
group totals = { compact };
claims { history: require refines(all totals, sequence); }
"#,
    );
    let original = "account(xs, live(xs, saved, n), n)";
    for input in [src.clone(), reverse_laws(&src)] {
        let proof = check(&dir, &input);
        assert!(proof.contains("Eq.symm"));
        audit_clean(&dir, "pkg", "audit", 4);
    }
    for replacement in [
        "account(xs, live(xs, saved, n), n + 1)",
        "account(xs, live(saved, xs, n), n)",
        "account(saved, live(xs, saved, n), n)",
    ] {
        let bad = src.replace(original, replacement);
        assert_ne!(bad, src);
        let m = project(&dir, &bad, true, 4, &[0, 1, 2]);
        assert_eq!(m["not_emitted"][0]["verdict"], "violated");
    }
    let missing = src.replace("integrated: require refines(all runs, account);", "");
    let m = project(&dir, &missing, true, 3, &[0, 1]);
    assert_eq!(m["not_emitted"][0]["verdict"], "uncertified");
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn shared_readers_keep_their_local_comparisons_in_both_import_orders() {
    let dir = scratch("m3-imported-windows");
    copy_deflate(&dir);
    let base = repo().join("tests/lean/verification");
    let path = dir.join("sliding_window.hl");
    let windows = fs::read_to_string(base.join("sliding_window.hl")).unwrap();
    let changed = windows.replace(
        "readBytesSinglePass(prefix(xs, 0, 0), n)",
        "readBytesSinglePass(prefix(xs, 0, 0), n + 1)",
    );
    assert_ne!(windows, changed);
    fs::copy(base.join("overlap_codec.hl"), dir.join("overlap_codec.hl")).unwrap();

    // Both imports declare comparisons over the same wire functions.
    // The outer group also repeats each decoder's comparison to baseline.
    let a = r#"import "./sliding_window" as scalar { inflateSinglePass as bounded };"#;
    let b = r#"import "./overlap_codec" as runs { inflateSinglePass as periodic };"#;
    for (first, second, offset) in [(a, b, 0), (b, a, 20)] {
        let src = format!(
            r#"{first}
{second}
import "./deflate" as wire {{ baseline }};
group services = {{ bounded, periodic }};
claims {{ complete: require refines(all services, baseline); }}
fn main() {{}}
"#
        );
        fs::write(&path, &windows).unwrap();
        project(&dir, &src, true, 41, &(0..41).collect::<Vec<_>>());
        fs::write(&path, &changed).unwrap();
        let kept = (1..41)
            .filter(|i| *i != offset + 19 && *i != offset + 20)
            .collect::<Vec<_>>();
        let m = project(&dir, &src, true, 41, &kept);
        let gaps = m["not_emitted"].as_array().unwrap();
        for (row, name) in gaps.iter().zip([
            "complete",
            "scalar::singlePassBaseline",
            "scalar::singlePassFrame",
        ]) {
            assert_eq!(row["name"], name);
            assert_eq!(row["verdict"], "uncertified");
        }
    }
    fs::remove_dir_all(dir).unwrap();
}

// The caller adds a shared tax to two independently computed schedules.
// Each side and the rate comparison fit separately. Their union exceeds
// a single traversal even though they have identical shared operands.
fn invoices() -> String {
    use std::fmt::Write;
    let mut s = String::from(
        r#"type Log { row: Entry = Entry::End; }
type Entry = enum { End, Charge(Int, Log) };
fn post(x: Int, xs: Log) -> Log { return Log { row: Entry::Charge(x, xs) }; }
"#,
    );
    for (name, count) in [("fees", 48), ("payout", 48), ("tax", 104)] {
        for i in 0..count {
            write!(s, "fn {name}{i}(x: Int) -> Int {{ return x * {}", i + 1).unwrap();
            for child in [2 * i + 1, 2 * i + 2] {
                if child < count {
                    write!(s, " + {name}{child}(x)").unwrap();
                }
            }
            s.push_str("; }\n");
        }
    }
    s.push_str(
        r#"fn computed(xs: Log, n: Int) -> Log { return post(fees0(n), xs); }
fn due(xs: Log, n: Int) -> Log { return post(payout0(n), xs); }
fn record(xs: Log, n: Int) -> Log { return post(tax0(n), computed(xs, n)); }
fn stated(xs: Log, n: Int) -> Log { return post(tax0(n), due(xs, n)); }
group bills = { record };
group charges = { computed };
claims {
    invoices: require refines(all bills, stated);
    detail: require refines(all charges, due);
}
"#,
    );
    s.push_str("fn main() {}\n");
    s
}

#[test]
fn separate_schedules_require_the_original_arguments_and_independent_proofs() {
    let dir = scratch("m3-billing-closure");
    let src = invoices();
    let original = project(&dir, &src, false, 2, &[1]);
    assert_eq!(original["not_emitted"][0]["verdict"], "uncertified");
    for input in [src.clone(), reverse_laws(&src)] {
        let proof = check(&dir, &input);
        assert!(proof.contains("exact (congrArg (fun x2 :"));
        audit_clean(&dir, "pkg", "audit", 2);
    }
    for bad in [
        src.replace("computed(xs, n)", "computed(xs, n + 1)"),
        src.replace("tax0(n), computed", "tax0(n + 1), computed"),
        // Adding the separate pay schedule on both sides overflows
        // the caller alone, even with identical surrounding operands.
        src.replace("post(tax0(n),", "post(tax0(n) + payout0(n),"),
    ] {
        assert_ne!(bad, src);
        let m = project(&dir, &bad, true, 2, &[1]);
        assert_eq!(m["not_emitted"][0]["name"], "invoices");
    }
    let double = src.replace("fees0(n), xs", "fees0(n) + payout0(n), xs");
    let m = project(&dir, &double, true, 2, &[]);
    assert_eq!(m["not_emitted"][1]["verdict"], "violated");
    let missing = src.replace("detail: require refines(all charges, due);", "");
    project(&dir, &missing, true, 1, &[]);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn independent_schedules_meet_at_the_original_billed_amount() {
    let dir = scratch("m3-shared-schedule");
    // The two price trees have no declared comparison with each
    // other. Each must establish the full result of the flat rate.
    let src = invoices()
        .replace(
            "group bills =",
            "fn schedule(xs: Log, n: Int) -> Log { return post(n * 1176, xs); }\ngroup bills =",
        )
        .replace("charges = { computed }", "charges = { computed, due }")
        .replace("all charges, due", "all charges, schedule");
    let ordinary = project(&dir, &src, false, 2, &[]);
    assert!(ordinary["not_emitted"]
        .as_array()
        .unwrap()
        .iter()
        .all(|r| r["verdict"] == "uncertified"));
    for input in [src.clone(), reverse_laws(&src)] {
        let proof = check(&dir, &input);
        assert!(proof.contains("exact (congrArg (fun x2 :"));
        assert!(proof.contains("exact (Eq.trans (congrArg") && proof.contains("(Eq.symm (Cut_"));
        audit_clean(&dir, "pkg", "audit", 2);
    }
    for bad in [
        src.replace("computed(xs, n)", "computed(xs, n + 1)"),
        src.replace("computed, due", "computed"),
        src.replace("computed, due", "due"),
    ] {
        assert_ne!(bad, src);
        let m = project(&dir, &bad, true, 2, &[1]);
        assert_eq!(m["not_emitted"][0]["name"], "invoices");
    }
    let m = project(&dir, &src.replace("1176", "1175"), true, 2, &[]);
    assert_eq!(m["not_emitted"][1]["verdict"], "violated");
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_common_ledger_requires_both_equations_at_the_same_arguments() {
    let dir = scratch("m3-shared-rate");
    // Use the same public calculation for both implementations. One
    // side substitutes in the guard as well as in the two charge sites.
    let base = super::monthly_billing();
    let (left, monthly) = base.split_once("fn month(").unwrap();
    let right = monthly
        .replace("cost(t, key) == fee", "quote(t, key) == fee")
        .replace("group reports = { month };", "group reports = { ledger };")
        .replace(
            "group estimates = { estimate };",
            "group estimates = { charge };",
        )
        .replace("all reports, ledger", "all reports, month")
        .replace("all estimates, charge", "all estimates, estimate");
    let src = format!("{left}fn month({right}");
    // Removing every unrelated comparison must preserve the proof.
    let small = src
        .lines()
        .filter(|line| {
            !line.starts_with("fn aaa")
                && !line.starts_with("group unrelated")
                && !line.trim().starts_with("other:")
        })
        .collect::<Vec<_>>()
        .join("\n");
    for small_input in [small.clone(), reverse_laws(&small)] {
        let proof = check(&dir, &small_input);
        assert!(proof.contains("Eq.symm (Cut_"));
        audit_clean(&dir, "pkg", "audit", 6);
    }
    for input in [src.clone(), reverse_laws(&src)] {
        let proof = check(&dir, &input);
        assert!(proof.contains("Eq.symm (Cut_"));
        audit_clean(&dir, "pkg", "audit", 7);
    }
    // Neither half of a cycle may serve as evidence for the other.
    for (input, kept) in [(&src, &[0, 2, 4, 5, 6][..]), (&small, &[1, 3, 4, 5][..])] {
        let cycle = input.replace("all reports, month", "all reports, invoice");
        let m = project(&dir, &cycle, true, kept.len() + 2, kept);
        for row in m["not_emitted"].as_array().unwrap() {
            assert_eq!(row["verdict"], "uncertified");
        }
    }
    let missing = src.replace("months: require refines(all reports, month);", "");
    let m = project(&dir, &missing, true, 6, &[0, 1, 3, 4, 5]);
    assert_eq!(m["not_emitted"][0]["name"], "batch");
    let changed = src.replace("charge(t, zone)", "charge(t, key)");
    let m = project(&dir, &changed, true, 7, &[0, 2, 4, 5, 6]);
    for row in m["not_emitted"].as_array().unwrap() {
        assert_eq!(row["verdict"], "violated");
    }
    fs::remove_dir_all(dir).unwrap();
}

fn packed_stream(dir: &Path) -> String {
    super::mixed_decoder(dir);
    fs::write(
        dir.join("unaligned_widths.hl"),
        super::unaligned_widths(dir),
    )
    .unwrap();
    fs::write(dir.join("octet_writer.hl"), source(dir)).unwrap();
    let base = repo().join("tests/lean/verification");
    for module in [
        "unaligned_decoder.hl",
        "packed_matches.hl",
        "overlap_codec.hl",
    ] {
        fs::copy(base.join(module), dir.join(module)).unwrap();
    }
    fs::read_to_string(base.join("packed_stream.hl")).unwrap()
}

#[test]
fn unaligned_reader_composes_both_packed_writers_in_the_same_model() {
    let dir = scratch("m3-joint-reader");
    let src = packed_stream(&dir);
    let m = project(&dir, &src, true, 126, &(0..126).collect::<Vec<_>>());
    for (i, name) in [
        (1, "onlineAgreement"),
        (7, "readerStep"),
        (8, "writerStep"),
        (10, "streaming"),
        (11, "result"),
        (13, "frameStreaming"),
        (14, "frameResult"),
    ] {
        assert_eq!(m["theorems"][i]["name"], name);
    }
    let result = m["structural_projections"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["ordinal"] == 11)
        .unwrap();
    assert!(result["functions"].as_array().unwrap().len() > 192);
    fs::remove_dir_all(dir).unwrap();
}

// Keep the same public stream laws and change the implementation
// of the dynamic width reader, including its own independent claims.
#[test]
fn packed_writers_keep_both_reader_comparisons_with_a_second_symbol_lookup() {
    let dir = scratch("m3-packed-symbols");
    let src = packed_stream(&dir);
    fs::write(dir.join("unaligned_widths.hl"), super::symbol_widths(&dir)).unwrap();
    let m = project(&dir, &src, true, 139, &(0..139).collect::<Vec<_>>());
    let proofs = super::equation_sources(&dir, &m);
    for (i, name) in [
        (10, "streaming"),
        (11, "result"),
        (13, "frameStreaming"),
        (14, "frameResult"),
    ] {
        assert_eq!(m["theorems"][i]["name"], name);
        let ns = format!("HaleIR.Equations{i}\n");
        let (_, body) = proofs.split_once(&format!("namespace {ns}")).unwrap();
        let (body, _) = body.split_once(&format!("end {ns}")).unwrap();
        assert!(body.contains(".eq_def"), "{name}");
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn an_extra_byte_of_room_loses_only_the_five_dependent_comparisons() {
    let dir = scratch("m3-joint-reader-room");
    let src = packed_stream(&dir);
    let changed = src.replace("unaligned(encoded(xs), n)", "unaligned(encoded(xs), n + 1)");
    assert_ne!(src, changed);
    let kept = (0..7).chain(12..126).collect::<Vec<_>>();
    let m = project(&dir, &changed, true, 126, &kept);
    for (row, name) in m["not_emitted"].as_array().unwrap().iter().zip([
        "readerStep",
        "writerStep",
        "unchanged",
        "streaming",
        "result",
    ]) {
        assert_eq!(row["name"], name);
    }
    fs::remove_dir_all(dir).unwrap();
}

fn supplied_runs(dir: &Path) -> String {
    fs::write(dir.join("octet_writer.hl"), source(dir)).unwrap();
    let base = repo().join("tests/lean/verification");
    for module in ["overlap_codec.hl", "packed_matches.hl", "checksum.hl"] {
        fs::copy(base.join(module), dir.join(module)).unwrap();
    }
    fs::read_to_string(base.join("supplied_runs.hl")).unwrap()
}

#[test]
fn packed_receipts_keep_the_unaligned_reader_and_supplied_trailer() {
    let dir = scratch("m3-unaligned-receipts");
    packed_stream(&dir);
    fs::write(dir.join("supplied_runs.hl"), supplied_runs(&dir)).unwrap();
    fs::write(dir.join("unaligned_widths.hl"), super::symbol_widths(&dir)).unwrap();
    let src =
        fs::read_to_string(repo().join("tests/lean/verification/unaligned_receipt.hl")).unwrap();
    let m = project(&dir, &src, true, 139, &(0..139).collect::<Vec<_>>());
    for (i, name) in ["allFrames", "stages", "supplied", "online", "receipt"]
        .iter()
        .enumerate()
    {
        assert_eq!(m["theorems"][i]["name"], *name);
        assert!(m["sequence_bounds"]
            .as_array()
            .unwrap()
            .iter()
            .any(|b| b["ordinal"] == i
                && b["argument"] == (if i == 0 { 1 } else { 2 })
                && b["word_fit"].is_object()));
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn overlapping_matches_keep_the_supplied_trailer_and_output_room() {
    let dir = scratch("m3-supplied-runs");
    let src = supplied_runs(&dir);
    let m = project(&dir, &src, true, 64, &(0..64).collect::<Vec<_>>());
    for (i, name) in ["independent", "agreement", "compressed", "receipt"]
        .iter()
        .enumerate()
    {
        assert_eq!(m["theorems"][i]["name"], *name);
        assert!(m["sequence_bounds"]
            .as_array()
            .unwrap()
            .iter()
            .any(|b| { b["ordinal"] == i && b["argument"] == 2 && b["word_fit"].is_object() }));
    }
    let (code, out, err) = run(&["run", "--lean-derive", "main.hl"], &dir);
    assert_eq!(code, 0, "{out} {err}");
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn changing_the_callers_supplied_trailer_refutes_only_the_last_comparison() {
    let dir = scratch("m3-wrong-run-trailer");
    let src = supplied_runs(&dir);
    let changed = src.replace(
        "fast(coalesceRuns(xs), w, n)",
        "fast(coalesceRuns(xs), w ^ 1, n)",
    );
    assert_ne!(src, changed);
    let kept = (0..3).chain(4..64).collect::<Vec<_>>();
    let m = project(&dir, &changed, true, 64, &kept);
    assert_eq!(m["not_emitted"][0]["name"], "receipt");
    assert_eq!(m["not_emitted"][0]["verdict"], "violated");
    fs::remove_dir_all(dir).unwrap();
}

// The bill and its correctness claim live in the library. Another
// importer has enough specializations of bill to fill the hint table.
#[test]
fn importing_other_plans_preserves_the_monthly_invoice() {
    let dir = scratch("m3-billing-imports");
    let library = statements(2);
    fs::write(dir.join("billing.hl"), &library).unwrap();
    let report = r#"import "./billing" as bills { Orders, Report, Row, bill, settle, cost };
fn monthly(xs: Orders) -> Report { return Report { node: Row::Due(73, bill(xs, 0, 0)) }; }
fn summary(xs: Orders) -> Report { return Report { node: Row::Due(73, settle(cost(xs), 0, 0)) }; }
group visible = { monthly };
claims { invoice: require refines(all visible, summary); }
"#;
    let module = |src: &str| format!("{src}fn main() {{}}\n");
    project(&dir, &module(report), true, 2, &[0, 1]);
    fs::write(dir.join("invoice.hl"), module(report)).unwrap();
    let mut prices = String::from("import \"./billing\" as bills { Report, Orders, bill };\n");
    for i in 0..34 {
        prices.push_str(&format!(
            "fn advance{i}(xs: Orders) -> Report {{ return bill(xs, {}, 0); }}\n\
             fn fee{i}(xs: Orders) -> Report {{ return bill(xs, {i} + 1, 0); }}\n\
             group plan{i} = {{ advance{i} }};\n\
             claims {{ feeLaw{i}: require refines(all plan{i}, fee{i}); }}\n",
            i + 1
        ));
    }
    fs::write(dir.join("advances.hl"), module(&prices)).unwrap();
    let a = r#"import "./advances" as plans { advance0 };"#;
    let b = r#"import "./invoice" as client { monthly };"#;
    for imports in [format!("{a}\n{b}\n"), format!("{b}\n{a}\n")] {
        let src = module(&imports);
        check(&dir, &src);
        audit_clean(&dir, "pkg", "audit", 36);
        let m: serde_json::Value =
            serde_json::from_slice(&fs::read(dir.join("pkg/MANIFEST.json")).unwrap()).unwrap();
        let i = m["theorems"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["name"] == "client::invoice")
            .unwrap()["ordinal"]
            .as_u64()
            .unwrap() as usize;
        let plans = (0..36).filter(|n| *n != i && *n != 0).collect::<Vec<_>>();
        project(&dir, &src, false, 36, &plans);
        let changed = report.replace("bill(xs, 0, 0)", "bill(xs, 1, 0)");
        fs::write(dir.join("invoice.hl"), module(&changed)).unwrap();
        let others = (0..36).filter(|n| *n != i).collect::<Vec<_>>();
        let m = project(&dir, &src, true, 36, &others);
        assert_eq!(m["not_emitted"][0]["name"], "client::invoice");
        fs::write(dir.join("invoice.hl"), module(report)).unwrap();
    }
    fs::remove_dir_all(dir).unwrap();
}

fn bounded_writer(dir: &Path) -> String {
    supplied_runs(dir);
    fs::read_to_string(repo().join("tests/lean/verification/bounded_writer.hl")).unwrap()
}

#[test]
fn bounded_writer_keeps_the_split_symbol_header_and_supplied_trailer() {
    let dir = scratch("m3-bounded-writer");
    let src = bounded_writer(&dir);
    let m = project(&dir, &src, true, 62, &(0..62).collect::<Vec<_>>());
    for (i, argument) in [4, 2, 2, 2, 1, 1, 1, 1].into_iter().enumerate() {
        assert!(m["sequence_bounds"].as_array().unwrap().iter().any(|b| {
            b["ordinal"] == i && b["argument"] == argument && b["word_fit"].is_object()
        }));
    }
    // The two callers never invoke this intermediate directly.
    // Their nested equalities still need its definition in their own scope.
    let projections = m["structural_projections"].as_array().unwrap();
    for (i, reference) in [(4, "plain"), (5, "asBits"), (6, "plain"), (7, "asBits")] {
        let p = projections.iter().find(|p| p["ordinal"] == i).unwrap();
        assert!(p["functions"]
            .as_array()
            .unwrap()
            .iter()
            .any(|f| f["name"] == reference));
    }
    let (code, out, err) = run(&["run", "--lean-derive", "main.hl"], &dir);
    assert_eq!(code, 0, "{out} {err}");
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_different_trailer_seed_refutes_only_the_header_and_caller() {
    let dir = scratch("m3-writer-seed");
    let src = bounded_writer(&dir);
    let changed = src.replace("adler(rawRuns(xs), 1, 0)", "adler(rawRuns(xs), 2, 0)");
    assert_ne!(changed, src);
    let proved = (0..4).chain(8..62).collect::<Vec<_>>();
    let m = project(&dir, &changed, true, 62, &proved);
    for claim in m["not_emitted"].as_array().unwrap() {
        assert_eq!(claim["verdict"], "violated");
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_wrong_spill_threshold_keeps_the_independent_encoder_laws() {
    let dir = scratch("m3-writer-spill");
    let src = bounded_writer(&dir);
    let changed = src.replace("if n >= 3 {", "if n >= 4 {");
    assert_ne!(changed, src);
    project(&dir, &changed, true, 62, &(8..62).collect::<Vec<_>>());
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_complete_frame_is_decoded_with_its_own_room() {
    let dir = scratch("m3-two-quotas");
    let root = repo().join("tests/lean/verification");
    fs::write(dir.join("bounded_writer.hl"), bounded_writer(&dir)).unwrap();
    fs::copy(
        root.join("frame_readback.hl"),
        dir.join("frame_readback.hl"),
    )
    .unwrap();
    let src = fs::read_to_string(root.join("bounded_transfer.hl")).unwrap();
    let m = project(&dir, &src, true, 86, &(0..86).collect::<Vec<_>>());
    let bounds = m["sequence_bounds"].as_array().unwrap();
    for (i, name) in [
        (0, "outcome"),
        (5, "endToEnd"),
        (8, "written"),
        (9, "content"),
    ] {
        assert_eq!(m["theorems"][i]["name"], name);
        let bound = bounds.iter().find(|b| b["ordinal"] == i).unwrap();
        assert_eq!(bound["argument"], 2);
        assert!(bound["word_fit"].is_object());
    }
    let caller = m["structural_projections"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["ordinal"] == 0)
        .unwrap();
    let functions = caller["functions"].as_array().unwrap();
    for name in ["send", "publish", "baseline", "compact", "fits", "observed"] {
        assert!(
            functions
                .iter()
                .any(|f| f["name"].as_str().unwrap().rsplit("__").next() == Some(name)),
            "{name}"
        );
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_wrong_debit_or_high_bit_does_not_prove_publication() {
    let dir = scratch("m3-transfer-debit");
    copy_deflate(&dir);
    let src = fs::read_to_string(repo().join("tests/lean/verification/frame_readback.hl")).unwrap();
    let changed = src.replace("fits(t, room - 1)", "fits(t, room - 2)");
    let others = (0..12).filter(|&i| i != 6).collect::<Vec<_>>();
    let m = project(&dir, &changed, true, 12, &others);
    assert_eq!(m["not_emitted"][0]["name"], "transfer");
    assert_eq!(m["not_emitted"][0]["verdict"], "violated");
    let masked = src.replace("put(x & 255, low(t))", "put(x & 127, low(t))");
    let m = project(&dir, &masked, true, 12, &[10]);
    for name in ["fields", "transfer"] {
        assert!(m["not_emitted"]
            .as_array()
            .unwrap()
            .iter()
            .any(|row| row["name"] == name && row["verdict"] == "violated"));
    }
    let missing = src.replace("payload: require refines(all checks, copied);", "");
    let m = project(&dir, &missing, true, 11, &[0, 2, 3, 5, 8, 9]);
    for row in m["not_emitted"].as_array().unwrap() {
        assert_eq!(row["verdict"], "uncertified");
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn the_unaligned_reader_checks_published_frames_and_both_caller_capacities() {
    let dir = scratch("m3-bounded-codec");
    packed_stream(&dir);
    fs::write(dir.join("bounded_writer.hl"), bounded_writer(&dir)).unwrap();
    let base = repo().join("tests/lean/verification");
    for module in ["frame_readback.hl", "bounded_transfer.hl"] {
        fs::copy(base.join(module), dir.join(module)).unwrap();
    }
    let src = fs::read_to_string(base.join("bounded_codec.hl")).unwrap();
    let m = project(&dir, &src, true, 150, &(0..150).collect::<Vec<_>>());
    let pkg = dir.join("pkg");
    assert!(m["files"]["HaleEquations1.lean"].is_string());
    let declarations = fs::read_to_string(pkg.join("Proofs.lean")).unwrap();
    let lines = declarations.lines().collect::<Vec<_>>();
    for t in m["theorems"].as_array().unwrap() {
        let index = t["line"].as_u64().unwrap() as usize - 1;
        let name = t["theorem"].as_str().unwrap();
        assert!(lines[index].starts_with(&format!("theorem {name} ")));
    }
    for (i, name, capacity) in [
        (0, "envelope", 1),
        (1, "complete", 1),
        (2, "online", 2),
        (3, "outcome", 2),
        (4, "packed", 2),
        (5, "arranged", 2),
        (6, "receipt", 2),
        (82, "progress", 2),
    ] {
        let row = &m["theorems"][i];
        if i == 82 {
            // The import disambiguator depends on the package root.
            assert_eq!(row["source"], "bounded_transfer.hl");
            assert_eq!(
                row["name"].as_str().unwrap().rsplit("::").next(),
                Some(name)
            );
        } else {
            assert_eq!(row["name"], name);
        }
        assert!(m["sequence_bounds"].as_array().unwrap().iter().any(|b| {
            b["ordinal"] == i && b["argument"] == capacity && b["word_fit"].is_object()
        }));
    }
    let caller = m["structural_projections"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["ordinal"] == 3)
        .unwrap();
    let functions = caller["functions"].as_array().unwrap();
    for name in [
        "sendAndRead",
        "publish",
        "unaligned",
        "baseline",
        "fits",
        "observed",
    ] {
        assert!(
            functions
                .iter()
                .any(|f| f["name"].as_str().unwrap().rsplit("__").next() == Some(name)),
            "{name}"
        );
    }
    // Re-emitting a small package removes only previously generated
    // parts that still match their digest.
    let modified = pkg.join("HaleEquations1.lean");
    fs::write(&modified, "-- keep this edit").unwrap();
    let unrelated = pkg.join("HaleEquations01.lean");
    fs::write(&unrelated, "-- user file").unwrap();
    let small = "fn a() {} fn b() {} group aa = { a }; group bb = { b }; claims { ok: forbid reaches(aa, bb); } fn main() {}";
    fs::write(dir.join("small.hl"), small).unwrap();
    let (code, out, err) = run(&["verify", "small.hl", "--lean", "pkg"], &dir);
    assert_eq!(code, 0, "{out} {err}");
    assert!(!pkg.join("HaleEquations0.lean").exists());
    assert_eq!(fs::read_to_string(modified).unwrap(), "-- keep this edit");
    assert_eq!(fs::read_to_string(unrelated).unwrap(), "-- user file");
    fs::remove_dir_all(dir).unwrap();
}

fn copy_codec(dir: &Path) {
    packed_stream(dir);
    let base = repo().join("tests/lean/verification");
    for module in [
        "bounded_writer.hl",
        "frame_readback.hl",
        "bounded_transfer.hl",
        "bounded_codec.hl",
    ] {
        fs::copy(base.join(module), dir.join(module)).unwrap();
    }
}

// Keep the complete set of imported comparisons available to search.
// Request only the callers under test and their independent controls.
fn caller_claims(
    dir: &Path,
    text: &str,
    count: usize,
) -> (hale_frontend::snapshot::Snapshot, hale_model::ClaimIrTable) {
    use hale_frontend::{
        frontend::LoadMode,
        snapshot::{Config, Snapshot},
        source::Disk,
    };

    let main = dir.join("main.hl");
    fs::write(&main, text).unwrap();
    let Ok(snap) = Snapshot::load(
        &main,
        LoadMode::WholeSeed,
        &Disk,
        Config::check(true, false),
    ) else {
        panic!("codec caller should load")
    };
    let table = hale_types::claim_lowering::lower_claims_over(
        &snap.bundle(),
        snap.demand_model().unwrap(),
        snap.demand_law_selection().unwrap(),
    );
    assert_eq!(table.rows.len(), count);
    (snap, table)
}

#[test]
fn a_bounded_delivery_preserves_both_capacities_and_the_actual_trailer() {
    use hale_model::ClaimIr;
    use hale_types::proof::{Evaluation, Evidence, Refusal};

    let dir = scratch("m3-supplied-delivery");
    copy_codec(&dir);
    let base = repo().join("tests/lean/verification");
    for module in ["supplied_runs.hl", "checksum.hl"] {
        fs::copy(base.join(module), dir.join(module)).unwrap();
    }
    let src = fs::read_to_string(base.join("bounded_trailer.hl")).unwrap();
    let verify = |text: &str, original: bool| {
        let (snap, table) = caller_claims(&dir, text, 177);
        let batch = Evaluation::new(true, &table, snap.demand_model().unwrap());
        let goal = |i: usize| {
            let ClaimIr::Proof(q) = &table.rows[i].law else {
                panic!("expected comparison {i}")
            };
            q
        };
        let prove = |i| {
            let proof = batch.evaluate(goal(i)).unwrap();
            let [Evidence::Structural(p)] = proof.as_slice() else {
                panic!("expected structural comparison {i}")
            };
            if i == 0 {
                let names = p
                    .order
                    .iter()
                    .map(|&i| snap.demangler().demangle(&p.program.functions[i].name))
                    .collect::<Vec<_>>();
                for name in ["write", "publish", "fits", "unaligned", "messageSpec"] {
                    assert!(
                        names.iter().any(|f| f.rsplit("::").next() == Some(name)),
                        "missing dependency {name} in {names:?}"
                    );
                }
            }
        };
        if original {
            for i in [0, 1, 2, 6, 7] {
                prove(i);
            }
        } else {
            for i in [0, 3] {
                assert!(matches!(
                    batch.evaluate(goal(i)),
                    Err(Refusal::Violated(_) | Refusal::Open(_))
                ));
            }
        }
        // Both the reader and writer comparisons are independent of
        // the arguments passed at this particular delivery site.
        prove(9);
        prove(16);
    };
    verify(&src, true);
    for call in [
        "decode(store(xs, w, space), n + 1)",
        "decode(store(xs, w, n), space)",
        "decode(store(xs, w ^ 1, space), n)",
    ] {
        let changed = src.replace("decode(store(xs, w, space), n)", call);
        assert_ne!(changed, src);
        verify(&changed, false);
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn external_frames_preserve_publication_and_reader_capacity_independently() {
    use hale_model::ClaimIr;
    use hale_types::proof::{structural::Derivation, Evaluation, Evidence, Refusal};
    let dir = scratch("m3-external-frame");
    copy_codec(&dir);
    let base = repo().join("tests/lean/verification");
    let src = fs::read_to_string(base.join("receive_external.hl")).unwrap();
    enum Expected {
        Proved,
        Refuted,
        Open,
    }
    let verify = |text: &str, order: [usize; 3], expected: Expected| {
        let (snap, table) = caller_claims(&dir, text, 153);
        let batch = Evaluation::new(true, &table, snap.demand_model().unwrap());
        for (role, i) in order.into_iter().enumerate() {
            let ClaimIr::Proof(q) = &table.rows[i].law else {
                panic!("expected comparison {i}")
            };
            let result = batch.evaluate(q);
            // Only the streaming caller changes. The scalar law and
            // its output bounds must survive every mutation.
            if role != 1 {
                match expected {
                    Expected::Proved => {}
                    Expected::Refuted => {
                        assert!(matches!(result, Err(Refusal::Violated(_))));
                        continue;
                    }
                    Expected::Open => {
                        assert!(matches!(result, Err(Refusal::Open(_))));
                        continue;
                    }
                }
            }
            let evidence = result.unwrap();
            let [Evidence::Structural(p)] = evidence.as_slice() else {
                panic!("expected structural comparison {i}")
            };
            assert_eq!(p.capacity.as_ref().unwrap().budget, 2);
            assert!(p.bytes.as_ref().unwrap().unconditional());
            if role != 2 {
                assert!(matches!(
                    p.entries.as_slice(),
                    [(_, _, Derivation::Dispatch { .. })]
                ));
            }
            if role == 0 {
                let names = p
                    .order
                    .iter()
                    .map(|&id| snap.demangler().demangle(&p.program.functions[id].name))
                    .collect::<Vec<_>>();
                for name in ["staged", "fits", "publish", "unaligned", "frameSpec"] {
                    assert!(
                        names.iter().any(|f| f.rsplit("::").next() == Some(name)),
                        "missing dependency {name} in {names:?}"
                    );
                }
            }
        }
    };
    verify(&src, [0, 1, 2], Expected::Proved);
    verify(&reverse_laws(&src), [2, 1, 0], Expected::Proved);
    for (call, verdict) in [
        // A single zero byte and zero space gives Header instead of Full.
        ("decode(staged(xs, space + 1), room)", Expected::Refuted),
        ("decode(staged(xs, space), room + 1)", Expected::Open),
        ("decode(staged(xs, room), space)", Expected::Open),
    ] {
        let changed = src.replace("decode(staged(xs, space), room)", call);
        assert_ne!(src, changed);
        verify(&changed, [0, 1, 2], verdict);
    }
    fs::remove_dir_all(dir).unwrap();
}
