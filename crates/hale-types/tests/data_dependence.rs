//! F.69 (GH #2226): the data-dependence fact — each declaration's graph
//! of explicit dependences, the call rows that cross between them, the
//! summaries a call is crossed by, and the walk from a source's values to
//! the arguments they reach.
//!
//! A test names a source the way `forbid flows(Request.prompt, …)` will:
//! every read of the field is where the walk starts.

#[path = "support/entries.rs"]
mod entries;

use hale_model::{ApplicationModel, EntityRef, FlowCallee, FlowDetail, FlowNode, FlowType};
use hale_types::dependence::{FlowIndex, Mode, Reach};

fn model(src: &str) -> ApplicationModel {
    let snap = entries::load_files(&[("main.hl", src)], hale_frontend::snapshot::Config::check(true, false));
    let ds: Vec<String> = entries::checked(&snap).into_iter().map(|d| d.message).filter(|m| !m.contains("no subscriber")).collect();
    assert!(ds.is_empty(), "the program checks clean: {ds:#?}");
    let m = entries::model_of(&snap, &[]);
    m.validate().expect("the model validates");
    m
}

fn owner_name(m: &ApplicationModel, o: &EntityRef) -> String {
    match o {
        EntityRef::Function(f) => m.entities.functions[f.index()].display.clone(),
        EntityRef::LocusDecl(l) => m.entities.loci[l.index()].display.clone(),
        _ => unreachable!("a graph is a function's or a locus's"),
    }
}

fn function(m: &ApplicationModel, name: &str) -> EntityRef {
    let f = m.entities.functions.iter().position(|f| f.display == name).unwrap_or_else(|| panic!("no function `{name}`"));
    EntityRef::Function(hale_model::FunctionId(f as u32))
}

/// Every read of `ty.field`: a field source's values.
fn reads_of(m: &ApplicationModel, ty: &str, field: &str) -> Vec<(EntityRef, FlowNode)> {
    m.relations
        .flow_nodes
        .iter()
        .filter(|n| matches!(&n.detail, FlowDetail::Read { receiver: Some(r), field: f } if r == ty && f == field))
        .map(|n| (n.owner, n.node.clone()))
        .collect()
}

/// Every value whose type holds `ty`: a whole type's values.
fn values_of(m: &ApplicationModel, ty: &str) -> Vec<(EntityRef, FlowNode)> {
    m.relations
        .flow_nodes
        .iter()
        .filter(|n| matches!(n.node, FlowNode::Param(_) | FlowNode::SelfValue | FlowNode::Result { .. } | FlowNode::Read { .. } | FlowNode::Value { .. }))
        .filter(|n| matches!(&n.ty, Some(FlowType::Typed(ts)) if ts.iter().any(|t| t == ty)))
        .map(|n| (n.owner, n.node.clone()))
        .collect()
}

/// The arguments of calls to `sink` the walk reaches, as `(caller, call
/// site, argument)`.
fn sink_args(m: &ApplicationModel, reach: &Reach, sink: &str) -> Vec<(String, u32, u32)> {
    let EntityRef::Function(sink) = function(m, sink) else { unreachable!() };
    let mut out: Vec<(String, u32, u32)> = reach
        .reached
        .keys()
        .filter_map(|(o, n)| match n {
            FlowNode::Arg { call, index } => {
                let calls_sink = m.relations.flow_calls.iter().any(|c| c.owner == *o && c.call == *call && c.callee == FlowCallee::Function(sink));
                calls_sink.then(|| (owner_name(m, o), *call, *index))
            }
            _ => None,
        })
        .collect();
    out.sort();
    out
}

fn reach_from(m: &ApplicationModel, sources: Vec<(EntityRef, FlowNode)>) -> Reach {
    let ix = FlowIndex::new(m);
    let sums = ix.summaries();
    ix.reach(&sums, sources)
}

/// The notes of the stores the walk reaches.
fn stores(m: &ApplicationModel, reach: &Reach) -> Vec<String> {
    let mut out: Vec<String> = reach
        .reached
        .keys()
        .filter(|(_, n)| matches!(n, FlowNode::Store { .. }))
        .filter_map(|(o, n)| match &m.relations.flow_nodes.iter().find(|r| r.owner == *o && r.node == *n)?.detail {
            FlowDetail::Note(w) => Some(format!("{}: {w}", owner_name(m, o))),
            _ => None,
        })
        .collect();
    out.sort();
    out
}

const PRELUDE: &str = r#"
    type Request { prompt: String; model: String; }
    type Ticket { id: Int; header: String; }
    topic Tickets { payload: Ticket; }
    fn stream_publish(subject: String, body: String) { println(subject); println(body); }
"#;

fn program(body: &str, extra: &str) -> String {
    format!(
        r#"{PRELUDE}
        {extra}
        locus Api {{
            bus {{ publish Tickets; }}
            params {{ last: String = ""; }}
            fn handle(req: Request) {{
                {body}
            }}
        }}
        main locus App {{ params {{ api: Api = Api {{ }}; }} }}
        fn main() {{ App {{ }}; }}
    "#
    )
}

/// Each kind of explicit dependence carries the prompt to the sink: an
/// assignment, string building, a formatted string, a call's return of a
/// dependent argument, a method on a dependent receiver, a record's
/// field read back, a loop's element, a match arm's binding, a value a
/// loop accumulates, a helper that publishes it itself.
#[test]
fn every_explicit_dependence_reaches_the_sink() {
    let cases: &[(&str, &str, &str)] = &[
        ("assignment", "let mut p = \"\"; p = req.prompt; stream_publish(\"s\", p);", ""),
        ("string building", "stream_publish(\"s\", \"x-prompt: \" + req.prompt);", ""),
        ("formatting", "let h = f\"x-prompt: {req.prompt}\"; stream_publish(\"s\", h);", ""),
        ("a helper's return", "stream_publish(\"s\", header_of(req.prompt));", "fn header_of(p: String) -> String { return f\"x-prompt: {p}\"; }"),
        ("a method on a dependent receiver", "let t = req.prompt.trim(); stream_publish(\"s\", t);", ""),
        ("a record built from it", "let t = Ticket { id: 1, header: req.prompt }; stream_publish(\"s\", t.header);", ""),
        ("a loop's element", "for c in req.prompt.split(\",\") { stream_publish(\"s\", c); }", ""),
        (
            "a match arm's binding",
            "match wrap(req.prompt) { Parsed::Got(v) -> stream_publish(\"s\", v), Parsed::Nothing -> {} }",
            "type Parsed = enum { Got(String), Nothing }; fn wrap(s: String) -> Parsed { return Parsed::Got(s); }",
        ),
        ("a value a loop accumulates", "let mut acc = \"\"; for i in 0..3 { stream_publish(\"s\", acc); acc = acc + req.prompt; }", ""),
        ("a helper that publishes itself", "relay(req.prompt);", "fn relay(p: String) { let h = p + \"!\"; stream_publish(\"s\", h); }"),
    ];
    for (what, body, extra) in cases {
        let m = model(&program(body, extra));
        let reach = reach_from(&m, reads_of(&m, "Request", "prompt"));
        let hit = sink_args(&m, &reach, "stream_publish");
        assert!(hit.iter().any(|(_, _, i)| *i == 1), "{what}: the prompt reaches the body argument: {hit:?}");
    }
}

/// What is no explicit flow is not followed: a branch on the prompt
/// decides which constant is published (control dependence, out of
/// scope), and another field of the request is another source.
#[test]
fn control_dependence_and_other_fields_are_not_flows() {
    let m = model(&program(
        "if req.prompt == \"secret\" { stream_publish(\"s\", \"yes\"); } else { stream_publish(\"s\", \"no\"); } stream_publish(req.model, \"fixed\");",
        "",
    ));
    let reach = reach_from(&m, reads_of(&m, "Request", "prompt"));
    assert_eq!(sink_args(&m, &reach, "stream_publish"), Vec::<(String, u32, u32)>::new());
    let reach = reach_from(&m, reads_of(&m, "Request", "model"));
    let hit = sink_args(&m, &reach, "stream_publish");
    assert_eq!(hit.iter().map(|(_, _, i)| *i).collect::<Vec<_>>(), vec![0], "the model reaches the subject: {hit:?}");
}

/// A summary carries an argument back to its own call alone: `id` hands
/// back what it is given, so the call given the prompt is dependent and
/// the call given a constant is not. A function that reads the prompt
/// itself hands it to every caller.
#[test]
fn a_summary_returns_an_argument_to_its_own_call_and_a_source_to_every_call() {
    let m = model(&program(
        "stream_publish(\"a\", id(req.prompt)); stream_publish(\"b\", id(\"clean\")); stream_publish(\"c\", leak(req)); stream_publish(\"d\", leak(Request { prompt: \"\", model: \"\" }));",
        "fn id(x: String) -> String { return x; } fn leak(r: Request) -> String { return r.prompt; }",
    ));
    let reach = reach_from(&m, reads_of(&m, "Request", "prompt"));
    let hit = sink_args(&m, &reach, "stream_publish");
    let subjects: Vec<String> = hit.iter().map(|(_, c, _)| format!("{c}")).collect();
    // The publishes are call sites 0, 2, 4 and 6 of `Api::handle` (each
    // after the call its body argument makes): a, c and d are dependent,
    // b is not.
    let publishes: Vec<u32> = hit.iter().map(|(_, c, _)| *c).collect();
    assert_eq!(publishes.len(), 3, "{subjects:?} {hit:?}");
    let ix = FlowIndex::new(&m);
    let sums = ix.summaries();
    let EntityRef::Function(id) = function(&m, "id") else { unreachable!() };
    let EntityRef::Function(leak) = function(&m, "leak") else { unreachable!() };
    assert!(sums[&id].to_ret.contains(&FlowNode::Param(0)), "`id` returns its argument");
    assert!(sums[&leak].to_ret.contains(&FlowNode::Param(0)), "`leak` returns a read of its argument");
    let (_, (mode, _)) = reach.reached.iter().find(|((o, n), _)| *o == function(&m, "leak") && *n == FlowNode::Ret).expect("leak's return is reached");
    assert_eq!(*mode, Mode::Up, "a source read inside `leak` goes back to every caller");
    // The call given the constant: its body argument is the one not hit.
    let handle = function(&m, "Api::handle");
    let EntityRef::Function(sp) = function(&m, "stream_publish") else { unreachable!() };
    let mut all: Vec<u32> = m.relations.flow_calls.iter().filter(|c| c.owner == handle && c.callee == FlowCallee::Function(sp)).map(|c| c.call).collect();
    all.sort();
    assert_eq!(all.len(), 4);
    assert_eq!(publishes, vec![all[0], all[2], all[3]], "b, the second publish, is clean: {hit:?}");
}

/// A summary states which parameters reach the return and which of the
/// function's own call arguments, across the calls it makes and through
/// recursion.
#[test]
fn summaries_state_the_return_and_the_arguments_each_input_reaches() {
    let m = model(&program(
        "relay(req.prompt, 3); stream_publish(\"t\", twice(req.model, \"x\"));",
        "fn header_of(p: String) -> String { return f\"x-prompt: {p}\"; }
         fn relay(p: String, n: Int) { if n > 0 { relay(p, n - 1); } stream_publish(\"s\", header_of(p)); }
         fn twice(a: String, b: String) -> String { return pick(b, a); }
         fn pick(x: String, y: String) -> String { if y == \"\" { return x; } return twice(y, \"\"); }",
    ));
    let ix = FlowIndex::new(&m);
    let sums = ix.summaries();
    let sum = |n: &str| {
        let EntityRef::Function(f) = function(&m, n) else { unreachable!() };
        sums[&f].clone()
    };
    assert_eq!(sum("header_of").to_ret, [FlowNode::Param(0)].into());
    let relay = sum("relay");
    assert!(relay.to_ret.is_empty(), "relay returns nothing: {relay:?}");
    let p_args = &relay.to_args[&FlowNode::Param(0)];
    assert!(p_args.contains(&FlowNode::Arg { call: 0, index: 0 }), "p is the recursive call's first argument: {p_args:?}");
    assert!(p_args.iter().any(|a| matches!(a, FlowNode::Arg { index: 1, .. })), "p reaches the publish's body through header_of's summary: {p_args:?}");
    let n_args = relay.to_args.get(&FlowNode::Param(1)).cloned().unwrap_or_default();
    assert!(n_args.iter().all(|a| matches!(a, FlowNode::Arg { call: 0, index: 1 })), "n is only the recursive call's count: {n_args:?}");
    // Mutual recursion converges to the least summary: `twice(a, b)` is
    // `pick(b, a)`; `pick(x, y)` returns `x`, or `twice(y, "")`, which is
    // `pick("", y)` — `y` only ever goes back in as a `y`, which is compared
    // and never returned.
    assert_eq!(sum("pick").to_ret, [FlowNode::Param(0)].into());
    assert_eq!(sum("twice").to_ret, [FlowNode::Param(1)].into(), "b comes back as pick's x; a never does");
}

/// What the walk does not follow is a row it stops at, never left out: a
/// field of the locus, a bus hop's payload, a write through a parameter, a
/// param of a locus literal.
#[test]
fn a_place_the_walk_does_not_follow_is_a_store_it_reaches() {
    let m = model(&program(
        "self.last = req.prompt; Tickets <- Ticket { id: 1, header: req.prompt }; fill(req.prompt, req); let w = Worker { key: req.prompt };",
        "fn fill(p: String, r: Request) { r.model = p; }
         locus Worker { params { key: String = \"\"; } }",
    ));
    let reach = reach_from(&m, reads_of(&m, "Request", "prompt"));
    let got = stores(&m, &reach);
    for want in [
        "Api::handle: `self.last`, a field of the locus, read back by its methods",
        "Api::handle: a bus hop's payload, published on `Tickets`",
        "fill: `r.model`, written through the parameter `r` into the caller's value",
        "Api::handle: the param `key` of the `Worker` the literal builds, read back through `self.key`",
    ] {
        assert!(got.iter().any(|g| g == want), "no store `{want}` in {got:#?}");
    }
}

/// A call the walk cannot follow is a row whose callee is unknown, with
/// why; its value still depends on every argument.
#[test]
fn a_call_through_a_function_value_is_an_unknown_callee() {
    let m = model(&program(
        "let f: fn(String) -> String = shout; let s = f(req.prompt); stream_publish(\"s\", s);",
        "fn shout(x: String) -> String { return x + \"!\"; }",
    ));
    let handle = function(&m, "Api::handle");
    let unknown: Vec<&String> = m
        .relations
        .flow_calls
        .iter()
        .filter(|c| c.owner == handle)
        .filter_map(|c| match &c.callee {
            FlowCallee::Unknown(w) => Some(w),
            _ => None,
        })
        .collect();
    assert!(unknown.iter().any(|w| w.contains("function value")), "{unknown:?}");
    let reach = reach_from(&m, reads_of(&m, "Request", "prompt"));
    assert!(sink_args(&m, &reach, "stream_publish").iter().any(|(_, _, i)| *i == 1), "the unknown call's value depends on its argument");
}

/// Every node carries the named types its value holds, a record's field
/// types transitively, so a claim over a whole type finds the values that
/// hold one: a `Vault` holding a `Credential` is a value of `Credential`.
#[test]
fn a_node_s_type_holds_what_its_value_holds() {
    let m = model(&program(
        "let v = Vault { cred: Credential { token: \"t\" }, name: \"n\" }; stream_publish(\"s\", v.name); stream_publish(\"t\", v.cred.token);",
        "type Credential { token: String; } type Vault { cred: Credential; name: String; }",
    ));
    let handle = function(&m, "Api::handle");
    let lits: Vec<String> = m
        .relations
        .flow_nodes
        .iter()
        .filter(|n| n.owner == handle && matches!(n.node, FlowNode::Value { .. }))
        .map(|n| format!("{:?} {:?}", n.detail, n.ty))
        .collect();
    assert!(lits.iter().any(|l| l.contains("a `Vault` literal") && l.contains("\"Credential\"") && l.contains("\"Vault\"")), "{lits:#?}");
    let reach = reach_from(&m, values_of(&m, "Credential"));
    let hit = sink_args(&m, &reach, "stream_publish");
    // `v.name` is a read of the vault, which holds a credential: below a
    // value that holds the source the walk is field-insensitive, so both
    // are reached (a whole-type law errs toward the sink).
    assert_eq!(hit.len(), 2, "{hit:?}");
}

/// A default is a value of where it is evaluated: a parameter's default
/// flows into the parameter, a const's initializer into its read, a record
/// default a literal leaves into the literal.
#[test]
fn defaults_and_consts_are_evaluated_where_they_are_read() {
    let m = model(&program(
        "greet(); let t = Ticket2 { id: 1 }; stream_publish(\"t\", t.header);",
        "const SEED: Request = Request { prompt: \"p\", model: \"m\" };
         const SEED_PROMPT: String = SEED.prompt;
         fn greet(p: String = SEED_PROMPT) { stream_publish(\"g\", p); }
         type Ticket2 { id: Int; header: String = SEED.prompt; }",
    ));
    let reach = reach_from(&m, reads_of(&m, "Request", "prompt"));
    let hit = sink_args(&m, &reach, "stream_publish");
    assert!(hit.iter().any(|(o, _, i)| o == "greet" && *i == 1), "the default reaches greet's publish: {hit:?}");
    assert!(hit.iter().any(|(o, _, i)| o == "Api::handle" && *i == 1), "the record default reaches the handler's publish: {hit:?}");
}

/// The relation is complete and canonical: every node an edge names is a
/// row, the rows are sorted, the model validates (the helper asserts it),
/// a body with no calls still has its graph, and no flow fact is a hole.
#[test]
fn the_rows_are_canonical_and_complete() {
    let m = model(&program("let x = req.model; stream_publish(\"s\", x);", ""));
    let r = &m.relations;
    assert!(r.flow_nodes.windows(2).all(|w| (w[0].owner, &w[0].node) < (w[1].owner, &w[1].node)));
    assert!(r.flow_edges.iter().all(|e| r.flow_nodes.iter().any(|n| n.owner == e.owner && n.node == e.from)));
    let main = function(&m, "main");
    assert!(r.flow_nodes.iter().any(|n| n.owner == main && n.node == FlowNode::Ret), "main has a graph");
    assert!(!m.holes.iter().any(|h| format!("{h:?}").contains("flow")), "no flow fact is a hole");
}

/// The witness path a reached argument names runs from a read of the
/// source, into the helper's input, to the argument.
#[test]
fn a_reached_node_names_the_path_from_its_source() {
    let m = model(&program("relay(req.prompt);", "fn relay(p: String) { stream_publish(\"s\", p + \"!\"); }"));
    let reach = reach_from(&m, reads_of(&m, "Request", "prompt"));
    let relay = function(&m, "relay");
    let at = reach.reached.keys().find(|(o, n)| *o == relay && matches!(n, FlowNode::Arg { index: 1, .. })).cloned().expect("relay's publish body is reached");
    let path: Vec<String> = reach.path(&at).iter().map(|(o, n)| format!("{} {n:?}", owner_name(&m, o))).collect();
    assert_eq!(path.first().map(String::as_str), Some("Api::handle Read { site: 0 }"), "{path:#?}");
    assert!(path.iter().any(|p| p == "relay Param(0)"), "{path:#?}");
    assert_eq!(path.last(), Some(&format!("relay {:?}", at.1)));
}

/// A call through an interface is a row per method that can serve it, all
/// at one site, and the walk enters each; a fallible callee's `fail`
/// payload is its return, which an `or` handler's `err` reads.
#[test]
fn an_interface_call_enters_every_method_that_can_serve_it() {
    let m = model(&program(
        "let s: Sink = Loud { }; s.put(req.prompt); let e = check(req.prompt) or err.kind; stream_publish(\"e\", e);",
        "interface Sink { fn put(k: String); }
         locus Loud { fn put(k: String) { stream_publish(\"loud\", k); } }
         locus Quiet { fn put(k: String) { println(\"quiet\"); } }
         type Bad { kind: String; }
         fn check(p: String) -> String fallible(Bad) { if p == \"\" { fail Bad { kind: p }; } return \"ok\"; }",
    ));
    let handle = function(&m, "Api::handle");
    let EntityRef::Function(loud) = function(&m, "Loud::put") else { unreachable!() };
    let EntityRef::Function(quiet) = function(&m, "Quiet::put") else { unreachable!() };
    let put_calls: Vec<u32> = m.relations.flow_calls.iter().filter(|c| c.owner == handle && c.callee == FlowCallee::Function(loud)).map(|c| c.call).collect();
    assert_eq!(put_calls.len(), 1);
    assert!(m.relations.flow_calls.iter().any(|c| c.owner == handle && c.call == put_calls[0] && c.callee == FlowCallee::Function(quiet)), "both methods at one site");
    let reach = reach_from(&m, reads_of(&m, "Request", "prompt"));
    let hit = sink_args(&m, &reach, "stream_publish");
    assert!(hit.iter().any(|(o, _, i)| o == "Loud::put" && *i == 1), "the prompt reaches Loud's publish: {hit:?}");
    assert!(hit.iter().any(|(o, _, i)| o == "Api::handle" && *i == 1), "the failure payload reaches the handler's publish through `err`: {hit:?}");
}

/// A local holding a locus is a handle on the locus's state: a write
/// through it, or a standard-library method that may keep its argument in
/// it, is a store the locus's methods read back — never a local update
/// the walk follows and drops when the local dies.
#[test]
fn a_write_through_a_locus_handle_a_local_holds_is_a_store() {
    let m = model(&program(
        "let w = Worker { }; w.key = req.prompt; let c = Cache { }; c.hold(req.model);",
        "locus Worker { params { key: String = \"\"; } fn show() { stream_publish(\"w\", self.key); } }
         locus Cache { params { n: Int = 0; } fn hold(k: String) { self.n = self.n + 1; } }",
    ));
    let reach = reach_from(&m, reads_of(&m, "Request", "prompt"));
    let got = stores(&m, &reach);
    assert!(got.iter().any(|g| g == "Api::handle: `w.key`, a field of the locus the local `w` holds, read back by its methods"), "{got:#?}");
}

/// A locus's state is read field by field: in a locus that holds a
/// credential beside its logger, the logger read is no value of the
/// credential, and the credential's own field is.
#[test]
fn a_read_through_a_locus_handle_depends_on_that_param_alone() {
    let m = model(&program(
        "stream_publish(\"s\", req.model);",
        "type Credential { token: String; }
         locus Vault {
             params { cred: Credential = Credential { token: \"t\" }; label: String = \"v\"; }
             fn show() { stream_publish(self.label, \"x\"); stream_publish(\"t\", self.cred.token); }
         }",
    ));
    let reach = reach_from(&m, values_of(&m, "Credential"));
    let hit = sink_args(&m, &reach, "stream_publish");
    assert_eq!(hit.iter().map(|(o, _, i)| (o.as_str(), *i)).collect::<Vec<_>>(), vec![("Vault::show", 1)], "only the token is a value of the credential: {hit:?}");
}

/// A computed callee is walked once, as any expression (review of #2351):
/// `pick()(x)` is two call sites — the call to `pick`, a function of the
/// program, and the outer call through the value it returns, unknown — and
/// a factory handed an argument has that argument's edge into it.
#[test]
fn a_computed_callee_is_walked_and_its_own_calls_are_sites() {
    let m = model(&program(
        "let s = pick()(req.prompt); stream_publish(\"s\", make(req.prompt)(s));",
        "fn shout(x: String) -> String { return x + \"!\"; }
         fn pick() -> fn(String) -> String { return shout; }
         fn make(p: String) -> fn(String) -> String { println(p); return shout; }",
    ));
    let handle = function(&m, "Api::handle");
    let EntityRef::Function(pick) = function(&m, "pick") else { unreachable!() };
    let EntityRef::Function(make) = function(&m, "make") else { unreachable!() };
    let calls: Vec<&FlowCallee> = m.relations.flow_calls.iter().filter(|c| c.owner == handle).map(|c| &c.callee).collect();
    assert!(calls.contains(&&FlowCallee::Function(pick)), "the call to `pick` is a site: {calls:?}");
    assert!(calls.contains(&&FlowCallee::Function(make)), "the call to `make` is a site: {calls:?}");
    assert_eq!(calls.iter().filter(|c| matches!(c, FlowCallee::Unknown(_))).count(), 2, "both outer calls are through a value: {calls:?}");
    let reach = reach_from(&m, reads_of(&m, "Request", "prompt"));
    let make_param = (function(&m, "make"), FlowNode::Param(0));
    assert!(reach.reached.contains_key(&make_param), "the factory's argument enters it");
    assert!(sink_args(&m, &reach, "stream_publish").iter().any(|(_, _, i)| *i == 1), "the outer call's value depends on its argument");
}

/// A call through an interface enters the methods of the loci the checker
/// admits as conforming (review of #2351): a locus that declares `put` but
/// not the interface's `flush` cannot serve the call, and is no callee.
#[test]
fn an_interface_call_enters_only_the_conforming_loci() {
    let m = model(&program(
        "let s: Sink = Full { }; s.put(req.prompt);",
        "interface Sink { fn put(k: String); fn flush(); }
         locus Full { fn put(k: String) { println(k); } fn flush() { } }
         locus Half { fn put(k: String) { stream_publish(\"half\", k); } }",
    ));
    let handle = function(&m, "Api::handle");
    let EntityRef::Function(full) = function(&m, "Full::put") else { unreachable!() };
    let EntityRef::Function(half) = function(&m, "Half::put") else { unreachable!() };
    let callees: Vec<&FlowCallee> = m.relations.flow_calls.iter().filter(|c| c.owner == handle).map(|c| &c.callee).collect();
    assert!(callees.contains(&&FlowCallee::Function(full)), "{callees:?}");
    assert!(!callees.contains(&&FlowCallee::Function(half)), "a locus missing `flush` serves no `Sink` call: {callees:?}");
    let reach = reach_from(&m, reads_of(&m, "Request", "prompt"));
    assert!(sink_args(&m, &reach, "stream_publish").is_empty(), "the prompt never enters `Half::put`");
}

/// The index that selects a locus out of an array is a dependence of what
/// is read from it (review of #2351): a method returning `self.cs[k].n`
/// returns a value of `k`.
#[test]
fn a_read_through_a_selected_locus_depends_on_the_selection() {
    let m = model(&program(
        "stream_publish(\"s\", req.model);",
        "locus Counter { params { n: Int = 0; } fn bump() { self.n = self.n + 1; } }
         locus Bank {
             params { cs: [Counter; 3] = [Counter { }; 3]; }
             fn at(k: Int) -> Int { return self.cs[k].n; }
         }",
    ));
    let ix = FlowIndex::new(&m);
    let sums = ix.summaries();
    let EntityRef::Function(at) = function(&m, "Bank::at") else { unreachable!() };
    assert!(sums[&at].to_ret.contains(&FlowNode::Param(0)), "`k` selects the counter whose `n` is returned: {:?}", sums[&at]);
}

/// A call through a function-valued field reads the field (review of
/// #2351): `self.by(n)` and `let f = self.by; f(n)` both return a value of
/// the read of `Scaler.by`.
#[test]
fn a_call_through_a_function_valued_field_reads_the_field() {
    let m = model(&program(
        "stream_publish(\"s\", req.model);",
        "fn shout(x: String) -> String { return x + \"!\"; }
         locus Scaler {
             params { by: fn(String) -> String = shout; }
             fn direct(n: String) -> String { return self.by(n); }
             fn bound(n: String) -> String { let f = self.by; return f(n); }
         }",
    ));
    let reach = reach_from(&m, reads_of(&m, "Scaler", "by"));
    for f in ["Scaler::direct", "Scaler::bound"] {
        assert!(reach.reached.contains_key(&(function(&m, f), FlowNode::Ret)), "{f}'s return is a value of the read of `by`");
    }
}

/// A specialization of a generic locus holds itself alone (review of
/// #2351): `Cache<Credential, String>` holding only a capacity holds no
/// credential, so its capacity is no value of one.
#[test]
fn a_generic_locus_s_type_arguments_are_no_data_of_it() {
    let m = model(&program(
        "stream_publish(\"s\", req.model);",
        "type Credential { token: String; }
         locus Cache<K, V> { params { cap: Int = 1; } }
         fn size(c: Cache<Credential, String>) { stream_publish(\"cap\", to_string(c.cap)); }",
    ));
    let size = function(&m, "size");
    let param = m.relations.flow_nodes.iter().find(|n| n.owner == size && n.node == FlowNode::Param(0)).expect("size's parameter");
    assert!(matches!(&param.ty, Some(FlowType::Typed(ts)) if !ts.iter().any(|t| t == "Credential")), "{:?}", param.ty);
    let reach = reach_from(&m, values_of(&m, "Credential"));
    assert!(sink_args(&m, &reach, "stream_publish").is_empty(), "the capacity is no value of a credential");
}

/// The types a node's parameter holds, by function name.
fn param_holds(m: &ApplicationModel, f: &str) -> Vec<String> {
    let owner = function(m, f);
    match &m.relations.flow_nodes.iter().find(|n| n.owner == owner && n.node == FlowNode::Param(0)).expect("a parameter").ty {
        Some(FlowType::Typed(ts)) => ts.clone(),
        other => panic!("{f}'s parameter is {other:?}"),
    }
}

/// A specialization of a generic record holds its fields as its template
/// is with its parameters bound (review of #2351): a `Packet<Int>` holds
/// the `Stamp` its template names outright.
#[test]
fn a_specialized_record_holds_its_template_s_fields() {
    let m = model(&program(
        "stream_publish(\"s\", req.model);",
        "type Stamp { at: Int; }
         type Packet<T> { body: T; stamp: Stamp; }
         fn forward(p: Packet<Int>) { println(to_string(p.body)); }",
    ));
    let holds = param_holds(&m, "forward");
    assert!(holds.iter().any(|t| t == "Stamp"), "{holds:?}");
}

/// A recursive record holds what each of its members holds, whichever is
/// asked first (review of #2351): `Chain` and `Link` both hold the `Label`
/// a chain carries, in either order.
#[test]
fn a_recursive_record_holds_the_closure_in_either_order() {
    for order in [["chain", "link"], ["link", "chain"]] {
        let fns: Vec<String> = order
            .iter()
            .map(|f| match *f {
                "chain" => "fn a_chain(c: Chain) { println(c.label.text); }".to_string(),
                _ => "fn a_link(l: Link) { println(\"l\"); }".to_string(),
            })
            .collect();
        let m = model(&program(
            "stream_publish(\"s\", req.model);",
            &format!(
                "type Label {{ text: String; }}
                 type Link = enum {{ End, Next(Chain) }};
                 type Chain {{ label: Label; next: Link = Link::End; }}
                 {}",
                fns.join("\n")
            ),
        ));
        for f in ["a_chain", "a_link"] {
            let holds = param_holds(&m, f);
            assert!(holds.iter().any(|t| t == "Label"), "{order:?}: {f} holds {holds:?}");
        }
    }
}

/// A nested generic application in a specialization's field is the
/// specialization the checker made of it (review of #2351): a `Page<Int>`
/// holding a `bounded[Row<Int>; 4]` is typed, holding `Row_Int`, never
/// untyped for the template's unbound view of `Row<T>`.
#[test]
fn a_nested_generic_field_is_its_own_specialization() {
    let m = model(&program(
        "stream_publish(\"s\", req.model);",
        "type Row<T> { v: T; }
         type Page<T> { rows: bounded[Row<T>; 4]; }
         fn first(p: Page<Int>) { for r in p.rows { println(to_string(r.v)); } }",
    ));
    let holds = param_holds(&m, "first");
    assert!(holds.iter().any(|t| t == "Page_Int") && holds.iter().any(|t| t == "Row_Int"), "{holds:?}");
}
