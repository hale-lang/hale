//! Check the complete source argument lists and constructor transitions.
//! The projection alone cannot grant a target binding.
use hale_frontend::{
    frontend::LoadMode,
    snapshot::{Config, Snapshot},
    source::Disk,
};
use hale_model::proof::structural::{Equations, Program, Value};
use hale_types::proof::structural::spine::{composition, register_pair, register_pass, Step};
use std::path::Path;
use Value::{Apply, Lit, Slot};

fn program(name: &str) -> Program {
    let file = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/lean/verification")
        .join(name);
    let snap = Snapshot::load(
        &file,
        LoadMode::WholeSeed,
        &Disk,
        Config::check(true, false),
    )
    .ok()
    .unwrap();
    snap.demand_model()
        .unwrap()
        .analyses
        .proof_bodies
        .structural
        .clone()
}

fn symbol(p: &Program, suffix: &str) -> usize {
    let found: Vec<_> = p
        .symbols
        .iter()
        .filter(|(name, _)| name.as_str() == suffix || name.ends_with(&format!("__{suffix}")))
        .map(|(_, i)| *i)
        .collect();
    assert_eq!(found.len(), 1, "{suffix}");
    found[0]
}

#[test]
fn checked_prefix_uses_four_distinct_words_and_every_output_tag() {
    let p = program("zlib.hl");
    let member = symbol(&p, "checkedPrefix");
    let (first, second) = register_pair(&p, member).unwrap();
    assert_eq!(first.machine.worker, symbol(&p, "limit"));
    assert_eq!(first.machine.forwarded, 1);
    assert_eq!(second.machine.worker, symbol(&p, "inspect"));
    assert_eq!(second.machine.forwarded, 3);
    assert!(second.machine.initial.is_empty());
    assert_eq!(first.steps.len(), 11);
    assert_eq!(second.steps.len(), 11);
    assert!(matches!(second.steps[0], Step::Test(..)));
    for tag in 1..10 {
        let Step::Return {
            call: None,
            output: Some((terminal, fields)),
        } = &second.steps[tag]
        else {
            panic!("unhandled terminal {tag}")
        };
        assert_eq!(*terminal, tag);
        assert!(fields.is_empty());
    }
    let Step::Return {
        call: Some(words),
        output: Some((tag, fields)),
    } = &second.steps[10]
    else {
        panic!("missing byte transition")
    };
    assert_eq!(*tag, 10);
    assert_eq!(fields, &[Some(Slot(4)), None]);
    assert_eq!(
        words,
        &[
            Slot(1),
            Apply(symbol(&p, "aStep"), vec![Slot(2), Slot(4)]),
            Apply(symbol(&p, "bStep"), vec![Slot(3), Slot(2), Slot(4)])
        ]
    );
    let c = composition(&p, member, |_| true).unwrap();
    assert_eq!(c.inner, first.machine.worker);
    assert_eq!(c.worker(), second.machine.worker);
}

#[test]
fn no_implicit_register_or_substitution_in_a_nested_call() {
    let p = program("zlib.hl");
    let member = symbol(&p, "checkedPrefix");
    for change in 0..4 {
        let mut q = p.clone();
        let Ok(Equations::Return(Apply(_, args))) = &mut q.functions[member].equations else {
            panic!()
        };
        match change {
            0 => args.swap(2, 3),
            1 => args[1] = Lit(0),
            2 => args[1] = Slot(1),
            _ => {
                let Apply(_, inner) = &mut args[0] else {
                    panic!()
                };
                inner[1] = Slot(3);
            }
        }
        assert!(register_pair(&q, member).is_none());
        assert!(composition(&q, member, |_| true).is_none());
    }
}

#[test]
fn packet_reader_preserves_the_terminal_and_input_child() {
    let mut p = program("paired_readings.hl");
    let sample = symbol(&p, "sample");
    let pass = register_pass(&p, sample).unwrap();
    assert_eq!(pass.machine.forwarded, 2);
    assert_eq!(pass.steps.len(), 2);
    assert!(matches!(pass.steps[0], Step::Test(..)));
    let restrict = symbol(&p, "restrict");
    let limit = register_pass(&p, restrict).unwrap();
    assert_eq!(limit.steps.len(), 5);
    let Ok(Equations::Cases(arms)) = &mut p.functions[restrict].equations else {
        panic!()
    };
    let Value::Branch(_, _, _, emit) = &mut arms[4] else {
        panic!()
    };
    let Value::Construct(_, _, fields) = emit.as_mut() else {
        panic!()
    };
    let Apply(_, args) = &mut fields[1] else {
        panic!()
    };
    assert_eq!(args[0], Slot(3));
    args[0] = Slot(0);
    assert!(register_pass(&p, restrict).is_none());
}
