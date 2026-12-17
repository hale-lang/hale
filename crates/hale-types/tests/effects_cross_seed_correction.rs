//! A classified correction, pinned (F.40 phase 3, E1 3 of 6).
//!
//! The effects manifest (`--dump-effects-manifest`,
//! `--check-effects-manifest`) and replay's live-effects gate used to
//! build their own summary with `summarize_with_stdlib`, which ignores
//! the bundle's import renames. A call into an imported seed was an
//! unresolved edge the walk did not follow, so a fn's row reported
//! only what its own seed did: a fail-open, the manifest
//! under-reporting what a seed does through the seeds it imports
//! (`GovernanceCli::review_profile` reported `{alloc}` where it
//! performs syscalls, blocking, time, entropy, environment and secret
//! use through imported code). Both now read the snapshot's effect
//! rows, whose walk resolves cross-seed calls through the renames.
//!
//! The per-seed tests pin, for each of the five DNA seeds the
//! correction touches, every manifest row it changed or added, with
//! its classes as the rows now report them, and the row counts before
//! and after: the renames-blind rows are the same producer over the
//! same bundle with its renames cleared, which is what the old summary
//! saw. `no_other_seed_changes` checks the other DNA seeds' manifests
//! are untouched. `the_replay_gate_refuses_what_it_refused` pins that
//! the correction moves no replay refusal: the classes the live-effects
//! gate refuses on (`syscall`, `ffi`, `unclassified`) are the same,
//! seed by seed, with the renames as without them.
//!
//! GH #2032 made every `std::io::fs` call that reaches the file system
//! `block`. A seed's own file calls now give the renames-blind rows
//! `block` too, so rows whose only imported difference was `block`
//! left the `api`, `host`, `operations` and `organization_runtime`
//! pins, and rows whose own file call is `block` now read `block` in
//! the lists that stay.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use hale_frontend::frontend::LoadMode;
use hale_frontend::snapshot::{Config, Snapshot};
use hale_frontend::source::Disk;
use hale_types::effect_rows::{derive_effect_rows, EffectRows};

fn dna() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../dna").canonicalize().unwrap()
}

/// The DNA seeds: every directory of `dna/` holding a `.hl` file, but
/// the test files.
fn seeds() -> Vec<String> {
    let mut out: Vec<String> = std::fs::read_dir(dna())
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.is_dir() && !p.ends_with("tests"))
        .filter(|p| hale_corpus::holds_hl(p))
        .map(|p| p.file_name().unwrap().to_string_lossy().to_string())
        .collect();
    // the host's verb program, a seed inside the host's (GH #1490)
    out.push("host/verb".to_string());
    out.sort();
    out
}

/// Run `f` over the seed's snapshot, loaded as `hale check <dir>`
/// loads it, with its effect rows and the renames-blind rows beside
/// them. On a thread of its own: a whole DNA seed's walk is deep.
fn over_seed<T: Send>(seed: &str, f: impl FnOnce(&Snapshot, &EffectRows, &EffectRows) -> T + Send) -> T {
    let dir = dna().join(seed);
    std::thread::scope(|s| {
        std::thread::Builder::new()
            .stack_size(256 << 20)
            .spawn_scoped(s, move || {
                let Ok(snap) = Snapshot::load(&dir, LoadMode::WholeSeed, &Disk, Config::check(true, false)) else {
                    panic!("dna/{seed} does not load");
                };
                let Ok(rows) = snap.demand_effects() else { panic!("dna/{seed}: the effect rows are blocked") };
                let Ok(top) = snap.demand_scope() else { panic!("dna/{seed}: the scope is blocked") };
                let mut blind = snap.bundle();
                blind.import_renames.clear();
                let blind_summary = hale_types::alloc_summary::derive_alloc_summary(&blind);
                let blind_rows = derive_effect_rows(&blind, top, std::sync::Arc::new(blind_summary));
                f(&snap, rows, &blind_rows)
            })
            .unwrap()
            .join()
            .unwrap()
    })
}

/// The manifest's rows (the header line dropped).
fn manifest_rows(snap: &Snapshot, rows: &EffectRows) -> Vec<String> {
    hale_types::dump_effects_manifest(&snap.bundle(), rows)
        .lines()
        .filter(|l| !l.starts_with('#'))
        .map(str::to_string)
        .collect()
}

/// Per seed: (rows before, rows now, every row the correction changed
/// or added, as it reads now).
fn correction(seed: &str) -> (usize, usize, Vec<String>) {
    over_seed(seed, |snap, rows, blind| {
        let before = manifest_rows(snap, blind);
        let now = manifest_rows(snap, rows);
        let old: BTreeSet<&String> = before.iter().collect();
        let changed = now.iter().filter(|r| !old.contains(r)).cloned().collect();
        (before.len(), now.len(), changed)
    })
}

fn pinned(seed: &str, rows_before: usize, rows_now: usize, expected: &str) {
    let (before, now, changed) = correction(seed);
    let expected: Vec<&str> = expected.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
    assert_eq!(
        changed, expected,
        "dna/{seed}: the rows the cross-seed correction changes are pinned; a difference here is \
         a change to what the manifest reports, and is classified before the pin moves"
    );
    assert_eq!((before, now), (rows_before, rows_now), "dna/{seed}: the manifest's row counts");
}

/// The ten seeds pinned below are the only ones whose manifest the
/// correction changes.
#[test]
fn no_other_seed_changes() {
    let mut corrected = Vec::new();
    for seed in seeds() {
        let (_, _, changed) = correction(&seed);
        if !changed.is_empty() {
            corrected.push(seed);
        }
    }
    // GH #2238: `dna/organism` and `dna/reflexes` join: their `main`
    // builds an imported locus, which the renames-blind walk cannot name.
    assert_eq!(
        corrected,
        ["api", "core", "host", "host/verb", "operations", "organism", "organization_runtime", "organization_source", "reflexes", "ui"]
    );
}

/// The live-effects gate refuses on the same classes, seed by seed,
/// before and after the correction.
#[test]
fn the_replay_gate_refuses_what_it_refused() {
    let residue = |snap: &Snapshot, rows: &EffectRows| -> BTreeSet<String> {
        let bundle = snap.bundle();
        let programs: Vec<&hale_syntax::ast::Program> = bundle.programs.values().copied().collect();
        hale_types::effects::effect_manifest_with_inference(&programs, rows)
            .into_iter()
            .flat_map(|r| r.inferred)
            .filter(|c| c == "syscall" || c == "ffi" || c == "unclassified")
            .collect()
    };
    let mut refused = Vec::new();
    for seed in seeds() {
        let (now, before) = over_seed(&seed, |snap, rows, blind| (residue(snap, rows), residue(snap, blind)));
        // GH #2216: a call on a field of an imported seed's literal is
        // typed through the renames, so `unclassified` can leave a seed's
        // classes; the seed is refused, or not, as it was. GH #2228: so
        // can a call on a receiver only the check's typing names, which
        // is what leaves `host`'s and `host/verb`'s.
        assert!(now.is_subset(&before), "dna/{seed}: the correction added a refused class");
        assert_eq!(now.is_empty(), before.is_empty(), "dna/{seed}: the correction moved a replay refusal");
        refused.push(format!("{seed} {{{}}}", now.into_iter().collect::<Vec<_>>().join(",")));
    }
    assert_eq!(
        refused,
        [
            "api {syscall}",
            "core {syscall}",
            "host {syscall}",
            "host/verb {syscall}",
            "oidc {syscall}",
            "operations {syscall}",
            "organism {syscall}",
            "organization_runtime {syscall}",
            "organization_source {syscall}",
            "reflexes {syscall}",
            "ui {syscall}",
        ]
    );
}

/// api: 6 of 287 rows. Since the head serves a surface (R3) the
/// program-alone rows carry the surface's generated receiver methods
/// (`Commands::birth`, `::dissolve`, `::__rpc_call_1`, `::__rpc_ev`,
/// `::__rpc_hello_1`) and the rows adapter's `check`, plus `held_elsewhere`;
/// the own-rows projection closing `decl_index` up restored the six
/// generated ones the shifted index had dropped. The cross-seed rows are
/// unchanged. The row total fell from 361 (363) to 287 (289) when the
/// cutover (R4) removed the bus subscriptions from `dna/api`: the 13
/// command topics and the 8 Knowledge topics, each a handler method
/// with the fns only it reached, so the manifest lost 74 rows. None of
/// the six cross-seed rows listed is among them.
#[test]
fn api() {
    // GH #1530 step 3: the two exposures' eaters of `preview_batch`
    // (`__rpc_row_<n>_12`, generated per row of the served surface) call it,
    // so they carry what it does; every row's eater, decoder and encoder
    // is a manifest row of its own (56 more on each side).
    // The faces index row (`Commands::index`) shifts the served rows'
    // numbering by one (`__rpc_row_1_13`, `__rpc_row_2_13`) and adds 13 rows on
    // each side: the row's eater, decoder and encoder and the fns of
    // `record_index.hl`, none of them a row the correction changes.
    // GH #1554: two more rows on both sides, `{alloc}` from the stores
    // into a child locus's field from outside its methods (`self.reader.root
    // = self.root`), which lowering copies (GH #1561) and the survey now
    // sees through the checker's types.
    // Phase 4: the habitat's three reads (`Commands::allocations`, `::hosts`,
    // `::policy`) sort before `preview_batch`, so its eaters are row 16 now,
    // and add 26 rows on each side: each row's eater, decoder and encoder,
    // its admission and handler, and the fns of `habitat_rows.hl`, none of
    // them a row the correction changes. The nurseries' and saplings' four
    // rows (`add_nursery`, `nurseries`, `ratify_sapling`, `saplings`) add 31
    // more; `add_nursery` and `nurseries` sort before `preview_batch`, which
    // is row 18 now. The hosts' rows (`add_host` sorting before it) made it
    // row 19. The brief (`Commands::brief`, `habitat_brief.hl`) sorts before
    // it too, and the head serves the surface over a third transport
    // (`mcp::Rpc`), so each served row has a third eater (`__rpc_row_3_23`).
    // The json codec's encoders write through one string builder (a
    // record's text linear in its size), whose calls the survey reads as
    // pure: two encoders of records whose fields are all non-string
    // scalars did nothing else, and leave the manifest on both sides.
    // The probes of an allocation's address (`observe_row`, through the
    // core's `observe_address`) and of an organism's face
    // (`index_answers`) dial `dna::loopback_host()`, which reads
    // `HALE_DNA_LOOPBACK_HOST`: both gain `env` through the core, which
    // only the renames-aware walk sees.
    // The org read's habitat (`OrganizationHabitat` and the fns of
    // org_chart.hl that read it) adds five rows on each side, none of them a
    // row the correction changes.
    // The habitat's organizations list (organization_list.hl) adds nine
    // rows on each side; one of them, `fetch_organizations`, dials the
    // habitat through `dna::reach_host`, which reads
    // `HALE_DNA_LOOPBACK_HOST`, so it gains `env` through the core as the
    // probes above do, which only the renames-aware walk sees.
    // A grafted organism's revision on the index (`index_organisms`, read
    // from its latest `habitat.organism.upgraded` row) looks it up in a map
    // of the core's `LatestRow` with a `dna::LatestRow { }` default, which
    // the renames-blind walk cannot resolve: there the row is
    // `{unclassified}`, and so are `org_chart` and `record_index` that call
    // it, the members that serve them (`Commands::index`, `::org`, their
    // admissions and the eaters `__rpc_row_<n>_19` and `_25`). The rows as
    // the manifest reports them do not move; the correction is what
    // classifies them.
    // GH #1758: the core's `local_habitat_dir` reads the current habitat's
    // file and probes the habitats' directories, so the rows that reach it
    // only through the core (here `applies_dir` and `placed_body`) gain `syscall` and `block`, which only
    // the renames-aware walk sees.
    // GH #2216: a call on a literal of an imported seed's locus (`let a
    // = db::Args { }; a.add(…)`, `pq::PgConn { … }.open()`) types its
    // receiver through the renames, so the walk follows it; it used to
    // name nothing (a typed miss) or, through a field of it, fail closed
    // as `unclassified`. The rows that reach such a call read what it does.
    // GH #2238: a fn's inferred effects follow its locus literals into
    // what building them runs (hooks, params defaults, an owner's
    // `accept`). The renames-blind walk cannot name an imported locus a
    // literal builds, so the rows that build one (directly or through
    // what they call) read what its build does.
    // GH #2338: two more rows, `LocalKnowledge::read_on` and `ownership_on`
    // (a request that finds the held sessions in use dials its own)
    pinned(
        "api",
        898,
        902,
        "
        Api::definition_draft_handle  does={syscall,block,time,entropy,env,alloc,secret_use,stdio}
        Api::definitions_read  does={syscall,block,time,entropy,env,alloc,secret_use,stdio}
        Api::handle  does={syscall,block,time,entropy,env,alloc,secret_use,stdio}
        Api::review_candidate_read  does={syscall,block,time,entropy,env,alloc,secret_use,stdio}
        CommandAdmission::add_nursery  does={syscall,block,time,entropy,env,alloc,secret_use,stdio}
        CommandAdmission::brief  does={syscall,block,time,entropy,env,alloc,secret_use,stdio}
        CommandAdmission::index  does={syscall,block,time,entropy,env,alloc,secret_use,stdio}
        CommandAdmission::org  does={syscall,block,time,entropy,env,alloc,secret_use,stdio}
        CommandAdmission::place_allocation  does={syscall,block,time,entropy,env,alloc,secret_use,stdio}
        CommandAdmission::preview_batch  does={syscall,block,time,entropy,env,alloc,secret_use,stdio}
        CommandAdmission::probe_model  does={syscall,block,time,entropy,env,alloc,secret_use,stdio,external_model}
        CommandAdmission::ratify_sapling  does={syscall,block,time,entropy,env,alloc,secret_use,stdio}
        CommandAdmission::saplings  does={syscall,block,time,entropy,env,alloc,secret_use,stdio}
        Commands::__rpc_call_1  does={syscall,block,publish,time,entropy,env,alloc,secret_use,stdio,external_model}
        Commands::__rpc_call_2  does={syscall,block,publish,time,entropy,env,alloc,secret_use,stdio,external_model}
        Commands::__rpc_call_3  does={syscall,block,publish,time,entropy,env,alloc,secret_use,stdio,external_model}
        Commands::__rpc_row_1_13  does={syscall,block,time,entropy,env,alloc,secret_use,stdio}
        Commands::__rpc_row_1_2  does={syscall,block,time,entropy,env,alloc,secret_use,stdio}
        Commands::__rpc_row_1_27  does={syscall,block,time,entropy,env,alloc,secret_use,stdio}
        Commands::__rpc_row_1_35  does={syscall,block,time,entropy,env,alloc,secret_use,stdio}
        Commands::__rpc_row_1_37  does={syscall,block,time,entropy,env,alloc,secret_use,stdio}
        Commands::__rpc_row_1_43  does={syscall,block,time,entropy,env,alloc,secret_use,stdio}
        Commands::__rpc_row_1_45  does={syscall,block,time,entropy,env,alloc,secret_use,stdio,external_model}
        Commands::__rpc_row_1_49  does={syscall,block,time,entropy,env,alloc,secret_use,stdio}
        Commands::__rpc_row_1_60  does={syscall,block,time,entropy,env,alloc,secret_use,stdio}
        Commands::__rpc_row_2_13  does={syscall,block,time,entropy,env,alloc,secret_use,stdio}
        Commands::__rpc_row_2_2  does={syscall,block,time,entropy,env,alloc,secret_use,stdio}
        Commands::__rpc_row_2_27  does={syscall,block,time,entropy,env,alloc,secret_use,stdio}
        Commands::__rpc_row_2_35  does={syscall,block,time,entropy,env,alloc,secret_use,stdio}
        Commands::__rpc_row_2_37  does={syscall,block,time,entropy,env,alloc,secret_use,stdio}
        Commands::__rpc_row_2_43  does={syscall,block,time,entropy,env,alloc,secret_use,stdio}
        Commands::__rpc_row_2_45  does={syscall,block,time,entropy,env,alloc,secret_use,stdio,external_model}
        Commands::__rpc_row_2_49  does={syscall,block,time,entropy,env,alloc,secret_use,stdio}
        Commands::__rpc_row_2_60  does={syscall,block,time,entropy,env,alloc,secret_use,stdio}
        Commands::__rpc_row_3_13  does={syscall,block,time,entropy,env,alloc,secret_use,stdio}
        Commands::__rpc_row_3_2  does={syscall,block,time,entropy,env,alloc,secret_use,stdio}
        Commands::__rpc_row_3_27  does={syscall,block,time,entropy,env,alloc,secret_use,stdio}
        Commands::__rpc_row_3_35  does={syscall,block,time,entropy,env,alloc,secret_use,stdio}
        Commands::__rpc_row_3_37  does={syscall,block,time,entropy,env,alloc,secret_use,stdio}
        Commands::__rpc_row_3_43  does={syscall,block,time,entropy,env,alloc,secret_use,stdio}
        Commands::__rpc_row_3_45  does={syscall,block,time,entropy,env,alloc,secret_use,stdio,external_model}
        Commands::__rpc_row_3_49  does={syscall,block,time,entropy,env,alloc,secret_use,stdio}
        Commands::__rpc_row_3_60  does={syscall,block,time,entropy,env,alloc,secret_use,stdio}
        Commands::__rpc_seam_1  does={syscall,block,publish,time,entropy,env,alloc,secret_use,stdio,external_model}
        Commands::__rpc_seam_2  does={syscall,block,publish,time,entropy,env,alloc,secret_use,stdio,external_model}
        Commands::__rpc_seam_3  does={syscall,block,publish,time,entropy,env,alloc,secret_use,stdio,external_model}
        Commands::add_nursery  does={syscall,block,time,entropy,env,alloc,secret_use,stdio}
        Commands::brief  does={syscall,block,time,entropy,env,alloc,secret_use,stdio}
        Commands::index  does={syscall,block,time,entropy,env,alloc,secret_use,stdio}
        Commands::org  does={syscall,block,time,entropy,env,alloc,secret_use,stdio}
        Commands::place_allocation  does={syscall,block,time,entropy,env,alloc,secret_use,stdio}
        Commands::preview_batch  does={syscall,block,time,entropy,env,alloc,secret_use,stdio}
        Commands::probe_model  does={syscall,block,time,entropy,env,alloc,secret_use,stdio,external_model}
        Commands::ratify_sapling  does={syscall,block,time,entropy,env,alloc,secret_use,stdio}
        Commands::saplings  does={syscall,block,time,entropy,env,alloc,secret_use,stdio}
        ContextWire::read  does={syscall,block,time,entropy,env,alloc,secret_use,stdio}
        HeadBoard::define  does={syscall,block,time,entropy,env,alloc,secret_use,stdio}
        KeyBearer::principal  does={syscall,block,env,alloc}
        KeyedBearer::principal  does={syscall,block,time,env,alloc}
        KnowledgeWire::texts  does={alloc}
        LocalKnowledge::supported  does={env}
        LocalKnowledgeCommands::admit  does={syscall,block,time,entropy,env,alloc,secret_use,stdio}
        LocalKnowledgeCommands::lookup  does={syscall,block,time,entropy,env,alloc,secret_use,stdio}
        LocalKnowledgeCommands::submit  does={syscall,block,time,entropy,env,alloc,secret_use,stdio}
        Observer::observe  does={syscall,block,time,entropy,env,alloc,secret_use,stdio}
        OidcBearer::principal  does={syscall,block,time,env,alloc}
        SourceReader::read  does={syscall,block,time,entropy,env,alloc,secret_use,stdio}
        TaskWire::row  does={syscall,block,time,entropy,env,alloc,secret_use,stdio}
        WorkflowRead::attempt_json  does={syscall,block,time,entropy,env,alloc,secret_use,stdio}
        WorkflowRead::row  does={syscall,block,time,entropy,env,alloc,secret_use,stdio}
        WorkflowRead::usage  does={syscall,block,time,entropy,env,alloc,secret_use,stdio}
        allocation_links  does={syscall,block,time,entropy,env,alloc,secret_use,stdio}
        allocation_of_row  does={syscall,block,env,alloc}
        applied_at  does={syscall,block,env,alloc}
        applies_dir  does={syscall,block,env,alloc}
        board_write  does={syscall,block,time,entropy,env,alloc,secret_use,stdio}
        chart_states  does={syscall,block,time,entropy,env,alloc,secret_use,stdio}
        fetch_organizations  does={syscall,block,time,env,alloc}
        habitat_alerts  does={syscall,block,env,alloc}
        habitat_allocate_forge  does={syscall,block,env,alloc}
        habitat_apply_log  does={syscall,block,env,alloc}
        habitat_brief  does={syscall,block,time,entropy,env,alloc,secret_use,stdio}
        habitat_graft_log  does={syscall,block,env,alloc}
        habitat_host_plan_remove  does={syscall,block,time,entropy,env,alloc,secret_use,stdio}
        habitat_journal  does={syscall,block,time,entropy,env,alloc,secret_use,stdio}
        habitat_journal_by  does={syscall,block,time,entropy,env,alloc,secret_use,stdio}
        habitat_nursery_add  does={syscall,block,time,entropy,env,alloc,secret_use,stdio}
        habitat_organism_plan_remove  does={syscall,block,time,entropy,env,alloc,secret_use,stdio}
        habitat_organism_remove  does={syscall,block,time,entropy,env,alloc,secret_use,stdio}
        habitat_place  does={syscall,block,time,entropy,env,alloc,secret_use,stdio}
        habitat_probe_model  does={syscall,block,time,entropy,env,alloc,secret_use,stdio,external_model}
        habitat_sapling_ratify  does={syscall,block,time,entropy,env,alloc,secret_use,stdio}
        habitat_saplings  does={syscall,block,time,entropy,env,alloc,secret_use,stdio}
        hand_in_target  does={syscall,block,time,entropy,env,alloc,secret_use,stdio}
        host_removal_refusal  does={syscall,block,time,entropy,env,alloc,secret_use,stdio}
        index_answers  does={syscall,block,env}
        index_organisms  does={syscall,block,time,entropy,env,alloc,secret_use,stdio}
        local_person  does={syscall,block,time,entropy,env,alloc,secret_use,stdio}
        local_ui  does={syscall,block,alloc}
        main  does={syscall,block,publish,time,entropy,env,alloc,secret_use,stdio}
        observe_row  does={syscall,block,time,entropy,env,alloc,secret_use,stdio}
        oidc_ui  does={syscall,block,time,env,alloc,stdio}
        org_chart  does={syscall,block,time,entropy,env,alloc,secret_use,stdio}
        organism_face_by_key  does={syscall,block,time,entropy,env,alloc,secret_use,stdio}
        organism_root_of  does={syscall,block,env,alloc}
        organism_to_remove  does={syscall,block,time,entropy,env,alloc,secret_use,stdio}
        placed_body  does={syscall,block,env,alloc}
        placement_host  does={syscall,block,time,entropy,env,alloc,secret_use,stdio}
        placement_refusal  does={syscall,block,time,entropy,env,alloc,secret_use,stdio}
        placement_targets_dir  does={syscall,block,env,alloc}
        record_index  does={syscall,block,time,entropy,env,alloc,secret_use,stdio}
        seat_holds  does={alloc}
        seat_works  does={alloc}
        serve  does={syscall,block,publish,time,entropy,env,alloc,secret_use,stdio}
        serve_with_commands  does={syscall,block,publish,time,entropy,env,alloc,secret_use,stdio}
        serve_with_people  does={syscall,block,publish,time,entropy,env,alloc,secret_use,stdio}
        serve_with_source_commands  does={syscall,block,publish,time,entropy,env,alloc,secret_use,stdio}
        serve_with_source_evidence  does={syscall,block,publish,time,entropy,env,alloc,secret_use,stdio}
        serve_with_source_runtime  does={syscall,block,publish,time,entropy,env,alloc,secret_use,stdio}
        solo_claim  does={syscall,block,time,entropy,env,alloc,secret_use,stdio}
        solo_done  does={syscall,block,time,entropy,env,alloc,secret_use,stdio}
        solo_hand  does={syscall,block,time,entropy,env,alloc,secret_use,stdio}
        solo_hand_row  does={syscall,block,time,entropy,env,alloc,secret_use,stdio}
        solo_note  does={syscall,block,time,entropy,env,alloc,secret_use,stdio}
        solo_read  does={syscall,block,time,entropy,env,alloc,secret_use,stdio}
        solo_take  does={syscall,block,time,entropy,env,alloc,secret_use,stdio}
        solo_write  does={syscall,block,time,entropy,env,alloc,secret_use,stdio}
        task_rows  does={syscall,block,time,entropy,env,alloc,secret_use,stdio}
        ",
    );
}

/// core: the migration's rows, which open their connection on a literal
/// of the Postgres driver's locus (GH #2216).
#[test]
fn core() {
    // GH #2216: a call on a literal of an imported seed's locus (`let a
    // = db::Args { }; a.add(…)`, `pq::PgConn { … }.open()`) types its
    // receiver through the renames, so the walk follows it; it used to
    // name nothing (a typed miss) or, through a field of it, fail closed
    // as `unclassified`. The rows that reach such a call read what it does.
    // GH #2338: one more row, `RecordRoles::scan_now` (the scan, under a
    // guard a concurrent request waits on)
    pinned(
        "core",
        2123,
        2123,
        "
        migrate  does={syscall,block,time,entropy,env,alloc,secret_use,stdio}
        migrate_for  does={syscall,block,time,entropy,env,alloc,secret_use,stdio}
        migrated  does={syscall,block,time,entropy,env,alloc,secret_use,stdio}
        migrated_head  does={syscall,block,time,entropy,env,alloc,secret_use,stdio}
        migrated_owner  does={syscall,block,time,entropy,env,alloc,secret_use,stdio}
        ",
    );
}

/// host/verb, the host's verb program (GH #1490): its one row, `main`,
/// whose every verb is an imported call.
#[test]
fn host_verb() {
    // GH #2216: a call on a literal of an imported seed's locus (`let a
    // = db::Args { }; a.add(…)`, `pq::PgConn { … }.open()`) types its
    // receiver through the renames, so the walk follows it; it used to
    // name nothing (a typed miss) or, through a field of it, fail closed
    // as `unclassified`. The rows that reach such a call read what it does.
    pinned(
        "host/verb",
        3,
        3,
        "
        main  does={syscall,block,time,entropy,env,alloc,secret_use,stdio}
        ",
    );
}

/// host: 114 of 517 rows.
#[test]
fn host() {
    // GH #1554: the renames-blind side gains a row, `{alloc}` from a copy
    // its walk, which resolves no imported type, cannot rule out.
    // Phase 4: `placement.hl` adds eight rows on each side; two of them,
    // `habitat_address` and `habitat_apply_verb`, reach imported code (the
    // core's `run_tool` and `ComposeProvider`), so the correction changes them.
    // `secret_value` (a secret's value, piped or typed) adds one row on each
    // side and reaches nothing imported.
    // GH #2399: `secret_whitespace_warning`, the warning for a value that
    // still ends in whitespace, adds one row on each side and reaches
    // nothing imported. The exchange's inbox sized to what
    // the nerves' server can reserve adds three rows on each side; two of
    // them, `stream_put` and `exchange_stream_place`, reach pond's NATS
    // client, as `nerves_migrate` does, so the correction changes them.
    // The chart's personas (#1900), the host verb that carries out a plan
    // at the habitat's Forgejo, add five rows on each side; two of them,
    // `persona_grant` and `persona_remove`, reach imported code (the core's
    // `ForgejoApi` and `run_tool`), so the correction changes them.
    // GH #1758: the core's `local_habitat_dir` reads the current habitat's
    // file and probes the habitats' directories, so the rows that reach it
    // only through the core (here `forget_volume`) gain `syscall` and `block`, which only
    // the renames-aware walk sees.
    // GH #2216: a call on a literal of an imported seed's locus (`let a
    // = db::Args { }; a.add(…)`, `pq::PgConn { … }.open()`) types its
    // receiver through the renames, so the walk follows it; it used to
    // name nothing (a typed miss) or, through a field of it, fail closed
    // as `unclassified`. The rows that reach such a call read what it does.
    // GH #2238: a fn's inferred effects follow its locus literals into
    // what building them runs (hooks, params defaults, an owner's
    // `accept`). The renames-blind walk cannot name an imported locus a
    // literal builds, so the rows that build one (directly or through
    // what they call) read what its build does.
    // GH #2228: a method call on a receiver only the check's typing names
    // (a call's result, an `or`-unwrapped one, an array's element) used to
    // fail closed as `unclassified`; the walk now follows it, so the rows
    // that reach one (the host's and node's loops, the mains) read what it
    // does, and the replay gate below refuses `syscall` alone.
    pinned(
        "host",
        621,
        629,
        "
        GovernanceCli::answered  does={syscall,block,time,entropy,env,alloc,secret_use,stdio}
        GovernanceCli::lookup  does={syscall,block,time,entropy,env,alloc,secret_use,stdio}
        GovernanceCli::review_profile  does={syscall,block,time,entropy,env,alloc,secret_use,stdio}
        Host::ack_reading  does={publish,alloc}
        Host::body_assert  does={syscall,block,time,entropy,env,alloc,secret_use,stdio}
        Host::bring_up  does={syscall,block,publish,time,entropy,env,alloc,secret_use,stdio}
        Host::child_envs  does={syscall,block,env,alloc}
        Host::cut_artifact  does={syscall,block,alloc}
        Host::hand_compose_habitat  does={syscall,block,env,alloc}
        Host::hand_compose_secrets  does={syscall,block,env,alloc}
        Host::nerves_read_now  does={syscall,block,time,entropy,env,alloc,secret_use}
        Host::no_application  does={syscall,block,alloc}
        Host::read_model_calls  does={alloc}
        Host::run  does={syscall,block,publish,time,entropy,env,alloc,secret_use,stdio}
        Host::say_nerves_read  does={syscall,env,alloc,stdio}
        Host::sha12  does={syscall,block,alloc}
        Host::start_memory  does={syscall,block,time,entropy,env,alloc,secret_use,stdio}
        Host::start_organization_launch  does={syscall,block,time,entropy,env,alloc,secret_use,stdio}
        Host::supervise  does={syscall,block,publish,time,entropy,env,alloc,secret_use,stdio}
        Host::tick  does={syscall,block,publish,time,entropy,env,alloc,secret_use,stdio}
        Host::wait_nerves  does={syscall,block,time,entropy,env,alloc,secret_use,stdio}
        LocalTransport::probe  does={syscall,block,alloc}
        NatsExchange::birth  does={env,alloc}
        NatsExchange::deliver  does={syscall,block,time,entropy,env,alloc,secret_use}
        Node::act_on_reflexes  does={syscall,block,time,entropy,env,alloc,secret_use,stdio}
        Node::begin  does={syscall,block,env,alloc,stdio}
        Node::express  does={syscall,block,time,entropy,env,alloc,secret_use,stdio}
        Node::read_instance  does={time,alloc}
        Node::reap  does={syscall,block,time,entropy,env,alloc,secret_use,stdio}
        Node::tick  does={syscall,block,time,entropy,env,alloc,secret_use,stdio}
        OrganizationRollbackCodec::answered  does={syscall,block,time,entropy,env,alloc,secret_use,stdio}
        OrganizationRollbackCodec::claimed  does={syscall,block,time,entropy,env,alloc,secret_use,stdio}
        OrganizationRollbackCodec::launch_claim  does={syscall,block,time,entropy,env,alloc,secret_use,stdio}
        OrganizationRollbackCodec::rolled_back  does={syscall,block,time,entropy,env,alloc,secret_use,stdio}
        Projection::review_of  does={syscall,block,time,entropy,env,alloc,secret_use,stdio}
        RecordPeerKeys::save  does={syscall,block,time,entropy,env,alloc,secret_use,stdio}
        ReferenceInfrastructure::allocated  does={syscall,block,env,alloc}
        ReferenceInfrastructure::allocation  does={syscall,block,alloc}
        ReferenceInfrastructure::knowledge_database  does={syscall,block,time,entropy,env,alloc,secret_use,stdio}
        ReferenceInfrastructure::knowledge_database_if_up  does={syscall,block,time,env,alloc,stdio}
        ReferenceInfrastructure::nerves_if_up  does={syscall,block,time,env,alloc,stdio}
        ReferenceInfrastructure::nerves_server  does={syscall,block,time,entropy,env,alloc,secret_use,stdio}
        ReferenceInfrastructure::probe  does={syscall,block,env,alloc}
        ReferenceInfrastructure::published  does={syscall,block,time,env,alloc,stdio}
        ReferenceInfrastructure::restart_if_up  does={syscall,block,time,env,alloc,stdio}
        ReferenceInfrastructure::senses_if_up  does={syscall,block,time,env,alloc,stdio}
        ReferenceInfrastructure::senses_store  does={syscall,block,time,entropy,env,alloc,secret_use,stdio}
        RepositoryCompose::check  does={syscall,block,alloc}
        RepositoryCompose::own  does={syscall,block,alloc}
        RepositoryCompose::services  does={syscall,block,alloc}
        RepositoryCompose::up  does={syscall,block,time,alloc}
        SshTransport::probe  does={syscall,block,alloc}
        admits_here  does={syscall,block,time,entropy,env,alloc,secret_use,stdio}
        alive  does={syscall,block,alloc}
        allocation_files  does={syscall,block,env,alloc}
        application_remove_verb  does={syscall,block,time,entropy,env,alloc,secret_use,stdio}
        apply_drops  does={syscall,block,time,entropy,env,alloc,secret_use,stdio}
        attached_application  does={syscall,block,time,entropy,env,alloc,secret_use,stdio}
        base_of  does={syscall,block,time,entropy,env,alloc,secret_use,stdio}
        body_holder  does={syscall,block,env,alloc}
        body_key  does={syscall,block,alloc}
        body_lease_from_store  does={syscall,block,time,entropy,env,alloc,secret_use,stdio}
        body_lease_read  does={syscall,block,time,entropy,env,alloc,secret_use,stdio}
        body_line  does={syscall,block,time,entropy,env,alloc,secret_use,stdio}
        body_target  does={syscall,block,env,alloc}
        build_cache_dir  does={syscall,block,env,alloc}
        build_cache_keep  does={syscall,block,alloc}
        chart_verb  does={syscall,block,time,entropy,env,alloc,secret_use,stdio}
        codebase_verb  does={syscall,block,time,entropy,env,alloc,secret_use,stdio}
        compose_key  does={alloc}
        compose_sweep  does={syscall,block,alloc}
        database_provision_verb  does={syscall,block,time,entropy,env,alloc,secret_use,stdio}
        declared_secret_line  does={syscall,block,env,alloc}
        descendants  does={syscall,block,alloc}
        draw_secret  does={syscall,block,alloc}
        draw_secret_sized  does={syscall,block,alloc}
        drop_here  does={syscall,block,alloc}
        drop_include_line  does={syscall,block,alloc}
        edge_admits_here  does={syscall,block,time,entropy,env,alloc,secret_use,stdio}
        exchange_key  does={syscall,block,alloc}
        exchange_migrate  does={syscall,block,time,entropy,env,alloc,secret_use}
        exchange_stream_place  does={syscall,block,time,entropy,alloc}
        family_labels_of  does={syscall,block,env,alloc}
        fence_compose_down  does={syscall,block,alloc}
        fill_check  does={syscall,block,time,entropy,env,alloc,secret_use,stdio}
        fill_equipment  does={syscall,block,time,entropy,env,alloc,secret_use,stdio}
        fleet_export  does={syscall,block,env,alloc}
        fleet_rel_of  does={syscall,block,env,alloc}
        forge_kind  does={syscall,block,env,alloc}
        forge_name  does={syscall,block,env,alloc}
        forge_token_slot  does={syscall,block,env,alloc}
        forgejo_exec  does={syscall,block,time,env,alloc,stdio}
        forgejo_healthy  does={syscall,block,time,env,alloc}
        forgejo_up  does={syscall,block,time,env,alloc,secret_use,stdio}
        forgejo_user  does={syscall,block,time,env,alloc,secret_use,stdio}
        forget_allocation_items  does={syscall,block,env,alloc}
        forget_newest_row  does={syscall,block,time,entropy,env,alloc,secret_use,stdio}
        forget_organism_slots  does={syscall,block,time,entropy,env,alloc,secret_use,stdio}
        forget_volume  does={syscall,block,env,alloc}
        genome  does={syscall,block,alloc}
        genome_branch  does={syscall,block,alloc}
        genome_candidate  does={syscall,block,alloc}
        genome_candidates  does={syscall,block,alloc}
        genome_changed  does={syscall,block,alloc}
        genome_checkout  does={syscall,block,alloc}
        genome_commit  does={syscall,block,alloc}
        genome_default_branch  does={syscall,block,alloc}
        genome_diff  does={syscall,block,alloc}
        genome_fast_forward  does={syscall,block,alloc}
        genome_fetch_commit  does={syscall,block,alloc}
        genome_fetch_default  does={syscall,block,time,alloc}
        genome_push_branch  does={syscall,block,alloc}
        genome_remote  does={syscall,block,env,alloc}
        genome_reset  does={syscall,block,alloc}
        genome_root  does={syscall,block,alloc}
        genome_show  does={syscall,block,alloc}
        genome_uncandidate  does={syscall,block,alloc}
        git_config  does={syscall,block,env,alloc}
        git_config_all  does={syscall,block,env,alloc}
        habitat_address  does={syscall,block,alloc}
        habitat_apply_verb  does={syscall,block,time,entropy,env,alloc,secret_use,stdio}
        habitat_forge_personas_verb  does={syscall,block,time,env,alloc,secret_use,stdio}
        habitat_forge_provision_verb  does={syscall,block,time,env,alloc,secret_use,stdio}
        habitat_forget_unrecorded_verb  does={syscall,block,time,entropy,env,alloc,secret_use,stdio}
        habitat_teardown_run_verb  does={syscall,block,time,entropy,env,alloc,secret_use,stdio}
        heart_handover_verb  does={syscall,block,time,entropy,env,alloc,secret_use,stdio}
        heart_key  does={syscall,block,env,alloc}
        held_state  does={syscall,block,time,entropy,env,alloc,secret_use,stdio}
        host_main  does={syscall,block,publish,time,entropy,env,alloc,secret_use,stdio}
        host_owner  does={syscall,block,env,alloc}
        include_names  does={syscall,block,env,alloc}
        key_list  does={syscall,block,env,alloc}
        kill_tree  does={syscall,block,alloc}
        ledger_verb  does={syscall,block,time,entropy,env,alloc,secret_use,stdio}
        main  does={syscall,block,publish,time,entropy,env,alloc,secret_use,stdio}
        mapped_key_names  does={syscall,block,time,entropy,env,alloc,secret_use,stdio}
        mapped_key_slots  does={syscall,block,time,entropy,env,alloc,secret_use,stdio}
        memory_fence_for  does={syscall,block,time,entropy,env,alloc,secret_use,stdio}
        memory_migrate_verb  does={syscall,block,time,entropy,env,alloc,secret_use,stdio}
        memory_refusal  does={syscall,block,env,alloc}
        missing_drawn  does={syscall,block,time,entropy,env,alloc,secret_use,stdio}
        model_key_vault  does={alloc}
        nats_account_path  does={syscall,block,env,alloc}
        nats_accounts_dir  does={syscall,block,env,alloc}
        nats_conf_path  does={syscall,block,env,alloc}
        nats_secrets_path  does={syscall,block,env,alloc}
        nerves_drop_verb  does={syscall,block,time,entropy,env,alloc,secret_use}
        nerves_listening  does={syscall,block,time,entropy,alloc}
        nerves_migrate  does={syscall,block,time,entropy,alloc}
        nerves_migrate_verb  does={syscall,block,time,entropy,env,alloc,secret_use,stdio}
        nerves_restart_hint  does={syscall,block,env,alloc}
        nerves_urls  does={syscall,block,time,entropy,env,alloc,secret_use,stdio}
        node_main  does={syscall,block,publish,time,entropy,env,alloc,secret_use,stdio}
        nursery_sources_verb  does={syscall,block,time,entropy,env,alloc,secret_use,stdio}
        oidc_issuer  does={syscall,block,alloc}
        organism_here  does={syscall,block,time,entropy,env,alloc,secret_use,stdio}
        organism_secrets  does={syscall,block,time,entropy,env,alloc,secret_use,stdio}
        organism_secrets_with  does={syscall,block,time,entropy,env,alloc,secret_use,stdio}
        organizations_in_record  does={syscall,block,time,entropy,env,alloc,secret_use,stdio}
        own_nerves  does={syscall,block,time,env,alloc,stdio}
        owner_here  does={syscall,block,env,alloc}
        owner_json  does={syscall,block,env,alloc}
        owner_of_person_here  does={syscall,block,time,entropy,env,alloc,secret_use,stdio}
        owners_here  does={syscall,block,time,entropy,env,alloc,secret_use,stdio}
        ownership_graph_here  does={syscall,block,time,entropy,env,alloc,secret_use,stdio}
        ownership_note  does={syscall,block,time,entropy,env,alloc,secret_use,stdio}
        peer_exchange_key  does={syscall,block,alloc}
        persona_ensure  does={syscall,block,time,env,alloc,secret_use,stdio}
        persona_grant  does={syscall,block,env,alloc,secret_use}
        persona_remove  does={syscall,block,time,env,alloc,stdio}
        postgres_secrets_path  does={syscall,block,env,alloc}
        practice_candidates  does={syscall,block,time,entropy,env,alloc,secret_use,stdio}
        profile_name  does={syscall,block,time,entropy,env,alloc,secret_use,stdio}
        profile_verb  does={syscall,block,time,entropy,env,alloc,secret_use,stdio}
        project_dir_name  does={syscall,block,alloc}
        project_name  does={syscall,block,alloc}
        provision_secrets  does={syscall,block,time,entropy,env,alloc,secret_use,stdio}
        rec  does={syscall,env,alloc}
        record_append  does={syscall,block,time,entropy,env,alloc,secret_use,stdio}
        record_append_batch  does={syscall,block,time,entropy,env,alloc,secret_use,stdio}
        record_body_verb  does={syscall,block,time,entropy,env,alloc,secret_use,stdio}
        record_genesis_verb  does={syscall,block,time,entropy,env,alloc,secret_use,stdio}
        record_head  does={syscall,block,time,entropy,env,alloc,secret_use,stdio}
        record_head_verb  does={syscall,block,time,entropy,env,alloc,secret_use,stdio}
        record_identity  does={syscall,block,alloc}
        record_identity_verb  does={syscall,block,time,entropy,env,alloc,secret_use,stdio}
        record_key_verb  does={syscall,block,time,entropy,env,alloc,secret_use,stdio}
        record_refusal  does={syscall,block,time,entropy,env,alloc,secret_use,stdio}
        request_digest_id  does={syscall,block,time,entropy,env,alloc,secret_use,stdio}
        review_knowledge  does={syscall,block,time,entropy,env,alloc,secret_use,stdio}
        revoke_app_secret  does={syscall,block,time,env,alloc,stdio}
        route_verb  does={syscall,block,time,entropy,env,alloc,secret_use,stdio}
        row_verified  does={syscall,block,time,entropy,env,alloc,secret_use,stdio}
        secrets_board  does={syscall,block,time,entropy,env,alloc,secret_use,stdio}
        secrets_declared_verb  does={syscall,block,time,entropy,env,alloc,secret_use,stdio}
        secrets_provision_verb  does={syscall,block,time,entropy,env,alloc,secret_use,stdio}
        secrets_status_verb  does={syscall,block,time,entropy,env,alloc,secret_use,stdio}
        seeded_listing  does={syscall,block,time,entropy,env,alloc,secret_use,stdio}
        senses_up_verb  does={syscall,block,time,entropy,env,alloc,secret_use,stdio}
        server_conf_rewrite  does={syscall,block,env,alloc,stdio}
        shared_here  does={syscall,block,env,alloc}
        signers_verb  does={syscall,block,time,entropy,env,alloc,secret_use,stdio}
        signing  does={syscall,block,env,alloc}
        slot_vault  does={syscall,block,env,alloc}
        store_lease_key  does={syscall,block,env,alloc}
        stream_put  does={syscall,block,time,entropy,alloc}
        sync_record  does={syscall,block,time,entropy,env,alloc,secret_use,stdio}
        this_host  does={syscall,block,alloc}
        trust_mode  does={syscall,block,env,alloc}
        under_node  does={syscall,block,time,entropy,env,alloc,secret_use,stdio}
        write_app_secret  does={syscall,block,time,env,alloc,secret_use,stdio}
        write_include_secret  does={syscall,block,time,env,alloc,secret_use,stdio}
        write_nerves_conf  does={syscall,block,env,alloc,stdio}
        write_nerves_secrets  does={syscall,block,time,env,alloc,secret_use,stdio}
        ",
    );
}

/// operations: 23 of 452 rows.
#[test]
fn operations() {
    // GH #1554: the renames-blind side gains `ingest_ext  does={alloc}`
    // (a copy its walk, which resolves no imported type, cannot rule
    // out), so the row is no longer one the correction changes.
    // GH #2216: a call on a literal of an imported seed's locus (`let a
    // = db::Args { }; a.add(…)`, `pq::PgConn { … }.open()`) types its
    // receiver through the renames, so the walk follows it; it used to
    // name nothing (a typed miss) or, through a field of it, fail closed
    // as `unclassified`. The rows that reach such a call read what it does.
    // GH #2238: a fn's inferred effects follow its locus literals into
    // what building them runs (hooks, params defaults, an owner's
    // `accept`). The renames-blind walk cannot name an imported locus a
    // literal builds, so the rows that build one (directly or through
    // what they call) read what its build does.
    pinned(
        "operations",
        542,
        561,
        "
        AttemptCommandCodec::claim_kind  does={syscall,block,time,entropy,env,alloc,secret_use,stdio}
        AttemptCommandCodec::graph_position  does={alloc}
        AttemptCommandCodec::known_position  does={syscall,block,time,entropy,env,alloc,secret_use,stdio}
        AttemptCommandCodec::receipts_ok  does={alloc}
        DefinitionCodec::field_allowed  does={alloc}
        DefinitionDrafts::recapture  does={syscall,block,env,alloc}
        DefinitionDrafts::semantic  does={syscall,block,env,alloc}
        DefinitionDrafts::validate  does={syscall,block,env,alloc}
        Definitions::load  does={syscall,block,env,alloc}
        GovernanceCommands::file_receipts  does={syscall,block,time,entropy,env,alloc,secret_use,stdio}
        GraphIngest::list_files  does={syscall,block,alloc}
        MemoryProjection::birth  does={syscall,block,env,alloc}
        MemoryProjection::ready  does={env}
        Organization::ownership_json  does={env,alloc}
        ProjectWorkflowCatalog::snapshot  does={syscall,block,env,alloc}
        TaskProjection::relevant  does={alloc}
        TaskProjection::terminal  does={alloc}
        attempt_ledger_for  does={syscall,block,env,alloc}
        attempt_words_within  does={alloc}
        graph_holder_ok  does={alloc}
        graph_ref_ok  does={alloc}
        hat_body  does={alloc}
        hat_digest  does={alloc}
        hat_json  does={alloc}
        hat_position_of  does={alloc}
        held_machine  does={alloc}
        hold_person  does={alloc}
        hole_role_position  does={alloc}
        ingest_program  does={alloc}
        record_trust_of  does={syscall,block,env,alloc}
        repository_files  does={syscall,block,alloc}
        under_node_of  does={syscall,block,time,entropy,env,alloc,secret_use,stdio}
        ",
    );
}

/// organization_runtime: 4 of 24 rows.
#[test]
fn organization_runtime() {
    // GH #2216: a call on a literal of an imported seed's locus (`let a
    // = db::Args { }; a.add(…)`, `pq::PgConn { … }.open()`) types its
    // receiver through the renames, so the walk follows it; it used to
    // name nothing (a typed miss) or, through a field of it, fail closed
    // as `unclassified`. The rows that reach such a call read what it does.
    // GH #2238: a fn's inferred effects follow its locus literals into
    // what building them runs (hooks, params defaults, an owner's
    // `accept`). The renames-blind walk cannot name an imported locus a
    // literal builds, so the rows that build one (directly or through
    // what they call) read what its build does.
    pinned(
        "organization_runtime",
        15,
        15,
        "
        OrganizationLaunchSource::attempt  does={syscall,block,time,entropy,env,alloc,secret_use,stdio}
        OrganizationLaunchSource::basis  does={syscall,block,time,entropy,env,alloc,secret_use,stdio}
        OrganizationLaunchSource::exited  does={syscall,block,time,entropy,env,alloc,secret_use,stdio}
        OrganizationLaunchSource::fact  does={syscall,block,time,entropy,env,alloc,secret_use,stdio}
        OrganizationLaunchSource::file_digest  does={syscall,block,alloc}
        OrganizationLaunchSource::launched  does={syscall,block,time,entropy,env,alloc,secret_use,stdio}
        OrganizationLaunchSource::live  does={syscall,block,time,entropy,env,alloc,secret_use,stdio}
        OrganizationLaunchSource::observed  does={syscall,block,time,entropy,env,alloc,secret_use,stdio}
        OrganizationLaunchSource::scope  does={syscall,block,time,entropy,env,alloc,secret_use,stdio}
        ",
    );
}

/// organization_source: 4 of 48 rows.
#[test]
fn organization_source() {
    // GH #1554: as `host`'s, the renames-blind side gains a row.
    // GH #2216: a call on a literal of an imported seed's locus (`let a
    // = db::Args { }; a.add(…)`, `pq::PgConn { … }.open()`) types its
    // receiver through the renames, so the walk follows it; it used to
    // name nothing (a typed miss) or, through a field of it, fail closed
    // as `unclassified`. The rows that reach such a call read what it does.
    // GH #2238: a fn's inferred effects follow its locus literals into
    // what building them runs (hooks, params defaults, an owner's
    // `accept`). The renames-blind walk cannot name an imported locus a
    // literal builds, so the rows that build one (directly or through
    // what they call) read what its build does.
    pinned(
        "organization_source",
        51,
        51,
        "
        OrganizationPublicationInputs::applied  does={syscall,block,time,env,alloc}
        OrganizationPublicationInputs::applied_at  does={syscall,block,time,env,alloc}
        OrganizationPublicationInputs::base_topology  does={syscall,block,time,env,alloc}
        OrganizationPublicationInputs::basis  does={env,alloc}
        OrganizationPublicationInputs::birth  does={syscall,block,env,alloc}
        OrganizationPublicationInputs::candidate_worktree  does={syscall,block,time,env,alloc}
        OrganizationPublicationInputs::destination  does={syscall,block,time,env,alloc}
        OrganizationPublicationInputs::destination_at  does={syscall,block,time,env,alloc}
        OrganizationPublicationInputs::inputs_exact  does={syscall,block,time,env,alloc}
        OrganizationPublicationInputs::owned  does={syscall,block,time,env,alloc}
        OrganizationPublicationInputs::owner  does={env,alloc}
        OrganizationPublicationInputs::request_valid  does={syscall,block,env,alloc}
        OrganizationSource::birth  does={syscall,block,env,alloc}
        OrganizationSource::declared  does={syscall,block,env,alloc}
        OrganizationSource::draft  does={syscall,block,time,env,alloc}
        OrganizationSource::head  does={syscall,block,env,alloc}
        OrganizationSource::read  does={syscall,block,time,env,alloc}
        OrganizationSource::remove_scratch  does={syscall,block,alloc}
        OrganizationSource::scratch  does={syscall,block,alloc}
        OrganizationSource::unchanged  does={syscall,block,time,env,alloc}
        ",
    );
}

/// ui: the identity checks it reaches through the core
/// (`dna::issuer_loopback`, `dna::endpoint_allowed`) admit the habitat's
/// declared address, read from `HALE_DNA_HABITAT_ADDRESS`, so the rows
/// that call them gain `env`, which only the renames-aware walk sees; the
/// issuer's documents are fetched through `dna::reach_url`
/// (`HALE_DNA_LOOPBACK_HOST`), so `read_keys` and `verify` gain it too.
#[test]
fn ui() {
    pinned(
        "ui",
        31,
        34,
        "
        Ui::bearer_subject  does={syscall,block,time,env,alloc}
        Ui::begin_sign_in  does={syscall,block,time,entropy,env,alloc}
        Ui::clear_cookie  does={alloc}
        Ui::cookie  does={alloc}
        Ui::discovered  does={syscall,block,time,env,alloc}
        Ui::read_keys  does={syscall,block,time,env,alloc}
        Ui::set_cookie  does={alloc}
        Ui::token_subject  does={syscall,block,time,env,alloc}
        Ui::verify  does={syscall,block,time,env,alloc}
        issuer_get  does={syscall,block,env,alloc}
        ",
    );
}

/// organism (GH #2238): its one changed row, `main`, which builds the
/// imported organism locus; the renames-blind walk cannot name the locus,
/// so it follows nothing of its build.
#[test]
fn organism() {
    pinned(
        "organism",
        5,
        5,
        "
        main  does={syscall,block,publish,time,entropy,env,alloc,secret_use,stdio,genome_apply,toolchain_run,worktree_io,repo_write}
        ",
    );
}

/// reflexes (GH #2238): its one changed row, `main`, as `organism`'s.
#[test]
fn reflexes() {
    pinned(
        "reflexes",
        11,
        11,
        "
        main  does={syscall,block,publish,time,entropy,env,alloc,secret_use,stdio}
        ",
    );
}
