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

#[test]
fn paired_codes_preserve_both_fields_and_reset() {
    use hale_types::proof::structural::spine::token_codes;
    let shared = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../tests/lean/verification/deflate/shared.hl"
    ));
    let fixed = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../tests/lean/verification/deflate/fixed.hl"
    ));
    let src = format!(
        "{shared}\n{}\ngroup decoders = {{ fused }};\nclaims {{ expansion: require refines(all decoders, expected); }}\nfn main() {{}}",
        fixed.split_once("fn block(").unwrap().0
    );
    let discover = |s: &str| {
        let snapshot = project(s);
        let ir = &snapshot
            .demand_model()
            .unwrap()
            .analyses
            .proof_bodies
            .structural;
        let exp = Expansion::project(ir, ir.symbols["bits"]).unwrap();
        token_codes(
            ir,
            ir.symbols["parse"],
            exp.tape.cell,
            &[1, 0, 0, 0, 1, 1, 1],
            [1, 2],
            6,
        )
    };
    let book = discover(&src).unwrap();
    let rows = |xs: &[hale_types::proof::structural::spine::FieldCode]| {
        xs.iter()
            .map(|x| (x.width, x.code, x.extra, x.base))
            .collect::<Vec<_>>()
    };
    let l = rows(&book.first);
    let d = rows(&book.second);
    assert_eq!((l.len(), d.len()), (29, 30));
    assert_eq!(
        (l[0], l[22], l[23]),
        ((7, 1, 0, 3), (7, 23, 4, 99), (8, 192, 4, 115))
    );
    assert_eq!((l[27], l[28]), ((8, 196, 5, 227), (8, 197, 0, 258)));
    assert_eq!((d[0], d[29]), ((5, 0, 0, 1), (5, 29, 13, 24577)));
    for changed in [
        src.replace("weight * 2", "weight * 3"),
        src.replace("len + x * weight", "len + x"),
        src.replace("p + x * weight", "p + weight"),
        src.replace("copies(len, p +", "copies(0, p +"),
        src.replace("0, 1, framed, last))", "0, 1, framed, 1))"),
    ] {
        assert_ne!(changed, src);
        assert!(discover(&changed).is_none());
    }
}

#[test]
fn station_pairs_carry_the_first_channel_and_forward_the_key() {
    use hale_types::proof::structural::spine::token_codes;
    let src = concat!(
        include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../tests/lean/verification/station_channels.hl"
        )),
        r#"
fn post(a: Int, b: Int, t: Samples) -> Samples { return push(a, push(b, t)); }
fn paired(xs: Samples, stage: Int, key: Int, n: Int, acc: Int, saved: Int) -> Samples {
    return match xs.node {
        Link::End -> Samples { node: Link::End },
        Link::Next(b, t) -> if stage == 0 {
            paired(t, 1, key, 0, 0, b + 1)
        } else { post(saved, b + 10, paired(t, 0, key, 0, 0, 0)) },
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
        token_codes(
            ir,
            ir.symbols["paired"],
            exp.tape.cell,
            &[0, 1, 0, 0, 0],
            [2, 3],
            1,
        )
    };
    let book = discover(src).unwrap();
    assert_eq!(
        book.first.iter().map(|x| x.base).collect::<Vec<_>>(),
        [1, 2]
    );
    assert_eq!(
        book.second.iter().map(|x| x.base).collect::<Vec<_>>(),
        [10, 11]
    );
    for changed in [
        src.replace("post(saved,", "post(key,"),
        src.replace("paired(t, 0, key,", "paired(t, 0, 1,"),
        src.replace("paired(t, 0, key,", "paired(xs, 0, key,"),
    ] {
        assert_ne!(changed, src);
        assert!(discover(&changed).is_none());
    }
}
