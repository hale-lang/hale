//! The model's arrangement is the placement table's rows, projected
//! (F.40 phase 3, P1 part 4; `notes/f40-placement-correspondence.md`
//! § 2.4), held to the three identity contracts the design keeps apart.
//!
//! 1. **Shape identity.** The arrangement is outside the shape half, so
//!    `shape_hash` does not read it: each program's hash is the value the
//!    builder before the switch (#1315) stamped, and clearing the
//!    arrangement leaves it where it is.
//! 2. **Observation entity ids.** `obs_entity_ids` stamps subjects, locus
//!    declarations and bindings, never instances: the digest is the old
//!    build's, and clearing the arrangement leaves it where it is.
//! 3. **Arrangement-instance correspondence.** `LocusInstanceId` is the
//!    index in path order, so an added or removed path renumbers what
//!    sorts after it. No numeric id is promised stable: each table below
//!    is path → old id (#1315's build) → new id, per M row, and a
//!    consumer that holds an instance across builds joins by path.
//!
//! Each program loads through the frontend's snapshot, so the model reads
//! the table the snapshot demands.

use std::path::PathBuf;

use hale_frontend::frontend::LoadMode;
use hale_frontend::snapshot::{Config, Snapshot};
use hale_frontend::source::Disk;
use hale_model::ApplicationModel;

fn snapshot(src: &str) -> Snapshot {
    let program = hale_syntax::parse_source(src).expect("parse");
    Snapshot::from_program(program, Vec::new(), Config::check(false, false)).unwrap_or_else(|_| panic!("load"))
}

fn fixture(rel: &str) -> Snapshot {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures").join(rel);
    Snapshot::load(&path, LoadMode::WholeSeed, &Disk, Config::check(path.is_dir(), false))
        .unwrap_or_else(|_| panic!("load {rel}"))
}

fn model(s: &Snapshot) -> &ApplicationModel {
    let m = s.demand_model().unwrap_or_else(|b| panic!("the model is blocked: {:?}", b.because));
    assert_eq!(m.validate(), Ok(()), "the projected arrangement is a lawful model");
    m
}

/// The arrangement, one line per instance in id order: `id path decl
/// replica domain parent`.
fn arrangement(m: &ApplicationModel) -> Vec<String> {
    let e = &m.entities;
    let r = &m.relations;
    e.locus_instances
        .iter()
        .enumerate()
        .map(|(i, inst)| {
            let domain = r
                .placed_in
                .iter()
                .find(|p| p.instance.0 as usize == i)
                .map(|p| e.thread_domains[p.domain.0 as usize].name.as_str())
                .unwrap_or("-");
            let parent = r
                .owns
                .iter()
                .find(|o| o.child.0 as usize == i)
                .map(|o| o.parent.0.to_string())
                .unwrap_or_else(|| "-".into());
            let replica = inst.replica.map(|r| r.to_string()).unwrap_or_else(|| "-".into());
            format!("{i} {} {} {replica} {domain} {parent}", inst.path, e.loci[inst.decl.0 as usize].name)
        })
        .collect()
}

/// The locus-grained holes, `decl reason`.
fn locus_holes(m: &ApplicationModel) -> Vec<String> {
    m.holes
        .iter()
        .filter_map(|h| match h.at {
            hale_model::EntityRef::LocusDecl(d) => {
                Some(format!("{} {}", m.entities.loci[d.0 as usize].name, h.reason))
            }
            _ => None,
        })
        .collect()
}

fn shape(m: &ApplicationModel) -> String {
    format!("{:016x}", hale_types::topology_projection::project_shape_hash(m))
}

fn obs(m: &ApplicationModel) -> String {
    format!("{:016x}", hale_model::obs_ids::digest(&hale_model::obs_ids::obs_entity_ids(m)))
}

/// Contracts 1 and 2: the hashes are the old build's, and neither reads
/// the arrangement (clearing its tables moves neither).
fn identities_hold(m: &ApplicationModel, old_shape: &str, old_obs: &str) {
    assert_eq!(shape(m), old_shape, "contract 1: shape_hash is the one #1315's builder stamped");
    assert_eq!(obs(m), old_obs, "contract 2: the obs-id digest is the one #1315's builder stamped");
    let mut bare = m.clone();
    bare.entities.locus_instances.clear();
    bare.relations.realizes.clear();
    bare.relations.placed_in.clear();
    bare.relations.owns.clear();
    bare.relations.affined_to.clear();
    assert_eq!(shape(&bare), old_shape, "contract 1: shape_hash does not read the arrangement");
    assert_eq!(obs(&bare), old_obs, "contract 2: the obs ids do not read the arrangement");
}

/// Contract 3's remapping for one program: each `(path, old id, new id)`,
/// `None` where the path is absent from that build. Every path the new
/// arrangement holds is listed.
fn remapped(m: &ApplicationModel, table: &[(&str, Option<u32>, Option<u32>)]) {
    let ids: Vec<(String, u32)> =
        m.entities.locus_instances.iter().enumerate().map(|(i, x)| (x.path.clone(), i as u32)).collect();
    for (path, _old, new) in table {
        let now = ids.iter().find(|(p, _)| p == path).map(|(_, i)| *i);
        assert_eq!(now, *new, "contract 3: `{path}`'s id");
    }
    let listed: Vec<&str> = table.iter().filter(|(_, _, n)| n.is_some()).map(|(p, _, _)| *p).collect();
    let all: Vec<&str> = ids.iter().map(|(p, _)| p.as_str()).collect();
    assert_eq!(all, listed, "contract 3: every path the arrangement holds is in the table");
}

/// M-1: the arrangement is rooted at the root lowering deploys, never at
/// an imported `main`. The seed has no `main locus` of its own; the
/// builder before the switch rooted the arrangement at the library's
/// (the first `main` in program order). The table has no root, so the
/// arrangement is empty, and with it every domain the library's
/// placement named. The model dump's dispatch plan and capability lines
/// read the arrangement and move with it.
#[test]
fn the_arrangement_is_rooted_at_the_deployed_main() {
    let s = fixture("model_arrangement/imported_root/seed");
    let m = model(&s);
    let app = "__lib_tests__fixtures__model_arrangement__imported_root__lib___lib__App";
    let (side, w, leaf) = (format!("{app}.side"), format!("{app}.w"), format!("{app}.w.leaf"));
    remapped(m, &[(app, Some(0), None), (&side, Some(1), None), (&w, Some(2), None), (&leaf, Some(3), None)]);
    assert!(m.entities.thread_domains.is_empty(), "no domain is the imported root's: {:?}", m.entities.thread_domains);
    identities_hold(m, "ac9ffc19e280a6f2", "eb9f93ef2d701a6e");
}

const M3: &str = r#"
locus Reader {
    params {
        n: Int = 0;
    }
}

locus Tail { }

main locus App {
    params {
        a: Reader = Reader { };
        l: std::io::udp::Reader = std::io::udp::Reader { port: 0 };
        z: Tail = Tail { };
    }
    placement {
        l: cooperative(pool = io);
    }
}

fn main() { App { }; }
"#;

/// M-3: a field typed by a qualified stdlib path whose last segment
/// names a user locus was arranged as the user's locus, on the stdlib
/// field's pool. The table realizes the stdlib declaration, which the
/// user-only projection leaves out (U-4): the wrongly inferred
/// `Reader` goes, the later id shifts down, and `pool:io` is no
/// domain of the arrangement any more. (The case was written over
/// `std::io::tcp::Listener`, which is now the TCP connection
/// substrate's, appended to the program that names it rather than a
/// declaration of the stdlib's analysis copy; the bundled UDP `Reader`
/// is the stdlib field since, and the identities are pinned over it.)
#[test]
fn the_wrongly_inferred_twin_is_removed() {
    let s = snapshot(M3);
    let m = model(&s);
    remapped(m, &[("App", Some(0), Some(0)), ("App.a", Some(1), Some(1)), ("App.l", Some(2), None), ("App.z", Some(3), Some(2))]);
    assert_eq!(arrangement(m), ["0 App App - main -", "1 App.a Reader - main 0", "2 App.z Tail - main 0"]);
    // GH #2238: `main`'s inferred effects follow `App { }` into the
    // `std::io::udp::Reader` its params default builds, so the hashed
    // effects map, and with it the shape hash, moves; the obs-id digest
    // does not.
    identities_hold(m, "bcef66498f2f2200", "76ab966fa69b16ae");
}

/// U-4 (M-2): the projection is user-only. The table places the stdlib
/// instance (here on pool `io`), and the arrangement leaves it out with
/// its subtree: its declaration is no entity of this model, and adding
/// one would be shape. No hole stands for it; the coverage is partial by
/// design, and the table answers every placement question.
#[test]
fn stdlib_instances_are_left_out_of_the_arrangement() {
    let s = snapshot(M3);
    let t = s.demand_placement().unwrap_or_else(|_| panic!("placement is blocked"));
    let stdlib: Vec<String> = t
        .instances
        .iter()
        .filter(|(_, r)| {
            r.realizes.as_ref().is_some_and(|d| d.site.universe == hale_types::placement::SiteUniverse::StdlibAnalysis)
        })
        .map(|(k, _)| k.path.iter().map(|s| s.field.as_str()).collect::<Vec<_>>().join("."))
        .collect();
    assert_eq!(stdlib, ["l", "l.buf"], "the table places the stdlib field and its subtree");
    let m = model(&s);
    assert!(!m.entities.locus_instances.iter().any(|i| i.path.starts_with("App.l")));
    assert!(locus_holes(m).is_empty(), "{:?}", locus_holes(m));
}

const M5: &str = r#"
interface Router {
    fn route() -> Int;
}

locus RouterV1 {
    fn route() -> Int { return 1; }
}

type Held = Holder;

locus Leaf { }

locus Holder {
    params {
        t: Leaf = Leaf { };
    }
}

locus Tail { }

main locus App {
    params {
        h: Held = Holder { };
        r: Router = RouterV1 { };
        z: Tail = Tail { };
    }
    placement {
        h: pinned;
    }
}

fn main() { App { }; }
"#;

/// M-5: an aliased and a contract-typed user field, which the builder
/// before the switch skipped (it read a field's last segment and kept
/// only a user locus), are arranged as the declarations they realize,
/// with what nests under them; the later id shifts up.
#[test]
fn aliased_and_contract_typed_fields_are_added() {
    let s = snapshot(M5);
    let m = model(&s);
    remapped(
        m,
        &[
            ("App", Some(0), Some(0)),
            ("App.h", None, Some(1)),
            ("App.h.t", None, Some(2)),
            ("App.r", None, Some(3)),
            ("App.z", Some(1), Some(4)),
        ],
    );
    assert_eq!(
        arrangement(m),
        [
            "0 App App - main -",
            "1 App.h Holder - pinned:App.h 0",
            "2 App.h.t Leaf - pinned:App.h 1",
            "3 App.r RouterV1 - main 0",
            "4 App.z Tail - main 0",
        ]
    );
    identities_hold(m, "59a01f7667f8dbf9", "10ad616cf9728b3e");
}

/// M-9: below a held row whose source the producer cannot link the
/// table asserts nothing, and the declared type's default subtree the
/// builder before the switch fabricated there goes.
#[test]
fn nothing_is_arranged_below_an_unlinked_held_row() {
    let s = fixture("placement/held_unlinked.hl");
    let m = model(&s);
    remapped(
        m,
        &[
            ("App", Some(0), Some(0)),
            ("App.h", Some(1), Some(1)),
            ("App.h.roles", Some(2), Some(2)),
            ("App.h.roles.k", Some(3), None),
        ],
    );
    identities_hold(m, "61b5aeea6b3720f1", "af7c2c5ce5fa9bea");
}

/// M-7: the entry's implicit construction adds no row of its own. A
/// `main locus` no literal builds is arranged from its declaration's
/// defaults, as before, and a literal `fn main` builds besides the root
/// stays outside the arrangement, a birth its hole accounts for.
#[test]
fn the_entry_adds_no_arrangement_row_of_its_own() {
    let claims_only = snapshot("locus Leaf { }\nmain locus App {\n    params {\n        l: Leaf = Leaf { };\n    }\n}\n");
    let m = model(&claims_only);
    assert_eq!(arrangement(m), ["0 App App - main -", "1 App.l Leaf - main 0"]);
    assert!(locus_holes(m).is_empty(), "{:?}", locus_holes(m));
    identities_hold(m, "09f0e56b070be72d", "ccc8c3ec47f273ff");

    let with_side = snapshot(
        "locus Side { }\nlocus Leaf { }\nmain locus App {\n    params {\n        l: Leaf = Leaf { };\n    }\n}\n\
         fn main() {\n    let s = Side { };\n    App { };\n}\n",
    );
    let m = model(&with_side);
    assert_eq!(arrangement(m), ["0 App App - main -", "1 App.l Leaf - main 0"]);
    assert_eq!(
        locus_holes(m),
        ["Side instance born outside the arrangement: owner and placement resolve at runtime"]
    );
    identities_hold(m, "d41addd316edbb9f", "db323984f4298dfa");
}

/// The model's `replica` column is the replica row's own index, never an
/// ancestor's copied into a descendant (`validate` requires `None` on
/// every path whose last component is not a replica), while the path
/// carries it for every row under the replicated field.
#[test]
fn a_replica_index_stays_on_its_own_row() {
    let s = snapshot(
        "locus Leaf { }\nlocus Wide {\n    params {\n        inner: Leaf = Leaf { };\n    }\n}\n\
         main locus App {\n    params {\n        v: Wide = Wide { };\n    }\n    placement {\n        v: pinned(replicas = 2);\n    }\n}\n\
         fn main() { App { }; }\n",
    );
    let m = model(&s);
    assert_eq!(
        arrangement(m),
        [
            "0 App App - main -",
            "1 App.v[0] Wide 0 pinned:App.v[0] 0",
            "2 App.v[0].inner Leaf - pinned:App.v[0] 1",
            "3 App.v[1] Wide 1 pinned:App.v[1] 0",
            "4 App.v[1].inner Leaf - pinned:App.v[1] 3",
        ]
    );
    identities_hold(m, "e1db47d63e2839d3", "b7e5edf4a6b220ce");
}

/// Contract 3's construction templates: a path has no construction
/// component, so the root's two literals reach `App.gw.router` with two
/// realizations. The path is left out, and each declaration realized
/// there is a hole naming it; `App.gw`, on which they agree, is arranged.
#[test]
fn templates_that_disagree_at_a_path_leave_it_a_hole() {
    let s = snapshot(
        r#"
interface Router {
    fn route() -> Int;
}

locus RouterV1 {
    fn route() -> Int { return 1; }
}

locus RouterV2 {
    fn route() -> Int { return 2; }
}

locus Gateway {
    params {
        router: Router = RouterV1 { };
    }
}

main locus App {
    params {
        gw: Gateway = Gateway { };
    }
}

fn build(two: Bool) {
    if two {
        App { gw: Gateway { router: RouterV2 { } } };
    } else {
        App { };
    }
}

fn main() { build(true); }
"#,
    );
    let m = model(&s);
    assert_eq!(arrangement(m), ["0 App App - main -", "1 App.gw Gateway - main 0"]);
    let disagree = "the root's construction templates disagree at `App.gw.router`: the arrangement names no instance there";
    let holes = locus_holes(m);
    for decl in ["RouterV1", "RouterV2"] {
        assert!(holes.contains(&format!("{decl} {disagree}")), "{decl}: {holes:?}");
    }
    identities_hold(m, "7a3dab914ecdbe5c", "23e954518d6a8109");
}

/// U-5: the model projects `affined_to` from the table's resolved domain
/// affinity, never from the written entries. Two entries name pool `io`
/// and one carries `cores = 2..4`: one row for the pool, the set its one
/// worker may run on. `pinned(cores = { 5, 6 }, replicas = 2)` gives each
/// replica's thread its own core. A CPU set is a column of a thread
/// domain and never a domain of its own, so the domains are the ones the
/// instances run in, and a pinned field with no affinity has no row. The
/// model dump gains its `affined_to` lines only where a domain has a set;
/// shape identity's own check is separate (contract 1: the arrangement,
/// this column included, is outside the shape half).
#[test]
fn the_affinity_column_is_projected() {
    let s = snapshot(
        "locus Worker { }\n\nmain locus App {\n    params {\n        a: Worker = Worker { };\n        b: Worker = Worker { };\n        \
         w: Worker = Worker { };\n        free: Worker = Worker { };\n    }\n    placement {\n        \
         a: cooperative(pool = io, cores = 2..4);\n        b: cooperative(pool = io);\n        \
         w: pinned(cores = { 5, 6 }, replicas = 2);\n        free: pinned;\n    }\n}\n\nfn main() { App { }; }\n",
    );
    let m = model(&s);
    let domains: Vec<&str> = m.entities.thread_domains.iter().map(|d| d.name.as_str()).collect();
    assert_eq!(domains, ["main", "pinned:App.free", "pinned:App.w[0]", "pinned:App.w[1]", "pool:io"]);
    let rows: Vec<(String, Vec<u32>)> = m
        .relations
        .affined_to
        .iter()
        .map(|a| (m.entities.thread_domains[a.domain.0 as usize].name.clone(), a.cores.0.clone()))
        .collect();
    assert_eq!(
        rows,
        [
            ("pinned:App.w[0]".to_string(), vec![5]),
            ("pinned:App.w[1]".to_string(), vec![6]),
            ("pool:io".to_string(), vec![2, 3]),
        ]
    );
    let dump = hale_types::model_builder::render_internal(m);
    let at = dump.find("affined_to (3):\n").expect("the dump lists the CPU sets");
    assert_eq!(
        &dump[at..at + dump[at..].find("dispatch_plan").unwrap()],
        "affined_to (3):\n  pinned:App.w[0] cpus [5]\n  pinned:App.w[1] cpus [6]\n  pool:io cpus [2,3]\n"
    );
    identities_hold(m, "6e7cb77bb037547e", "6f7ec26b0442cb4d");
}

/// U-5: a program with no affinity dumps no `affined_to` lines.
#[test]
fn a_program_with_no_affinity_dumps_no_cpu_sets() {
    let s = snapshot(M5);
    let m = model(&s);
    assert!(m.relations.affined_to.is_empty());
    assert!(!hale_types::model_builder::render_internal(m).contains("affined_to"));
}

/// Review of #1332: an unenumerated descendant in one construction
/// cannot be filled in from another construction's default subtree.
#[test]
fn unenumerated_descendants_in_any_template_are_not_arranged() {
    let source = r#"
interface Router { fn route() -> Int; }
locus RouterV1 { fn route() -> Int { return 1; } }
locus RouterV2 { fn route() -> Int { return 2; } }
locus Roles { params { router: Router = RouterV1 { }; } }
locus Holder { params { roles: Roles = Roles { }; } }
main locus App { params { h: Holder = Holder { }; } }
fn build_roles() -> Roles { return Roles { router: RouterV2 { } }; }
fn start(r: Roles) { App { h: Holder { roles: r } }; }
fn main() {
    if true { App { }; }
    else { start(Roles { router: RouterV2 { } }); }
}
"#;
    for (case, source) in [
        ("unlinked held value", source.to_string()),
        ("unenumerable factory", source.replace("roles: r", "roles: build_roles()")),
        ("alternatives within one construction", source
            .replace("App { h: Holder { roles: r } };", "App { h: if true { Holder { } } else { Holder { roles: r } } };")
            .replace("if true { App { }; }\n    else { start(Roles { router: RouterV2 { } }); }", "start(Roles { router: RouterV2 { } });")),
    ] {
        let s = snapshot(&source);
        let checked = s.demand_check().expect("check available");
        assert!(checked.diags.is_empty(), "{case}: {:?}", checked.diags);
        let m = model(&s);
        assert_eq!(arrangement(m), [
            "0 App App - main -",
            "1 App.h Holder - main 0",
            "2 App.h.roles Roles - main 1",
        ], "{case}");
        let expected = "RouterV1 the root's construction templates disagree at `App.h.roles.router`: the arrangement names no instance there";
        assert!(locus_holes(m).iter().any(|h| h == expected), "{case}: {:?}", locus_holes(m));
    }
    // Complete coverage of two equal realizations still publishes the path.
    let s = snapshot(&source.replace("roles: r", "roles: Roles { }"));
    let m = model(&s);
    assert!(arrangement(m).iter().any(|row| row.contains(" App.h.roles.router RouterV1 ")));
}

/// C3, retargeted in R4: a serve site's expressions (`roles:`,
/// `principals:`) are copied into the generated exposure's params with
/// their source spans intact. Their source location is not their birth
/// context, and must not erase the adapter's model dispatch domains.
#[test]
fn copied_api_binding_expressions_keep_params_birth_provenance() {
    let src = include_str!("../../../tests/hale/api_binding_run_test.hl");
    let program = hale_syntax::parse_source(src).expect("parse API fixture");
    let mut config = Config::check(false, false);
    // This fixture exercises async_io. Derive its Linux model on every
    // test host; no native code is emitted or run here.
    config.target = hale_frontend::snapshot::Target {
        name: "x86_64-unknown-linux-gnu".into(),
        spec: hale_types::target::TargetSpec::parse("x86_64-unknown-linux-gnu").unwrap(),
        explicit: true,
    };
    let s = Snapshot::from_program(program, Vec::new(), config).unwrap_or_else(|_| panic!("load"));
    let m = model(&s);
    let graph = s.demand_ownership_graph().expect("ownership");
    for child in ["Table", "Tokens"] {
        let sites: Vec<_> = graph.sites.iter().filter(|site| site.child_ty == child).collect();
        // The authored `roles: Table { }` sits in `run()`, a body birth; its
        // copy in the generated listener's params is a params default.
        let copies: Vec<_> = sites.iter().filter(|site| site.params_field.is_some()).collect();
        assert!(!copies.is_empty(), "the exposure's copy of {child} is a graph row: {sites:?}");
        assert!(copies.iter().all(|site| site.params_default), "{:?}", copies.iter().map(|s| (s.span.start, &s.enclosing_locus, &s.params_field)).collect::<Vec<_>>());
    }
    let plan = &m.analyses.dispatch_plan;
    let call = plan.subjects.iter().find(|p| p.subject == "__api.rpc.call").expect("rpc call dispatch");
    assert_eq!(call.subscriber_domains, ["pool:work"], "the receiver's pool is arranged: {call:?}");
    let out = plan.subjects.iter().find(|p| p.subject == "__api.http.out").expect("http out dispatch");
    assert_eq!(out.publisher_domains, ["pool:__api_http"], "the exposure's publisher is arranged: {out:?}");
    // The serve sites are born in `run()`, and so are their `roles:` and
    // `principals:` sources; each is a body birth, dynamic by rule. What
    // the exposure builds from them (the copies above) adds no row of its own.
    assert_eq!(locus_holes(m), [
        "Table instance born outside the arrangement: owner and placement resolve at runtime",
        "Tokens instance born outside the arrangement: owner and placement resolve at runtime",
        "__RpcSurface_1 instance born outside the arrangement: owner and placement resolve at runtime",
        "__RpcSurface_2 instance born outside the arrangement: owner and placement resolve at runtime",
        "__StdApiExposure instance born outside the arrangement: owner and placement resolve at runtime",
        "__StdApiHttpConns instance born outside the arrangement: owner and placement resolve at runtime",
        "__StdApiHttpCorsTable instance born outside the arrangement: owner and placement resolve at runtime",
        "__StdApiHttpPeer instance born outside the arrangement: owner and placement resolve at runtime",
        "__StdApiHttpRpc instance born outside the arrangement: owner and placement resolve at runtime",
        "__StdApiNoExpiry instance born outside the arrangement: owner and placement resolve at runtime",
        "__StdApiNoRevision instance born outside the arrangement: owner and placement resolve at runtime",
        "__StdApiRpcEntries instance born outside the arrangement: owner and placement resolve at runtime",
        "__StdApiUnixConns instance born outside the arrangement: owner and placement resolve at runtime",
        "__StdApiUnixPeer instance born outside the arrangement: owner and placement resolve at runtime",
        "__StdApiUnixPendings instance born outside the arrangement: owner and placement resolve at runtime",
        "__StdApiUnixRpc instance born outside the arrangement: owner and placement resolve at runtime",
        "__StdApiWaitRoom instance born outside the arrangement: owner and placement resolve at runtime",
        // the TCP connection substrate the runtime carries: a listener
        // builds its consumer in birth(), on the route of its final name,
        // and the consumer its per-connection children in a body
        "__StdHttpResponder instance born outside the arrangement: owner and placement resolve at runtime",
        "__StdIoTcpConnFlow instance born outside the arrangement: owner and placement resolve at runtime",
        "__StdIoTcpConnInline instance born outside the arrangement: owner and placement resolve at runtime",
        "__StdIoTcpConnections instance born outside the arrangement: owner and placement resolve at runtime",
        "__StdIoTcpFlows instance born outside the arrangement: owner and placement resolve at runtime",
    ], "body births and the exposure's connection peers remain dynamic");
}

/// C3: even an overlapping span cannot turn a method-body birth into a
/// params default. The model must keep the child's dynamic-placement
/// hole beside its arranged instance.
#[test]
fn body_birth_with_a_params_span_stays_dynamic() {
    use hale_syntax::ast::{LocusMember, TopDecl};
    let mut p = hale_syntax::parse_source(r#"
        locus Kid { }
        main locus App {
            params { k: Kid = Kid { }; }
            run() { let extra = Kid { }; }
        }
        fn main() { App { }; }
    "#).unwrap();
    for item in &mut p.items {
        if let TopDecl::Locus(l) = item {
            for member in &mut l.members {
                if let LocusMember::Params(pb) = member {
                    pb.span = l.span;
                }
            }
        }
    }
    let s = Snapshot::from_program(p, Vec::new(), Config::check(false, false)).unwrap_or_else(|_| panic!("load"));
    let m = model(&s);
    let graph = s.demand_ownership_graph().expect("ownership");
    let flags: Vec<_> = graph.sites.iter().filter(|s| s.child_ty == "Kid").map(|s| s.params_default).collect();
    assert_eq!(flags, [true, false]);
    assert!(locus_holes(m).iter().any(|h| h.starts_with("Kid instance born outside the arrangement")), "{:?}", locus_holes(m));
    assert_eq!(arrangement(m), ["0 App App - main -", "1 App.k Kid - main 0"]);
}

/// C3: a qualified stdlib birth whose leaf matches a user declaration
/// belongs to the stdlib, so it cannot add a placement hole to that
/// user's locus. The model intentionally contains user declarations.
#[test]
fn qualified_birth_does_not_join_an_unrelated_user_name() {
    let s = snapshot(r#"
        locus Stream { }
        main locus App {
            params { own: Stream = Stream { }; }
            run() {
                let external = std::io::tcp::Stream { conn_fd: -1, owns_fd: false };
            }
        }
        fn main() { App { }; }
    "#);
    let m = model(&s);
    assert!(locus_holes(m).is_empty(), "{:?}", locus_holes(m));
    assert_eq!(arrangement(m), ["0 App App - main -", "1 App.own Stream - main 0"]);
}

/// C3: a real import has no bare `Kid` declaration in the seed. Both
/// params and body births must join the imported declaration identity;
/// the static instance remains beside its dynamic-placement hole.
#[test]
fn imported_births_join_the_declaration_the_loader_resolved() {
    let dir = std::env::temp_dir().join(format!("hale-c3-imported-births-{}", std::process::id()));
    let seed = dir.join("seed");
    let lib = dir.join("lib");
    std::fs::create_dir_all(&seed).unwrap();
    std::fs::create_dir_all(&lib).unwrap();
    std::fs::write(lib.join("lib.hl"), "locus Kid { }\n").unwrap();
    std::fs::write(seed.join("main.hl"), r#"
        import "../lib" as lib;
        main locus App {
            params { k: lib::Kid = lib::Kid { }; }
            run() { lib::Kid { }; }
        }
        fn main() { App { }; lib::Kid { }; }
    "#).unwrap();
    let s = Snapshot::load(&seed, LoadMode::WholeSeed, &Disk, Config::check(true, false))
        .unwrap_or_else(|_| panic!("load imported seed"));
    std::fs::remove_dir_all(&dir).unwrap();
    let kid = s.import_renames().iter()
        .find(|(path, _)| path == &["lib", "Kid"])
        .map(|(_, name)| name.as_str()).expect("resolved import");
    let g = s.demand_ownership_graph().expect("ownership");
    let births: Vec<_> = g.sites.iter().filter(|b| b.child_ty == kid).collect();
    assert_eq!(births.len(), 2, "qualified births are collected: {:?}", g.sites);
    assert_eq!(births.iter().map(|b| b.params_default).collect::<Vec<_>>(), [true, false]);
    let declared = &g.declarations[births[0].child_decl.unwrap()];
    assert!(declared.id.is_some(), "the loader minted the declaration");
    assert!(births.iter().all(|b| b.child_decl == births[0].child_decl && b.child_key.as_deref() == Some(kid)));
    assert!(g.free_fn_sites.iter().any(|b| b.child_key.as_deref() == Some(kid) && b.child_decl == births[0].child_decl));
    let m = model(&s);
    assert_eq!(arrangement(m), ["0 App App - main -".to_string(), format!("1 App.k {kid} - main 0")]);
    assert_eq!(locus_holes(m), [format!("{kid} instance born outside the arrangement: owner and placement resolve at runtime")]);
}

#[test]
fn aliased_body_and_free_function_births_are_dynamic() {
    let s = snapshot(r#"
        locus Kid { }
        type Held = Kid;
        main locus App {
            params { k: Kid = Kid { }; }
            run() { Held { }; }
        }
        fn main() { App { }; Held { }; }
    "#);
    let m = model(&s);
    assert_eq!(arrangement(m), ["0 App App - main -", "1 App.k Kid - main 0"]);
    assert_eq!(locus_holes(m), ["Kid instance born outside the arrangement: owner and placement resolve at runtime"]);
}

/// A params default is evaluated for each construction of its holder.
/// A static occurrence does not account for an additional dynamic one.
#[test]
fn dynamic_holder_defaults_keep_their_children_dynamic() {
    let s = snapshot(r#"
        locus Leaf { }
        locus Holder { params { leaf: Leaf = Leaf { }; } }
        main locus App {
            params { held: Holder = Holder { }; }
            run() { Holder { }; }
        }
        fn main() { App { }; }
    "#);
    let m = model(&s);
    assert_eq!(arrangement(m), [
        "0 App App - main -",
        "1 App.held Holder - main 0",
        "2 App.held.leaf Leaf - main 1",
    ]);
    assert_eq!(locus_holes(m), [
        "Holder instance born outside the arrangement: owner and placement resolve at runtime",
        "Leaf instance born outside the arrangement: owner and placement resolve at runtime",
    ]);
}

/// An overridden default does not execute. Merely following all params
/// edges from a dynamic holder would invent a second Leaf instance.
#[test]
fn overriding_a_dynamic_holders_default_creates_no_extra_birth() {
    let s = snapshot(r#"
        locus Leaf { }
        locus Holder { params { leaf: Leaf = Leaf { }; } }
        main locus App {
            params { leaf: Leaf = Leaf { }; }
            run() { Holder { leaf: self.leaf }; }
        }
        fn main() { App { }; }
    "#);
    let m = model(&s);
    assert_eq!(arrangement(m), ["0 App App - main -", "1 App.leaf Leaf - main 0"]);
    assert_eq!(locus_holes(m), ["Holder instance born outside the arrangement: owner and placement resolve at runtime"]);
}

/// An explicitly initialized root field is part of that construction's
/// arrangement even though its literal is written inside a free fn.
#[test]
fn an_explicit_arranged_field_is_not_an_extra_dynamic_birth() {
    let s = snapshot(r#"
        locus Leaf { }
        main locus App { params { leaf: Leaf; } }
        fn main() { App { leaf: Leaf { } }; }
    "#);
    let m = model(&s);
    assert_eq!(arrangement(m), ["0 App App - main -", "1 App.leaf Leaf - main 0"]);
    assert!(locus_holes(m).is_empty(), "{:?}", locus_holes(m));
}

/// Binding adapters are outside the arrangement, but their construction
/// still decides which defaults execute. An explicit held field does not
/// create the default child a second time.
#[test]
fn binding_adapter_defaults_follow_the_binding_construction() {
    let src = r#"
type Ping { n: Int = 0; }
topic Beat { payload: Ping; }
locus Leaf { }
locus Adapter {
    params { leaf: Leaf = Leaf { }; }
    fn send(subject: String, bytes: Bytes) { }
}
main locus App {
    params { leaf: Leaf = Leaf { }; }
    bindings { Beat: Adapter { }; }
    bus { publish Beat; }
}
fn main() { App { }; }
"#;
    let s = snapshot(src);
    let m = model(&s);
    assert_eq!(arrangement(m), ["0 App App - main -", "1 App.leaf Leaf - main 0"]);
    assert_eq!(locus_holes(m), [
        "Adapter instance born outside the arrangement: owner and placement resolve at runtime",
        "Leaf instance born outside the arrangement: owner and placement resolve at runtime",
    ]);
    // The explicit held field this pinned was `Adapter { leaf: self.leaf }`,
    // which never built — an adapter binding is built by the prelude,
    // before `App`, so there is no `self` — and is refused at check now
    // (`placement::an_adapter_binding_literal_that_reads_self_is_refused_at_the_read`).
    // An explicit literal is the field's one construction: the default's
    // `Leaf { }` does not run beside it.
    let s = snapshot(&src.replace("Beat: Adapter { }", "Beat: Adapter { leaf: Leaf { } }"));
    assert_eq!(locus_holes(model(&s)), [
        "Adapter instance born outside the arrangement: owner and placement resolve at runtime",
        "Leaf instance born outside the arrangement: owner and placement resolve at runtime",
    ]);
}
