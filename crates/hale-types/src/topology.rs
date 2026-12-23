//! GH #382 phase 2 — the topology artifact: the serialized model.
//!
//! The claims DSL's real interface is the SCHEMA of the derived
//! model — sorts, relations, labels — not its syntax. The artifact
//! is that model serialized, plus every named claim's result. The
//! degree of independent re-evaluation this buys is scoped
//! honestly below (see "v1 SCOPE") — the trust root is the
//! derivation (source → model), which is where it should be; that
//! half is defended by the classified frontier and the conformance
//! loops.
//!
//! Identity: `shape_hash` is FNV-1a/64 over the canonical
//! serialization of the MODEL half (sorts + relations + groups +
//! labels + unknowns, stable BTree order; claim RESULTS excluded —
//! two builds with one topology and different law share a shape). v1 note: this is the compiler-side
//! shape identity; reconciling it with the observer protocol's
//! runtime per-topic `shape_hash` (lotus_obs.c, PROTOCOL.md) is
//! tracked on #382 — the two live in different namespaces until
//! then ("topology.shape_hash" vs per-subject payload hashes).
//!
//! Names render in AUTHOR spelling (cross-seed symbols demangled)
//! — an artifact naming `__lib_lib_delta_d_Triage` points at
//! something that appears nowhere in anyone's source. ONE
//! exception (#399): the `topics` section's `subject` field is the
//! byte-exact runtime-manifest join key and stays RAW — a
//! subject-less imported topic really does register under its
//! mangled local name, and the artifact exposing that
//! non-portable identity is deliberate (declare `subject:` on
//! shared topics to fuse across binaries). Each row carries the
//! author-spelled `name` beside it.
//!
//! Consumed by `hale check <t> --dump-topology` and diffed by
//! `--check-topology <path>` — the `.hale.effects` manifest
//! precedent: emit for review, commit, and an unreviewed topology
//! change fails CI the way an API break does.
//!
//! v2 SCOPE (schema 1.1, #392 thread 1 — the normalized model
//! export): the hashed model half carries the sorts, the
//! call/publish/subscribe relations WITH WEIGHTS (loop nesting,
//! unbounded-loop membership, interface-dispatch tags), the
//! through-stdlib CONTRACTED user→user call edges
//! (`calls_via_stdlib` — the paths the evaluator walks through
//! stdlib bodies, collapsed to their user endpoints with a
//! conservative loop flag), the declared groups, the effect labels
//! (declared carriers), the PHASE RELATION (`phases` — lifecycle
//! hooks vs. ordinary methods, what `during` evaluates
//! against), the SEED SORT (`seeds` — alias → member decls, what
//! `cover` evaluates against), the compiler-DERIVED per-fn effect
//! sets (`effects` — the full-walk inference, what effect-class
//! claim endpoints evaluate against), and the UNKNOWNS (fns with
//! indirect calls, untyped-receiver method calls, dead
//! uninhabited-interface dispatch, or computed publish subjects —
//! each recorded so an outside evaluator applies the same rule).
//!
//! What that supports independently replaying: every claim verb
//! over the exported relations — `forbid`/`only edges` incl.
//! through-stdlib reachability, `require`/`count` bus-end
//! cardinality, `cover` via the seed sort, `during` via the phase
//! relation, and `bound` over USER classes via labels + weights
//! (dispatch alternatives group by (from fn, interface, method)
//! and fold with max). Remaining compiler-certified: `bound` over
//! BUILT-IN classes (site counting through the stdlib interior,
//! which the artifact deliberately does not serialize) and any
//! walk past the step ceiling.
//!
//! PROVENANCE (unhashed): a `provenance` section carries per-edge
//! and per-decl source spans as bundle-global byte offsets
//! (`[start, end]`). It is excluded from `shape_hash` on purpose —
//! moving code must not change the shape identity — and sits with
//! the claim results in the unhashed half.

use std::collections::{BTreeMap, BTreeSet};

use hale_syntax::ast::*;

use crate::alloc_summary::{self, FnKey};
use crate::symbol::Bundle;

/// 1.10 (downstream handoff P25, 2026-08-12): `supervision` in the
/// HASHED half — one row per `on_failure` handler (supervising
/// locus, supervised child + error types, the recovery ops the body
/// invokes, a literal retry bound when written), plus spanned
/// `provenance.supervision` rows. Existing `shape_hash` values
/// change. The observer's live RESTART/SUPERV_TRANS/DISSOLVE stream
/// finally has declared policy to anchor to.
///
/// 1.9 (GH #436 review): `labels.sealed` in the HASHED half — the
/// loci whose state is confined. Sealing is a structural
/// confidentiality property, and without it in the model a locus
/// could gain or lose `@sealed` with no `shape_hash` diff at all,
/// which is exactly the invisible security change the artifact
/// exists to surface. Existing `shape_hash` values change.
///
/// The artifact's schema version. Additions are minor versions;
/// changes are breaking. 1.1 (#392): weights on call edges,
/// `calls_via_stdlib`, `phases`, `seeds`, `effects` in the hashed
/// half (existing `shape_hash` values change); unhashed
/// `provenance` section. 1.2 (#399): unhashed `topics` section —
/// the per-topic OBSERVATION identity (wire subject, canonical
/// payload shape, `payload_hash`), the join key a recording/WAL
/// segment carries; model `shape_hash` values unchanged. 1.3:
/// unhashed-by-`shape_hash` but now COVERED `artifact_digest` — a
/// whole-body integrity hash as the final key, so a consumer that
/// trusts an artifact it did not produce can verify the sections
/// `shape_hash` omits (`topics`, `provenance`, claim results). 1.4:
/// `verdict` (`clean` / `law_failed`), the document's own outcome;
/// and one result vocabulary across `claims` and `lowered` — see
/// [`crate::verdict::Verdict`], which adds `uncertified` as a state
/// distinct from `violated`. 1.5 (#409): a claim row gains an
/// optional `source` — the constitution an adopted clause came from.
/// 1.6 (#409 review): an `evaluation` section naming the adopted
/// constitutions and the digest of each one's normalized closure, so
/// two entrypoints can be shown to have resolved the SAME claimset
/// rather than merely the same name. 1.7 (#415 review 2): that
/// section splits into `roots` (named directly) and `closure`
/// (everything they reach), and gains the `environment` label —
/// identities now come from the adoption traversal, so a constitution
/// contributing no clause of its own is no longer invisible.
/// 1.11 (GH #476 Change 6): three unhashed, digest-covered typed
/// sections — `law` (every lowered ClaimIr row: ordinal, name,
/// origin, judgment family, machine verdict, provenance; plus
/// `law_digest` and `inputs_digest`, the sidecar ties a consumer
/// checks before trusting external evidence against this
/// artifact), `capabilities` (the model's positive completeness
/// account, typed), and `adequacy` (per migrated judgment family:
/// `exact` when capabilities vouch every relation family that
/// judgment consumes, else `degraded`). The legacy `claims` /
/// `lowered` string rows remain, now PROJECTED from the same
/// canonical path.
// 1.12 (GH #476 Change 7): canonical endpoint identity joins the
// HASHED model half — an explicitly versioned shape transition.
// Shape hashes change for every bus-carrying program; recorded
// baselines and `.halerec` admissions must be re-recorded once.
// 1.17: `@budget` is a judged family (Change 5h), certified through
// the evidence sidecar. Its rows carry `"family": "budget"`, their
// own `certs` evidence and an `adequacy.budget` entry, and
// `law.legacy` is now EMPTY for every program — nothing is
// unmigrated. The section stays so older artifacts still decode.
//
// 1.16: `depends:` joins it (Change 5g), on the same terms —
// `"family": "depends"`, its own rendered form, an
// `adequacy.depends` entry, no legacy entry. `law.legacy` now
// covers `@budget` alone.
//
// 1.15: `causes:` is a judged family (GH #476 Change 5f), not an
// unmigrated row importing an outside verdict. Its rows now carry
// `"family": "causes"` and an `adequacy.causes` entry, and they no
// longer appear in `law.legacy` — which is why this is a version
// transition and not an additive field: a 1.14 consumer looking
// for a legacy entry to justify a causes row finds none.
//
// 1.14: every typed law row that renders a compatibility form now
// STATES it, and admission REQUIRES it — a row whose law renders a
// form and omits the field is refused. That is a decoding-contract
// change, not an additive field: a schema-1.13 artifact carries
// rows without the key and would be refused under a 1.13 reader
// built from this tree. Requiring a field is a version transition
// (review round 2 of #496), so the number moves with it.
//
// 1.13: `relations.calls_via_stdlib` is INTERPRETED by the model's
// contraction, not by the pre-model walk it used to reproduce.
//
// Both answer "which user fns does a path through stdlib bodies
// connect", and they agree on endpoints; they can disagree on the
// hashed `loop` bit. The old walk kept a set-valued `seen` per
// caller, so a stdlib body first reached on a non-looped path was
// never revisited when a looped path reached it later — the bit
// stayed false. The model's relation revisits on strengthening, so
// the bit is true whenever ANY path is loop-nested. The model's
// answer is the sound one for the question the bit is asked
// (does this carrier repeat per iteration?), and this is the
// versioned transition that adopts it: a program in the
// distinguishing class gets a new `shape_hash` and must be
// re-recorded once. No corpus program is in that class — today's
// stdlib re-emerges into user code only from inside its own loops,
// which sets the bit either way — so this bumps the schema without
// moving a single committed baseline hash.
// 1.20 (GH #1327): `require separate_domains` has a typed two-group
// law payload, a `placement` judgment family and a required
// `adequacy.placement` entry. Historical schemas do not admit this law.
// 1.21 (GH #1592): an unhashed `observe` section — the observe backends
// the main locus holds as params (`std::observe::Scrape`), each with its
// param and a scrape's host, port and path, or an OTLP backend's
// endpoint. Absent when the program holds none; shapes are unchanged.
// 1.22 (F.69, GH #2223): every `law.groups` row carries `fns`, the
// group's function-grain membership as the reachability judgment reads
// it (`judgment::group_fn_sets`). A 1.21 decoder refuses the row's new
// key, and a 1.22 one requires it, so the row layout is a version
// transition, not an additive field.
// 1.23 (F.69, GH #2227): an unhashed `listens` section — every site where
// a declaration builds a listening transport (`std::http::Server`, the
// tcp and udp listeners, an `api::serve` transport), its owner, the address
// as the checker read it (a constant host, a Unix socket path, or `unknown`
// with the reason) and whether it is loopback. The `require listens` law
// row (`require_listens`, with its `class`) reads these. Absent when the
// program builds none; shapes are unchanged.
// 1.24 (F.69, GH #2224): an unhashed `builds` section — every site where a
// declaration constructs a struct or locus value (a literal, or a field
// assignment through a receiver the walk typed), its owner, the type as
// the checker resolved it (`type`, with `opaque` for a standard-library
// locus; or `unknown` with what was written) and the fields it sets. The
// `forbid builds` law row (`forbid_builds`, with its `type` and `fields`)
// is judged over these. Stated when the program has such a law, absent
// otherwise; shapes are unchanged.
// 1.25 (F.69, GH #2226): an unhashed `flows` section — each declaration's
// data-dependence graph: its values (`nodes`, each with what its type holds
// or `untyped`, a field read's receiver and field, a store's note), its call
// sites with their callees (`calls`) and its explicit dependences
// (`edges`). The `forbid flows` law row (`forbid_flows`, with its `source`,
// `field` and `sinks`) is judged over these. Stated when the program has
// such a law, absent otherwise; shapes are unchanged.
// 1.26 (F.69, LN4): an unhashed `sys` section — the transition system the
// temporal claims read: its counters (`counters`, each spelled), its
// transition rows (`transitions`: the locus, the trigger, the functions it
// runs, what it sends `lo..=hi` times, builds and writes, or why its outputs
// are `unknown`), the principal each instance runs under (`runs_under`), and
// its steps (`steps`: the row, the subject a send step sends, the guard's
// atoms and each counter's move). The temporal law row (`temporal`, with
// its `form`, `pred` or `events`, and `invariant`) is judged over it. Stated
// when the program has such a law, absent otherwise; shapes are unchanged.
pub const TOPOLOGY_SCHEMA: &str = "1.26";

/// GH #408 Phase 0: what the rows MEAN, as distinct from their shape.
///
/// `schema` says a row has these fields. It cannot say that "an
/// interface dispatch fans out to every conformer" or "unknown
/// implies violation" were the rules in force when the rows were
/// produced. Two compilers agreeing on the schema and disagreeing on
/// the semantics would compose artifacts into a model neither of them
/// would certify — and nothing in the document would reveal it.
///
/// Bump whenever the interpretation of any row changes, even when its
/// shape does not. A consumer that does not recognise the value must
/// refuse rather than assume equivalence.
/// 2 (GH #476 Change 6): law verdicts come from the canonical
/// judgments, whose interpretation is stricter in two documented
/// places — a certificate naming a cyclically-defined or
/// undeclared effect class reports `invalid` (previously a vacuous
/// `holds`), and `require attributed` over a body the analysis
/// could not walk reports `uncertified` (previously a fail-open
/// `holds`).
pub const MODEL_SEMANTICS: u32 = 2;

/// The artifact of `bundle`, projected from `app_model`, the model the
/// caller holds (F.40 phase 2.3: `hale check`'s snapshot's, the one its
/// laws were judged over, so a check of a program with claims derives
/// one model, not two). One authority: every emitted section is a
/// PROJECTION of `ApplicationModel` (GH #476 Change 6 inverted the
/// direction; Change 9 deleted the legacy gathering that had stayed
/// behind as the corpus differential's comparison arm). `effects` is
/// the effects certificate report of the same check, which the law
/// evidence reads, `summary` the allocation summary that check read
/// (`demand_alloc_summary`), and `laws` the law selection that check
/// reported (`demand_law_selection`): the law rows' clauses, the
/// constitution identities projected from its adoption and the
/// environment it was made for.
pub fn dump_topology_over(
    bundle: &Bundle<'_>,
    app_model: &hale_model::ApplicationModel,
    effects: &crate::effects::EffectCertificates,
    summary: &alloc_summary::AllocSummary,
    laws: &crate::claims::LawSelection,
) -> String {
    let programs: Vec<&Program> =
        bundle.programs.values().copied().collect();
    // User code only — an app's artifact describes the app, the
    // same ruling as the effects manifest (a library's own artifact
    // comes from checking that library): the summary's own rows.

    // Author-spelling map: mangled -> alias::Name.
    let demangle: BTreeMap<&str, String> = bundle
        .import_renames
        .iter()
        .map(|(segs, mangled)| (mangled.as_str(), segs.join("::")))
        .collect();
    let name = |n: &str| -> String {
        demangle.get(n).cloned().unwrap_or_else(|| n.to_string())
    };
    let fn_name = |k: &FnKey| -> String {
        match &k.locus {
            Some(l) => format!("{}::{}", name(l), k.fn_name),
            None => name(&k.fn_name),
        }
    };

    // ---- sorts ----
    let mut loci: BTreeSet<String> = BTreeSet::new();
    let mut fns: BTreeSet<String> = BTreeSet::new();
    let mut topics: BTreeSet<String> = BTreeSet::new();
    fn walk(
        items: &[TopDecl],
        loci: &mut BTreeSet<String>,
        topics: &mut BTreeSet<String>,
        free_fns: &mut BTreeSet<String>,
    ) {
        for item in items {
            match item {
                TopDecl::Locus(l) => {
                    loci.insert(l.name.name.clone());
                }
                TopDecl::Topic(t) => {
                    topics.insert(t.name.name.clone());
                }
                TopDecl::Fn(f) => {
                    free_fns.insert(f.name.name.clone());
                }
                _ => {}
            }
        }
    }
    let mut raw_loci = BTreeSet::new();
    let mut raw_topics = BTreeSet::new();
    let mut raw_free_fns = BTreeSet::new();
    for p in &programs {
        walk(&p.items, &mut raw_loci, &mut raw_topics, &mut raw_free_fns);
    }
    for l in &raw_loci {
        loci.insert(name(l));
    }
    for t in &raw_topics {
        topics.insert(name(t));
    }
    // The fn sort is the summary's user keys.
    let user_key = |k: &FnKey| -> bool {
        match &k.locus {
            Some(l) => raw_loci.contains(l),
            None => raw_free_fns.contains(&k.fn_name),
        }
    };
    for k in summary.fns.keys() {
        if summary.is_own(k) && user_key(k) {
            fns.insert(fn_name(k));
        }
    }

    // GH #476 Change 9: the legacy relation gathering (calls,
    // publishes, subscribes, labels, unknowns, group rows) lived
    // here and served only the second serialization. Every one of
    // those sections is now projected from `ApplicationModel`,
    // which holds the same facts at finer grain — so the gathering
    // is deleted rather than left running unpublished.
    // ---- through-stdlib contraction (#392) ----
    // The evaluator walks the stdlib-merged summary; the artifact
    // deliberately serializes only user rows. Collapse every path
    // that ENTERS non-user bodies and re-emerges at a user fn into
    // one contracted edge, so reachability over the artifact matches
    // reachability as evaluated. `looped` is conservative: true if
    // ANY contraction path crosses a loop-nested or unbounded edge.
    // ---- the normalized model (#392): phases, seeds, decl spans ----
    let vmodel =
        crate::model::Model::derive(&programs, &bundle.import_renames);
    // Phase relation, user loci only (the sort the artifact serializes).
    let mut phase_rows: BTreeMap<String, (String, bool)> =
        BTreeMap::new();
    for (k, p) in &vmodel.phases {
        if user_key(k) {
            phase_rows
                .insert(fn_name(k), (p.phase.clone(), p.hook));
        }
    }
    // Seed sort: alias -> author-spelled member decls.
    let mut seed_rows: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for (alias, members) in &vmodel.seeds {
        seed_rows.insert(
            alias.clone(),
            members.iter().map(|m| name(m)).collect(),
        );
    }
    // Compiler-derived per-fn effect sets over the stdlib-merged
    // walk — what an effect-class claim endpoint evaluates against.
    // PURE fns are omitted; an unclassifiable walk renders as
    // ["unclassified"], honestly.
    let effect_classes = crate::effect_classes::EffectClassTable::of(&programs);
    let effect_names = effect_classes.names();
    let ffi = crate::effects::ffi_names(&programs);
    let mut derived_effects: BTreeMap<String, Vec<String>> =
        BTreeMap::new();
    for k in summary.fns.keys() {
        if !user_key(k) {
            continue;
        }
        let e = crate::frontier::infer_effects(summary, k, &ffi);
        let classes =
            crate::frontier::render_effects_named(e, &effect_names);
        if !classes.is_empty() {
            derived_effects.insert(fn_name(k), classes);
        }
    }
    // GH #476 Change 9: the supervision rows the legacy
    // gathering collected here are gone with it — the artifact's
    // supervision section projects from the model's `supervises`
    // relation, which is where the fact lives.

    // ---- labels: declared effect carriers (`is:` tags) ----
    for (k, set) in &summary.carries {
        if !summary.is_own(k) || !user_key(k) {
            continue;
        }
        let classes =
            crate::frontier::render_effects_named(*set, &effect_names);
        if !classes.is_empty() {
        }
    }

    // ---- claims ----
    // The artifact's law rows are PROJECTED from the canonical path
    // (ClaimIr renders the forms, the Change-5 judgments produce
    // the verdicts, the evidence sidecar carries the certificate
    // results) — and since Change 9 that same judgment is what
    // `hale check` reports, so the document and the checker cannot
    // disagree about a law. Law SELECTION still comes from the
    // claim surface, which is where adoption is settled: the check's
    // selection, handed in, whose adoption projects to the
    // constitution identities.
    let identities = laws.identities(&programs);
    let vmodel = app_model;
    let law_table = crate::claim_lowering::lower_claims_over(bundle, vmodel, laws);
    let law_evidence = crate::evidence::derive_certificate_evidence_over(
        bundle, &law_table, vmodel, effects, summary,
    );
    let source_bases: Vec<u32> =
        bundle.sources.iter().map(|f| f.base).collect();
    // Change 5h: nothing is unmigrated, so nothing is imported.
    let legacy_unmigrated: std::collections::BTreeMap<
        u32,
        crate::verdict::Verdict,
    > = std::collections::BTreeMap::new();
    let (outcomes, projected_lowered, law_rows, law_issues) =
        crate::topology_projection::project_law_rows_with_search(
            laws.derive_theorems,
            bundle,
            &vmodel,
            &law_table,
            &law_evidence,
            &source_bases,
            &legacy_unmigrated,
        );
    // Rendered forms carry post-mangle topic refs; rewrite them to
    // author spelling (longest-mangled-first, the demangle_imports
    // rule, so a prefix symbol cannot partially rewrite another).
    // Only a `__` name is rewritten inside a text (the `Demangler`'s
    // rule): an `@ffi` fn's row keeps its C name, an ordinary word a
    // claim's own name may hold.
    let mut demangle_pairs: Vec<(&str, String)> = demangle
        .iter()
        .filter(|(m, _)| m.starts_with("__"))
        .map(|(m, p)| (*m, p.clone()))
        .collect();
    demangle_pairs.sort_by_key(|(m, _)| std::cmp::Reverse(m.len()));
    let demangle_str = |s: &str| -> String {
        let mut s = s.to_string();
        for (mangled, public) in &demangle_pairs {
            if s.contains(mangled) {
                s = s.replace(mangled, public);
            }
        }
        s
    };

    // ---- the hashed model half ----
    //
    // GH #476 Change 9: PROJECTED, full stop. Change 6 inverted
    // the direction (production emits the projection) but kept the
    // legacy gathering here as the corpus differential's
    // comparison arm; that arm was ~190 lines of second
    // serialization of facts the model already holds, and it is
    // deleted with the rest of the duplicate authorities.
    // `tests/topology_projection.rs` now pins artifact identity
    // against a committed baseline instead of against a rival
    // implementation.

    let model =
        crate::topology_projection::project_model_half(&vmodel);
    let shape_hash = fnv1a64(model.as_bytes());
    debug_assert_eq!(
        shape_hash,
        crate::topology_projection::project_shape_hash(&vmodel)
    );

    let mut out = String::new();
    out.push_str("{\n");
    out.push_str(&format!(
        "  \"schema\": {},\n  \"semantics\": {},\n",
        quote(TOPOLOGY_SCHEMA),
        MODEL_SEMANTICS
    ));
    out.push_str(&format!(
        "  \"shape_hash\": \"{:016x}\",\n",
        shape_hash
    ));
    out.push_str(&model);
    // GH #408 Phase 0: the source map, so a span means something
    // outside the process that produced it.
    //
    // Bundle-global offsets are a concatenation artifact. A consumer
    // composing artifacts from separately compiled applications
    // cannot turn `[1204, 1231]` into a location, so no cross-artifact
    // witness could say where to look — which is most of what a
    // witness is for. Paths are relative to the checked target and
    // carry a content digest, so an artifact stays comparable across
    // machines and a consumer can tell a stale pairing from a fresh
    // one.
    // GH #476 Change 9: the UNHASHED tail — sources, provenance,
    // topics — is PROJECTED from the model, and the legacy
    // gathering that used to be rebuilt here for the corpus
    // differential is gone with the rest of the second authority.
    out.push_str(
        &crate::topology_projection::project_unhashed_tail(&vmodel),
    );
    // Round 8: the typed ENDPOINT section — every bus endpoint the
    // model carries, at WIRE-SUBJECT grain, including a declared
    // publisher with no send site (`bus {{ publish "addr" of type
    // T; }}` is a real endpoint the V1 site-grained relations
    // never show). `law.subjects` must equal exactly the subjects
    // this section and the topics section carry — the full model
    // subject universe is validated against its own typed
    // projection, never reverse-engineered from the narrower V1
    // view. Unhashed (endpoint rows are join surface, not shape).
    {
        let subj_pat = |sid: hale_model::SubjectId| -> &str {
            vmodel
                .entities
                .subjects
                .get(sid.index())
                .map(|su| su.pattern.as_str())
                .unwrap_or("")
        };
        // Round 10: every endpoint row carries its TYPED identity
        // — the wire subject AND the declared topic when one
        // covers the end. A literal address whose text collides
        // with a topic display stays a literal (`declared_topic`
        // is the model's syntactic fact, never inferred from
        // strings).
        let topic_field = |t: &Option<hale_model::TopicId>|
         -> String {
            match t {
                Some(tid) => vmodel
                    .entities
                    .topics
                    .get(tid.index())
                    .map(|tp| {
                        format!(
                            ", \"topic\": {}",
                            quote(&tp.display)
                        )
                    })
                    .unwrap_or_default(),
                None => String::new(),
            }
        };
        // Round 11: site rows are LOSSLESS — each carries its
        // owning fn/handler and authored site ordinal, so no two
        // typed rows collapse under the legacy display projection
        // (a topic-covered end and a colliding literal stay
        // distinct facts).
        let fn_disp = |fid: hale_model::FunctionId| -> &str {
            vmodel
                .entities
                .functions
                .get(fid.index())
                .map(|f| f.display.as_str())
                .unwrap_or("")
        };
        // Round 12: every site row is ANCHORED to the typed
        // provenance account — its authored span, which must
        // correspond to the span-grained provenance section rows.
        let ep_loc = |pid: hale_model::ProvenanceId| -> String {
            match vmodel.provenance.records.get(pid.index()) {
                Some(hale_model::Provenance::Source {
                    source,
                    span,
                }) => vmodel
                    .provenance
                    .sources
                    .get(source.index())
                    .map(|su| {
                        format!(
                            ", \"file\": {}, \"span\": [{}, {}]",
                            quote(&su.path),
                            span.0,
                            span.1
                        )
                    })
                    .unwrap_or_default(),
                _ => String::new(),
            }
        };
        let mut rows: Vec<String> = Vec::new();
        for r in &vmodel.relations.publishes {
            rows.push(format!(
                "{{\"verb\": \"publish\", \"subject\": {}, \"via\": \"site\", \"fn\": {}, \"site\": {}{}{}}}",
                quote(subj_pat(r.subject)),
                quote(fn_disp(r.function)),
                r.site,
                topic_field(&r.declared_topic),
                ep_loc(r.provenance)
            ));
        }
        for r in &vmodel.relations.declares_publish {
            let locus = vmodel
                .entities
                .loci
                .get(r.locus.index())
                .map(|l| l.display.as_str())
                .unwrap_or("");
            rows.push(format!(
                "{{\"verb\": \"publish\", \"subject\": {}, \"via\": \"declaration\", \"locus\": {}{}{}}}",
                quote(subj_pat(r.subject)),
                quote(locus),
                topic_field(&r.declared_topic),
                ep_loc(r.provenance)
            ));
        }
        for r in &vmodel.relations.subscribes {
            rows.push(format!(
                "{{\"verb\": \"subscribe\", \"subject\": {}, \"via\": \"declaration\", \"fn\": {}, \"site\": {}{}{}}}",
                quote(subj_pat(r.subject)),
                quote(fn_disp(r.handler)),
                r.site,
                topic_field(&r.declared_topic),
                ep_loc(r.provenance)
            ));
        }
        rows.sort();
        rows.dedup();
        out.push_str(&format!(
            ",\n  \"endpoints\": [{}]",
            rows.join(", ")
        ));
        // Round 9: the DECLARED-publisher relation as its own
        // typed projection (`declares_publish(locus, subject)`) —
        // the anchor for `via: declaration` publish endpoints,
        // which no site-grained relation shows.
        let mut decl_rows: Vec<String> = vmodel
            .relations
            .declares_publish
            .iter()
            .map(|r| {
                let locus = vmodel
                    .entities
                    .loci
                    .get(r.locus.index())
                    .map(|l| l.display.as_str())
                    .unwrap_or("");
                format!(
                    "{{\"locus\": {}, \"subject\": {}{}{}}}",
                    quote(locus),
                    quote(subj_pat(r.subject)),
                    topic_field(&r.declared_topic),
                    ep_loc(r.provenance)
                )
            })
            .collect();
        decl_rows.sort();
        decl_rows.dedup();
        out.push_str(&format!(
            ",\n  \"declares_publish\": [{}]",
            decl_rows.join(", ")
        ));
        // GH #527 B4 (schema 1.18): the per-locus CONTRACT section
        // — what `hale model diff` compares locus by locus: params,
        // methods, the topics it publishes and subscribes (with the
        // subscription's queue bound), the supervision it declares,
        // and its statically exact instances with their owner and
        // thread domain. Every fact here already lives in the model;
        // the diff needs them grouped by locus, and a diff over
        // artifacts (replayable, both inputs storable as evidence)
        // cannot regroup what the artifact does not carry. Unhashed:
        // a regrouping of shape facts is not new shape.
        {
            let e = &vmodel.entities;
            let r = &vmodel.relations;
            let owner_of = |fid: hale_model::FunctionId| -> Option<hale_model::LocusDeclId> {
                e.functions.get(fid.index()).and_then(|f| f.owner)
            };
            let topic_disp = |t: &Option<hale_model::TopicId>, subj: hale_model::SubjectId| -> String {
                match t {
                    Some(tid) => e.topics.get(tid.index()).map(|tp| tp.display.clone()).unwrap_or_default(),
                    None => format!("\"{}\"", subj_pat(subj)),
                }
            };
            let mut rows: Vec<String> = Vec::new();
            for (li, l) in e.loci.iter().enumerate() {
                let lid = hale_model::LocusDeclId(li as u32);
                let params: Vec<String> = l
                    .params
                    .iter()
                    // author spelling for an imported type (GH #566 F3: a grown
                    // position reads `dna::Leader`, not the mangled symbol)
                    .map(|p| format!("{{\"name\": {}, \"type\": {}}}", quote(&p.name), quote(&demangle_str(&p.type_name))))
                    .collect();
                let mut methods: Vec<String> = r
                    .member_of
                    .iter()
                    .filter(|m| m.locus == lid)
                    .filter_map(|m| e.functions.get(m.function.index()))
                    .map(|f| quote(&f.display))
                    .collect();
                methods.sort();
                methods.dedup();
                let mut publishes: BTreeSet<String> = BTreeSet::new();
                for pr in &r.publishes {
                    if owner_of(pr.function) == Some(lid) {
                        publishes.insert(quote(&topic_disp(&pr.declared_topic, pr.subject)));
                    }
                }
                for dr in &r.declares_publish {
                    if dr.locus == lid {
                        publishes.insert(quote(&topic_disp(&dr.declared_topic, dr.subject)));
                    }
                }
                let mut subscribes: BTreeSet<String> = BTreeSet::new();
                for sr in &r.subscribes {
                    if owner_of(sr.handler) != Some(lid) {
                        continue;
                    }
                    let cap = match sr.capacity {
                        hale_model::Capacity::Unbounded => "null".to_string(),
                        hale_model::Capacity::Bounded(n) => n.to_string(),
                    };
                    let shed = match sr.shed {
                        hale_model::ShedPolicy::None => "none",
                        hale_model::ShedPolicy::DropOld => "drop_old",
                        hale_model::ShedPolicy::DropNew => "drop_new",
                    };
                    subscribes.insert(format!(
                        "{{\"topic\": {}, \"handler\": {}, \"capacity\": {}, \"shed\": {}}}",
                        quote(&topic_disp(&sr.declared_topic, sr.subject)),
                        quote(&fn_disp(sr.handler)),
                        cap,
                        quote(shed)
                    ));
                }
                let mut supervises: Vec<(u32, String)> = r
                    .supervises
                    .iter()
                    .filter(|sv| sv.parent == lid)
                    .map(|sv| {
                        let child = match &sv.child {
                            hale_model::SupervisedRef::Locus(c) => {
                                e.loci.get(c.index()).map(|x| x.display.clone()).unwrap_or_default()
                            }
                            hale_model::SupervisedRef::External(n) => n.clone(),
                        };
                        let retry = match sv.policy.retry_bound {
                            Some(n) => n.to_string(),
                            None => "null".to_string(),
                        };
                        let ops: Vec<String> = sv.policy.ops.iter().map(|o| quote(o)).collect();
                        (
                            sv.authored_ordinal,
                            format!(
                                "{{\"child\": {}, \"error\": {}, \"ops\": [{}], \"retry\": {}}}",
                                quote(&child),
                                quote(&sv.error_type),
                                ops.join(", "),
                                retry
                            ),
                        )
                    })
                    .collect();
                supervises.sort();
                let mut instances: Vec<String> = Vec::new();
                for (ii, inst) in e.locus_instances.iter().enumerate() {
                    if inst.decl != lid {
                        continue;
                    }
                    let iid = hale_model::LocusInstanceId(ii as u32);
                    let owner = r
                        .owns
                        .iter()
                        .find(|o| o.child == iid)
                        .and_then(|o| e.locus_instances.get(o.parent.index()))
                        .map(|p| quote(&p.path))
                        .unwrap_or_else(|| "null".to_string());
                    let domain = r
                        .placed_in
                        .iter()
                        .find(|pl| pl.instance == iid)
                        .and_then(|pl| e.thread_domains.get(pl.domain.index()))
                        .map(|d| quote(&d.name))
                        .unwrap_or_else(|| "null".to_string());
                    instances.push(format!(
                        "{{\"path\": {}, \"owner\": {}, \"domain\": {}}}",
                        quote(&inst.path),
                        owner,
                        domain
                    ));
                }
                instances.sort();
                rows.push(format!(
                    "{{\"locus\": {}, \"sealed\": {}, \"params\": [{}], \"methods\": [{}], \"publishes\": [{}], \"subscribes\": [{}], \"supervises\": [{}], \"instances\": [{}]{}}}",
                    quote(&l.display),
                    l.sealed,
                    params.join(", "),
                    methods.join(", "),
                    publishes.iter().cloned().collect::<Vec<_>>().join(", "),
                    subscribes.iter().cloned().collect::<Vec<_>>().join(", "),
                    supervises.into_iter().map(|(_, s)| s).collect::<Vec<_>>().join(", "),
                    instances.join(", "),
                    ep_loc(l.provenance)
                ));
            }
            rows.sort();
            out.push_str(&format!(
                ",\n  \"contracts\": [{}]",
                rows.join(", ")
            ));
        }
        // GH #528 (schema 1.19): the DECLARED bindings — which topics
        // the main locus routes across a process boundary, on which
        // transport, in which role. A deployment fact of the source
        // that `hale habitat graft` seeds the Journal from and a fleet
        // consumer can read without re-parsing. Unhashed (a binding
        // changes where a message goes, not the model's shape).
        {
            let e = &vmodel.entities;
            let mut rows: Vec<String> = Vec::new();
            for tb in &vmodel.relations.binds {
                let Some(b) = e.bindings.get(tb.binding.index()) else { continue };
                let topic = e.topics.get(tb.topic.index()).map(|t| t.display.clone()).unwrap_or_default();
                let transport = match &b.transport {
                    hale_model::TransportKind::Unix => "unix".to_string(),
                    hale_model::TransportKind::Udp => "udp".to_string(),
                    hale_model::TransportKind::ShmRing => "shm_ring".to_string(),
                    hale_model::TransportKind::Adapter(n) => format!("adapter:{n}"),
                };
                let role = match b.role {
                    hale_model::BindingRole::Listen => "listen",
                    hale_model::BindingRole::Connect => "connect",
                };
                let loss = match b.loss {
                    hale_model::keys::BindingLossBehavior::Drop => "drop",
                    hale_model::keys::BindingLossBehavior::WaitCapable => "wait_capable",
                    hale_model::keys::BindingLossBehavior::Fail => "fail",
                };
                rows.push(format!(
                    "{{\"topic\": {}, \"subject\": {}, \"transport\": {}, \"role\": {}, \"loss\": {}{}}}",
                    quote(&topic),
                    quote(subj_pat(b.subject)),
                    quote(&transport),
                    quote(role),
                    quote(loss),
                    ep_loc(b.provenance)
                ));
            }
            rows.sort();
            rows.dedup();
            out.push_str(&format!(",\n  \"bindings\": [{}]", rows.join(", ")));
        }
    }
    // GH #1592 (schema 1.21): the backends the main locus is observed
    // through (its `std::observe` params), with the endpoint a deployment
    // annotates: a scrape's host, port and path. A value the source
    // computes (another param, an environment read) is `null`: it is known
    // at run, not here. Absent when the program holds none; unhashed, as
    // `bindings` is.
    {
        let rows = observe_rows(&programs);
        if !rows.is_empty() {
            out.push_str(&format!(",\n  \"observe\": [{}]", rows.join(", ")));
        }
    }
    // F.69, GH #2227 (schema 1.23): the listeners the program's declarations
    // build, each with its owner, the address as the checker read it and
    // whether that is loopback. Absent when the program builds none;
    // unhashed, as `observe` is.
    if !vmodel.relations.listens.is_empty() {
        let e = &vmodel.entities;
        let rows: Vec<String> = vmodel
            .relations
            .listens
            .iter()
            .map(|x| {
                let owner = match x.owner {
                    hale_model::EntityRef::Function(f) => e.functions[f.index()].display.clone(),
                    hale_model::EntityRef::LocusDecl(l) => e.loci[l.index()].display.clone(),
                    _ => String::new(),
                };
                let (key, value) = match &x.address {
                    hale_model::ListenAddress::Host(h) => ("host", h),
                    hale_model::ListenAddress::Unix(p) => ("unix", p),
                    hale_model::ListenAddress::Unknown(w) => ("unknown", w),
                };
                let at = match vmodel.provenance.records.get(x.provenance.index()) {
                    Some(hale_model::Provenance::Source { source, span }) => vmodel
                        .provenance
                        .sources
                        .get(source.index())
                        .map(|su| format!(", \"file\": {}, \"span\": [{}, {}]", quote(&su.path), span.0, span.1))
                        .unwrap_or_default(),
                    _ => String::new(),
                };
                format!(
                    "{{\"owner\": {}, \"transport\": {}, \"{}\": {}, \"loopback\": {}{}}}",
                    quote(&owner),
                    quote(&x.transport),
                    key,
                    quote(value),
                    x.address.is_loopback(),
                    at
                )
            })
            .collect();
        out.push_str(&format!(",\n  \"listens\": [{}]", rows.join(", ")));
    }
    // F.69, GH #2224 (schema 1.24): the construction sites the program's
    // declarations hold, each with its owner, the type as resolved and the
    // fields it sets. Nearly every program constructs something, and the
    // rows are a fifth again of a large artifact, so they are stated when a
    // `forbid builds` law reads them and absent otherwise; unhashed, as
    // `listens` is.
    if !vmodel.relations.builds.is_empty() && law_table.rows.iter().any(|r| matches!(r.law, hale_model::ClaimIr::ForbidBuilds { .. })) {
        let e = &vmodel.entities;
        let rows: Vec<String> = vmodel
            .relations
            .builds
            .iter()
            .map(|x| {
                let owner = match x.owner {
                    hale_model::EntityRef::Function(f) => e.functions[f.index()].display.clone(),
                    hale_model::EntityRef::LocusDecl(l) => e.loci[l.index()].display.clone(),
                    _ => String::new(),
                };
                let ty = match &x.ty {
                    hale_model::BuiltType::Known { display, opaque, .. } => format!("\"type\": {}, \"opaque\": {}", quote(display), opaque),
                    hale_model::BuiltType::Unknown(w) => format!("\"unknown\": {}", quote(w)),
                };
                let how = match x.how {
                    hale_model::BuildKind::Literal => "literal",
                    hale_model::BuildKind::Assign => "assign",
                    hale_model::BuildKind::Call => "call",
                };
                let at = match vmodel.provenance.records.get(x.provenance.index()) {
                    Some(hale_model::Provenance::Source { source, span }) => vmodel
                        .provenance
                        .sources
                        .get(source.index())
                        .map(|su| format!(", \"file\": {}, \"span\": [{}, {}]", quote(&su.path), span.0, span.1))
                        .unwrap_or_default(),
                    _ => String::new(),
                };
                let default_of = match &x.default_of {
                    Some(p) => format!(", \"default_of\": {}", quote(p)),
                    None => String::new(),
                };
                format!(
                    "{{\"owner\": {}, {}, \"how\": \"{}\", \"fields\": [{}]{}{}}}",
                    quote(&owner),
                    ty,
                    how,
                    x.fields.iter().map(|f| quote(f)).collect::<Vec<_>>().join(", "),
                    default_of,
                    at
                )
            })
            .collect();
        out.push_str(&format!(",\n  \"builds\": [{}]", rows.join(", ")));
    }
    // F.69, GH #2226 (schema 1.25): the data dependences the program's
    // declarations hold. Every body has a graph, so the section is the
    // largest of the artifact by far; stated when a `forbid flows` law
    // reads it, absent otherwise, and unhashed as `builds` is.
    if law_table.rows.iter().any(|r| matches!(r.law, hale_model::ClaimIr::ForbidFlows { .. })) {
        out.push_str(&format!(",\n  \"flows\": {}", flows_section(vmodel)));
    }
    // F.69, LN4 (schema 1.26): the transition system a temporal law reads,
    // stated when one does, absent otherwise, and unhashed.
    if law_table.rows.iter().any(|r| matches!(r.law, hale_model::ClaimIr::Temporal { .. })) {
        out.push_str(&format!(",\n  \"sys\": {}", sys_section(vmodel)));
    }
    out.push_str(",\n  \"claims\": [\n");
    for o in &outcomes {
        // GH #409: `source` names the constitution an adopted clause
        // came from, absent for one written in this main. It is what
        // makes "product law or environment rail?" answerable by
        // looking, and it is what a workspace check reads to ask
        // whether every entrypoint adopted the shared claimset.
        let src = match &o.source {
            Some(c) => format!(", \"source\": {}", quote(c)),
            None => String::new(),
        };
        out.push_str(&format!(
            "    {{\"name\": {}, \"form\": {}, \"result\": {}, \
             \"ordinal\": {}{}}},\n",
            quote(&o.name),
            quote(&demangle_str(&o.form)),
            quote(o.result.as_str()),
            o.ordinal,
            src
        ));
    }
    trim_trailing_comma(&mut out);
    // #392 §8: every fn-grained certificate — `@effects` asserts,
    // `@phase_effects` contracts, `@budget` in both families —
    // lowered to the claim IR's vocabulary with its verdict, from
    // the same evaluations that gate the build. One schema of
    // record: the artifact carries ALL law, bundle-quantified and
    // fn-grained, in one place. Unhashed like the claim results —
    // rows are law + verdicts, not topology.
    // Effects-family certificates come from the evidence sidecar
    // (Change 6); `@budget` rows keep their old producers until the
    // quantitative engines migrate (JudgmentFamily::Unmigrated).
    let lowered: Vec<crate::effects::LoweredCertificate> =
        projected_lowered
            .iter()
            .map(|r| crate::effects::LoweredCertificate {
                subject: r.subject.clone(),
                form: r.form.clone(),
                result: r.result,
            })
            .collect();
    // Round 6: every lowered row is KEYED to the typed law it
    // evidences — (law ordinal, certificate ordinal). Certificate
    // rows carry theirs from the projection; the legacy budget /
    // quantitative producers are keyed by their form re-rendered
    // from the typed operands (`ClaimRow::budget_lowered_form`),
    // consumed in table order.
    let lowered_keys: Vec<Option<(u32, Option<u32>)>> =
        projected_lowered
            .iter()
            .map(|r| Some((r.ordinal, r.cert)))
            .collect();
    // Change 5h: the budget engines' certificates used to be
    // APPENDED here, keyed back to their law row by a re-rendered
    // form. They now arrive from the projection like every other
    // certificate — the law row carries them, because the evidence
    // sidecar does. Appending them again would duplicate every
    // budget row in `lowered`.
    // Close the `claims` array before opening `lowered` — omitting
    // this emitted a document no standards-compliant JSON parser
    // accepts, for every shape (no claims, one, many, with or
    // without lowered rows). It survived because the artifact tests
    // asserted on substrings and never parsed the whole document;
    // `topology_artifact_is_valid_json` now does.
    out.push_str("  ],\n  \"lowered\": [\n");
    for (r, key) in lowered.iter().zip(lowered_keys.iter()) {
        let keyed = match key {
            Some((o, Some(c))) => {
                format!(", \"ordinal\": {}, \"cert\": {}", o, c)
            }
            Some((o, None)) => format!(", \"ordinal\": {}", o),
            None => String::new(),
        };
        out.push_str(&format!(
            "    {{\"subject\": {}, \"form\": {}, \"result\": {}{}}},\n",
            quote(&demangle_str(&r.subject)),
            quote(&demangle_str(&r.form)),
            quote(r.result.as_str()),
            keyed
        ));
    }
    trim_trailing_comma(&mut out);
    out.push_str("  ]");

    // GH #476 Change 6: the TYPED law section — every lowered
    // ClaimIr row with its judgment family and machine verdict,
    // addressable by ordinal, plus the two digests a consumer
    // checks before trusting external evidence against this
    // artifact. Unhashed by `shape_hash` (law rows are results,
    // not topology), covered by `artifact_digest`.
    // Round 7: `law_digest` is a RECOMPUTABLE canonical fingerprint
    // over the serialized law rows — the rows text parsed and
    // re-serialized through serde_json (BTreeMap keys, compact
    // separators), then fnv1a64 — so a consumer recomputes it from
    // the parsed document, and editing a row while keeping the
    // stale digest refuses. (The ClaimIrTable's internal semantic
    // digest remains the derive-time evidence tie; this field is
    // the EXTERNAL contract.)
    let law_rows_text = {
        let mut rows_out = String::from("[\n");
        for r in &law_rows {
        let prov = match &r.provenance {
            Some((file, a, b)) => format!(
                ", \"file\": {}, \"span\": [{}, {}]",
                quote(file),
                a,
                b
            ),
            None => String::new(),
        };
        let diag_list = |ds: &[(
            String,
            Option<(String, u32, u32)>,
        )]|
         -> String {
            let items: Vec<String> = ds
                .iter()
                .map(|(msg, at)| {
                    let at = match at {
                        Some((file, a, b)) => format!(
                            ", \"file\": {}, \"span\": [{}, {}]",
                            quote(file),
                            a,
                            b
                        ),
                        None => String::new(),
                    };
                    format!(
                        "{{\"message\": {}{}}}",
                        quote(&demangle_str(msg)),
                        at
                    )
                })
                .collect();
            format!("[{}]", items.join(", "))
        };
        let certs = if r.certs.is_empty() {
            String::new()
        } else {
            let cs: Vec<String> = r
                .certs
                .iter()
                .map(|(i, form, res, diags)| {
                    let ev = if diags.is_empty() {
                        String::new()
                    } else {
                        format!(
                            ", \"evidence\": {}",
                            diag_list(diags)
                        )
                    };
                    format!(
                        "{{\"ordinal\": {}, \"form\": {}, \
                         \"result\": {}{}}}",
                        i,
                        quote(&demangle_str(form)),
                        quote(res.as_str()),
                        ev
                    )
                })
                .collect();
            format!(", \"certs\": [{}]", cs.join(", "))
        };
        let evidence = if r.evidence.is_empty() {
            String::new()
        } else {
            format!(
                ", \"evidence\": {}",
                diag_list(&r.evidence)
            )
        };
        // The row's own RENDERED FORM. Admission re-renders it from
        // the typed payload, so editing an operand orphans it — the
        // defense that already covers claims-block rows through the
        // compatibility `claims` section, extended to the
        // annotation-origin families that have no entry there
        // (GH #476 Change 5f: this is what `law.legacy` was
        // providing for rows that imported an outside verdict, and
        // it must not disappear when a family stops importing one).
        let form = match law_table
            .rows
            .iter()
            .find(|lr| lr.ordinal == r.ordinal)
            .and_then(|lr| lr.legacy_form())
        {
            Some(f) => {
                format!(", \"form\": {}", quote(&demangle_str(&f)))
            }
            None => String::new(),
        };
        rows_out.push_str(&format!(
            "      {{\"ordinal\": {}, \"name\": {}, \"origin\": {}, \
             \"family\": {}, \"verdict\": {}, \"law\": {}{}{}{}{}}},\n",
            r.ordinal,
            quote(&demangle_str(&r.name)),
            quote(&r.origin),
            quote(r.family.as_str()),
            quote(r.verdict.as_str()),
            // Verbatim: the payload carries RAW (canonical) and
            // DISPLAY spellings side by side — demangling the
            // whole object would collapse the raw identity.
            r.law,
            form,
            certs,
            evidence,
            prov
        ));
    }
        trim_trailing_comma(&mut rows_out);
        rows_out.push_str("    ]");
        rows_out
    };
    // Round 9: the law-selection ISSUES participate in the digest
    // and the document verdict — no claim error disappears between
    // checking and projection.
    let law_issues_text = {
        let items: Vec<String> = law_issues
            .iter()
            .map(|(msg, at)| {
                let loc = match at {
                    Some((f, a, b)) => format!(
                        ", \"file\": {}, \"span\": [{}, {}]",
                        quote(f),
                        a,
                        b
                    ),
                    None => String::new(),
                };
                format!(
                    "{{\"message\": {}{}}}",
                    quote(&demangle_str(msg)),
                    loc
                )
            })
            .collect();
        format!("[{}]", items.join(", "))
    };
    let law_digest = {
        let rows: serde_json::Value =
            serde_json::from_str(&law_rows_text)
                .expect("the emitter's own law rows parse");
        let issues: serde_json::Value =
            serde_json::from_str(&law_issues_text)
                .expect("the emitter's own issues parse");
        fnv1a64(
            serde_json::to_string(&serde_json::json!({
                "issues": issues,
                "rows": rows,
            }))
            .expect("canonical serialization")
            .as_bytes(),
        )
    };
    out.push_str(",\n  \"law\": {\n");
    out.push_str(&format!(
        "    \"law_digest\": \"{:016x}\",\n",
        law_digest
    ));
    out.push_str(&format!(
        "    \"inputs_digest\": \"{:016x}\",\n",
        law_evidence.inputs_digest
    ));
    // Round 5/6: the FULL law-subject catalogs — annotation
    // subjects resolve against the whole model function table
    // (module fns included), wider than the legacy `sorts.fns`
    // summary universe. Round 6: every catalog entry is a
    // CANONICAL PAIR `{name: raw, display}` — the raw half is the
    // machine join key, and a resolved reference must match one
    // exact pair (cross-row consistency alone cannot anchor a
    // singleton reference).
    {
        // Round 10: function-grain ANALYSIS COVERAGE — the model's
        // `analyzed` bit per function (false for `on_failure`
        // handlers). The analyzed subset
        // must equal `sorts.fns` exactly (the hashed summary
        // universe), which is what anchors the coverage account.
        {
            let mut rows: Vec<String> = vmodel
                .entities
                .functions
                .iter()
                .map(|f| {
                    let kind = match f.kind {
                        hale_model::FunctionKind::Hook => "hook",
                        hale_model::FunctionKind::Method => {
                            "method"
                        }
                        hale_model::FunctionKind::Free => "free",
                        hale_model::FunctionKind::FailureHandler => {
                            "failure"
                        }
                    };
                    let owner = match f.owner {
                        Some(l) => vmodel
                            .entities
                            .loci
                            .get(l.index())
                            .map(|l| {
                                format!(
                                    ", \"owner\": {}",
                                    quote(&l.display)
                                )
                            })
                            .unwrap_or_default(),
                        None => String::new(),
                    };
                    format!(
                        "{{\"name\": {}, \"display\": {}, \"analyzed\": {}, \"summarized\": {}, \"kind\": {}{}}}",
                        quote(&f.name),
                        quote(&f.display),
                        f.analyzed,
                        f.summarized,
                        quote(kind),
                        owner
                    )
                })
                .collect();
            rows.sort();
            rows.dedup();
            out.push_str(&format!(
                "    \"fn_universe\": [{}],\n",
                rows.join(", ")
            ));
        }
        // Loci carry an ANALYZABLE flag: a locus with an executable
        // member the engines did not walk has no engine report for
        // its phase contracts, which judge `uncertified` — a
        // consumer needs the discriminator to
        // hold the two shapes to their exact verdicts. Round 9:
        // the fact is the MODEL's (`LocusDecl::analyzable`) — one
        // authority shared with the evidence layer; this
        // projection never re-walks source.
        {
            let mut rows: Vec<String> = vmodel
                .entities
                .loci
                .iter()
                .map(|l| {
                    format!(
                        "{{\"name\": {}, \"display\": {}, \"analyzable\": {}}}",
                        quote(&l.name),
                        quote(&l.display),
                        l.analyzable
                    )
                })
                .collect();
            rows.sort();
            rows.dedup();
            out.push_str(&format!(
                "    \"loci\": [{}],\n",
                rows.join(", ")
            ));
        }
        // Groups carry their function-grain membership as the
        // judgment reads it (`judgment::group_fn_sets`, the judgment's own
        // expansion, by display): the `groups` section is the AUTHORED selector list,
        // which a reader cannot always resolve (a role's handlers,
        // `program`, a set difference's function-level exclusions), so
        // the claim view shows these instead.
        {
            let sets = crate::judgment::group_fn_sets(vmodel).fns;
            let mut rows: Vec<String> = vmodel
                .entities
                .groups
                .iter()
                .enumerate()
                .map(|(i, g)| {
                    let mut fns: Vec<String> = sets
                        .get(&hale_model::GroupId(i as u32))
                        .into_iter()
                        .flatten()
                        .copied()
                        .map(|f| quote(&vmodel.entities.functions[f.index()].display))
                        .collect();
                    fns.sort();
                    fns.dedup();
                    format!(
                        "{{\"name\": {}, \"display\": {}, \"fns\": [{}]}}",
                        quote(&g.name),
                        quote(&g.display),
                        fns.join(", ")
                    )
                })
                .collect();
            rows.sort();
            rows.dedup();
            out.push_str(&format!("    \"groups\": [{}],\n", rows.join(", ")));
        }
        // Topics carry their wire subject too — the selector
        // binding recomputes candidate sets from these rows with
        // the SAME matching rule the lowering used
        // (`hale_model::bus_ref_matches`).
        let mut topic_rows: Vec<String> = vmodel
            .entities
            .topics
            .iter()
            .map(|t| {
                let subject = vmodel
                    .entities
                    .subjects
                    .get(t.subject.index())
                    .map(|su| su.pattern.as_str())
                    .unwrap_or("");
                format!(
                    "{{\"name\": {}, \"display\": {}, \"subject\": {}}}",
                    quote(&t.name),
                    quote(&t.display),
                    quote(subject)
                )
            })
            .collect();
        topic_rows.sort();
        topic_rows.dedup();
        out.push_str(&format!(
            "    \"topics\": [{}],\n",
            topic_rows.join(", ")
        ));
        // The wire-subject universe — selector SUBJECT candidates
        // resolve against the model's subject table, which is
        // wider than the declared topics (raw publish subjects).
        let mut subject_rows: Vec<&str> = vmodel
            .entities
            .subjects
            .iter()
            .map(|su| su.pattern.as_str())
            .collect();
        subject_rows.sort_unstable();
        subject_rows.dedup();
        out.push_str(&format!(
            "    \"subjects\": [{}],\n",
            subject_rows
                .iter()
                .map(|s| quote(s))
                .collect::<Vec<_>>()
                .join(", ")
        ));
    }
    // …and the effect-class catalog: which user classes are
    // DECLARED and which are cyclic — the facts a consumer needs
    // to independently justify an `invalid` certificate verdict.
    {
        let mut rows: Vec<String> = vmodel
            .entities
            .effect_classes
            .iter()
            .map(|c| {
                format!(
                    "{{\"name\": {}, \"declared\": {}, \"cyclic\": {}}}",
                    quote(&c.name),
                    c.declared,
                    matches!(
                        c.definition,
                        hale_model::EffectClassDefinition::InvalidCycle
                    )
                )
            })
            .collect();
        rows.sort();
        out.push_str(&format!(
            "    \"effect_classes\": [{}],\n",
            rows.join(", ")
        ));
    }
    // Round 6: the typed LEGACY report — the old engines'
    // verdicts for the unmigrated non-budget families (`causes:` /
    // `depends:`), keyed by law ordinal and by the form
    // FINGERPRINT re-rendered from the typed operands. Admission
    // re-renders the fingerprint from the decoded payload: an
    // operand mutation orphans the report entry, so a bare
    // imported verdict cannot survive a payload edit.
    {
        let mut entries: Vec<String> = Vec::new();
        for row in &law_table.rows {
            // A MIGRATED family renders a form (the row states it,
            // and admission re-renders it) but imports no outside
            // verdict, so it claims no entry here.
            if row.family() != hale_model::JudgmentFamily::Unmigrated {
                continue;
            }
            let Some(form) = row.legacy_form() else { continue };
            let Some(vd) = legacy_unmigrated.get(&row.ordinal)
            else {
                continue;
            };
            entries.push(format!(
                "{{\"ordinal\": {}, \"form\": {}, \"result\": {}}}",
                row.ordinal,
                quote(&demangle_str(&form)),
                quote(vd.as_str())
            ));
        }
        out.push_str(&format!(
            "    \"legacy\": [{}],\n",
            entries.join(", ")
        ));
    }
    out.push_str(&format!(
        "    \"issues\": {},\n",
        law_issues_text
    ));
    out.push_str("    \"rows\": ");
    out.push_str(&law_rows_text);
    out.push_str("\n  }");

    // The model's positive completeness account, typed — what the
    // artifact can promise is exact, without reverse-engineering
    // the `unknowns` strings.
    out.push_str(",\n  \"capabilities\": {\n");
    {
        let caps = vmodel.capabilities.vouched_families();
        for (i, (cname, claimed, _)) in caps.iter().enumerate() {
            out.push_str(&format!(
                "    \"{}\": {}{}\n",
                cname,
                claimed,
                if i + 1 == caps.len() { "" } else { "," }
            ));
        }
    }
    out.push_str("  }");

    // Per migrated judgment family: can this model support the
    // family's judgment EXACTLY (`exact`), or do holes degrade it
    // (`degraded` — judgments still run; reachable holes force
    // `uncertified`)?
    out.push_str(",\n  \"adequacy\": {\n");
    {
        let adequacy =
            crate::topology_projection::family_adequacy(&vmodel);
        for (i, (fam, exact)) in adequacy.iter().enumerate() {
            out.push_str(&format!(
                "    \"{}\": {}{}\n",
                fam.as_str(),
                quote(if *exact { "exact" } else { "degraded" }),
                if i + 1 == adequacy.len() { "" } else { "," }
            ));
        }
    }
    out.push_str("  }");

    // GH #409 (review finding 5): WHICH evaluation this artifact
    // certifies. Per-claim `source` answers "where did this clause
    // come from"; it cannot answer "which deployment was this run
    // for". Two environments extending one base can produce
    // identical claim rows, so without this the artifacts of a dev
    // check and a prod check are indistinguishable while certifying
    // different things.
    //
    // Inside the digest-covered body: an evaluation context that
    // could be edited after the fact would certify nothing.
    out.push_str(",\n  \"evaluation\": {\n");
    // The environment this run was for, when one was named. Two
    // environment labels selecting identical law produce equivalent
    // certificates on the `closure` alone — but the prose promised
    // this section says WHICH deployment was certified, and only the
    // label can say that. It is the selection's: the environment the
    // law was selected for.
    if let Some(env) = &laws.environment {
        out.push_str(&format!(
            "    \"environment\": {},\n",
            quote(&env)
        ));
    }
    // `roots` — what was asked for. `closure` — what applied.
    //
    // Both come from the adoption traversal. Deriving them from the
    // `source` of emitted claim rows dropped every constitution that
    // contributes no clause of its own, so a directly-selected
    // `constitution Dev extends Left { }` never appeared at all.
    let mut section = |label: &str, ids: &[crate::claims::ConstitutionIdentity], last: bool| {
        out.push_str(&format!("    \"{}\": [\n", label));
        for (i, id) in ids.iter().enumerate() {
            out.push_str(&format!(
                "      {{\"name\": {}, \"digest\": {}}}{}\n",
                quote(&id.name),
                quote(&id.digest),
                if i + 1 == ids.len() { "" } else { "," }
            ));
        }
        out.push_str(if last { "    ]\n" } else { "    ],\n" });
    };
    section("roots", &identities.roots, false);
    section("closure", &identities.closure, true);
    out.push_str("  }");

    // The document's own verdict (schema 1.4). Every law in this
    // artifact — bundle claims and fn-grained certificates alike —
    // reduces to one field a consumer can read without scanning
    // rows.
    //
    // Composing artifacts across binaries requires "did this
    // component pass?" as a precondition, and reconstructing that by
    // walking two arrays and knowing which verdict strings count as
    // passing is exactly the kind of thing a consumer gets subtly
    // wrong. `Verdict::passed()` is the single definition, and only
    // `holds` passes — `uncertified` does not, because a law that
    // could not be checked has not been satisfied.
    //
    // Note this says nothing about whether the program TYPECHECKS.
    // It does not have to: an artifact is only emitted for a program
    // that does, so its existence already carries that.
    // Change 6: the MACHINE verdicts join the pass condition. For
    // the migrated families the law rows are the judgment's word —
    // stricter than the engine replay in the two documented places
    // (cyclic/undeclared classes ⇒ invalid; attributed-over-hole ⇒
    // uncertified). EVERY application-tier row participates — no
    // family imports an outside verdict any more — so no
    // non-passing law row can coexist with a `clean` document
    // verdict (round 1).
    //
    // The rule is the model's (`hale_model::document_verdict`), the
    // one admission recomputes the field with.
    let document = hale_model::document_verdict(
        outcomes
            .iter()
            .map(|o| o.result)
            .chain(lowered.iter().map(|r| r.result))
            .chain(
                law_rows
                    .iter()
                    .filter(|r| {
                        !matches!(
                            r.family,
                            hale_model::JudgmentFamily::Fleet
                        )
                    })
                    .map(|r| r.verdict),
            )
            .map(hale_model::VerdictIr::from),
        law_issues.len(),
    );
    out.push_str(&format!(
        ",\n  \"verdict\": {}",
        quote(document.as_str())
    ));

    // Integrity (schema 1.3). `shape_hash` is an IDENTITY, not an
    // integrity check: it deliberately covers the model half only,
    // so `topics`, `provenance` and the claim results all sit
    // outside it. That is right for what those sections were for —
    // moving a comment must not churn the model identity — but it
    // leaves two holes the moment anything TRUSTS an artifact it
    // did not produce:
    //
    //   * cross-binary composition joins endpoints on the `topics`
    //     rows (wire subject + payload hash). Verifying `shape_hash`
    //     and then joining on unhashed rows means the join key is
    //     outside the thing that was verified.
    //   * a baseline gate that greps `shape_hash` out of a file can
    //     be defeated by editing that one line — the rest of the
    //     document need not agree with it.
    //
    // So the digest covers the ENTIRE body, results and provenance
    // included, and is the last key: everything preceding it is
    // exactly what was hashed, which makes verification a prefix
    // hash with no need to re-serialize or canonicalize.
    let digest = fnv1a64(out.as_bytes());
    out.push_str(&format!(
        "{}{:016x}\"\n}}\n",
        ARTIFACT_DIGEST_KEY, digest
    ));
    out
}

/// The exact byte sequence introducing the integrity digest. It is
/// the artifact's final key, so everything before this marker is the
/// hashed body. Written once and shared by the emitter and the
/// verifier so the two cannot drift.
pub const ARTIFACT_DIGEST_KEY: &str = ",\n  \"artifact_digest\": \"";

/// Verify an artifact's integrity digest.
///
/// `None` means the document carries no digest — every artifact
/// emitted before schema 1.3. That is reported distinctly from
/// `Some(false)` on purpose: a consumer may choose to accept an
/// older artifact, but it must never mistake "nothing to check"
/// for "checked and intact".
pub fn verify_artifact_digest(artifact: &str) -> Option<bool> {
    // Round 4 (#490): located STRUCTURALLY — the digest is the
    // TOP-LEVEL entry, and the covered body is everything before
    // the comma that terminates the preceding top-level entry
    // (byte-identical to what the emitter hashed). A nested
    // `artifact_digest` inside some section is data, never the
    // verified value.
    let top = scan_top_level(artifact).ok()?;
    let at = top
        .iter()
        .position(|(k, _, _)| k == "artifact_digest")?;
    let body_end = top.get(at.checked_sub(1)?)?.2;
    let body = &artifact[..body_end];
    let entry = &artifact[top[at].1..top[at].2];
    let claimed = entry.split('"').nth(3)?;
    Some(claimed == format!("{:016x}", fnv1a64(body.as_bytes())))
}

/// One RAW STRUCTURAL scan of an artifact document (GH #476
/// Change 7, rounds 3–4). The raw admission pass and the parsed
/// consumption must never disagree, which forces two properties
/// the earlier textual helpers lacked:
///
///  * duplicate object keys are detected on their DECODED names —
///    `"shape\u005fhash"` and `"shape_hash"` are one parsed key,
///    so they are one scanner key (serde's last-wins map would
///    otherwise consume a value the raw pass never verified);
///  * the identity fields are located STRUCTURALLY at the top
///    level — a nested `shape_hash` (or `artifact_digest`) inside
///    some other section is data, never the value the verifiers
///    check.
///
/// Returns the top-level entries in document order:
/// (decoded key, key position, terminator position — the byte
/// index of the `,` or `}` that ends the entry). `Err` names the
/// first duplicated key (any depth) or the malformation.
pub fn scan_top_level(
    doc: &str,
) -> Result<Vec<(String, usize, usize)>, String> {
    fn unescape(raw: &str) -> Option<String> {
        let mut out = String::with_capacity(raw.len());
        let mut it = raw.chars();
        while let Some(c) = it.next() {
            if c != '\\' {
                out.push(c);
                continue;
            }
            match it.next()? {
                '"' => out.push('"'),
                '\\' => out.push('\\'),
                '/' => out.push('/'),
                'b' => out.push('\u{8}'),
                'f' => out.push('\u{c}'),
                'n' => out.push('\n'),
                'r' => out.push('\r'),
                't' => out.push('\t'),
                'u' => {
                    let mut cp = 0u32;
                    for _ in 0..4 {
                        cp = cp * 16
                            + it.next()?.to_digit(16)?;
                    }
                    if (0xD800..0xDC00).contains(&cp) {
                        // Surrogate pair.
                        if it.next()? != '\\'
                            || it.next()? != 'u'
                        {
                            return None;
                        }
                        let mut lo = 0u32;
                        for _ in 0..4 {
                            lo = lo * 16
                                + it.next()?.to_digit(16)?;
                        }
                        if !(0xDC00..0xE000).contains(&lo) {
                            return None;
                        }
                        cp = 0x10000
                            + ((cp - 0xD800) << 10)
                            + (lo - 0xDC00);
                    }
                    out.push(char::from_u32(cp)?);
                }
                _ => return None,
            }
        }
        Some(out)
    }
    enum Scope {
        Object {
            keys: std::collections::BTreeSet<String>,
            expect_key: bool,
        },
        Array,
    }
    let mut stack: Vec<Scope> = Vec::new();
    let mut top: Vec<(String, usize, usize)> = Vec::new();
    let mut open_entry: Option<(String, usize)> = None;
    let mut chars = doc.char_indices().peekable();
    while let Some((i, c)) = chars.next() {
        match c {
            '{' => stack.push(Scope::Object {
                keys: std::collections::BTreeSet::new(),
                expect_key: true,
            }),
            '[' => stack.push(Scope::Array),
            '}' | ']' => {
                if stack.len() == 1 {
                    if let Some((k, pos)) = open_entry.take() {
                        top.push((k, pos, i));
                    }
                }
                stack.pop();
            }
            ',' => {
                if stack.len() == 1 {
                    if let Some((k, pos)) = open_entry.take() {
                        top.push((k, pos, i));
                    }
                }
                if let Some(Scope::Object {
                    expect_key, ..
                }) = stack.last_mut()
                {
                    *expect_key = true;
                }
            }
            '"' => {
                let start = i + 1;
                let mut end = start;
                let mut esc = false;
                for (j, sc) in chars.by_ref() {
                    if esc {
                        esc = false;
                        continue;
                    }
                    match sc {
                        '\\' => esc = true,
                        '"' => {
                            end = j;
                            break;
                        }
                        _ => {}
                    }
                }
                let at_top = stack.len() == 1;
                if let Some(Scope::Object {
                    keys,
                    expect_key,
                }) = stack.last_mut()
                {
                    if *expect_key {
                        *expect_key = false;
                        let key = unescape(&doc[start..end])
                            .ok_or_else(|| {
                                format!(
                                    "malformed string escape in \
                                     key at byte {}",
                                    start
                                )
                            })?;
                        if !keys.insert(key.clone()) {
                            return Err(format!(
                                "duplicate object key `{}`",
                                key
                            ));
                        }
                        if at_top {
                            open_entry = Some((key, i));
                        }
                    }
                }
            }
            _ => {}
        }
    }
    Ok(top)
}

/// The canonical TOP-LEVEL key sequence the emitter writes
/// (GH #476 Change 7, round 5). Order is not JSON pedantry here:
/// it DEFINES the verified hash ranges — `shape_hash` covers the
/// bytes between its entry and `sources`, and `artifact_digest`
/// covers everything before itself — so a document that reorders
/// known keys (or introduces unknown ones) moves modeled facts in
/// or out of the verified ranges and is refused.
const CANONICAL_TOP_LEVEL: &[&str] = &[
    "schema",
    "semantics",
    "shape_hash",
    "sorts",
    "sealed",
    "relations",
    "groups",
    "labels",
    "phases",
    "seeds",
    "effects",
    "supervision",
    "unknowns",
    "endpoint_identity",
    "sources",
    "provenance",
    "topics",
    "endpoints",
    "declares_publish",
    "contracts",
    "bindings",
    "observe",
    "listens",
    "builds",
    "flows",
    "sys",
    "claims",
    "lowered",
    "law",
    "capabilities",
    "adequacy",
    "evaluation",
    "verdict",
    "artifact_digest",
];

/// Enforce the canonical top-level layout on a scanned document:
/// every key known, keys in canonical relative order (absences
/// allowed — a bus-free program has no `endpoint_identity`), and
/// `artifact_digest` the FINAL entry. Run at every consumption
/// boundary right after [`scan_top_level`].
pub fn verify_top_level_order(
    top: &[(String, usize, usize)],
) -> Result<(), String> {
    let mut cursor = 0usize;
    for (k, _, _) in top {
        let Some(pos) =
            CANONICAL_TOP_LEVEL.iter().position(|c| c == k)
        else {
            return Err(format!(
                "unknown top-level key `{}`",
                k
            ));
        };
        if pos < cursor {
            return Err(format!(
                "top-level key `{}` out of canonical order — \
                 order defines the verified hash ranges",
                k
            ));
        }
        cursor = pos + 1;
    }
    match top.last() {
        Some((k, _, _)) if k == "artifact_digest" => Ok(()),
        _ => Err(
            "artifact_digest must be the final top-level entry"
                .to_string(),
        ),
    }
}

/// Recompute the MODEL-HALF hash from the raw artifact text and
/// compare it with the declared `shape_hash` (GH #476 Change 7).
/// Rounds 2 + 4: the field is located STRUCTURALLY at the top
/// level (a nested `shape_hash` is never the checked value), and
/// the model half is exactly the bytes between the top-level
/// `shape_hash` entry and the top-level `sources` entry — the
/// substring the emitter hashed. `None` = the document has no
/// top-level shape_hash / sources to check.
pub fn verify_shape_hash(artifact: &str) -> Option<bool> {
    let top = scan_top_level(artifact).ok()?;
    let sh = top.iter().find(|(k, _, _)| k == "shape_hash")?;
    let sources_at = top
        .iter()
        .position(|(k, _, _)| k == "sources")?;
    // The model half runs from just after the shape_hash entry's
    // terminator (`,` + newline) to the terminator of the entry
    // preceding `sources` — the comma the tail's `,\n  "sources"`
    // begins with.
    let model_start = sh.2 + ",\n".len();
    let model_end = top.get(sources_at.checked_sub(1)?)?.2;
    if model_end <= model_start {
        return None;
    }
    let model = &artifact[model_start..model_end];
    // The declared value: the quoted string after the key.
    let val = artifact[sh.1..sh.2]
        .split('"')
        .nth(3)?;
    Some(val == format!("{:016x}", fnv1a64(model.as_bytes())))
}
pub(crate) fn join_str<'a>(items: impl Iterator<Item = &'a String>) -> String {
    items
        .map(|s| quote(s))
        .collect::<Vec<_>>()
        .join(", ")
}

/// Minimal JSON string escaping — names are identifiers and wire
/// subjects, but fail-closed on the full set anyway.
/// The `observe` section's rows: one per observe backend a main locus
/// holds as a param (`observe_expand::backends`), each endpoint field as
/// its literal writes it, its declaration's default, or `null` when the
/// source computes it (a read of another param, an environment read).
fn observe_rows(programs: &[&Program]) -> Vec<String> {
    let declares = programs.iter().flat_map(|p| p.items.iter()).any(|item| {
        matches!(item, TopDecl::Locus(l) if l.is_main && !crate::observe_expand::backends(l).is_empty())
    });
    if !declares {
        return Vec::new();
    }
    // the literal's value of a field, or its declaration's default
    let lit = |e: &Expr| -> String {
        match e {
            Expr::Literal(Literal::Int(n), _) => n.to_string(),
            Expr::Literal(Literal::String(v), _) => quote(v),
            _ => "null".to_string(),
        }
    };
    // the backends are the stdlib's, declared in `observe.hl`
    let stdlib: Option<Program> = hale_syntax::parse_source(hale_stdlib::OBSERVE_SOURCE).ok();
    let decl_default = |locus: &str, field: &str| -> Option<String> {
        stdlib.iter().flat_map(|p| p.items.iter()).find_map(|item| match item {
            TopDecl::Locus(l) if l.name.name == locus => l.members.iter().find_map(|m| match m {
                LocusMember::Params(pb) => pb.params.iter().find(|p| p.name.name == field).map(|p| match &p.init {
                    ParamInit::Value(e) => lit(e),
                    _ => "null".to_string(),
                }),
                _ => None,
            }),
            _ => None,
        })
    };
    let mut rows = Vec::new();
    for p in programs {
        for item in p.items.iter() {
            let TopDecl::Locus(l) = item else { continue };
            if !l.is_main {
                continue;
            }
            for b in crate::observe_expand::backends(l) {
                let (backend, locus, fields): (&str, &str, &[&str]) = match b.kind {
                    "metrics" => ("std::observe::Scrape", "__StdObserveScrape", &["host", "port", "path"]),
                    "events" => ("std::observe::Otlp", "__StdObserveOtlp", &["endpoint"]),
                    _ => continue,
                };
                let inits: &[hale_syntax::ast::StructInit] = match b.literal {
                    Some(Expr::Struct { inits, .. }) => inits,
                    _ => &[],
                };
                let mut row = format!(
                    "{{\"param\": {}, \"kind\": {}, \"backend\": {}",
                    quote(b.param),
                    quote(b.kind),
                    quote(backend)
                );
                for f in fields {
                    let v = inits
                        .iter()
                        .find(|i| i.name.name == *f)
                        .map(|i| lit(&i.value))
                        .or_else(|| decl_default(locus, f))
                        .unwrap_or_else(|| "null".to_string());
                    row.push_str(&format!(", {}: {}", quote(f), v));
                }
                row.push('}');
                rows.push(row);
            }
        }
    }
    rows.sort();
    rows
}

pub(crate) fn quote(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                out.push_str(&format!("\\u{:04x}", c as u32))
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// Drop the trailing ",\n" of the last array element (valid JSON).
pub(crate) fn trim_trailing_comma(s: &mut String) {
    if s.ends_with(",\n") {
        s.truncate(s.len() - 2);
        s.push('\n');
    }
}

/// FNV-1a, 64-bit — the runtime's hash family (lotus_obs.c uses
/// FNV for the per-topic payload shape); deterministic, dependency-
/// free, stable across platforms.
pub(crate) fn fnv1a64(bytes: &[u8]) -> u64 {
    hale_graph::identity::fnv64(bytes)
}

/// F.69, GH #2226: the artifact's `flows` section — each row by its owner
/// as the model displays it. A node is written `param 0`, `self`, `ret`,
/// `arg 3.1` (call 3's second argument), `recv 3`, `result 3`, `read 5`,
/// `value 2` or `store 1`.
fn flows_section(m: &hale_model::ApplicationModel) -> String {
    use hale_model::{FlowCallee, FlowDetail, FlowNode, FlowType};
    let e = &m.entities;
    let owner = |o: &hale_model::EntityRef| match o {
        hale_model::EntityRef::Function(f) => e.functions[f.index()].display.clone(),
        hale_model::EntityRef::LocusDecl(l) => e.loci[l.index()].display.clone(),
        _ => String::new(),
    };
    let node = |n: &FlowNode| match n {
        FlowNode::Param(i) => format!("param {i}"),
        FlowNode::SelfValue => "self".to_string(),
        FlowNode::Ret => "ret".to_string(),
        FlowNode::Arg { call, index } => format!("arg {call}.{index}"),
        FlowNode::Receiver { call } => format!("recv {call}"),
        FlowNode::Result { call } => format!("result {call}"),
        FlowNode::Read { site } => format!("read {site}"),
        FlowNode::Value { site } => format!("value {site}"),
        FlowNode::Store { site } => format!("store {site}"),
    };
    let nodes: Vec<String> = m
        .relations
        .flow_nodes
        .iter()
        .map(|x| {
            let ty = match &x.ty {
                Some(FlowType::Typed(ns)) => format!(", \"holds\": [{}]", ns.iter().map(|n| quote(n)).collect::<Vec<_>>().join(", ")),
                Some(FlowType::Untyped(w)) => format!(", \"untyped\": {}", quote(w)),
                None => String::new(),
            };
            let detail = match &x.detail {
                FlowDetail::Plain => String::new(),
                FlowDetail::Read { receiver, field } => format!(
                    ", \"receiver\": {}, \"field\": {}",
                    receiver.as_deref().map_or_else(|| "null".to_string(), quote),
                    quote(field)
                ),
                FlowDetail::Note(w) => format!(", \"note\": {}", quote(w)),
            };
            format!("{{\"owner\": {}, \"node\": {}{ty}{detail}}}", quote(&owner(&x.owner)), quote(&node(&x.node)))
        })
        .collect();
    let calls: Vec<String> = m
        .relations
        .flow_calls
        .iter()
        .map(|c| {
            let callee = match &c.callee {
                FlowCallee::Function(f) => format!("\"fn\": {}", quote(&e.functions[f.index()].display)),
                FlowCallee::Outside(p) => format!("\"outside\": {}", quote(p)),
                FlowCallee::Unknown(w) => format!("\"unknown\": {}", quote(w)),
            };
            format!("{{\"owner\": {}, \"call\": {}, {callee}}}", quote(&owner(&c.owner)), c.call)
        })
        .collect();
    let edges: Vec<String> = m
        .relations
        .flow_edges
        .iter()
        .map(|x| format!("[{}, {}, {}]", quote(&owner(&x.owner)), quote(&node(&x.from)), quote(&node(&x.to))))
        .collect();
    format!(
        "{{\"nodes\": [{}], \"calls\": [{}], \"edges\": [{}]}}",
        nodes.join(", "),
        calls.join(", "),
        edges.join(", ")
    )
}

/// F.69, LN4: the artifact's `sys` section — the transition rows, the
/// principals each instance runs under, and the system read off them.
fn sys_section(m: &hale_model::ApplicationModel) -> String {
    use hale_model::Trigger;
    let e = &m.entities;
    let sys = crate::sys::derive(m);
    let counters: Vec<String> = (0..sys.vars.len()).map(|v| quote(&sys.describe(m, v))).collect();
    let fn_name = |f: &hale_model::FunctionId| quote(&e.functions[f.index()].display);
    let transitions: Vec<String> = m
        .relations
        .transitions
        .iter()
        .enumerate()
        .map(|(i, t)| {
            let locus = t.locus.map_or_else(|| "null".to_string(), |l| quote(&e.loci[l.index()].display));
            let trigger = match &t.trigger {
                Trigger::Main => "main".to_string(),
                Trigger::Settle => "settle".to_string(),
                Trigger::Birth => "birth".to_string(),
                Trigger::Run => "run".to_string(),
                Trigger::Teardown => "teardown".to_string(),
                Trigger::Hook { phase } => phase.clone(),
                Trigger::Deliver { .. } => "deliver".to_string(),
                Trigger::Failure { .. } => "failure".to_string(),
                Trigger::Serve { .. } => "serve".to_string(),
                Trigger::Ingress { .. } => "ingress".to_string(),
            };
            let outputs: Vec<String> = t
                .outputs
                .iter()
                .map(|o| {
                    format!(
                        "{{\"subject\": {}, \"lo\": {}, \"hi\": {}}}",
                        quote(&crate::sys::subject_display(m, o.subject)),
                        o.lo,
                        o.hi.map_or_else(|| "null".to_string(), |h| h.to_string())
                    )
                })
                .collect();
            let unknown = t.unknown.as_ref().map_or_else(String::new, |u| format!(", \"unknown\": {}", quote(u)));
            format!(
                "{{\"row\": {}, \"locus\": {}, \"trigger\": \"{}\", \"step\": {}, \"functions\": [{}], \"outputs\": [{}], \"spawns\": [{}], \"writes\": [{}]{}}}",
                i,
                locus,
                trigger,
                quote(&crate::sys::describe_transition(m, i)),
                t.functions.iter().map(fn_name).collect::<Vec<_>>().join(", "),
                outputs.join(", "),
                t.spawns.iter().map(|l| quote(&e.loci[l.index()].display)).collect::<Vec<_>>().join(", "),
                t.writes.iter().map(|w| quote(w)).collect::<Vec<_>>().join(", "),
                unknown
            )
        })
        .collect();
    let runs_under: Vec<String> = m
        .relations
        .runs_under
        .iter()
        .map(|r| {
            format!(
                "{{\"instance\": {}, \"principal\": {}, \"declared\": {}}}",
                quote(&e.locus_instances[r.instance.index()].path),
                quote(&e.principals[r.principal.index()].name),
                r.declared
            )
        })
        .collect();
    let lin = |l: &crate::sys::Lin| {
        format!(
            "{{\"terms\": [{}], \"const\": {}}}",
            l.terms.iter().map(|(v, c)| format!("[{}, {}]", v, c)).collect::<Vec<_>>().join(", "),
            l.konst
        )
    };
    let steps: Vec<String> = sys
        .steps
        .iter()
        .map(|st| {
            let effect: Vec<String> = st
                .effect
                .iter()
                .map(|x| format!("[{}, {}, {}]", x.var, x.lo, x.hi.map_or_else(|| "null".to_string(), |h| h.to_string())))
                .collect();
            let send = st.send.map_or_else(String::new, |sub| format!(", \"send\": {}", quote(&crate::sys::subject_display(m, sub))));
            format!(
                "{{\"row\": {}{}, \"guard\": [{}], \"effect\": [{}], \"teardown\": {}}}",
                st.transition,
                send,
                st.guard.iter().map(lin).collect::<Vec<_>>().join(", "),
                effect.join(", "),
                st.teardown
            )
        })
        .collect();
    format!(
        "{{\"counters\": [{}], \"transitions\": [{}], \"runs_under\": [{}], \"steps\": [{}]}}",
        counters.join(", "),
        transitions.join(", "),
        runs_under.join(", "),
        steps.join(", ")
    )
}
