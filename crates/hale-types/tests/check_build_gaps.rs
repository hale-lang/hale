//! Three shapes `hale check` passed and `hale build` refused, from a
//! verification pass over the project's technical articles: a `Drain<T>`
//! batch handler on a topic no `shm_ring` carries (GH #2434), an index on a
//! locus such as a `replicas` field (GH #2435), and a `Drain<T>` bound by
//! `let` (GH #2436). Each is refused at the check now.

#[path = "support/entries.rs"]
mod entries;
use entries::check_program;
use hale_syntax::parse_source;

fn messages(src: &str) -> Vec<String> {
    let prog = parse_source(src).expect("parse");
    check_program(&prog).into_iter().map(|d| d.message).collect()
}

#[test]
fn a_drain_handler_on_an_unbound_topic_is_refused() {
    let src = "type Update { n: Int = 0; }\ntopic Updates { payload: Update; subject: \"u\"; }\nlocus Agg {\n    params { total: Int = 0; }\n    bus { subscribe Updates as on_updates; }\n    fn on_updates(feed: Drain<Update>) { for u in feed { self.total = self.total + u.n; } }\n}\nfn main() { Agg { }; }\n";
    let got = messages(src);
    assert!(got.iter().any(|m| m.contains("`Drain<T>` batch handler") && m.contains("no binding carries this topic")), "{got:?}");
}

#[test]
fn an_index_on_a_locus_is_refused() {
    let src = "locus Worker {\n    params { n: Int = 0; }\n}\nmain locus App {\n    params { w: Worker = Worker { }; }\n    run() { println(self.w[0].n); }\n}\nfn main() { App { }; }\n";
    let got = messages(src);
    assert!(got.iter().any(|m| m.contains("`self.w[i]`") && m.contains("has no index")), "{got:?}");
}

#[test]
fn a_drain_bound_by_let_is_refused() {
    let src = "type Update { n: Int = 0; }\ntopic Updates { payload: Update; subject: \"u\"; }\nlocus Agg {\n    params { total: Int = 0; }\n    bus { subscribe Updates as on_updates; }\n    fn on_updates(feed: Drain<Update>) {\n        let f = feed;\n        for u in f { self.total = self.total + u.n; }\n    }\n}\nfn main() { Agg { }; }\n";
    let got = messages(src);
    assert!(got.iter().any(|m| m.contains("is no storable value")), "{got:?}");
}

#[test]
fn a_record_the_program_names_drain_something_is_its_own() {
    let src = "locus Update { params { x: Int = 0; } }\ntype Drain_Update { y: Int = 1; }\nfn main() {\n    let r = Drain_Update { y: 42 };\n    println(r.y);\n}\n";
    let got = messages(src);
    assert!(!got.iter().any(|m| m.contains("is no storable value")), "{got:?}");
}

/// #2466 review: a record the program declares as `Drain_Update` beside a
/// real `Drain<Update>` parameter leaves both as they are: the record binds,
/// the batch drain does not.
#[test]
fn a_drain_beside_a_record_named_like_it_is_still_refused() {
    let src = "type Update { n: Int = 0; }\ntype Drain_Update { label: Int = 0; }\ntopic Updates { payload: Update; subject: \"u\"; }\nlocus Agg {\n    params { total: Int = 0; }\n    bus { subscribe Updates as on_updates; }\n    fn on_updates(feed: Drain<Update>) {\n        let r = Drain_Update { label: 1 };\n        let f = feed;\n        for u in f { self.total = self.total + u.n + r.label; }\n    }\n}\nfn main() { Agg { }; }\n";
    let got = messages(src);
    let refused: Vec<&String> = got.iter().filter(|m| m.contains("is no storable value")).collect();
    assert_eq!(refused.len(), 1, "{got:?}");
    assert!(refused[0].starts_with("let `f`"), "{got:?}");
}

#[test]
fn an_index_on_a_generic_locus_is_refused() {
    let src = "locus Worker<T> { params { n: Int = 1; } }\nfn get(w: Worker<Int>) -> Int { return w[0].n; }\nfn main() { println(get(Worker<Int> { })); }\n";
    let got = messages(src);
    assert!(got.iter().any(|m| m.contains("`w[i]`") && m.contains("has no index")), "{got:?}");
}
