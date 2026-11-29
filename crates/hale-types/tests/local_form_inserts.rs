//! GH #2240: an insert into a growing form the call builds as a
//! `let`-bound literal and drops on return is the call's own, not an
//! accumulation. The form dissolves at the call's scope exit with what
//! was inserted; only a form the call returns, stores into a field,
//! sends, or hands to a callee that keeps it outlives the call.

use hale_types::alloc_summary::{summarize_identified, AllocSummary};

/// The summary of `src` alone, minted as `app.hl`.
fn summarize(src: &str) -> AllocSummary {
    let mut program = hale_syntax::parse_source(src).expect("parse");
    let ids = hale_types::snapshot::mint([("app.hl", &mut program)], &[]);
    summarize_identified(&[(&program, &ids)], &[])
}

/// The leak sites of `owner` (`Locus::fn`).
fn leaks_in(s: &AllocSummary, owner: &str) -> Vec<String> {
    s.leak_sites()
        .iter()
        .filter(|l| l.owner.display() == owner)
        .map(|l| format!("{:?} {:?} {:?}", l.kind, l.escape, l.reason))
        .collect()
}

/// A per-message handler that builds a `Bag`, inserts into it, and does
/// `BODY` with it; `Keeper` reads a bag it is handed, or keeps one.
fn handler(body: &str) -> String {
    format!(
        r#"
        type Msg {{ a: Int; }}

        @form(vec)
        locus Bag {{
            params {{ n: Int = 0; }}
            capacity {{ heap data of Int; }}
        }}

        locus Keeper {{
            params {{ held: Bag = Bag {{ }}; }}
            fn count(b: Bag) -> Int {{ return self.measure(b); }}
            fn measure(b: Bag) -> Int {{ return b.len(); }}
            fn keep(b: Bag) {{ self.held = b; }}
            fn pass(b: Bag) {{ self.keep(b); }}
        }}

        locus Handler {{
            params {{ k: Keeper = Keeper {{ }}; last: Bag = Bag {{ }}; }}
            bus {{ subscribe "in" as on_in of type Msg; }}
            fn on_in(m: Msg) {{
                let b = Bag {{ }};
                b.push(m.a);
                b.push(m.a + 1);
                {body}
            }}
        }}

        fn main() {{ Handler {{ }}; }}
    "#
    )
}

/// The issue's shape: the bag is built, filled with a fixed handful of
/// elements, read by a callee that keeps nothing of it (through a second
/// callee), and dropped. It used to be reported: an insert on any form
/// receiver read as a store that accumulates until the handler's locus
/// dissolves.
#[test]
fn an_insert_into_a_form_the_call_drops_is_no_accumulation() {
    let s = summarize(&handler("println(self.k.count(b));"));
    assert_eq!(leaks_in(&s, "Handler::on_in"), Vec::<String>::new());
}

/// The same in a loop of the call's own: the bag holds one element per
/// iteration, and all of it dies with the call.
#[test]
fn an_insert_in_the_call_s_own_loop_dies_with_the_call() {
    let s = summarize(&handler("let mut i = 0; while i < m.a { b.push(i); i = i + 1; } println(self.k.count(b));"));
    assert_eq!(leaks_in(&s, "Handler::on_in"), Vec::<String>::new());
}

/// The controls: a bag the call stores into a field, or hands to a
/// callee that keeps it (directly or through another callee), outlives
/// the call, and its inserts accumulate as before.
#[test]
fn an_insert_into_a_form_that_outlives_the_call_accumulates() {
    for body in ["self.last = b;", "self.k.keep(b);", "self.k.pass(b);"] {
        let s = summarize(&handler(body));
        let leaks = leaks_in(&s, "Handler::on_in");
        assert_eq!(leaks.len(), 2, "{body}: {leaks:?}");
        assert!(leaks.iter().all(|l| l.contains("CollectionInsert")), "{body}: {leaks:?}");
    }
}
