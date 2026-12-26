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
    assert_eq!(guard.worker, p.symbols["streamCheckedWindow"]);
    assert_eq!((guard.state, guard.control, guard.stop), (2, 3, 0));
    assert_eq!(
        guard.updates.into_iter().collect::<Vec<_>>(),
        [p.symbols["pushBounded"]]
    );
    assert_eq!(guard.input, 2);
    let original = p.functions[guard.worker].equations.clone();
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
