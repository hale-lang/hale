//! Exercise discovery on a separate acquisition format. No linked
//! worker is inferred for this test of the source projection.
use super::*;
use hale_frontend::{
    frontend::LoadMode,
    snapshot::{Config, Snapshot},
    source::Overlay,
};
use std::path::PathBuf;

fn project(src: &str) -> Snapshot {
    let path = PathBuf::from("/acquisition/main.hl");
    let files = BTreeMap::from([(path.clone(), src.to_owned())]);
    Snapshot::load(
        &path,
        LoadMode::WholeSeed,
        &Overlay::new(&files),
        Config::check(true, false),
    )
    .ok()
    .unwrap()
    .settled()
}

fn setup(ir: &Program, input: &List) -> Option<selection::Selection> {
    let frame = json!({
        "parser_call":[
            {"function":ir.symbols["frame"],"words":[0,0]},
            {"function":ir.symbols["readings"],"words":[]}
        ],
        "guarded_return":{"deferred":ir.symbols["extract"]}
    });
    selection::discover(ir, &frame, input)
}

#[test]
fn noncontiguous_sensor_bits_cross_a_word_after_five_channels() {
    let src = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../tests/lean/verification/station_channels.hl"
    ));
    let snapshot = project(src);
    let ir = &snapshot
        .demand_model()
        .unwrap()
        .analyses
        .proof_bodies
        .structural;
    let exp = Expansion::project(ir, ir.symbols["samples"]).unwrap();
    assert_eq!(exp.words.len(), 5);
    let sel = setup(ir, &exp.input).unwrap();
    assert_eq!(sel.suffix, 1);
    assert_eq!(sel.guards.len(), 2);
    assert!(exp.exclude("short", 4).is_some());
    assert!(exp.exclude("whole", 5).is_none());

    // Nonzero channels 6 and 5, then zero channels 3 and 0 of
    // this word and channels 6 and 4 of the following word.
    let mut path = json!({"guards":[
        {"word":0,"equal":true,"value":1},{"word":2,"equal":false,"value":0}
    ],"fold":{"start":3,"value":0,"seed":0,"scale":3}});
    let cells = exp.expand(ir, 3..5).unwrap();
    let derive = |p: &Json| masks::derive(&exp, p, &cells[..7], 3, vec![]);
    assert_eq!(
        derive(&path).unwrap().tests,
        ["(x3 &&& (105#64)) = (96#64)", "(x4 &&& (80#64)) = (0#64)"]
    );
    path["fold"]["start"] = json!(2);
    assert!(derive(&path).is_none());

    // A right fold that changes a sample cannot select the input.
    let changed = project(&src.replace("push(x, xs)", "push(x + 1, xs)"));
    let ir = &changed
        .demand_model()
        .unwrap()
        .analyses
        .proof_bodies
        .structural;
    let exp = Expansion::project(ir, ir.symbols["samples"]).unwrap();
    assert!(setup(ir, &exp.input).is_none());
}

// A station packs five non-adjacent bits per sample. Its alarm stream
// has three two-bit symbols, a zero terminator and reordered registers.
#[test]
fn station_codes_must_emit_the_symbol_and_restore_every_register() {
    use hale_types::proof::structural::spine::literal_codes;
    let station = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../tests/lean/verification/station_channels.hl"
    ));
    let src = format!(
        "{station}\n{}",
        r#"
fn alarm(xs: Samples, v: Int, key: Int, n: Int) -> Samples {
    return match xs.node {
        Link::End -> Samples { node: Link::End },
        Link::Next(b, t) -> if n == 0 {
            alarm(t, b, key, 1)
        } else { if v * 2 + b == 0 { Samples { node: Link::End } }
            else { Samples { node: Link::Next(v * 2 + b - 1, alarm(t, 0, key, 0)) } } },
    };
}
"#
    );
    let discover = |s: &str| {
        let snapshot = project(s);
        let ir = &snapshot
            .demand_model()
            .unwrap()
            .analyses
            .proof_bodies
            .structural;
        let exp = Expansion::project(ir, ir.symbols["samples"]).unwrap();
        let worker = ir.symbols["alarm"];
        let book = literal_codes(ir, worker, exp.tape.cell, &[0, 1, 0], [2, 0], 1)?;
        Some(book.codes)
    };
    assert_eq!(discover(&src), Some(vec![(2, 1), (2, 2), (2, 3)]));
    for changed in [
        src.replace("b - 1", "b - 2"),
        src.replace("alarm(t, 0, key, 0)", "alarm(t, 0, key, 1)"),
        src.replace("alarm(t, b, key, 1)", "alarm(t, b, key + 1, 1)"),
        src.replace("alarm(t, b, key, 1)", "alarm(t, b, 1, 1)"),
    ] {
        assert_eq!(discover(&changed), None);
    }
}
