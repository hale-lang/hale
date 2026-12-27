use hale_frontend::{
    frontend::LoadMode,
    snapshot::{Config, Snapshot},
    source::Disk,
};
use hale_model::proof::structural::{Equations, Value};
use hale_types::proof::structural::spine::state_guard;
use std::path::Path;

#[test]
fn carried_state_checks_the_member_and_every_recursive_update() {
    let file = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/lean/verification/sliding_window.hl");
    let snap = Snapshot::load(
        &file,
        LoadMode::WholeSeed,
        &Disk,
        Config::check(true, false),
    )
    .ok()
    .unwrap();
    let mut p = snap
        .demand_model()
        .unwrap()
        .analyses
        .proof_bodies
        .structural
        .clone();
    let member = p.symbols["checkedWindowed"];
    let guard = state_guard(&p, member).unwrap();
    let helpers = guard.word_helpers(&p);
    let [a, b] = ["aStep", "bStep"].map(|name| {
        p.symbols
            .iter()
            .find(|(s, _)| s.ends_with(name))
            .map(|(_, i)| *i)
            .unwrap()
    });
    assert!(helpers.contains(&(b, vec![a, b])));
    assert!(helpers.contains(&(a, vec![a])));
    let stream = guard.stream(&p, member, b).unwrap();
    assert_eq!(stream.initial, [1, 0]);
    assert_eq!(stream.query.query, p.symbols["windowLoad"]);
    assert_eq!(stream.arms[7].query, None);
    assert_eq!(
        stream.arms[8].query,
        Some(vec![Value::Slot(7), Value::Slot(3)])
    );
    let read = Value::Apply(
        stream.query.query,
        vec![Value::Slot(2), Value::Slot(7), Value::Slot(3)],
    );
    assert_eq!(
        stream.arms[8].helper,
        Some(vec![Value::Slot(6), Value::Slot(5), read.clone()])
    );
    assert_eq!(stream.arms[8].update, Some(vec![read, Value::Slot(3)]));
    assert_eq!(guard.worker, p.symbols["streamCheckedWindow"]);
    assert_eq!((guard.state, guard.control, guard.stop), (2, 3, 0));
    assert_eq!(
        guard.updates.iter().copied().collect::<Vec<_>>(),
        [p.symbols["pushBounded"]]
    );
    assert_eq!(guard.input, 2);
    let update = p.symbols["pushBounded"];
    let prepend = guard.prepend(&p, update).unwrap();
    assert_eq!(prepend.tag, 1);
    assert_eq!(prepend.head, Value::Slot(0));
    assert_eq!(prepend.pass.machine.worker, p.symbols["trimStep"]);
    let saved = p.functions[update].equations.clone();
    let Ok(Equations::Return(Value::Branch(_, _, _, keep))) = &mut p.functions[update].equations
    else {
        panic!()
    };
    let Value::Apply(_, put) = keep.as_mut() else {
        panic!()
    };
    let Value::Apply(_, trim) = &mut put[1] else {
        panic!()
    };
    trim[1] = Value::Slot(0);
    assert!(guard.prepend(&p, update).is_none());
    // The reset invariant alone still holds with the wrong trim argument.
    assert!(state_guard(&p, member).is_some());
    p.functions[update].equations = saved;

    let original = p.functions[guard.worker].equations.clone();
    let Ok(Equations::Cases(rows)) = &mut p.functions[guard.worker].equations else {
        panic!()
    };
    // Change only the distance used by the sentinel check. Reads of
    // the emitted value and the next state must agree on every slot.
    let Value::Branch(_, _, _, distance) = &mut rows[8] else {
        panic!()
    };
    let Value::Branch(_, _, check, _) = distance.as_mut() else {
        panic!()
    };
    let Value::Branch(_, operands, _, _) = check.as_mut() else {
        panic!()
    };
    let Value::Apply(_, args) = &mut operands[0] else {
        panic!()
    };
    args[1] = Value::Slot(1);
    assert!(guard.stream(&p, member, b).is_none());
    p.functions[guard.worker].equations = original.clone();
    let Ok(Equations::Cases(rows)) = &mut p.functions[guard.worker].equations else {
        panic!()
    };
    // Change only the literal branch. The other recursive path is unchanged.
    let Value::Branch(_, _, _, emit) = &mut rows[7] else {
        panic!()
    };
    let Value::Construct(_, _, fields) = emit.as_mut() else {
        panic!()
    };
    let Value::Apply(_, args) = &mut fields[1] else {
        panic!()
    };
    args[3] = Value::Slot(4);
    assert!(state_guard(&p, member).is_none());
    p.functions[guard.worker].equations = original;
    let Ok(Equations::Return(Value::Apply(_, args))) = &mut p.functions[member].equations else {
        panic!()
    };
    args[3] = Value::Lit(0);
    assert!(state_guard(&p, member).is_none());
    let Ok(Equations::Return(Value::Apply(_, args))) = &mut p.functions[member].equations else {
        panic!()
    };
    args[3] = Value::Slot(guard.input);
    args[2] = Value::Construct(guard.family, 1, vec![Value::Lit(1), args[2].clone()]);
    assert!(state_guard(&p, member).is_none());
}

#[test]
fn direct_history_follows_the_selected_read_and_the_old_tail() {
    use hale_types::proof::structural::spine::Stream;
    let file = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/lean/verification/sliding_window.hl");
    let snap = Snapshot::load(
        &file,
        LoadMode::WholeSeed,
        &Disk,
        Config::check(true, false),
    )
    .ok()
    .unwrap();
    let mut p = snap
        .demand_model()
        .unwrap()
        .analyses
        .proof_bodies
        .structural
        .clone();
    let id = |name: &str| *p.symbols.iter().find(|(s, _)| s.ends_with(name)).unwrap().1;
    let (member, worker, update, query) = (id("windowed"), id("stream"), id("put"), id("at"));
    assert!(state_guard(&p, member).is_none());
    let flow = Stream::direct(&p, member).unwrap();
    assert_eq!(
        (flow.worker, flow.update, flow.query.query),
        (worker, update, query)
    );
    assert_eq!(flow.helper, None);
    assert!(flow.initial.is_empty());
    let run = Stream::direct(&p, p.symbols["copyRunUnbounded"]).unwrap();
    assert_eq!(run.empty, None);
    assert_eq!(run.arms[1].query, Some(vec![Value::Slot(3)]));
    assert_eq!(run.worker, p.symbols["copyRunUnbounded"]);

    let bounded = p.symbols["copyRunFromWindow"];
    assert!(Stream::direct(&p, bounded).is_none());
    let copy = Stream::trimmed(&p, bounded).unwrap();
    let trim = copy.trimmed.unwrap();
    assert_eq!(copy.worker, p.symbols["copyRunWindow"]);
    assert_eq!(trim.control, 4);
    assert_eq!(trim.prepend.pass.machine.worker, p.symbols["trimStep"]);
    assert_eq!(
        copy.arms[1].query,
        Some(vec![Value::Slot(3), Value::Slot(4)])
    );
    let saved = p.functions[bounded].equations.clone();
    let Ok(Equations::Return(Value::Apply(_, args))) = &mut p.functions[bounded].equations else {
        panic!()
    };
    let Value::Apply(_, prepare) = &mut args[2] else {
        panic!()
    };
    // Distance and window have identical types. Only one controls trimming.
    prepare[1] = Value::Slot(3);
    assert!(Stream::trimmed(&p, bounded).is_none());
    p.functions[bounded].equations = saved;

    assert_eq!(flow.arms[7].update, Some(vec![Value::Slot(4)]));
    assert_eq!(flow.arms[8].query, Some(vec![Value::Slot(4)]));
    assert!(Stream::direct(&p, p.symbols["checkedWindowed"]).is_none());

    let orig = p.functions[update].equations.clone();
    let Ok(Equations::Return(Value::Construct(_, _, fields))) = &mut p.functions[update].equations
    else {
        panic!()
    };
    fields[1] = Value::Construct(flow.state, flow.empty.unwrap(), vec![]);
    assert!(Stream::direct(&p, member).is_none());
    p.functions[update].equations = orig;
    let Ok(Equations::Cases(cases)) = &mut p.functions[worker].equations else {
        panic!()
    };
    let Value::Branch(_, _, _, allowed) = &mut cases[8] else {
        panic!()
    };
    let Value::Branch(_, operands, _, _) = allowed.as_mut() else {
        panic!()
    };
    let Value::Apply(_, args) = &mut operands[0] else {
        panic!()
    };
    args[1] = Value::Slot(3);
    assert!(Stream::direct(&p, member).is_none());
}
