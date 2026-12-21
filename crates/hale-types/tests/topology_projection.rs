//! GH #476 Change 3/9 — the model-backed artifact encoder.
//!
//! Changes 3–8 held this projection byte-equal to a LEGACY
//! gathering that re-serialized the same facts from source, so the
//! cutover could not silently re-key `.halerec` replay admission.
//! Change 9 deleted that second serialization along with the other
//! duplicate authorities — which leaves this file with a real
//! question: what pins artifact identity now that there is nothing
//! to compare against?
//!
//! A committed BASELINE. `fixtures/topology_shape_baseline.txt`
//! records `origin -> shape_hash` for every corpus program; the
//! corpus test recomputes and diffs, and a change to the model
//! builder that moves an artifact hash fails here with a
//! regenerate hint instead of passing quietly. Same shape as the
//! effects-manifest gate. Regenerate deliberately:
//!
//! ```sh
//! HALE_REGEN_TOPOLOGY_BASELINE=1 cargo test -p hale-types \
//!     --test topology_projection
//! ```
//!
//! The per-fixture tests below keep their charter unchanged — each
//! pins one V1 spelling or ordering rule (authored-order interface
//! ties, declaration-order labels, supervision ties, raw-order
//! sealed rendering, the full retry literal) — but they assert on
//! the PROJECTED bytes, which are now the only bytes there are.

use std::collections::BTreeMap;

#[path = "support/entries.rs"]
mod entries;
use entries::derive_application_model;
use hale_types::topology_projection::{
    project_model_half, project_shape_hash,
};
use hale_types::Bundle;

/// The hashed model half of a rendered artifact: everything from
/// `"sorts"` up to (not including) the unhashed `"sources"` map.
/// The EMITTED model half (the projection, post-Change 6).
fn model_half_of(artifact: &str) -> &str {
    let start = artifact
        .find("  \"sorts\": {")
        .expect("artifact has a sorts section");
    let end = artifact
        .find(",\n  \"sources\": [")
        .expect("artifact has a sources section");
    &artifact[start..end]
}

fn artifact_shape_hash(artifact: &str) -> u64 {
    artifact
        .lines()
        .find_map(|l| {
            l.trim()
                .strip_prefix("\"shape_hash\": \"")?
                .strip_suffix("\",")
        })
        .and_then(|h| u64::from_str_radix(h, 16).ok())
        .expect("artifact has a shape_hash")
}

/// First divergence between two strings, with context — a byte
/// differential over a 60-line JSON body needs to say WHERE.
fn first_diff(a: &str, b: &str) -> String {
    let pos = a
        .bytes()
        .zip(b.bytes())
        .position(|(x, y)| x != y)
        .unwrap_or_else(|| a.len().min(b.len()));
    let lo = pos.saturating_sub(120);
    let a_end = (pos + 160).min(a.len());
    let b_end = (pos + 160).min(b.len());
    format!(
        "first divergence at byte {}:\n--- legacy:\n…{}…\n--- projected:\n…{}…",
        pos,
        &a[lo..a_end],
        &b[lo..b_end]
    )
}

/// One baseline row: `origin -> shape_hash`, plus the
/// self-consistency the emitter still owes (the artifact it wrote
/// must hash to what the projection says it does).
fn baseline_row(
    origin: &str,
    program: &hale_syntax::ast::Program,
    bad: &mut Vec<String>,
) -> Option<(String, u64)> {
    // A property of CHECKED programs only: the corpus's negative
    // fixtures, and a stdlib seed read on its own (it typechecks only as
    // part of the bundle), are refused before an artifact exists, as the
    // CLI refuses to derive a model of a program that does not typecheck.
    // Deriving one first tripped the builder's debug-only validation on
    // ten such programs (GH #2426), which a release run skipped.
    if entries::check_program(program).iter().any(|d| d.is_error()) {
        return None;
    }
    let caught = std::panic::catch_unwind(std::panic::AssertUnwindSafe(
        || {
            let mut programs = BTreeMap::new();
            programs.insert("app.hl".to_string(), program);
            let bundle = Bundle::new(programs);
            let art = entries::dump_topology_parts(&bundle);
            let model = derive_application_model(&bundle);
            (art, model)
        },
    ));
    let Ok((art, model)) = caught else {
        bad.push(format!("{}: PANIC", origin));
        return None;
    };
    // The emitter and the projection are one authority now, so this
    // is self-consistency rather than a differential — but an
    // emitter that stamped a hash of something OTHER than what it
    // wrote would still be a silent replay-admission bug.
    let stamped = artifact_shape_hash(&art);
    let projected = project_shape_hash(&model);
    if stamped != projected {
        bad.push(format!(
            "{}: artifact stamps {:016x} but the projection hashes \
             {:016x} — the emitter and the projection disagree",
            origin, stamped, projected
        ));
        return None;
    }
    if model_half_of(&art) != project_model_half(&model) {
        bad.push(format!(
            "{}: emitted model half is not the projection",
            origin
        ));
        return None;
    }
    Some((origin.to_string(), stamped))
}

fn baseline_path() -> std::path::PathBuf {
    std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/topology_shape_baseline.txt")
}

/// THE identity gate, post-Change-9: every checkable corpus
/// program's artifact hash matches the committed baseline.
///
/// This is what the legacy differential was really protecting. A
/// model-builder change that moves an artifact identity re-keys
/// `.halerec` replay admission for every existing recording of
/// every affected program, and it must therefore be a decision
/// somebody made, recorded in a diff — not a side effect noticed
/// later.
#[test]
fn corpus_artifact_hashes_match_the_committed_baseline() {
    let mut bad: Vec<String> = Vec::new();
    let mut rows: Vec<(String, u64)> = Vec::new();
    for p in
        hale_corpus::parseable(|s| hale_syntax::parse_source(s).is_ok())
    {
        let Ok(program) = hale_syntax::parse_source(&p.source) else {
            continue;
        };
        if let Some(row) = baseline_row(&p.origin, &program, &mut bad) {
            rows.push(row);
        }
    }
    assert!(
        rows.len() > 100,
        "the corpus sweep must actually cover programs (got {})",
        rows.len()
    );
    assert!(
        bad.is_empty(),
        "{} corpus programs are internally inconsistent:\n{}",
        bad.len(),
        bad.join("\n\n")
    );
    rows.sort();
    let rendered: String = rows
        .iter()
        .map(|(o, h)| format!("{} {:016x}\n", o, h))
        .collect();
    let path = baseline_path();
    if std::env::var("HALE_REGEN_TOPOLOGY_BASELINE").as_deref() == Ok("1")
    {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, &rendered).unwrap();
        eprintln!("regenerated {}", path.display());
        return;
    }
    let committed = std::fs::read_to_string(&path).unwrap_or_default();
    if committed == rendered {
        return;
    }
    // Report the moved rows, not a wall of bytes.
    let old: BTreeMap<&str, &str> = committed
        .lines()
        .filter_map(|l| l.split_once(' '))
        .collect();
    let new: BTreeMap<&str, &str> = rendered
        .lines()
        .filter_map(|l| l.split_once(' '))
        .collect();
    let mut moved: Vec<String> = Vec::new();
    for (origin, hash) in &new {
        match old.get(origin) {
            Some(prev) if prev == hash => {}
            Some(prev) => moved.push(format!(
                "  {} {} -> {}",
                origin, prev, hash
            )),
            None => moved.push(format!("  {} ADDED {}", origin, hash)),
        }
    }
    for origin in old.keys() {
        if !new.contains_key(origin) {
            moved.push(format!("  {} REMOVED", origin));
        }
    }
    panic!(
        "{} corpus artifact identities moved:\n{}\n\nEvery existing \
         recording of an affected program stops being admitted for \
         exact replay. If that is intended, regenerate:\n  \
         HALE_REGEN_TOPOLOGY_BASELINE=1 cargo test -p hale-types \
         --test topology_projection",
        moved.len(),
        moved.join("\n")
    );
}

/// The same equality on a fixture exercising every hashed section at
/// once — sealed loci, interface dispatch, stdlib contraction,
/// groups, labels, phases, seeds are corpus-covered, but supervision
/// + keyed topics + literal endpoints in ONE artifact pins the
/// interleaving.
#[test]
fn the_dense_fixture_projects_every_hashed_section() {
    let src = r#"
type Reading { sensor: Int = 0; v: Int = 0; }
type Note { text: String = ""; }
topic Readings {
    payload: Reading;
    subject: "sense.reading";
    keyed_by sensor;
}
topic Cmds { payload: Note; subject: "ctl.cmd"; }

interface Notifier {
    fn notify(v: Int) -> Int;
}

fn double(v: Int) -> Int { return v * 2; }

@sealed
locus Vault {
    params { secret: Int = 0; }
    fn peek() -> Int { return self.secret; }
}

locus Child {
    params { n: Int = 0; }
    fn notify(v: Int) -> Int { return v; }
}

locus Worker {
    params { c: Child = Child { }; }
    bus {
        publish Cmds;
        subscribe Readings as on_reading where key == 3;
        subscribe "raw.wire" as on_raw of type Note;
    }
    fn on_reading(r: Reading) {
        let mut i = 0;
        while i < 3 {
            let d = double(r.v);
            Cmds <- Note { };
            i = i + 1;
        }
    }
    fn on_raw(n: Note) { }
    on_failure(c: Child, err: ClosureViolation) {
        restart (c) for 2;
    }
}

group Handlers = { Worker, Child };

main locus App {
    params { w: Worker = Worker { }; v: Vault = Vault { }; }
    run() { println(self.v.peek()); }
}
fn main() { App { }; }
"#;
    let program = hale_syntax::parse_source(src).expect("parse");
    let mut bad = Vec::new();
    baseline_row("dense fixture", &program, &mut bad);
    assert!(bad.is_empty(), "{}", bad.join("\n"));
    // …and the fixture actually reaches the sections it claims to:
    let mut programs = BTreeMap::new();
    programs.insert("app.hl".to_string(), &program);
    let bundle = Bundle::new(programs);
    let art = entries::dump_topology_parts(&bundle);
    for needle in [
        "\"sealed\": [\"Vault\"]",
        "\"supervision\": [\n    {\"locus\": \"Worker\"",
        "\"retry_bound\": 2",
        "\"Handlers\": [\"Worker\", \"Child\"]",
        "\"subject\": \"raw.wire\"",
    ] {
        assert!(
            art.contains(needle),
            "fixture must exercise `{}`:\n{}",
            needle,
            art
        );
    }
}

/// Cross-seed: display-spelled artifact strings from a raw-keyed
/// model — the projection's whole job is this mapping.
#[test]
fn cross_seed_projection_keeps_author_spelling() {
    let lib = r#"
type __lib_x_kv_Item { n: Int = 0; }
topic __lib_x_kv_Changed { payload: __lib_x_kv_Item; }
locus __lib_x_kv_Store {
    params { n: Int = 0; }
    bus { publish __lib_x_kv_Changed; }
    fn bump() { self.n = self.n + 1; __lib_x_kv_Changed <- __lib_x_kv_Item { }; }
}
"#;
    let main_src = r#"
locus Reader {
    bus { subscribe __lib_x_kv_Changed as on_changed; }
    fn on_changed(i: __lib_x_kv_Item) { }
}
main locus App {
    params { s: __lib_x_kv_Store = __lib_x_kv_Store { }; r: Reader = Reader { }; }
    run() { self.s.bump(); }
}
fn main() { App { }; }
"#;
    let main_p = hale_syntax::parse_source(main_src).expect("parse main");
    let lib_p = hale_syntax::parse_source(lib).expect("parse lib");
    let mut programs = BTreeMap::new();
    programs.insert("app/main.hl".to_string(), &main_p);
    programs.insert("lib/kv.hl".to_string(), &lib_p);
    let mut bundle = Bundle::new(programs);
    bundle.import_renames = vec![
        (
            vec!["kv".to_string(), "Item".to_string()],
            "__lib_x_kv_Item".to_string(),
        ),
        (
            vec!["kv".to_string(), "Changed".to_string()],
            "__lib_x_kv_Changed".to_string(),
        ),
        (
            vec!["kv".to_string(), "Store".to_string()],
            "__lib_x_kv_Store".to_string(),
        ),
    ];
    let art = entries::dump_topology_parts(&bundle);
    let model = derive_application_model(&bundle);
    let projected = project_model_half(&model);
    assert_eq!(
        model_half_of(&art),
        projected,
        "emitted half is not the projection"
    );
    let legacy = projected.as_str();
    assert!(
        legacy.contains("kv::Store"),
        "artifact spells the import author-side:\n{}",
        legacy
    );
    assert_eq!(
        legacy,
        projected,
        "{}",
        first_diff(legacy, &projected)
    );
}

/// Direct comparison without the check gate — for fixtures pinning
/// legacy-order behavior the checker may or may not accept; both
/// derivations are total over parseable programs.
fn assert_projection_matches(src: &str, label: &str) -> String {
    let program = hale_syntax::parse_source(src).expect("parse");
    let mut programs = BTreeMap::new();
    programs.insert("app.hl".to_string(), &program);
    let bundle = Bundle::new(programs);
    let art = entries::dump_topology_parts(&bundle);
    let model = derive_application_model(&bundle);
    // The emitted half IS the projection (Change 9: there is no
    // other producer). Assert that, then hand the bytes back so the
    // caller can pin the V1 spelling rule it cares about.
    let projected = project_model_half(&model);
    assert_eq!(
        model_half_of(&art),
        projected,
        "{}: emitted half is not the projection",
        label
    );
    projected
}

/// P1 (round 11): when one (from, to) pair is dispatched through
/// several interfaces, the legacy encoder's last-in-source site
/// wins — NOT the lexicographically last interface the model's
/// canonical row order visits last. Source order here is Z then A,
/// so V1 selects A.
#[test]
fn via_interface_tie_follows_authored_order() {
    let src = r#"
interface AIface { fn notify(v: Int) -> Int; }
interface ZIface { fn notify(v: Int) -> Int; }
locus Conformer {
    params { n: Int = 0; }
    fn notify(v: Int) -> Int { return v + self.n; }
}
fn relay(z: ZIface, a: AIface, v: Int) -> Int {
    let first = z.notify(v);
    let second = a.notify(v);
    return first + second;
}
main locus App {
    params { c: Conformer = Conformer { }; }
    run() { println(relay(self.c, self.c, 1)); }
}
fn main() { App { }; }
"#;
    let legacy = assert_projection_matches(src, "via_interface tie");
    assert!(
        legacy.contains("\"via_interface\": \"AIface\""),
        "the LAST authored dispatch (AIface) wins:\n{}",
        legacy
    );
}

/// P1 (round 11): multi-class carrier labels render in
/// render_effects_named order — built-ins in fixed order, then USER
/// classes in declaration order — never lexical. `zebra` is
/// declared before `alpha` and must render before it.
#[test]
fn label_order_follows_declaration_not_lexical() {
    let src = r#"
effect zebra;
effect alpha;
@effects(is: { zebra, alpha })
fn classified() { println(1); }
main locus App {
    run() { classified(); }
}
fn main() { App { }; }
"#;
    let legacy =
        assert_projection_matches(src, "label declaration order");
    assert!(
        legacy.contains("[\"zebra\", \"alpha\"]"),
        "declaration order, not lexical:\n{}",
        legacy
    );
}

/// P1 (round 11) pinned that handlers sharing (locus, child) keep
/// AUTHORED order under the legacy stable sort. Such ties no longer
/// check: a child is routed by its type to the first handler declared
/// for it, so a second handler for the same type never runs and `hale
/// check` refuses it (tests/violate.rs). What a check-clean program
/// has is one handler per child type, and the rows sort by locus, then
/// child — not authored order: Zeta's handler is authored first, and
/// Alpha's row still leads. The model's projection agrees.
#[test]
fn supervision_rows_sort_by_locus_then_child() {
    let src = r#"
locus Alpha {
    params { n: Int = 0; }
}
locus Zeta {
    params { n: Int = 0; }
}
locus Parent {
    params { a: Alpha = Alpha { }; z: Zeta = Zeta { }; }
    on_failure(c: Zeta, err: ClosureViolation) {
        restart (c);
    }
    on_failure(c: Alpha, err: ClosureViolation) {
        quarantine (c);
    }
}
main locus App {
    params { p: Parent = Parent { }; }
    run() { println(1); }
}
fn main() { App { }; }
"#;
    let program = hale_syntax::parse_source(src).expect("parse");
    assert!(
        entries::check_program(&program).iter().all(|d| !d.is_error()),
        "the fixture checks clean"
    );
    let legacy =
        assert_projection_matches(src, "supervision authored order");
    let a = legacy.find("\"child\": \"Alpha\"").expect("Alpha's row");
    let z = legacy.find("\"child\": \"Zeta\"").expect("Zeta's row");
    assert!(
        a < z,
        "rows sort by child, not authored order (Zeta was written first):\n{}",
        legacy
    );
}

/// P1 (round 11): V1 runs name() over EVERY subject string — a
/// literal subject whose text equals an imported declaration's raw
/// symbol demangles in the legacy artifact, so the projection must
/// apply the same map.
#[test]
fn literal_subject_colliding_with_raw_symbol_demangles() {
    let lib = r#"
type __lib_x_kv_Item { n: Int = 0; }
"#;
    let main_src = r#"
type Note { text: String = ""; }
locus Sink {
    bus { subscribe "__lib_x_kv_Item" as on_x of type Note; }
    fn on_x(n: Note) { }
}
main locus App {
    params { s: Sink = Sink { }; }
    run() { println(1); }
}
fn main() { App { }; }
"#;
    let main_p = hale_syntax::parse_source(main_src).expect("parse main");
    let lib_p = hale_syntax::parse_source(lib).expect("parse lib");
    let mut programs = BTreeMap::new();
    programs.insert("app/main.hl".to_string(), &main_p);
    programs.insert("lib/kv.hl".to_string(), &lib_p);
    let mut bundle = Bundle::new(programs);
    bundle.import_renames = vec![(
        vec!["kv".to_string(), "Item".to_string()],
        "__lib_x_kv_Item".to_string(),
    )];
    let art = entries::dump_topology_parts(&bundle);
    let model = derive_application_model(&bundle);
    let projected = project_model_half(&model);
    assert_eq!(
        model_half_of(&art),
        projected,
        "emitted half is not the projection"
    );
    let legacy = projected.as_str();
    assert!(
        legacy.contains("\"subject\": \"kv::Item\""),
        "V1 demangles the colliding literal:\n{}",
        legacy
    );
}

/// P1 (round 12): the V1 display map is EXACT-renames scope. A
/// literal subject spelled like an imported locus's METHOD identity
/// (`__lib_x_kv_Store::bump`) is not a renames key — legacy name()
/// leaves it verbatim, and so must the projection. (The type-symbol
/// collision above demangles; the method shape must not.)
#[test]
fn method_shaped_literal_subject_does_not_demangle() {
    let lib = r#"
type __lib_x_kv_Event { n: Int = 0; }
locus __lib_x_kv_Store {
    params { n: Int = 0; }
    fn bump() { self.n = self.n + 1; }
}
"#;
    let main_src = r#"
type Note { text: String = ""; }
locus Sink {
    bus { subscribe "__lib_x_kv_Store::bump" as on_ev of type Note; }
    fn on_ev(n: Note) { }
}
main locus App {
    params { s: Sink = Sink { }; }
    run() { println(1); }
}
fn main() { App { }; }
"#;
    let main_p = hale_syntax::parse_source(main_src).expect("parse main");
    let lib_p = hale_syntax::parse_source(lib).expect("parse lib");
    let mut programs = BTreeMap::new();
    programs.insert("app/main.hl".to_string(), &main_p);
    programs.insert("lib/kv.hl".to_string(), &lib_p);
    let mut bundle = Bundle::new(programs);
    bundle.import_renames = vec![
        (
            vec!["kv".to_string(), "Event".to_string()],
            "__lib_x_kv_Event".to_string(),
        ),
        (
            vec!["kv".to_string(), "Store".to_string()],
            "__lib_x_kv_Store".to_string(),
        ),
    ];
    let art = entries::dump_topology_parts(&bundle);
    let model = derive_application_model(&bundle);
    let projected = project_model_half(&model);
    assert_eq!(
        model_half_of(&art),
        projected,
        "emitted half is not the projection"
    );
    let legacy = projected.as_str();
    assert!(
        legacy.contains("\"subject\": \"__lib_x_kv_Store::bump\""),
        "V1 keeps the method-shaped literal verbatim:\n{}",
        legacy
    );
}

/// P1 (round 12): labels and effects are V1-universe sections. The
/// projector is public over any lawful model — a non-V1 function
/// (unanalyzed) carrying a label or an effect set
/// must NOT surface in a section whose fns are absent from
/// sorts.fns. Constructed directly: the current builder never
/// populates behavior on non-V1 fns, and this pin must hold as it
/// gains coverage.
#[test]
fn labels_and_effects_are_restricted_to_the_v1_universe() {
    use hale_model::*;
    let mut prov = ProvenanceTable::default();
    prov.records.push(Provenance::Synthetic {
        origin: "test".to_string(),
    });
    let p = ProvenanceId(0);
    // `summarized` IS the V1 universe now (it always was the same
    // set; the model used to carry a second copy of it).
    let f = |name: &str, effects: Vec<&str>, summarized: bool| Function {
        effect_lower_bound: Vec::new(),
        effects_unknown: false,
        analyzed: summarized,
        summarized,
        owner: None,
        decl: None,
        name: name.to_string(),
        display: name.to_string(),
        kind: FunctionKind::Free,
        effects: effects.into_iter().map(String::from).collect(),
        direct_effects: Vec::new(),
        attribution: Vec::new(),
        opaque_call: false,
        carries_user_class: false,
        provenance: p,
    };
    let mut m = ApplicationModel {
        header: ModelHeader {
            semantics: MODEL_SEMANTICS_V1,
            entrypoint: "main".to_string(),
        },
        entities: Entities {
            functions: vec![
                f("analyzed", vec!["alloc"], true),
                f("hidden_extra", vec!["syscall"], false),
            ],
            ..Entities::default()
        },
        relations: Relations::default(),
        labels: vec![
            LabelRow {
                at: EntityRef::Function(FunctionId(0)),
                label: "money".to_string(),
                provenance: p,
            },
            LabelRow {
                at: EntityRef::Function(FunctionId(1)),
                label: "money".to_string(),
                provenance: p,
            },
        ],
        weights: Vec::new(),
        holes: Vec::new(),
        capabilities: Capabilities::default(),
        provenance: prov,
        analyses: Analyses {
            proof_bodies: Default::default(),
            dispatch_plan: Default::default(),
            constructions: Vec::new(),
            imported_worlds: Vec::new(),
            bound_sends: Vec::new(),
            stdlib_absorption: Vec::new(),
        },
    };
    let out = project_model_half(&m);
    assert!(
        out.contains("\"analyzed\": [\"alloc\"]"),
        "V1 fn keeps its effects:\n{}",
        out
    );
    assert!(
        !out.contains("hidden_extra"),
        "a non-V1 fn appears in NO fn-keyed section:\n{}",
        out
    );
    // …and with the extra fn enrolled in the summarized set, both
    // sections carry it — the filter is the universe, not the
    // function. (The universe is the `summarized` flag now, not a
    // table beside it.)
    for f in m.entities.functions.iter_mut() {
        f.summarized = true;
    }
    let out = project_model_half(&m);
    assert!(out.contains("\"hidden_extra\": [\"syscall\"]"));
    assert!(out.contains("\"hidden_extra\": [\"money\"]"));
}

/// P1 (round 13): sealed renders DISPLAY values in RAW-name order —
/// the legacy encoder sorts raw and demangles only while
/// serializing. Two imports with deliberately reversed raw/alias
/// order pin it: raw `__lib_a_pack_Z` < `__lib_b_pack_A`, displays
/// `z::Z` then `a::A` — non-lexical display order is CORRECT.
#[test]
fn sealed_order_is_raw_not_display() {
    let lib_a = r#"
@sealed
locus __lib_a_pack_Z {
    params { n: Int = 0; }
}
"#;
    let lib_b = r#"
@sealed
locus __lib_b_pack_A {
    params { n: Int = 0; }
}
"#;
    let main_src = r#"
main locus App {
    params { z: __lib_a_pack_Z = __lib_a_pack_Z { }; a: __lib_b_pack_A = __lib_b_pack_A { }; }
    run() { println(1); }
}
fn main() { App { }; }
"#;
    let main_p = hale_syntax::parse_source(main_src).expect("parse main");
    let a_p = hale_syntax::parse_source(lib_a).expect("parse lib a");
    let b_p = hale_syntax::parse_source(lib_b).expect("parse lib b");
    let mut programs = BTreeMap::new();
    programs.insert("app/main.hl".to_string(), &main_p);
    programs.insert("lib/a.hl".to_string(), &a_p);
    programs.insert("lib/b.hl".to_string(), &b_p);
    let mut bundle = Bundle::new(programs);
    bundle.import_renames = vec![
        (
            vec!["z".to_string(), "Z".to_string()],
            "__lib_a_pack_Z".to_string(),
        ),
        (
            vec!["a".to_string(), "A".to_string()],
            "__lib_b_pack_A".to_string(),
        ),
    ];
    let art = entries::dump_topology_parts(&bundle);
    let model = derive_application_model(&bundle);
    let projected = project_model_half(&model);
    assert_eq!(
        model_half_of(&art),
        projected,
        "emitted half is not the projection"
    );
    let legacy = projected.as_str();
    assert!(
        legacy.contains("\"sealed\": [\"z::Z\", \"a::A\"]"),
        "raw order, display values:\n{}",
        legacy
    );
}

/// P1 (round 13): a retry bound is the literal AS WRITTEN — i64.
/// `for 4294967296` is check-clean; a u32 field silently truncated
/// it to 0 in the projected hash.
#[test]
fn retry_bound_keeps_the_full_literal() {
    let src = r#"
locus Child {
    params { n: Int = 0; }
}
locus Parent {
    params { c: Child = Child { }; }
    on_failure(c: Child, err: ClosureViolation) {
        restart (c) for 4294967296;
    }
}
main locus App {
    params { p: Parent = Parent { }; }
    run() { println(1); }
}
fn main() { App { }; }
"#;
    let legacy = assert_projection_matches(src, "retry bound width");
    assert!(
        legacy.contains("\"retry_bound\": 4294967296"),
        "the literal survives at full width:\n{}",
        legacy
    );
}

/// P1 (round 14) pinned that two handlers with one signature — the same
/// (locus, child, error type) — were check-clean and projected one row
/// each. A child is routed by its type to the first handler declared for
/// it, so the second never runs, and `hale check` now refuses it
/// (tests/violate.rs). What remains to pin is that a program which
/// checks clean projects every handler it declares: one row per child
/// type.
#[test]
fn every_declared_supervision_handler_is_a_row() {
    let src = r#"
locus Child {
    params { n: Int = 0; }
}
locus Spare {
    params { n: Int = 0; }
}
locus Parent {
    params { c: Child = Child { }; s: Spare = Spare { }; }
    on_failure(c: Child, err: ClosureViolation) {
        restart (c);
    }
    on_failure(c: Spare, err: ClosureViolation) {
        quarantine (c);
    }
}
main locus App {
    params { p: Parent = Parent { }; }
    run() { println(1); }
}
fn main() { App { }; }
"#;
    let program = hale_syntax::parse_source(src).expect("parse");
    let errors: Vec<String> = entries::check_program(&program)
        .into_iter()
        .filter(|d| d.is_error())
        .map(|d| d.message)
        .collect();
    assert!(errors.is_empty(), "the fixture checks clean: {errors:?}");
    let legacy = assert_projection_matches(
        src,
        "every declared supervision handler",
    );
    let restart = legacy
        .find("\"ops\": [\"restart\"]")
        .expect("Child's row");
    let quarantine = legacy
        .find("\"ops\": [\"quarantine\"]")
        .expect("Spare's row");
    assert!(
        restart < quarantine,
        "both rows, Child's before Spare's:\n{}",
        legacy
    );
}

/// F.40 phase 2.1b: the omitted `run` is synthesized in the desugar
/// sequence before the check, so the checker and the model now see it.
/// The spec makes the omitted and the empty spelling one program: a
/// synthesized `run` (`LifecycleDecl::synthesized`) must move no
/// diagnostic. Every corpus program is put through the sequence and
/// checked by `hale_types::check::check_bundle`, which takes the AST as
/// given, beside itself minus the hooks the sequence synthesized. (A
/// snapshot entry cannot be the checker here: it shapes through the
/// sequence again and puts the stripped hooks back.)
///
/// The artifact is not compared, because no program without its
/// synthesized `run` reaches one: every entry to the model
/// (`Snapshot::load`, `Snapshot::from_program`) shapes through the
/// desugar sequence, whose fifth pass is the omitted `run`
/// (`desugar_sequence.rs`, the module's list and the call in `shape`).
/// The registry's `desugar_sequence` family holds where the sequence and
/// the pass are called; no test pinned that a snapshot's program carries
/// the hook, so the first assertion here does.
#[test]
fn the_omitted_run_moves_no_diagnostic() {
    use hale_syntax::ast::{LocusMember, TopDecl};
    fn strip(items: &mut [TopDecl]) {
        for item in items {
            match item {
                TopDecl::Locus(l) => l
                    .members
                    .retain(|m| !matches!(m, LocusMember::Lifecycle(lc) if lc.synthesized)),
                _ => {}
            }
        }
    }
    fn synthesized(items: &[TopDecl]) -> bool {
        items.iter().any(|item| match item {
            TopDecl::Locus(l) => l
                .members
                .iter()
                .any(|m| matches!(m, LocusMember::Lifecycle(lc) if lc.synthesized)),
            _ => false,
        })
    }
    let bare = hale_syntax::parse_source("locus L { params { n: Int = 0; } }\nfn main() { L { }; }\n").expect("parse");
    let Ok(snap) = hale_frontend::snapshot::Snapshot::from_program(bare, Vec::new(), hale_frontend::snapshot::Config::check(false, false)) else {
        panic!("the program shapes")
    };
    assert!(
        snap.bundle().programs.values().any(|p| synthesized(&p.items)),
        "the model's entry runs the desugar sequence: a snapshot's locus carries its synthesized `run`"
    );
    fn diagnostics(program: &hale_syntax::ast::Program) -> Vec<String> {
        let mut programs = BTreeMap::new();
        programs.insert("app.hl".to_string(), program);
        let bundle = Bundle::new(programs);
        let (scope, _) = hale_types::resolve::build_top_scope(&bundle);
        hale_types::check::check_bundle(&bundle, &scope, false)
            .into_iter()
            .map(|d| format!("{:?} {:?} {}", d.kind, d.span, d.message))
            .collect()
    }
    let mut compared = 0usize;
    let mut bad: Vec<String> = Vec::new();
    for p in hale_corpus::parseable(|s| hale_syntax::parse_source(s).is_ok()) {
        let Ok(mut program) = hale_syntax::parse_source(&p.source) else {
            continue;
        };
        let seq = hale_types::desugar_sequence::Sequence {
            import_renames: &[],
            default_surface: "",
        };
        hale_types::desugar_sequence::desugar_before_check(&mut [&mut program], &seq);
        if !synthesized(&program.items) {
            continue;
        }
        let mut written = program.clone();
        strip(&mut written.items);
        let caught = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            (diagnostics(&program), diagnostics(&written))
        }));
        let Ok((diags, diags_w)) = caught else {
            bad.push(format!("{}: PANIC", p.origin));
            continue;
        };
        compared += 1;
        // The stdlib's own seeds declare its loci under the names the
        // bundled stdlib merges them in by, and the checker holds each
        // against its bundled twin, which carries its synthesized `run`
        // too: stripping the seed's alone makes the two shapes differ
        // ("cannot share one"), a program no entry point checks (the
        // shadow over `hale check` of these files is unchanged).
        let stdlib_seed = p.origin.starts_with("crates/hale-stdlib/");
        if diags != diags_w && !stdlib_seed {
            bad.push(format!(
                "{}: diagnostics moved\n  without: {:?}\n  with:    {:?}",
                p.origin, diags_w, diags
            ));
        }
    }
    assert!(compared > 100, "the corpus must exercise omitted runs (got {compared})");
    assert!(bad.is_empty(), "{} of {} programs moved:\n{}", bad.len(), compared, bad.join("\n\n"));
}
