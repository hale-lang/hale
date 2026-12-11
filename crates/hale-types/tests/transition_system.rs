//! F.69 (LN4; F.41's second phase): the `transitions` and `runs_under`
//! relations, and the transition system `Sys` read off them.

#[path = "support/entries.rs"]
mod entries;

use hale_model::{ApplicationModel, Trigger};
use hale_types::sys::{self, Var};

fn model(src: &str) -> ApplicationModel {
    let snap = entries::load_files(&[("main.hl", src)], hale_frontend::snapshot::Config::check(true, false));
    let ds: Vec<String> = entries::checked(&snap).into_iter().map(|d| d.message).filter(|m| !m.contains("no subscriber")).collect();
    assert!(ds.is_empty(), "the program checks clean: {ds:#?}");
    let m = entries::model_of(&snap, &[]);
    m.validate().expect("the model validates");
    m
}

fn errors(src: &str) -> Vec<String> {
    let snap = entries::load_files(&[("main.hl", src)], hale_frontend::snapshot::Config::check(true, false));
    entries::checked(&snap).into_iter().map(|d| d.message).filter(|m| !m.contains("no subscriber")).collect()
}

/// Each transition as `trigger => subject lo..hi, …`, the trigger in the
/// author's terms.
fn rows(m: &ApplicationModel) -> Vec<String> {
    let e = &m.entities;
    let sys = sys::derive(m);
    m.relations
        .transitions
        .iter()
        .enumerate()
        .map(|(i, t)| {
            assert!(sys.steps.iter().any(|s| s.transition == i), "a step per transition");
            let mut out = sys::describe_transition(m, i);
            let outs: Vec<String> = t
                .outputs
                .iter()
                .map(|o| {
                    let hi = o.hi.map_or_else(|| "*".to_string(), |h| h.to_string());
                    format!("{} {}..{}", sys::subject_display(m, o.subject), o.lo, hi)
                })
                .collect();
            if !outs.is_empty() {
                out.push_str(&format!(" => {}", outs.join(", ")));
            }
            if !t.spawns.is_empty() {
                let sp: Vec<&str> = t.spawns.iter().map(|l| e.loci[l.index()].display.as_str()).collect();
                out.push_str(&format!(" spawns {}", sp.join(", ")));
            }
            if !t.writes.is_empty() {
                out.push_str(&format!(" writes {}", t.writes.join(", ")));
            }
            if let Some(u) = &t.unknown {
                out.push_str(&format!(" unknown ({u})"));
            }
            out
        })
        .collect()
}

const PROTOCOL: &str = r#"
type Ask { n: Int = 0; }
topic Requests { payload: Ask; subject: "rr.requests"; }
topic Replies { payload: Ask; subject: "rr.replies"; }

locus Server {
    params { served: Int = 0; }
    bus { subscribe Requests as on_request; publish Replies; }
    fn on_request(a: Ask) {
        let back = a;
        Replies <- back;
        self.served = self.served + 1;
    }
}

locus Client {
    params { got: Int = 0; }
    bus { publish Requests; subscribe Replies as on_reply; }
    fn on_reply(a: Ask) { self.got = self.got + a.n; }
    birth() { Requests <- Ask { n: 1 }; }
}

main locus App {
    params { server: Server = Server { }; client: Client = Client { }; }
}

fn main() { App { }; }
"#;

#[test]
fn each_step_is_a_row_with_what_it_sends() {
    let m = model(PROTOCOL);
    let rows = rows(&m);
    assert!(rows.contains(&"`fn main`".to_string()), "{rows:#?}");
    assert!(rows.contains(&"the birth of `Server`".to_string()), "{rows:#?}");
    // A struct literal's defaults may call: the send is not definite.
    assert!(rows.contains(&"the birth of `Client` => Requests 0..1".to_string()), "{rows:#?}");
    // A send of a name after a `let` is.
    assert!(
        rows.contains(&"the delivery of `Requests` to `Server::on_request` => Replies 1..1 writes served".to_string()),
        "{rows:#?}"
    );
    assert!(rows.contains(&"the delivery of `Replies` to `Client::on_reply` writes got".to_string()), "{rows:#?}");
    assert!(m.relations.transitions.iter().all(|t| t.unknown.is_none()));
}

#[test]
fn a_send_through_a_helper_in_a_loop_or_a_recursion_has_no_bound() {
    let src = r#"
type Tick { n: Int = 0; }
topic Ticks { payload: Tick; subject: "t.ticks"; }

locus Pump {
    bus { publish Ticks; }
    fn once(n: Int) { Ticks <- Tick { n: n }; }
    fn many(k: Int) {
        for i in 0..k { self.once(i); }
    }
    fn down(k: Int) {
        if k > 0 {
            Ticks <- Tick { n: k };
            self.down(k - 1);
        }
    }
    birth() {
        self.once(1);
        self.once(2);
    }
    run() { self.many(3); }
    drain() { self.down(2); }
}

locus Sink {
    bus { subscribe Ticks as on_tick; }
    fn on_tick(t: Tick) { }
}

main locus App { params { p: Pump = Pump { }; s: Sink = Sink { }; } }
fn main() { App { }; }
"#;
    let m = model(src);
    let rows = rows(&m);
    // Two calls of a helper that sends once: at most twice, at least never
    // (the send is the helper's, not the step's own).
    assert!(rows.contains(&"the birth of `Pump` => Ticks 0..2".to_string()), "{rows:#?}");
    assert!(rows.contains(&"`Pump`'s `run` => Ticks 0..*".to_string()), "{rows:#?}");
    assert!(rows.contains(&"the teardown of `Pump` => Ticks 0..*".to_string()), "{rows:#?}");
}

#[test]
fn a_failure_handler_s_outputs_are_unknown() {
    let src = r#"
type Note { n: Int = 0; }
topic Notes { payload: Note; subject: "n.notes"; }
locus Worker {
    bus { publish Notes; }
    run() { Notes <- Note { n: 1 }; }
}
main locus App {
    params { w: Worker = Worker { }; failed: Int = 0; }
    on_failure(c: Worker, err: ClosureViolation) { self.failed = self.failed + 1; }
}
fn main() { App { }; }
"#;
    let m = model(src);
    let rows = rows(&m);
    let failure = rows.iter().find(|r| r.starts_with("the failure handler")).unwrap_or_else(|| panic!("{rows:#?}"));
    assert!(failure.contains("unknown ("), "{failure}");
}

#[test]
fn a_step_that_builds_a_locus_spawns_it() {
    let src = r#"
type Job { n: Int = 0; }
topic Jobs { payload: Job; subject: "j.jobs"; }
locus Task {
    params { n: Int = 0; }
    run() { }
}
locus Boss {
    bus { subscribe Jobs as on_job; }
    accept(t: Task) { }
    fn on_job(j: Job) { Task { n: j.n }; }
}
main locus App {
    params { b: Boss = Boss { }; }
    bus { publish Jobs; }
    run() { Jobs <- Job { n: 1 }; }
}
fn main() { App { }; }
"#;
    let m = model(src);
    let rows = rows(&m);
    assert!(rows.contains(&"the delivery of `Jobs` to `Boss::on_job` spawns Task".to_string()), "{rows:#?}");
    // A spawned locus's births are bounded by its spawns, not by its exact
    // instances (it has none).
    let sys = sys::derive(&m);
    let task = m.entities.loci.iter().position(|l| l.display == "Task").expect("Task");
    let birth = sys
        .steps
        .iter()
        .find(|s| {
            let t = &m.relations.transitions[s.transition];
            t.trigger == Trigger::Birth && t.locus.map(|l| l.index()) == Some(task)
        })
        .expect("Task's birth");
    let born = sys.index(&Var::Born(hale_model::LocusDeclId(task as u32))).unwrap();
    let spawned = sys.index(&Var::Spawned(hale_model::LocusDeclId(task as u32))).unwrap();
    let g = &birth.guard[0];
    assert_eq!((g.coeff(born), g.coeff(spawned), g.konst), (-1, 1, -1));
}

/// A guard in the author's terms.
fn guard_text(m: &ApplicationModel, s: &sys::Sys, step: usize) -> Vec<String> {
    s.steps[step]
        .guard
        .iter()
        .map(|l| {
            let terms: Vec<String> = l.terms.iter().map(|(v, a)| format!("{a}*{}", s.describe(m, *v))).collect();
            format!("{} + {} >= 0", terms.join(" + "), l.konst)
        })
        .collect()
}

#[test]
fn the_system_counts_sends_into_each_subscription() {
    // The client is born first, so the server's replies reach it exactly.
    let src = PROTOCOL.replace(
        "params { server: Server = Server { }; client: Client = Client { }; }",
        "params { client: Client = Client { }; server: Server = Server { }; }",
    );
    let m = model(&src);
    let s = sys::derive(&m);
    let e = &m.entities;
    let sub = |name: &str| m.relations.subscribes.iter().position(|x| e.functions[x.handler.index()].display == name).unwrap();
    let subject = |p: &str| hale_model::SubjectId(e.subjects.iter().position(|x| x.pattern == p).unwrap() as u32);
    let pending = s.index(&Var::Pending(sub("Server::on_request"))).unwrap();
    let delivered = s.index(&Var::Delivered(sub("Server::on_request"))).unwrap();
    let replies = s.index(&Var::Pending(sub("Client::on_reply"))).unwrap();
    let published = |p: &str| s.index(&Var::Published(subject(p))).unwrap();
    let steps = |what: &str| -> Vec<usize> { (0..s.steps.len()).filter(|i| sys::describe_step(&m, &s, *i) == what).collect() };
    let row = |what: &str| m.relations.transitions.iter().enumerate().position(|(i, _)| sys::describe_transition(&m, i) == what).unwrap();
    // The client's birth owes at most one request; its send puts at most
    // one in the server's queue: the server, born after it, may not be
    // subscribed yet.
    let birth = steps("the birth of `Client`");
    assert_eq!(birth.len(), 1);
    let owed_req = s.index(&Var::Owed(row("the birth of `Client`"), subject("rr.requests"))).unwrap();
    assert_eq!(s.effect(birth[0], owed_req), (0, Some(1)));
    assert_eq!(s.effect(birth[0], pending), (0, Some(0)), "the birth sends nothing itself");
    let send = steps("a send of `Requests` by the birth of `Client`");
    assert_eq!(send.len(), 1);
    assert_eq!(s.effect(send[0], owed_req), (-1, Some(-1)));
    assert_eq!(s.effect(send[0], published("rr.requests")), (1, Some(1)));
    assert_eq!(s.effect(send[0], pending), (0, Some(1)));
    // A delivery takes one and owes exactly one reply; the reply reaches
    // the client exactly while nothing is torn down, after a teardown at
    // most once.
    let deliver = steps("the delivery of `Requests` to `Server::on_request`");
    assert_eq!(deliver.len(), 1);
    let owed_rep = s.index(&Var::Owed(row("the delivery of `Requests` to `Server::on_request`"), subject("rr.replies"))).unwrap();
    assert_eq!(s.effect(deliver[0], pending), (-1, Some(-1)));
    assert_eq!(s.effect(deliver[0], delivered), (1, Some(1)));
    assert_eq!(s.effect(deliver[0], owed_rep), (1, Some(1)));
    let g = guard_text(&m, &s, deliver[0]);
    assert!(g.contains(&"1*pending(Requests at Server::on_request) + -1 >= 0".to_string()), "{g:#?}");
    assert!(g.contains(&"1*born(Server) + -1*ended(Server) + -1 >= 0".to_string()), "{g:#?}");
    let reply = steps("a send of `Replies` by the delivery of `Requests` to `Server::on_request`");
    assert_eq!(reply.len(), 2, "an exact and a torn variant");
    for r in &reply {
        let g = guard_text(&m, &s, *r);
        assert!(g.iter().any(|x| x.starts_with("1*owed(Replies, the delivery of `Requests` to `Server::on_request`)")), "{g:#?}");
        if g.contains(&"-1*torn + 0 >= 0".to_string()) {
            assert_eq!(s.effect(*r, replies), (1, Some(1)));
        } else {
            assert!(g.contains(&"1*torn + -1 >= 0".to_string()), "{g:#?}");
            assert_eq!(s.effect(*r, replies), (0, Some(1)));
        }
    }
    // Births follow the static tower: the client, then the server, then
    // the app; each once.
    let sorted = |mut v: Vec<String>| {
        v.sort();
        v
    };
    let sb = steps("the birth of `Server`");
    assert_eq!(sorted(guard_text(&m, &s, sb[0])), vec!["-1*born(Server) + 0 >= 0".to_string(), "1*born(Client) + -1 >= 0".to_string()]);
    let ab = steps("the birth of `App`");
    assert_eq!(sorted(guard_text(&m, &s, ab[0])), vec!["-1*born(App) + 0 >= 0".to_string(), "1*born(Server) + -1 >= 0".to_string()]);
}

#[test]
fn the_birth_order_is_the_static_tower_s() {
    let src = r#"
locus Leaf { params { tag: String = "leaf"; } }
locus Mid { params { a: Leaf = Leaf { tag: "a" }; b: Leaf = Leaf { tag: "b" }; } }
main locus App {
    params { x: Leaf = Leaf { tag: "x" }; m: Mid = Mid { }; y: Leaf = Leaf { tag: "y" }; }
}
fn main() { App { }; }
"#;
    let m = model(src);
    let order = sys::BirthOrder::of(&m);
    let paths: Vec<Vec<String>> = order
        .chains
        .iter()
        .map(|c| c.iter().map(|i| m.entities.locus_instances[*i].path.clone()).collect())
        .collect();
    // Each field in declaration order, its subtree first, the parent last
    // (what the runtime prints: x, m.a, m.b, m, y, App).
    let tails: Vec<String> = paths[0].iter().map(|p| p.split_once('.').map_or(p.clone(), |(_, t)| t.to_string())).collect();
    assert_eq!(tails, vec!["x", "m.a", "m.b", "m", "y", "App"], "{paths:#?}");
}

const PRINCIPALS: &str = r#"
principal operator holds reviewer;
principal reviewer holds auditor;
principal auditor;

locus Audit { params { n: Int = 0; } }

@runs_under(reviewer)
locus Review {
    params { audit: Audit = Audit { }; }
}

locus Plain { params { n: Int = 0; } }

main locus App {
    params { review: Review = Review { }; plain: Plain = Plain { }; }
}
fn main() { App { }; }
"#;

#[test]
fn every_instance_runs_under_its_own_principal_or_its_owner_s() {
    let m = model(PRINCIPALS);
    let e = &m.entities;
    let names: Vec<(String, bool, Vec<String>)> = e
        .principals
        .iter()
        .map(|p| (p.name.clone(), p.implicit, p.holds.iter().map(|h| e.principals[h.index()].name.clone()).collect()))
        .collect();
    assert_eq!(
        names,
        vec![
            ("auditor".to_string(), false, vec![]),
            ("operator".to_string(), false, vec!["auditor".to_string(), "reviewer".to_string()]),
            ("program".to_string(), true, vec!["auditor".to_string(), "operator".to_string(), "reviewer".to_string()]),
            ("reviewer".to_string(), false, vec!["auditor".to_string()]),
        ]
    );
    let under: Vec<(String, String, bool)> = m
        .relations
        .runs_under
        .iter()
        .map(|x| (e.locus_instances[x.instance.index()].path.clone(), e.principals[x.principal.index()].name.clone(), x.declared))
        .collect();
    assert_eq!(under.len(), e.locus_instances.len(), "one row per instance");
    let get = |path: &str| under.iter().find(|u| u.0.ends_with(path)).unwrap_or_else(|| panic!("{path}: {under:#?}")).clone();
    assert_eq!((get("review").1, get("review").2), ("reviewer".to_string(), true));
    // Inherited down the tree, and the program's at the root.
    assert_eq!((get("review.audit").1, get("review.audit").2), ("reviewer".to_string(), false));
    assert_eq!(get("plain").1, "program");
}

#[test]
fn a_locus_cannot_run_under_a_principal_its_owner_does_not_hold() {
    let held = PRINCIPALS.replace("locus Audit {", "@runs_under(operator)\nlocus Audit {");
    let ds = errors(&held);
    assert!(
        ds.iter().any(|d| d.contains("`Audit` runs under `operator`, but its owner `Review` runs under `reviewer`, which does not hold it")),
        "{ds:#?}"
    );
    // A principal the owner holds is fine.
    let ok = PRINCIPALS.replace("locus Audit {", "@runs_under(auditor)\nlocus Audit {");
    assert!(errors(&ok).is_empty(), "{:#?}", errors(&ok));
}

#[test]
fn the_principal_vocabulary_is_declared_once_declared_and_acyclic() {
    let twice = format!("{PRINCIPALS}\nprincipal auditor;\n");
    assert!(errors(&twice).iter().any(|d| d.contains("principal `auditor` is declared twice")), "{:#?}", errors(&twice));
    let undeclared = PRINCIPALS.replace("@runs_under(reviewer)", "@runs_under(nobody)");
    assert!(
        errors(&undeclared).iter().any(|d| d.contains("`@runs_under` on `Review` names principal `nobody`, which nothing declares")),
        "{:#?}",
        errors(&undeclared)
    );
    let cycle = PRINCIPALS.replace("principal auditor;", "principal auditor holds operator;");
    assert!(errors(&cycle).iter().any(|d| d.contains("holds itself through its `holds` chain")), "{:#?}", errors(&cycle));
    let program = format!("{PRINCIPALS}\nprincipal program;\n");
    assert!(errors(&program).iter().any(|d| d.contains("`program` is the program's own principal")), "{:#?}", errors(&program));
}

#[test]
fn the_parser_reads_the_principal_forms() {
    let p = hale_syntax::parse_source(PRINCIPALS).expect("parse");
    let decls: Vec<String> = p
        .items
        .iter()
        .filter_map(|i| match i {
            hale_syntax::ast::TopDecl::Principal(d) => {
                Some(format!("{} [{}]", d.name.name, d.holds.iter().map(|h| h.name.as_str()).collect::<Vec<_>>().join(",")))
            }
            _ => None,
        })
        .collect();
    assert_eq!(decls, vec!["operator [reviewer]", "reviewer [auditor]", "auditor []"]);
    let twice = hale_syntax::parse_source("principal a;\n@runs_under(a)\n@runs_under(a)\nlocus L { }\n").unwrap_err();
    assert!(format!("{twice:?}").contains("a locus runs under one principal"), "{twice:?}");
}

/// Review: an instance's rank among its locus's births is its place in
/// the birth order, not in the path-sorted instance table — `z` is the
/// first `Leaf` born though `a` sorts first, so `Middle` is born after one.
#[test]
fn a_birth_follows_one_birth_of_its_predecessor_s_locus_in_birth_order() {
    let src = r#"
locus Leaf { params { n: Int = 0; } }
locus Middle { params { n: Int = 0; } }
main locus App {
    params { z: Leaf = Leaf { }; m: Middle = Middle { }; a: Leaf = Leaf { }; }
}
fn main() { App { }; }
"#;
    let m = model(src);
    let s = sys::derive(&m);
    let e = &m.entities;
    let locus = |n: &str| hale_model::LocusDeclId(e.loci.iter().position(|l| l.display == n).unwrap() as u32);
    let leaf = s.index(&Var::Born(locus("Leaf"))).unwrap();
    let middle = s.index(&Var::Born(locus("Middle"))).unwrap();
    let mb = (0..s.steps.len()).find(|i| sys::describe_step(&m, &s, *i) == "the birth of `Middle`").unwrap();
    let mut at = vec![0i64; s.vars.len()];
    at[leaf] = 1;
    assert!(s.steps[mb].guard.iter().all(|g| g.eval(&at) >= 0), "Middle is born after one Leaf: {:?}", s.steps[mb].guard);
    at[leaf] = 0;
    assert!(s.steps[mb].guard.iter().any(|g| g.eval(&at) < 0), "and not before");
    at[middle] = 1;
    at[leaf] = 1;
    let lbs: Vec<usize> = (0..s.steps.len()).filter(|i| sys::describe_step(&m, &s, *i) == "the birth of `Leaf`").collect();
    assert!(lbs.iter().any(|i| s.steps[*i].guard.iter().all(|g| g.eval(&at) >= 0)), "the second Leaf follows Middle");
}

/// Review: a locus's defaults may call a helper any number of times (two
/// defaults, or omitted arguments of the helper's own), and a literal that
/// supplies the param calls it never: the settle row sends without bound
/// and never definitely, and the birth row sends nothing of it.
#[test]
fn a_settle_row_sends_without_bound_and_never_definitely() {
    let src = r#"
type Tick { n: Int = 0; }
topic Ticks { payload: Tick; subject: "t.ticks"; }
locus Pinger {
    bus { publish Ticks; }
    fn ping() { Ticks <- Tick { n: 1 }; }
}
locus Sink {
    bus { subscribe Ticks as on_tick; }
    fn on_tick(t: Tick) { }
}
main locus App {
    params { s: Sink = Sink { }; p: Pinger = Pinger { }; }
}
fn main() { App { }; }
"#;
    let m = model(src);
    let e = &m.entities;
    let ping = hale_model::FunctionId(e.functions.iter().position(|f| f.display == "Pinger::ping").unwrap() as u32);
    let sink = hale_model::LocusDeclId(e.loci.iter().position(|l| l.display == "Sink").unwrap() as u32);
    let definite: std::collections::BTreeSet<_> = m.relations.publishes.iter().map(|p| (p.function, p.provenance)).collect();
    let runs: std::collections::BTreeMap<_, _> = [(sink, (vec![ping], None))].into_iter().collect();
    let rows = hale_types::transitions::derive(&m, &definite, &Default::default(), &runs, &Default::default());
    let settle = rows.iter().find(|t| t.trigger == Trigger::Settle && t.locus == Some(sink)).unwrap();
    let ticks: Vec<(u32, Option<u32>)> = settle.outputs.iter().map(|o| (o.lo, o.hi)).collect();
    assert_eq!(ticks, vec![(0, None)]);
    let birth = rows.iter().find(|t| t.trigger == Trigger::Birth && t.locus == Some(sink)).unwrap();
    assert!(birth.outputs.is_empty());
}

/// Review: a default that calls through an interface reaches every
/// conforming method.
#[test]
fn a_default_s_interface_call_is_counted() {
    let src = r#"
type Note { n: Int = 0; }
topic Notes { payload: Note; subject: "i.notes"; }
interface Sender { fn send_note() -> Int; }
locus Pinger {
    bus { publish Notes; }
    fn send_note() -> Int {
        Notes <- Note { n: 1 };
        return 1;
    }
}
locus Reader {
    bus { subscribe Notes as on_note; }
    fn on_note(n: Note) { }
}
main locus App {
    params {
        reader: Reader = Reader { };
        sender: Sender = Pinger { };
        first: Int = self.sender.send_note();
    }
}
fn main() { App { }; }
"#;
    let m = model(src);
    let rows = rows(&m);
    let settle = rows.iter().find(|r| r.starts_with("the evaluation of `App`'s params")).unwrap_or_else(|| panic!("{rows:#?}"));
    assert!(settle.contains("Notes 0..*"), "{settle}");
}

/// Review: a callee's omitted argument is evaluated by its caller, each
/// call — a default's (the settle row) and a body's (a handler's) alike —
/// so `wrap() + wrap()` publishes what `notify()` does, without bound.
#[test]
fn an_omitted_argument_s_default_is_counted_at_every_caller() {
    let src = r#"
type Note { n: Int = 0; }
topic Notes { payload: Note; subject: "w.notes"; }
type Go { n: Int = 0; }
topic Gos { payload: Go; subject: "w.gos"; }
locus Pinger {
    bus { publish Notes; }
    fn send_note() -> Int {
        Notes <- Note { n: 1 };
        return 1;
    }
}
fn notify() -> Int {
    let p = Pinger { };
    return p.send_note();
}
fn wrap(v: Int = notify()) -> Int { return v; }
locus Reader {
    bus { subscribe Notes as on_note; }
    fn on_note(n: Note) { }
}
locus Doer {
    bus { subscribe Gos as on_go; }
    fn on_go(g: Go) { let x = wrap() + wrap(); }
}
main locus App {
    params {
        reader: Reader = Reader { };
        doer: Doer = Doer { };
        second: Int = wrap() + wrap();
    }
    bus { publish Gos; }
    run() { Gos <- Go { n: 1 }; }
}
fn main() { App { }; }
"#;
    let m = model(src);
    let rows = rows(&m);
    let settle = rows.iter().find(|r| r.starts_with("the evaluation of `App`'s params")).unwrap_or_else(|| panic!("{rows:#?}"));
    assert!(settle.contains("Notes 0..*"), "{settle}");
    let handler = rows.iter().find(|r| r.starts_with("the delivery of `Gos` to `Doer::on_go`")).unwrap_or_else(|| panic!("{rows:#?}"));
    assert!(handler.contains("Notes 0..*"), "{handler}");
}

/// Review: a count past `u32`'s range is unbounded, never rounded down.
#[test]
fn a_send_count_past_the_field_s_range_is_unbounded() {
    let mut fns = String::from("    fn f0() { Ticks <- Tick { n: 1 }; }\n");
    for k in 1..=32 {
        fns.push_str(&format!("    fn f{k}() {{\n        self.f{}();\n        self.f{}();\n    }}\n", k - 1, k - 1));
    }
    let src = format!(
        r#"
type Tick {{ n: Int = 0; }}
topic Ticks {{ payload: Tick; subject: "t.ticks"; }}
locus Pump {{
    bus {{ publish Ticks; }}
{fns}    run() {{ self.f32(); }}
}}
locus Sink {{
    bus {{ subscribe Ticks as on_tick; }}
    fn on_tick(t: Tick) {{ }}
}}
main locus App {{ params {{ p: Pump = Pump {{ }}; s: Sink = Sink {{ }}; }} }}
fn main() {{ App {{ }}; }}
"#
    );
    let m = model(&src);
    let rows = rows(&m);
    assert!(rows.contains(&"`Pump`'s `run` => Ticks 0..*".to_string()), "{rows:#?}");
}

/// Review: a row whose outputs are unknown sends each message as a step
/// of its own, so a delivery can fall between two of its sends; and a
/// failure handler can run before its owner's birth.
#[test]
fn an_unknown_row_s_sends_are_steps_and_a_failure_handler_has_no_guard() {
    let src = r#"
type Note { n: Int = 0; }
topic Notes { payload: Note; subject: "n.notes"; }
locus Worker {
    bus { publish Notes; }
    run() { Notes <- Note { n: 1 }; }
}
locus Reader {
    bus { subscribe Notes as on_note; }
    fn on_note(n: Note) { }
}
main locus App {
    params { r: Reader = Reader { }; w: Worker = Worker { }; failed: Int = 0; }
    on_failure(c: Worker, err: ClosureViolation) { self.failed = self.failed + 1; }
}
fn main() { App { }; }
"#;
    let m = model(src);
    let s = sys::derive(&m);
    let notes = hale_model::SubjectId(m.entities.subjects.iter().position(|x| x.pattern == "n.notes").unwrap() as u32);
    let published = s.index(&Var::Published(notes)).unwrap();
    let row = m.relations.transitions.iter().position(|t| t.unknown.is_some()).expect("the unknown row");
    let step = s.steps.iter().position(|x| x.transition == row && x.send.is_none()).unwrap();
    assert!(s.steps[step].guard.is_empty(), "a failure handler can run while its owner is still being built");
    assert_eq!(s.effect(step, published), (0, Some(0)), "the row sends nothing itself");
    let owed = s.index(&Var::Owed(row, notes)).unwrap();
    assert_eq!(s.effect(step, owed), (0, None), "it owes any number of sends");
    let sends: Vec<usize> = (0..s.steps.len()).filter(|i| s.steps[*i].transition == row && s.steps[*i].send == Some(notes)).collect();
    assert!(!sends.is_empty());
    for i in sends {
        assert_eq!(s.effect(i, published), (1, Some(1)), "each send is one");
        assert_eq!(s.effect(i, owed), (-1, Some(-1)));
    }
}

/// Review: an owner's `accept` runs while its params are still being
/// built, before a later field is constructed, so its sends reach that
/// field's subscriptions at most — never exactly — even before a teardown.
#[test]
fn an_accept_hook_s_send_reaches_a_later_field_at_most() {
    let src = r#"
type Note { n: Int = 0; }
topic Notes { payload: Note; subject: "a.notes"; }
locus Kid { params { n: Int = 0; } }
locus Maker {
    birth() { Kid { n: 1 }; }
}
locus Reader {
    bus { subscribe Notes as on_note; }
    fn on_note(n: Note) { }
}
main locus App {
    params { maker: Maker = Maker { }; reader: Reader = Reader { }; }
    bus { publish Notes; }
    accept(k: Kid) { Notes <- Note { n: 1 }; }
}
fn main() { App { }; }
"#;
    let m = model(src);
    let s = sys::derive(&m);
    let e = &m.entities;
    let sub = m.relations.subscribes.iter().position(|x| e.functions[x.handler.index()].display == "Reader::on_note").unwrap();
    let pending = s.index(&Var::Pending(sub)).unwrap();
    let notes = hale_model::SubjectId(e.subjects.iter().position(|x| x.pattern == "a.notes").unwrap() as u32);
    let published = s.index(&Var::Published(notes)).unwrap();
    let sends: Vec<usize> = (0..s.steps.len())
        .filter(|i| s.steps[*i].send == Some(notes) && sys::describe_transition(&m, s.steps[*i].transition) == "`App`'s `accept`")
        .collect();
    assert_eq!(sends.len(), 1, "one send step, no exact variant");
    assert_eq!(s.effect(sends[0], published), (1, Some(1)));
    assert_eq!(s.effect(sends[0], pending), (0, Some(1)), "the reader may not be subscribed yet");
}

/// Review: a param's default runs while the params settle, before a later
/// field is built, so its sends reach that field's subscription at most,
/// and can happen before that field's birth.
#[test]
fn a_default_s_send_can_precede_a_later_field_s_birth() {
    let src = r#"
type Note { n: Int = 0; }
topic Notes { payload: Note; subject: "d.notes"; }
locus Pinger {
    bus { publish Notes; }
    fn ping() { Notes <- Note { n: 1 }; }
}
fn notify() -> Int {
    let p = Pinger { };
    p.ping();
    return 1;
}
locus Reader {
    bus { subscribe Notes as on_note; }
    fn on_note(n: Note) { }
}
main locus App {
    params { first: Int = notify(); reader: Reader = Reader { }; }
}
fn main() { App { }; }
"#;
    let m = model(src);
    let s = sys::derive(&m);
    let e = &m.entities;
    let notes = hale_model::SubjectId(e.subjects.iter().position(|x| x.pattern == "d.notes").unwrap() as u32);
    let reader = hale_model::LocusDeclId(e.loci.iter().position(|l| l.display == "Reader").unwrap() as u32);
    let sub = m.relations.subscribes.iter().position(|x| e.functions[x.handler.index()].display == "Reader::on_note").unwrap();
    let (published, pending, born) = (
        s.index(&Var::Published(notes)).unwrap(),
        s.index(&Var::Pending(sub)).unwrap(),
        s.index(&Var::Born(reader)).unwrap(),
    );
    let settle = (0..s.steps.len()).find(|i| sys::describe_step(&m, &s, *i) == "the evaluation of `App`'s params").expect("the settle step");
    let send = (0..s.steps.len())
        .find(|i| s.steps[*i].send == Some(notes) && sys::describe_transition(&m, s.steps[*i].transition) == "the evaluation of `App`'s params")
        .expect("its send");
    // From the start: settle, then send — no birth needed, and the reader
    // may take nothing.
    let mut at = vec![0i64; s.vars.len()];
    assert!(s.steps[settle].guard.iter().all(|g| g.eval(&at) >= 0), "the defaults run before any birth");
    for ef in &s.steps[settle].effect {
        at[ef.var] += ef.hi.unwrap_or(ef.lo + 1);
    }
    assert!(s.steps[send].guard.iter().all(|g| g.eval(&at) >= 0), "and their send follows");
    assert_eq!(s.effect(send, published), (1, Some(1)));
    assert_eq!(s.effect(send, pending).0, 0, "zero copies allowed for the unregistered reader");
    assert_eq!(at[born], 0);
}

/// Review: a locus literal a default builds outside the static tower — an
/// omitted argument's, as a factory's — is a spawn of the settle row, so
/// its birth is reachable; the tower's own children (a param's literal and
/// the fields it sets) are not.
#[test]
fn a_default_s_locus_literal_outside_the_tower_is_a_settle_spawn() {
    let program = |first: &str| {
        format!(
            r#"
type Note {{ n: Int = 0; }}
topic Notes {{ payload: Note; subject: "p.notes"; }}
locus Pinger {{
    bus {{ publish Notes; }}
    birth() {{ Notes <- Note {{ n: 1 }}; }}
    fn value() -> Int {{ return 1; }}
}}
fn wrap(p: Pinger = Pinger {{ }}) -> Int {{ return p.value(); }}
fn make() -> Pinger {{ return Pinger {{ }}; }}
locus Reader {{
    params {{ inner: Pinger = Pinger {{ }}; }}
    bus {{ subscribe Notes as on_note; }}
    fn on_note(n: Note) {{ }}
}}
main locus App {{
    params {{ reader: Reader = Reader {{ inner: Pinger {{ }} }}; {first} }}
}}
fn main() {{ App {{ }}; }}
"#
        )
    };
    for first in ["first: Int = wrap();", "spare: Pinger = make();"] {
        let m = model(&program(first));
        let e = &m.entities;
        let name = |l: &hale_model::LocusDeclId| e.loci[l.index()].display.clone();
        let settle = m
            .relations
            .transitions
            .iter()
            .find(|t| t.trigger == Trigger::Settle && t.locus.map(|l| name(&l)) == Some("App".into()))
            .unwrap_or_else(|| panic!("{first}: no settle row"));
        let spawns: Vec<String> = settle.spawns.iter().map(name).collect();
        assert_eq!(spawns, vec!["Pinger".to_string()], "{first}");
        // The tower's children are no spawns.
        for t in &m.relations.transitions {
            assert!(!t.spawns.iter().any(|l| name(l) == "Reader"), "{first}: {t:?}");
        }
        // And the spawned Pinger's birth is a step its settle enables.
        let s = sys::derive(&m);
        let pinger = hale_model::LocusDeclId(e.loci.iter().position(|l| l.display == "Pinger").unwrap() as u32);
        let spawned = s.index(&Var::Spawned(pinger)).unwrap();
        assert!(
            s.steps.iter().any(|st| st.effect.iter().any(|ef| ef.var == spawned && ef.hi.is_none())
                && sys::describe_transition(&m, st.transition) == "the evaluation of `App`'s params"),
            "{first}"
        );
    }
}

/// A locus built outside the tower holds no slot: its own defaults'
/// locus literals are spawns too — whether or not the tower also holds an
/// instance of it (review: a resident `Worker` hid a built one's `Child`).
#[test]
fn a_spawned_locus_s_param_children_are_spawns() {
    for resident in ["", "params { resident: Worker = Worker { }; }"] {
    let src = r#"
type Go { n: Int = 0; }
topic Gos { payload: Go; subject: "s.gos"; }
locus Child { }
locus Worker { params { c: Child = Child { }; } }
main locus App {
    RESIDENT
    bus { subscribe Gos as on_go; publish Gos; }
    run() { Gos <- Go { n: 1 }; }
    fn on_go(g: Go) { let w = Worker { }; }
}
fn main() { App { }; }
"#
    .replace("RESIDENT", resident);
    let m = model(&src);
    let e = &m.entities;
    let settle = m
        .relations
        .transitions
        .iter()
        .find(|t| t.trigger == Trigger::Settle && t.locus.map(|l| e.loci[l.index()].display.clone()) == Some("Worker".into()))
        .unwrap_or_else(|| panic!("{resident}: Worker's settle row"));
    let spawns: Vec<String> = settle.spawns.iter().map(|l| e.loci[l.index()].display.clone()).collect();
    assert_eq!(spawns, vec!["Child".to_string()], "{resident}");
    // A second Child can be born once another Worker settles.
    let s = sys::derive(&m);
    let child = hale_model::LocusDeclId(e.loci.iter().position(|l| l.display == "Child").unwrap() as u32);
    let spawned = s.index(&Var::Spawned(child)).unwrap();
    assert!(
        s.steps.iter().any(|st| st.effect.iter().any(|ef| ef.var == spawned && ef.hi.is_none())
            && sys::describe_transition(&m, st.transition) == "the evaluation of `Worker`'s params"),
        "{resident}"
    );
    }
}

/// Review: `fn main` building its root twice builds two; the tower holds
/// one, so the second is a spawn of `main`, and so are its children.
#[test]
fn a_second_root_construction_in_main_is_a_spawn() {
    let src = r#"
locus Child { }
main locus App {
    params { child: Child = Child { }; }
}
fn main() {
    App { };
    App { };
}
"#;
    let m = model(src);
    let e = &m.entities;
    let name = |l: &hale_model::LocusDeclId| e.loci[l.index()].display.clone();
    let main = m.relations.transitions.iter().find(|t| t.trigger == Trigger::Main).expect("main's row");
    assert_eq!(main.spawns.iter().map(name).collect::<Vec<_>>(), vec!["App".to_string()]);
    let settle = m
        .relations
        .transitions
        .iter()
        .find(|t| t.trigger == Trigger::Settle && t.locus.map(|l| name(&l)) == Some("App".into()))
        .expect("App's settle row");
    assert_eq!(settle.spawns.iter().map(name).collect::<Vec<_>>(), vec!["Child".to_string()]);
    // In the system, `main` may build a second App.
    let s = sys::derive(&m);
    let app = hale_model::LocusDeclId(e.loci.iter().position(|l| l.display == "App").unwrap() as u32);
    let spawned = s.index(&Var::Spawned(app)).unwrap();
    assert!(s.steps.iter().any(|st| s.steps.len() > 0 && st.effect.iter().any(|ef| ef.var == spawned && ef.hi.is_none())));
    // One literal is the tower's birth, not a spawn.
    let one = model("locus Child { }\nmain locus App { params { child: Child = Child { }; } }\nfn main() { App { }; }\n");
    let main = one.relations.transitions.iter().find(|t| t.trigger == Trigger::Main).unwrap();
    assert!(main.spawns.is_empty());
}

/// Review (round 9, found in the claims harness): a program checked
/// without its sources has unplaced spans; a root literal there is still
/// the tower's birth, and a definite send still definite.
#[test]
fn a_program_checked_without_its_sources_keeps_its_root_birth_and_definite_sends() {
    let src = r#"
type Note { n: Int = 0; }
topic Notes { payload: Note; subject: "u.notes"; }
locus Reader {
    bus { subscribe Notes as on_note; }
    fn on_note(n: Note) { }
}
main locus App {
    params { reader: Reader = Reader { }; note: Note = Note { n: 1 }; }
    bus { publish Notes; }
    birth() { Notes <- self.note; }
}
fn main() { App { }; }
"#;
    let program = hale_syntax::parse_source(src).expect("parse");
    let snap = entries::from_program(program, Vec::new(), hale_frontend::snapshot::Config::check(true, false));
    let m = entries::model_of(&snap, &[]);
    let main = m.relations.transitions.iter().find(|t| t.trigger == Trigger::Main).expect("main's row");
    assert!(main.spawns.is_empty(), "{main:?}");
    let birth = m.relations.transitions.iter().find(|t| t.trigger == Trigger::Birth && t.locus.map(|l| m.entities.loci[l.index()].display.as_str()) == Some("App")).unwrap();
    assert_eq!(birth.outputs.iter().map(|o| (o.lo, o.hi)).collect::<Vec<_>>(), vec![(1, Some(1))]);
}

/// Review: two bodies of programs merged from separate inputs can hold
/// sends at the same unplaced offsets, which share one provenance row; a
/// definite send in one does not make the other's conditional send
/// definite.
#[test]
fn aligned_unplaced_sends_of_two_bodies_keep_their_own_bounds() {
    // The same text up to the send, so the two sends sit at the same
    // offsets of their inputs.
    let a = r#"
type Note { n: Int = 0; }
topic Notes { payload: Note; subject: "m.notes"; }
locus Reader {
    bus { subscribe Notes as on_note; }
    fn on_note(n: Note) { }
}
main locus App {
    params { reader: Reader = Reader { }; other: Other = Other { }; note: Note = Note { n: 1 }; }
    bus { publish Notes; }
    birth() { Notes <- self.note; }
}
fn main() { App { }; }
"#;
    // `Other`'s send padded to the offset of `App`'s in its own input.
    let head = "locus Other {\n    params { flag: Bool = false; note: Note = Note { n: 2 }; }\n    bus { publish Notes; }\n    birth() { if self.flag { ";
    let at = a.find("Notes <- self.note").unwrap();
    let b = format!("{}{head}Notes <- self.note; }} }}\n}}\n", " ".repeat(at - head.len()));
    assert_eq!(b.find("Notes <- self.note"), Some(at));
    let pa = hale_syntax::parse_source(a).expect("parse");
    let pb = hale_syntax::parse_source(&b).expect("parse");
    let merged = hale_frontend::frontend::merge_programs([&pa, &pb]).expect("two programs");
    let snap = entries::from_program(merged, Vec::new(), hale_frontend::snapshot::Config::check(true, false));
    let m = entries::model_of(&snap, &[]);
    let bounds = |locus: &str| {
        let t = m
            .relations
            .transitions
            .iter()
            .find(|t| t.trigger == Trigger::Birth && t.locus.map(|l| m.entities.loci[l.index()].display.as_str()) == Some(locus))
            .unwrap();
        t.outputs.iter().map(|o| (o.lo, o.hi)).collect::<Vec<_>>()
    };
    assert_eq!(bounds("App"), vec![(1, Some(1))]);
    assert_eq!(bounds("Other"), vec![(0, Some(1))]);
}
