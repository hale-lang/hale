//! Ordered run-hook evidence is anchored to the typed application.
#[path = "support/entries.rs"]
mod entries;

use hale_model::{
    proof::lifecycle::{Barrier, Reply, Step, Trace, Value},
    ApplicationModel, DispatchKind, FunctionId,
};
use hale_types::Bundle;
use std::collections::BTreeSet;

const SETTINGS: &str = include_str!("../../../tests/lean/verification/settings.hl");

fn derive(src: &str) -> ApplicationModel {
    let program = hale_syntax::parse_source(src).expect("parse");
    let bundle = Bundle::new([("app.hl".to_owned(), &program)].into_iter().collect());
    let model = entries::derive_application_model(&bundle);
    model.validate().expect("valid model");
    model
}
fn function(model: &ApplicationModel, name: &str) -> FunctionId {
    FunctionId(
        model
            .entities
            .functions
            .iter()
            .position(|f| f.name == name)
            .unwrap() as u32,
    )
}

fn trace<'a>(m: &'a ApplicationModel, name: &str) -> &'a Trace {
    let from = function(m, name);
    let trace = &m.analyses.proof_bodies.lifecycles[&from];
    assert_eq!(Some(trace.owner), m.entities.functions[from.index()].owner);
    let mut seen = BTreeSet::new();
    for step in &trace.steps {
        if let Step::Invoke { call, .. } = step {
            assert_eq!(call.from, from);
            assert_eq!(call.dispatch, DispatchKind::Direct);
            assert!(!call.in_loop && !call.unbounded);
            assert!(seen.insert(call.site));
            let mut rows = m
                .relations
                .calls
                .iter()
                .filter(|r| r.from == from && r.site == call.site);
            assert_eq!(rows.next(), Some(call));
            assert_eq!(rows.next(), None);
        }
    }
    trace
}

fn request(n: i64) -> Value {
    Value::Record {
        name: "Change".into(),
        fields: vec![("level".into(), Value::Int(n))],
    }
}

#[test]
fn settings_keeps_each_site_lookup_failure_reply_disposition_and_write() {
    let m = derive(SETTINGS);
    let steps = &trace(&m, "Device::run").steps;
    assert_eq!(steps.len(), 16);
    let binding = |i, n| {
        let Step::Bind { slot, ref value } = steps[i] else {
            panic!("missing binding at {i}")
        };
        assert_eq!(*value, request(n));
        slot
    };
    let first = binding(0, 18);
    let update = binding(10, 27);
    let mut slots = BTreeSet::from([first, update]);
    assert_eq!(slots.len(), 2);
    for (i, site, argument) in [
        (1, 0, Value::Local(first)),
        (2, 1, Value::Local(first)),
        (6, 5, request(-9)),
        (7, 6, Value::Local(first)),
        (11, 9, Value::Local(update)),
        (13, 10, Value::Local(update)),
    ] {
        let Step::Invoke {
            call,
            receiver,
            args,
            reply,
            fallback,
        } = &steps[i]
        else {
            panic!("step {i}")
        };
        assert_eq!(call.site, site);
        assert_eq!(call.to, function(&m, "Panel::apply"));
        assert_eq!(receiver, &["panel"]);
        assert_eq!(args, &[argument]);
        assert!(fallback.is_none());
        match reply {
            Reply::Discard => assert_eq!(site, 9),
            Reply::Bind(slot) => {
                assert_ne!(site, 9);
                assert!(slots.insert(*slot));
            }
        }
    }
    let Step::Invoke {
        call,
        receiver,
        args,
        reply: Reply::Bind(slot),
        fallback,
    } = &steps[3]
    else {
        panic!("missing lookup")
    };
    assert_eq!(call.site, 2);
    assert_eq!(call.to, function(&m, "Register::get"));
    assert_eq!(receiver, &["panel", "store"]);
    assert_eq!(args, &[Value::Int(7)]);
    assert!(slots.insert(*slot));
    assert_eq!(
        *fallback,
        Some(Value::Record {
            name: "Setting".into(),
            fields: vec![
                ("key".into(), Value::Int(0)),
                ("level".into(), Value::Int(-1))
            ]
        })
    );
    assert_eq!(
        steps[12],
        Step::Increment {
            path: vec!["journal_cursor".into()],
            by: 1
        }
    );
    for i in [4, 5, 8, 9, 14, 15] {
        assert_eq!(steps[i], Step::Barrier(Barrier::Assertion));
    }
}

const BOARD: &str = r#"
locus Gauge {
    params { value: Int = 0; }
    fn replace(next: Int) -> Int {
        let previous = self.value;
        self.value = next;
        return previous;
    }
    fn peek(delta: Int = 7) -> Int { return self.value + delta; }
}
main locus Board {
    params { east: Gauge = Gauge { }; west: Gauge = Gauge { }; count: Int = 1; }
    run() {
        let pulse = -3;
        let first = self.east.replace(pulse);
        let _ = self.west.replace(pulse);
        self.count += 2;
        let another = pulse;
        let next = self.east.replace(another);
        let omitted = self.east.peek();
        let last = self.east.replace(41);
    }
}
fn main() { Board { }; }
"#;

#[test]
fn same_method_different_receivers_and_an_explicit_local_copy() {
    let m = derive(BOARD);
    let steps = &trace(&m, "Board::run").steps;
    assert_eq!(steps.len(), 8, "{steps:?}");
    let Step::Bind {
        slot,
        value: Value::Int(-3),
    } = steps[0]
    else {
        panic!()
    };
    let Step::Bind {
        slot: copy,
        value: Value::Local(prior),
    } = steps[4]
    else {
        panic!()
    };
    assert_eq!(slot, prior);
    assert_ne!(slot, copy);
    let to = function(&m, "Gauge::replace");
    for (i, path, argument) in [
        (1, "east", Value::Local(slot)),
        (2, "west", Value::Local(slot)),
        (5, "east", Value::Local(copy)),
        (7, "east", Value::Int(41)),
    ] {
        let Step::Invoke {
            call,
            receiver,
            args,
            ..
        } = &steps[i]
        else {
            panic!("{steps:?}")
        };
        assert_eq!(call.to, to);
        assert_eq!(receiver, &[path]);
        assert_eq!(args, &[argument]);
    }
    assert_eq!(
        steps[3],
        Step::Increment {
            path: vec!["count".into()],
            by: 2
        }
    );
    // The omitted argument may execute a default. Preserve the later
    // independent call and refuse to cross the unknown evaluation.
    assert_eq!(steps[6], Step::Barrier(Barrier::Unresolved));
}

#[test]
fn unrelated_writes_and_control_effects_never_turn_into_private_increments() {
    for (statement, expected) in [
        (
            "self.journal_cursor = 1;",
            Barrier::Write(vec!["journal_cursor".into()]),
        ),
        (
            "self.panel.store.level = 1;",
            Barrier::Write(vec!["panel".into(), "store".into(), "level".into()]),
        ),
        (
            "self.journal_cursor = self.panel.store.level + 1;",
            Barrier::Write(vec!["journal_cursor".into()]),
        ),
        (
            "self.journal_cursor = self.journal_cursor - 1;",
            Barrier::Write(vec!["journal_cursor".into()]),
        ),
        (
            "if self.journal_cursor == 0 { self.journal_cursor = 1; }",
            Barrier::Unsupported,
        ),
        ("let alias = self.panel;", Barrier::Alias),
        ("let mut scratch = 3;", Barrier::Mutable),
    ] {
        let src = SETTINGS.replace("self.journal_cursor = self.journal_cursor + 1;", statement);
        let m = derive(&src);
        let steps = &trace(&m, "Device::run").steps;
        assert_eq!(steps[12], Step::Barrier(expected), "{statement}");
        assert!(matches!(
            steps[11],
            Step::Invoke {
                reply: Reply::Discard,
                ..
            }
        ));
        assert!(matches!(
            steps[2],
            Step::Invoke {
                reply: Reply::Bind(_),
                ..
            }
        ));
    }
}

#[test]
fn separate_equal_literals_do_not_identify_request_locals() {
    let src = SETTINGS.replace(
        "let receipt = self.panel.apply(update);",
        "let fresh = Change { level: 27 }; let receipt = self.panel.apply(fresh);",
    );
    let m = derive(&src);
    let steps = &trace(&m, "Device::run").steps;
    let Step::Bind { slot: original, .. } = steps[10] else {
        panic!()
    };
    let Step::Bind { slot: fresh, .. } = steps[13] else {
        panic!()
    };
    assert_ne!(original, fresh);
    assert!(matches!(&steps[11], Step::Invoke{args,..} if args==&[Value::Local(original)]));
    assert!(matches!(&steps[14], Step::Invoke{args,..} if args==&[Value::Local(fresh)]));
}

#[test]
fn mutable_or_indirect_uses_are_never_direct_requests() {
    let src = SETTINGS.replace("let update = Change", "let mut update = Change");
    let m = derive(&src);
    let steps = &trace(&m, "Device::run").steps;
    assert_eq!(steps[10], Step::Barrier(Barrier::Mutable));
    assert_eq!(steps[11], Step::Barrier(Barrier::Alias));
    assert_eq!(steps[13], Step::Barrier(Barrier::Alias));
    let src = SETTINGS.replace(
        "let receipt = self.panel.apply(update);",
        "let alias = self.panel; let receipt = alias.apply(update);",
    );
    let m = derive(&src);
    let steps = &trace(&m, "Device::run").steps;
    assert_eq!(steps[13], Step::Barrier(Barrier::Alias));
    assert!(matches!(
        steps[14],
        Step::Barrier(Barrier::Alias | Barrier::Unresolved)
    ));
    assert!(matches!(steps[11], Step::Invoke { .. }));
}

#[test]
fn later_local_writes_cannot_erase_completed_calls() {
    let src = SETTINGS.replace(
        "let update = Change { level: 27 };",
        "let mut update = Change { level: 27 }; update.level = 28;",
    );
    let m = derive(&src);
    let steps = &trace(&m, "Device::run").steps;
    assert!(matches!(steps[1], Step::Invoke { .. }), "{steps:?}");
    assert!(matches!(steps[2], Step::Invoke { .. }));
    assert_eq!(steps[10], Step::Barrier(Barrier::Mutable));
    assert_eq!(steps[11], Step::Barrier(Barrier::Mutable));
    assert_eq!(steps[12], Step::Barrier(Barrier::Alias));
}

#[test]
fn writing_through_a_local_alias_invalidates_an_earlier_record() {
    let src=SETTINGS.replace(
        "self.journal_cursor = self.journal_cursor + 1;",
        "let mut staged = update; staged.level = 28;"
    ).replace(
        "let receipt = self.panel.apply(update);",
        "let receipt = self.panel.apply(update); let fresh = Change { level: 3 }; let again = self.panel.apply(fresh);"
    );
    let m = derive(&src);
    let steps = &trace(&m, "Device::run").steps;
    assert!(matches!(steps[11], Step::Invoke { .. }));
    assert_eq!(steps[12], Step::Barrier(Barrier::Mutable));
    assert_eq!(steps[13], Step::Barrier(Barrier::Mutable));
    // Immutable local spelling alone cannot prove a stable request after
    // the write. A newly constructed request is independent.
    assert_eq!(steps[14], Step::Barrier(Barrier::Alias));
    let Step::Bind { slot, .. } = steps[15] else {
        panic!("{steps:?}")
    };
    assert!(matches!(&steps[16], Step::Invoke{args,..} if args==&[Value::Local(slot)]));
    // Preserving source occurrences does not authorize the independently
    // judged method. Its whole-program borrowed-field guard still applies.
    let handler = function(&m, "Panel::apply");
    assert!(m
        .analyses
        .proof_bodies
        .adapters
        .iter()
        .any(|(id, body)| *id == handler
            && matches!(body, Err("possible write through a borrowed record"))));
}

#[test]
fn writes_in_methods_keep_the_borrowed_argument_guard() {
    let src = SETTINGS.replace(
        "let prior = self.commit(change.level);",
        "let mut staged = change; staged.level = 42; let prior = self.commit(change.level);",
    );
    let m = derive(&src);
    let steps = &trace(&m, "Device::run").steps;
    assert_eq!(steps[0], Step::Barrier(Barrier::Alias));
    assert_eq!(steps[1], Step::Barrier(Barrier::Alias));
    assert_eq!(steps[2], Step::Barrier(Barrier::Alias));
}

#[test]
fn saving_a_reply_is_distinct_from_an_explicit_discard() {
    let src = SETTINGS.replace(
        "let _ = self.panel.apply(update);",
        "let ignored = self.panel.apply(update);",
    );
    let m = derive(&src);
    let steps = &trace(&m, "Device::run").steps;
    assert!(matches!(
        steps[11],
        Step::Invoke {
            reply: Reply::Bind(_),
            ..
        }
    ));
    assert!(matches!(
        steps[13],
        Step::Invoke {
            reply: Reply::Bind(_),
            ..
        }
    ));
}

#[test]
fn nested_calls_are_not_simple_assertions() {
    let src = SETTINGS.replace(
        "std::test::assert(row.key == 7 && row.level == 18, \"one stored setting\");",
        "std::test::assert(self.panel.apply(request).previous == 18, \"nested call\");",
    );
    let m = derive(&src);
    let steps = &trace(&m, "Device::run").steps;
    assert_eq!(steps[5], Step::Barrier(Barrier::Unsupported));
    assert!(matches!(steps[6], Step::Invoke { .. }));
    assert_eq!(steps[7], Step::Barrier(Barrier::Alias));
    assert!(matches!(
        steps[11],
        Step::Invoke {
            reply: Reply::Discard,
            ..
        }
    ));
}
