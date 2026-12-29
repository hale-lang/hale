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
