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
