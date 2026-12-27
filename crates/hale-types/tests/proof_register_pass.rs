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

#[test]
fn each_argument_has_its_own_evaluation_path() {
    use hale_types::proof::structural::spine::{strict_call, Reach::*};
    let mut p = program("zlib.hl");
    let caller = symbol(&p, "framedBlock");
    let bits = symbol(&p, "bits");
    let parse = Apply(bits, vec![Slot(0)]);
    let root = strict_call(&p, caller, &[]).unwrap();
    assert_eq!(root.function, symbol(&p, "blocks"));
    assert_eq!(root.arguments, &[parse.clone(), parse.clone()]);
    assert!(matches!(&root.steps[..], [Inside, Next(a), Next(b)] if *a == parse && *b == parse));

    let first = strict_call(&p, caller, &[0]).unwrap();
    let second = strict_call(&p, caller, &[1]).unwrap();
    for edge in [&first, &second] {
        assert_eq!(edge.function, bits);
        assert_eq!(edge.arguments, &[Slot(0)]);
    }
    assert!(matches!(&first.steps[..], [Inside, First, Next(Slot(0))]));
    assert!(matches!(&second.steps[..],
        [Inside, Next(before), First, Next(Slot(0))] if *before == parse));
    assert!(strict_call(&p, caller, &[2]).is_none());
    assert!(strict_call(&p, caller, &[1, 0]).is_none());
    assert!(strict_call(&p, bits, &[]).is_none());

    // Keep the same callee, but give its second occurrence a different
    // input. A proof of the first occurrence cannot supply this one.
    let changed = Apply(symbol(&p, "encode"), vec![Slot(0)]);
    let Ok(Equations::Return(Apply(_, args))) = &mut p.functions[caller].equations else {
        panic!()
    };
    args[1] = Apply(bits, vec![changed.clone()]);
    let other = strict_call(&p, caller, &[1]).unwrap();
    assert_eq!(other.arguments, &[changed]);
    assert_ne!(
        other.arguments,
        strict_call(&p, caller, &[0]).unwrap().arguments
    );
}

#[test]
fn strict_calls_stop_at_the_selected_argument_in_the_same_frame() {
    use hale_types::proof::structural::spine::{strict_call, Reach::*};
    let p = program("staged_stream.hl");
    let caller = symbol(&p, "group4");
    let mark = symbol(&p, "mark");
    let inner = strict_call(&p, caller, &[0, 0, 0]).unwrap();
    assert_eq!(inner.function, mark);
    assert_eq!(inner.arguments, &[Slot(0), Slot(1)]);
    assert!(matches!(
        &inner.steps[..],
        [Inside, First, First, First, Next(Slot(0)), Next(Slot(1))]
    ));
    assert!(strict_call(&p, caller, &[0, 0, 0, 0]).is_none());
    assert!(strict_call(&p, caller, &[0, 0, 1]).is_none());
    assert!(strict_call(&p, mark, &[]).is_none());
}

#[test]
fn framing_uses_the_inspected_result_and_original_budget() {
    use hale_types::proof::structural::spine::{strict_call, Reach::*};
    let mut p = program("zlib.hl");
    let caller = symbol(&p, "readBytes");
    let reader = symbol(&p, "windowed");
    let selected = strict_call(&p, caller, &[1, 0]).unwrap();
    assert_eq!(selected.function, reader);
    assert_eq!(selected.arguments[1], Slot(1));
    assert_eq!(
        selected.arguments[2],
        Apply(symbol(&p, "allowance"), vec![Slot(0)])
    );
    assert!(matches!(
        &selected.steps[..],
        [
            Inside,
            Next(Slot(0)),
            First,
            First,
            Next(_),
            Next(Slot(1)),
            Next(_)
        ]
    ));
    let consumer = strict_call(&p, caller, &[1]).unwrap();
    assert_eq!(consumer.function, symbol(&p, "inspect"));
    assert_eq!(
        consumer.arguments[0],
        Apply(reader, selected.arguments.to_vec())
    );
    assert_eq!(&consumer.arguments[2..], &[Lit(1), Lit(0)]);
    assert_eq!(
        strict_call(&p, caller, &[1, 1]).unwrap().function,
        symbol(&p, "trailer")
    );

    // Even when the same call is present under a guard, its execution
    // cannot be inferred by stepping into an arbitrary arm.
    let Ok(Equations::Return(Apply(_, args))) = &mut p.functions[caller].equations else {
        panic!()
    };
    let left = args[1].clone();
    args[1] = Value::Branch(
        hale_model::proof::Compare::Eq,
        Box::new([Slot(1), Lit(0)]),
        Box::new(left.clone()),
        Box::new(left),
    );
    assert!(strict_call(&p, caller, &[1]).is_none());
    assert!(strict_call(&p, caller, &[1, 0]).is_none());
}
