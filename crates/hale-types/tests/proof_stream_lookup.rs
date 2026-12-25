//! The projection must retain the ordered source register vector, even
//! if a particular command would give two of these words equal values.
use hale_frontend::snapshot::{Config, Snapshot};
use hale_model::proof::structural::{Op, Program, Value};
use hale_types::proof::structural::spine::{lookup, Step};

const SOURCE: &str = include_str!("../../../tests/lean/verification/window_reading.hl");

fn project(src: &str) -> Program {
    let program = hale_syntax::parse_source(src).expect("ordinary Hale");
    let Ok(snap) = Snapshot::from_program(program, vec![], Config::check(true, false)) else {
        panic!("snapshot")
    };
    snap.demand_model()
        .expect("checked source")
        .analyses
        .proof_bodies
        .structural
        .clone()
}
fn next(s: &Step) -> &[Value] {
    match s {
        Step::Test(_, _, _, no) => next(no),
        Step::Return {
            call: Some(words),
            output: None,
        } => words,
        _ => panic!("expected a call returning the child's word"),
    }
}
#[test]
fn scalar_lookup_keeps_both_updates_and_projects_the_inner_argument() {
    let p = project(SOURCE);
    let q = lookup(&p, p.symbols["sample"]).unwrap();
    assert_eq!(q.slots, [2]);
    assert_eq!(q.producer.machine.worker, p.symbols["front"]);
    assert_eq!(q.read.query, p.symbols["scan"]);
    let dec = |i| Value::Binary(Op::Sub, Value::Slot(i).into(), Value::Lit(1).into());
    assert_eq!(next(&q.read.reads[1]), &[dec(1), dec(2)]);
    assert!(q.read.masks.contains(&4095));

    let p = project(&SOURCE.replace("front(xs, room), pos", "front(xs, pos), pos"));
    assert_eq!(lookup(&p, p.symbols["sample"]).unwrap().slots, [1]);
}
#[test]
fn changed_caller_arguments_are_never_invented_or_discarded() {
    for update in [
        "scan(front(xs, room), room, pos)",
        "scan(front(xs, 4), pos, room)",
        "scan(front(xs, room), pos + 1, room)",
    ] {
        let p = project(&SOURCE.replace("scan(front(xs, room), pos, room)", update));
        assert!(lookup(&p, p.symbols["sample"]).is_none(), "{update}");
    }
}
