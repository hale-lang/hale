//! LAW SELECTION — which claims exist, over which entities.
//!
//! This file used to be the claim EVALUATOR too: ~1900 lines that
//! walked the program and returned a verdict per clause, in
//! parallel with the judgment engines answering the same questions
//! over the canonical model. GH #476 removed that duplication one
//! family at a time (Changes 5a–5h), and Change 10 deleted what was
//! left. `hale check` and the artifact read one judgment now.
//!
//! What stays is everything that runs BEFORE a verdict exists:
//!
//!   * **enumeration** — which clauses the bundle declares, across
//!     the world tier (a main locus's `claims { }`) and the library
//!     tier (a seed swearing about its own boundary);
//!   * **adoption** — constitutions, their closures, and the
//!     normalized digest that gives each an identity independent of
//!     its name;
//!   * **group resolution** — who a selector names, and whether the
//!     result is judgable at all (an unknown member and an
//!     undeclared-empty group are both refusals, and a law over a
//!     refused domain has no witness);
//!   * the small **vocabulary** helpers the model builder calls, so
//!     the model's effect columns are computed here once rather
//!     than approximated there.
//!
//! Selection is deliberately not a judgment. It reads clause text,
//! adoption, and membership — never the bus graph, and never an
//! effect walk, and its entry points take no graph.

use std::collections::{BTreeMap, BTreeSet};

use hale_syntax::ast::*;
use hale_syntax::Diag;

use crate::alloc_summary::{AllocSummary, Callee, FnKey};
use hale_model::GroupSelection;
use crate::effects::close;



/// THE law-selection result: the clauses selected, and every
/// diagnostic selection produced.
///
/// GH #476 Change 9 review: `selection_diags` and `lower_claims`
/// were BOTH doing selection, and doing different amounts of it.
/// The lowering called `enumerate_clauses` alone, so it saw
/// constitution problems but not group resolution — an unknown
/// group member failed `hale check` while the artifact recorded no
/// issue for it and could serialize the dependent law as `holds`.
/// The checker and the document then gave opposite machine-readable
/// answers about the same program, which is worse than the two
/// implementations this change set out to delete.
///
/// One result, three consumers: the check reports `diags`, the
/// lowering turns `claims` into rows and carries `groups` with them,
/// and the artifact projects `adoption` to identities
/// ([`LawSelection::identities`]). The issues cover clause
/// enumeration AND group resolution AND vacuity.
///
/// F.40 phase 4, A2: it is computed once per snapshot, a family cell
/// (`Snapshot::demand_law_selection`), and handed to each reader;
/// every reader used to run selection again for itself (four runs for
/// one `hale check --dump-topology`). A bundle no snapshot holds (the
/// test entries) selects for itself through [`select_laws`].
#[derive(Debug, Clone)]
pub struct LawSelection {
    /// Additional proof search requested by this judgment. It is not
    /// part of a proposition or of the application model.
    pub derive_theorems: bool,
    /// The clauses selected, in authored order: the world tier's, the
    /// adopted constitutions', then the library tier's.
    pub claims: Vec<ClaimDecl>,
    /// claim name → originating constitution (adopted clauses).
    pub origins: BTreeMap<String, String>,
    /// claim name → attribution alias (library-tier clauses).
    pub library: BTreeMap<String, Option<String>>,
    /// The constitutions adopted: the roots named and their closure.
    pub adoption: AdoptionInfo,
    /// Every diagnostic selection produced, in the author's spelling.
    pub diags: Vec<Diag>,
    /// Per-group outcome, by RAW name — carried, never re-derived.
    pub groups: BTreeMap<String, GroupSelection>,
    /// The deployment environment the selection was made for (GH
    /// #409): the artifact's `evaluation.environment`, carried here as
    /// data because the binding is an input of selection itself (an
    /// injected constitution's diagnostics name it).
    pub environment: Option<String>,
}

impl LawSelection {
    /// The identities of the constitutions adopted — GH #409's
    /// normalized-closure digests — projected from the adoption over
    /// `programs`, the programs selection read (whose declarations the
    /// digests cover). The artifact's `evaluation.roots` and `closure`
    /// read it, and the environment matrix compares the roots.
    pub fn identities(&self, programs: &[&Program]) -> Adoption {
        adoption_identities(programs, &self.adoption)
    }
}

/// GH #476 Change 9 — LAW SELECTION only: which laws exist at all,
/// for the environment `env` binds.
///
/// Clause enumeration (constitutions: unknown, cyclic, illegally
/// adopted, colliding), group resolution (a member naming nothing,
/// a group resolving to nothing without `may_be_empty`), and the
/// library/world tier rule. These are questions about the claim
/// SURFACE, and this module is their one authority.
///
/// What it deliberately does NOT do is judge. Verdicts — and the
/// validation diagnostics that precede them — come from the
/// judgment engines over the canonical model
/// (`judgment::claim_law_diags_over`). Before Change 9 both halves lived
/// here AND in the engines, and `hale check` read this copy while
/// the artifact read the other.
///
/// Demangles cross-seed symbols in the diagnostics so witnesses name
/// what the author wrote.
pub fn select_laws(
    programs: &[&Program],
    import_renames: &[(Vec<String>, String)],
    env: &EnvBinding,
) -> LawSelection {
    let mut selection = claims_report_inner(programs, import_renames, env);
    crate::stdlib_bodies::demangle_imports(&mut selection.diags, import_renames);
    for d in &mut selection.diags {
        if d.kind == hale_syntax::error::DiagKind::Type {
            d.kind = hale_syntax::error::DiagKind::Claim;
        }
    }
    selection
}

/// GH #409 (review finding 3): a constitution's identity is its
/// NORMALIZED CLOSURE, not its display name.
///
/// Constitution names are flat and unmangled so diagnostics can cite
/// them as written. That is right for display and useless for
/// identity: two seeds can each declare `Core` with different
/// clauses, and an environment binding a bare name would accept
/// either. The matrix would then have proved "each entrypoint had
/// SOME constitution called Core" — not "every entrypoint was
/// evaluated against one shared claimset".
///
/// The digest covers the constitution's own clauses (name + rendered
/// form, sorted) and, recursively, its bases' digests. Two
/// declarations agree iff their whole closure agrees.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConstitutionIdentity {
    pub name: String,
    pub digest: String,
}


/// Resolve an adoption's names to identities (name + normalized
/// closure digest): [`LawSelection::identities`].
fn adoption_identities(
    programs: &[&Program],
    adoption: &AdoptionInfo,
) -> Adoption {
    let mut consts: Vec<&ConstitutionDecl> = Vec::new();
    fn walk<'a>(items: &'a [TopDecl], out: &mut Vec<&'a ConstitutionDecl>) {
        for i in items {
            match i {
                TopDecl::Constitution(c) => out.push(c),
                _ => {}
            }
        }
    }
    for p in programs {
        walk(&p.items, &mut consts);
    }
    let by_name: BTreeMap<&str, &ConstitutionDecl> =
        consts.iter().map(|c| (c.name.name.as_str(), *c)).collect();
    let id_of = |n: &String| ConstitutionIdentity {
        name: n.clone(),
        digest: constitution_digest(n, &by_name, &mut Vec::new()),
    };
    Adoption {
        roots: adoption.roots.iter().map(&id_of).collect(),
        closure: adoption.closure.iter().map(&id_of).collect(),
    }
}

/// The identities an evaluation adopted: the roots it named directly,
/// and the whole closure those roots reach.
///
/// A consumer needs both. `roots` is what the manifest asked for, so
/// it is what a matrix must compare across entrypoints; `closure` is
/// the law that actually applied.
#[derive(Debug, Default, Clone)]
pub struct Adoption {
    pub roots: Vec<ConstitutionIdentity>,
    pub closure: Vec<ConstitutionIdentity>,
}

/// FNV-1a/64 over the normalized closure. Same family as the
/// artifact's other identities, and dependency-free.
fn constitution_digest(
    name: &str,
    by_name: &BTreeMap<&str, &ConstitutionDecl>,
    stack: &mut Vec<String>,
) -> String {
    if stack.iter().any(|s| s == name) {
        return "cycle".to_string();
    }
    let Some(cd) = by_name.get(name) else {
        return "unresolved".to_string();
    };
    stack.push(name.to_string());
    // Dedup the bases. Expansion already visits each constitution
    // once, so `extends Core, Core` and `extends Core` have identical
    // evaluated clauses — hashing the base twice gave them different
    // digests, which would report a false mismatch between two
    // semantically identical closures. Fail-closed, but it means the
    // value called a NORMALIZED closure was not normalized.
    let mut bases: Vec<&str> =
        cd.extends.iter().map(|b| b.name.as_str()).collect();
    bases.sort_unstable();
    bases.dedup();
    let mut parts: Vec<String> = bases
        .iter()
        .map(|b| constitution_digest(b, by_name, stack))
        .collect();
    parts.sort();
    let mut own: Vec<String> = cd
        .entries
        .iter()
        .map(|e| format!("{}={}", e.name.name, render_form(&e.form)))
        .collect();
    own.sort();
    parts.extend(own);
    stack.pop();
    let joined = parts.join(";");
    format!("{:016x}", hale_graph::identity::fnv64(joined.as_bytes()))
}


/// A resolved group: the decls it names, projected to the fn grain.
///
/// Groups name DECLARED PROGRAM ELEMENTS (loci, free fns); each claim
/// projects them onto the sorts its relation needs. `reaches`
/// evaluates over the fn-grained path graph — a locus member projects
/// to all of its methods and lifecycle hooks (everything the
/// summary holds under its name), which only ever ADDS sources and
/// sinks: the conservative direction.
#[derive(Default)]
struct ResolvedGroup {
    /// Number of decls (not fns) the group resolved to — vacuity is
    /// judged at the decl grain. A group naming one fn-less locus is
    /// non-empty even though its fn projection is.
    decl_count: usize,
    may_be_empty: bool,
    /// Locus names in the group (for projection + display).
    loci: BTreeSet<String>,
    /// Free fns in the group.
    free_fns: BTreeSet<String>,
    /// Stdlib modules in the group (`std::log`): their bodies are
    /// absorbed stdlib interiors, never entities of the model.
    std_modules: BTreeSet<String>,
    /// The handlers a `role R` member names, `(locus, method)` (the
    /// locus empty for a free fn): a difference whose base holds a role
    /// keeps them (F.69, GH #2223).
    handlers: BTreeSet<(String, String)>,
}

impl ResolvedGroup {


}



/// What a deployment environment contributed to this evaluation: its
/// label, and the constitutions it required.
///
/// An input of selection, passed as data ([`select_laws`]): the
/// snapshot builds it from its configuration's environment, so a
/// selection is explained by its own snapshot's environment whatever
/// was loaded since (outside review of #1283, finding 1). It used to
/// be a thread-local each demand and each serialization was wrapped
/// in; F.40 phase 4, A2 left it no reader.
#[derive(Debug, Default, Clone)]
pub struct EnvBinding {
    pub name: Option<String>,
    /// Constitutions injected by the manifest rather than written in
    /// source. Kept so a diagnostic about one can say WHERE it was
    /// required from — without this, "unknown constitution `Prod`"
    /// points at a `main locus` containing no `adopt` line at all,
    /// and the author has no way to know the manifest asked for it.
    pub injected: Vec<String>,
}

fn injected_from_manifest(env: &EnvBinding, name: &str) -> Option<String> {
    if env.injected.iter().any(|i| i == name) {
        Some(match &env.name {
            Some(env) => format!(
                ". `[environments.{}]` in hale.toml requires it — \
                 this entrypoint cannot see a declaration, so \
                 either import the seed that declares it or fix \
                 the manifest",
                env
            ),
            None => ". It was required by hale.toml".to_string(),
        })
    } else {
        None
    }
}

/// GH #409: what an evaluation adopted.
///
/// `roots` are the constitutions named directly (by source `adopt`
/// lines and by `--env` injection); `closure` is every constitution
/// reached from them. Both come from the adoption traversal, never
/// from inspecting which claims happened to be emitted.
#[derive(Debug, Default, Clone)]
pub struct AdoptionInfo {
    pub roots: Vec<String>,
    pub closure: Vec<String>,
}

/// GH #409: expand a main's `adopt` lines into its claim set,
/// returning claim-name → originating constitution.
///
/// Composition is UNION. A derived constitution may add clauses and
/// may not replace one, which is enforced by the collision rule
/// below: the same claim name arriving from two different origins is
/// an error. That is what makes weakening *unexpressible* rather
/// than merely discouraged — a stricter bound is a second named
/// claim that coexists with the inherited one, and both are checked.
fn expand_adoptions(
    consts: &[&ConstitutionDecl],
    adopts: &[Ident],
    lib_adopts: &[Ident],
    env: &EnvBinding,
    claims: &mut Vec<ClaimDecl>,
    diags: &mut Vec<Diag>,
    info: &mut AdoptionInfo,
) -> BTreeMap<String, String> {
    let mut origins: BTreeMap<String, String> = BTreeMap::new();

    // A library seed may DECLARE a constitution — that is how one is
    // shared — but adopting is the closing world's act, because
    // adoption is what fixes which world the clauses are evaluated
    // against.
    for a in lib_adopts {
        diags.push(Diag::ty(
            a.span,
            format!(
                "`adopt {}` is only legal in a `main locus`'s \
                 `claims` block. A constitution is evaluated against \
                 a CLOSED world, and a library seed does not close \
                 one — declare the constitution here and adopt it in \
                 each entrypoint",
                a.name
            ),
        ));
    }

    let mut by_name: BTreeMap<&str, &ConstitutionDecl> = BTreeMap::new();
    for c in consts {
        if let Some(prev) = by_name.insert(c.name.name.as_str(), c) {
            diags.push(Diag::ty(
                c.name.span,
                format!(
                    "constitution `{}` is declared twice — the second \
                     would silently shadow the first, and a claimset \
                     cited by name must resolve to one thing",
                    prev.name.name
                ),
            ));
        }
    }
    if adopts.is_empty() {
        return origins;
    }

    // Expansion, depth-first, deduped by CONSTITUTION. A diamond
    // (two bases sharing one) contributes the shared base's clauses
    // exactly once — dedup by origin, not by claim name, so a real
    // collision between two distinct origins still surfaces below.
    let mut done: BTreeSet<String> = BTreeSet::new();
    let mut collected: Vec<(String, ClaimDecl)> = Vec::new();
    fn visit(
        name: &Ident,
        by_name: &BTreeMap<&str, &ConstitutionDecl>,
        env: &EnvBinding,
        done: &mut BTreeSet<String>,
        stack: &mut Vec<String>,
        out: &mut Vec<(String, ClaimDecl)>,
        diags: &mut Vec<Diag>,
    ) {
        if stack.contains(&name.name) {
            diags.push(Diag::ty(
                name.span,
                format!(
                    "constitution `{}` extends itself, directly or \
                     through {}",
                    name.name,
                    stack.join(" -> ")
                ),
            ));
            return;
        }
        if !done.insert(name.name.clone()) {
            return; // already contributed (diamond)
        }
        let Some(cd) = by_name.get(name.name.as_str()) else {
            let mut msg = format!(
                "unknown constitution `{}` — nothing declares it",
                name.name
            );
            // Manifest provenance: an injected adoption has no source
            // line, so the span points at the main locus and the
            // author sees no `adopt` to explain the error.
            if let Some(extra) = injected_from_manifest(env, &name.name) {
                msg.push_str(&extra);
            }
            if let Some(near) = by_name.keys().find(|k| {
                k.len().abs_diff(name.name.len()) <= 2
                    && k.chars().next() == name.name.chars().next()
            }) {
                msg.push_str(&format!(". Did you mean `{}`?", near));
            }
            diags.push(Diag::ty(name.span, msg));
            return;
        };
        stack.push(name.name.clone());
        for base in &cd.extends {
            visit(base, by_name, env, done, stack, out, diags);
        }
        stack.pop();
        for e in &cd.entries {
            out.push((cd.name.name.clone(), e.clone()));
        }
    }
    let mut stack = Vec::new();
    for a in adopts {
        if !info.roots.contains(&a.name) {
            info.roots.push(a.name.clone());
        }
        visit(
            a,
            &by_name,
            env,
            &mut done,
            &mut stack,
            &mut collected,
            diags,
        );
    }
    // The EFFECTIVE closure comes from the traversal, which visits
    // every constitution reached — directly adopted roots, empty
    // composition constitutions, intermediates, bases, and
    // diamond-deduplicated ancestors alike.
    //
    // Deriving it instead from the `source` of emitted claim rows
    // silently dropped any constitution that contributes no clause of
    // its own. `constitution Dev extends Left { }` was then absent
    // from the artifact and from the matrix's identity comparison —
    // so two entrypoints resolving the SAME `Dev` to different bases
    // shared no comparison key and passed. Pure composition is not an
    // edge case; #415's own corpus fixture uses it.
    info.closure = done.iter().cloned().collect();

    // Collisions. Claim names are the contract of record — cited in
    // reviews, in diagnostics, in the artifact — and are deliberately
    // never mangled, so they are one flat namespace.
    let local: BTreeSet<String> =
        claims.iter().map(|c| c.name.name.clone()).collect();
    for (origin, decl) in &collected {
        if local.contains(&decl.name.name) {
            diags.push(Diag::ty(
                decl.name.span,
                format!(
                    "claim `{}` is declared in this main AND adopted \
                     from constitution `{}`. A local clause cannot \
                     replace an adopted one — that is how a law gets \
                     quietly weakened. Rename one; a stricter \
                     variant is a separate named claim",
                    decl.name.name, origin
                ),
            ));
            continue;
        }
        match origins.get(&decl.name.name) {
            Some(prev) if prev != origin => {
                diags.push(Diag::ty(
                    decl.name.span,
                    format!(
                        "claim `{}` is declared by two constitutions, \
                         `{}` and `{}`. Composition is union, so a \
                         name must mean one thing across the whole \
                         adopted set",
                        decl.name.name, prev, origin
                    ),
                ));
            }
            // Same origin, same name. Diamond duplication is already
            // handled by the constitution-level `done` set, so a
            // constitution's entries are collected exactly once —
            // which means reaching here can only be TWO clauses
            // declared with one name inside a single constitution.
            // Skipping it silently dropped the second clause and let
            // the build pass while a law the author wrote went
            // unchecked.
            Some(_) => {
                diags.push(Diag::ty(
                    decl.name.span,
                    format!(
                        "constitution `{}` declares claim `{}` twice. \
                         The second would silently replace nothing and \
                         go unchecked — claim names are the contract \
                         of record, so one name means one clause",
                        origin, decl.name.name
                    ),
                ));
            }
            None => {
                origins.insert(
                    decl.name.name.clone(),
                    origin.clone(),
                );
                claims.push(decl.clone());
            }
        }
    }
    origins
}

/// The clause universe — the ONE enumeration of every claims-block
/// law the evaluator sees: this main's world tier, adopted
/// constitution clauses (#409), and library-tier top-level blocks
/// (#392 thread 2), plus the group declarations and adoption info
/// the evaluation needs. Extracted from `claims_report_inner` so
/// the `ClaimIr` lowering (GH #476 Change 4) walks EXACTLY the
/// clauses the evaluator walks — two enumerations would drift.
pub(crate) struct ClauseUniverse<'a> {
    pub claims: Vec<ClaimDecl>,
    /// claim name → originating constitution (adopted clauses).
    pub origins: BTreeMap<String, String>,
    /// claim name → attribution alias (library-tier clauses).
    pub library: BTreeMap<String, Option<String>>,
    pub group_decls: Vec<&'a GroupDecl>,
    pub adoption: AdoptionInfo,
    pub diags: Vec<Diag>,
}

/// The clauses law selection SELECTED, in authored order, each
/// with the constitution it was adopted from (`None` for a
/// main-block or library-tier clause).
///
/// Change 10: the lowering's parity obligation used to be stated
/// against the evaluator's outcome list. That was always a proxy —
/// the evaluator walked exactly the selected clauses — and the
/// evaluator is gone. This is the thing it was standing in for.
pub fn selected_clauses(
    programs: &[&Program],
    import_renames: &[(Vec<String>, String)],
) -> Vec<(String, Option<String>)> {
    // Which clauses are selected does not depend on the environment's
    // label: the binding only words a diagnostic, and none is read here.
    let u = enumerate_clauses(programs, import_renames, &EnvBinding::default());
    u.claims
        .iter()
        .map(|c| {
            (
                c.name.name.clone(),
                u.origins.get(&c.name.name).cloned(),
            )
        })
        .collect()
}

/// The groups the clauses of `programs` name without declaring: the
/// built-in [`PROGRAM_GROUP`], and each stdlib module written inline
/// after `avoiding` (`std::log::*`, the group of that one member, named
/// by its spelling). Every clause is read, a constitution's included,
/// so an adopted law finds them in the adopting world; a clause no
/// world adopts costs an unused group row, never a law.
///
/// Each is one declaration per process, keyed by its name: it is
/// determined by the name alone, so the selection and the model builder
/// read the same row however many snapshots ask. Its spans are
/// synthetic; a diagnostic about the operand points at the operand.
pub(crate) fn implicit_group_decls(programs: &[&Program]) -> Vec<&'static GroupDecl> {
    use std::sync::Mutex;
    static DECLS: Mutex<BTreeMap<String, &'static GroupDecl>> = Mutex::new(BTreeMap::new());
    fn take<'p>(entries: &'p [ClaimDecl], out: &mut BTreeSet<&'p str>) {
        for c in entries {
            for g in c.form.group_operands() {
                if is_implicit_group_name(&g.name) {
                    out.insert(g.name.as_str());
                }
            }
        }
    }
    fn clause_names<'p>(items: &'p [TopDecl], out: &mut BTreeSet<&'p str>) {
        for item in items {
            match item {
                TopDecl::Claims(cb) => take(&cb.entries, out),
                TopDecl::Constitution(cd) => take(&cd.entries, out),
                // F.69 (GH #2223): `group g = program except { … };` names
                // the built-in as a base, so its row exists for the
                // difference to start from.
                TopDecl::Group(g) if matches!(g.base, hale_syntax::ast::GroupBase::Program) => {
                    out.insert(PROGRAM_GROUP);
                }
                TopDecl::Locus(l) => {
                    for m in &l.members {
                        if let LocusMember::Claims(cb) = m {
                            take(&cb.entries, out);
                        }
                    }
                }
                _ => {}
            }
        }
    }
    let mut names: BTreeSet<&str> = BTreeSet::new();
    for p in programs {
        clause_names(&p.items, &mut names);
    }
    if names.is_empty() {
        return Vec::new();
    }
    // GH #2217: an imported application's clauses read `program` as its
    // own seed's declarations ([`imported_main_alias`]).
    let imported_programs: Vec<String> = if names.contains(PROGRAM_GROUP) {
        crate::entry::entry_row_in(programs)
            .world()
            .filter_map(|m| {
                let (at, index) = m.index_in()?;
                let TopDecl::Locus(l) = programs[at].items.get(index)? else { return None };
                imported_main_alias(l).map(hale_syntax::ast::imported_program_group)
            })
            .collect()
    } else {
        Vec::new()
    };
    names.extend(imported_programs.iter().map(String::as_str));
    let mut decls = DECLS.lock().unwrap_or_else(|e| e.into_inner());
    names
        .into_iter()
        .map(|name| {
            *decls.entry(name.to_string()).or_insert_with(|| {
                let at = hale_syntax::Span::new(0, 0);
                let glob = name
                    .strip_suffix("::*")
                    .or_else(|| hale_syntax::ast::imported_program_alias(name));
                let members = match glob {
                    Some(prefix) => vec![GroupMember {
                        segments: prefix.split("::").map(|s| Ident::new(s.to_string(), at)).collect(),
                        glob: true,
                        role: false,
                        head: GroupHead::Unbound,
                        span: at,
                    }],
                    None => Vec::new(),
                };
                Box::leak(Box::new(GroupDecl {
                    name: Ident::new(name.to_string(), at),
                    members,
                    base: hale_syntax::ast::GroupBase::Members,
                    except: Vec::new(),
                    may_be_empty: false,
                    span: at,
                    id: NodeId::NONE,
                    doc: hale_syntax::ast::Doc::NONE,
                }))
            })
        })
        .collect()
}

/// The alias an imported `main locus` arrived under (`prog` for the
/// application imported `as prog`), from the author spelling the
/// import's renames record on it; `None` for the closing seed's own.
pub(crate) fn imported_main_alias(l: &LocusDecl) -> Option<&str> {
    if !l.imported {
        return None;
    }
    l.display.as_deref()?.rsplit_once("::").map(|(alias, _)| alias)
}

/// GH #2217: a clause an imported `main locus` states, inline or by
/// adopting a constitution, judged in that main's world, as its own
/// check of its seed judges it. `program` is its seed's declarations,
/// and a group name the clause leaves open (a POLICY seed's vocabulary,
/// which is the adopter's to answer) is looked up in its seed, never in
/// the importer's; one that seed does not declare stays undeclared.
/// `adopted` is whether the clause came from a constitution: its own
/// group names were bound where it was declared, and only the open ones
/// are the adopter's.
fn in_imported_world(
    c: &mut ClaimDecl,
    alias: &str,
    adopted: bool,
    import_renames: &[(Vec<String>, String)],
) {
    for g in c.form.group_operands_mut() {
        if g.name == PROGRAM_GROUP {
            g.name = hale_syntax::ast::imported_program_group(alias);
            continue;
        }
        let open = adopted
            && !hale_syntax::ast::is_implicit_group_name(&g.name)
            && !g.name.starts_with("__");
        if !open {
            continue;
        }
        let key = [alias.to_string(), g.name.clone()];
        g.name = match import_renames.iter().find(|(segs, _)| segs.as_slice() == key) {
            Some((_, mangled)) => mangled.clone(),
            None => hale_syntax::ast::unbound_group_sentinel(alias, &g.name),
        };
    }
}

/// F.69 (GH #2223): the group a difference written `program except { … }`
/// starts from. A difference an imported application declares (its name
/// is one the import renamed, under the alias `A`) reads `program` as
/// that application's own declarations, the implicit `program@A` row,
/// exactly as its clauses do (GH #2217); every other difference reads the
/// closing entrypoint's [`PROGRAM_GROUP`]. `declared` answers whether a
/// group row of the name exists, so a library seed's difference (no
/// imported main, no row) keeps the built-in.
pub(crate) fn difference_program_base(
    group: &str,
    import_renames: &[(Vec<String>, String)],
    declared: impl Fn(&str) -> bool,
) -> String {
    import_renames
        .iter()
        .filter(|(segs, mangled)| segs.len() == 2 && mangled == group)
        .map(|(segs, _)| hale_syntax::ast::imported_program_group(&segs[0]))
        .find(|n| declared(n))
        .unwrap_or_else(|| PROGRAM_GROUP.to_string())
}

/// How a difference's diagnostics name it: an imported one by its author
/// spelling under its alias (its row's name is the import's mangled
/// one, unspeakable), an inline one (F.69, GH #2223) as the set was
/// written, any other as declared.
fn group_shown(name: &str, import_renames: &[(Vec<String>, String)]) -> String {
    let spelled = import_renames
        .iter()
        .find(|(_, mangled)| mangled == name)
        .map(|(segs, _)| segs.join("::"))
        .unwrap_or_else(|| name.to_string());
    hale_syntax::ast::inline_difference_display(&spelled)
}

/// Whether `g` is one of [`implicit_group_decls`]' rows rather than a
/// group a program declared.
fn is_implicit_decl(g: &GroupDecl) -> bool {
    is_implicit_group_name(&g.name.name) && g.span == hale_syntax::Span::new(0, 0)
}

pub(crate) fn enumerate_clauses<'a>(
    programs: &[&'a Program],
    import_renames: &[(Vec<String>, String)],
    env: &EnvBinding,
) -> ClauseUniverse<'a> {
    let mut library: BTreeMap<String, Option<String>> = BTreeMap::new();
    // ---- collect group decls + claims blocks (modules included) ----
    //
    // #392 thread 2 — two tiers. Main-locus blocks are the WORLD
    // tier (bundle-wide law, as shipped). A TOP-LEVEL `claims { }`
    // block is the LIBRARY tier: a seed swears about itself and its
    // own boundary, the block travels with the import, and it
    // re-evaluates here — in the closing build's merged world —
    // every time. Library claims report with seed attribution
    // (`alias::name`), never as mangled symbols. A program that
    // declares `main locus` may not use the top-level form: world
    // law belongs in main (the closed-world gate), and the tier
    // split is what keeps a dependency from stating world-claims.
    let mut diags: Vec<Diag> = Vec::new();
    let mut group_decls: Vec<&GroupDecl> = Vec::new();
    let mut claims: Vec<ClaimDecl> = Vec::new();
    let mangled_to_alias: BTreeMap<&str, &str> = import_renames
        .iter()
        .filter_map(|(segs, mangled)| {
            segs.first().map(|a| (mangled.as_str(), a.as_str()))
        })
        .collect();
    fn walk_items<'a>(
        items: &'a [TopDecl],
        groups: &mut Vec<&'a GroupDecl>,
        top_blocks: &mut Vec<&'a ClaimsBlock>,
        consts: &mut Vec<&'a ConstitutionDecl>,
        lib_adopts: &mut Vec<Ident>,
    ) {
        for item in items {
            match item {
                // F.69 (GH #2223): a difference written inline is declared
                // by the file that wrote it, and its name is its spelling,
                // so two files of one seed spelling one set declare one
                // group, not a duplicate; a seed's own spelling never meets
                // another seed's, whose declarations the mangler renamed.
                TopDecl::Group(g)
                    if hale_syntax::ast::is_inline_difference_name(&g.name.name)
                        && groups.iter().any(|h| h.name.name == g.name.name) => {}
                TopDecl::Group(g) => groups.push(g),
                TopDecl::Role(_) => {}
                TopDecl::Claims(cb) => {
                    top_blocks.push(cb);
                    lib_adopts.extend(cb.adopts.iter().cloned());
                }
                TopDecl::Constitution(cd) => consts.push(cd),
                _ => {}
            }
        }
    }
    let mut top_blocks: Vec<&ClaimsBlock> = Vec::new();
    let mut consts: Vec<&ConstitutionDecl> = Vec::new();
    let mut adopts: Vec<Ident> = Vec::new();
    let mut lib_adopts: Vec<Ident> = Vec::new();
    for p in programs {
        walk_items(&p.items, &mut group_decls, &mut top_blocks, &mut consts, &mut lib_adopts);
    }
    group_decls.extend(implicit_group_decls(programs));
    // The world tier is the entry row's (`EntryRow::world`): every
    // `main locus` the bundle declares states world law, an imported
    // application's included (GH #733), in the witness's order, which is
    // this walk's.
    let entry = crate::entry::entry_row_in(programs);
    let has_main = entry.closes_a_world();
    // GH #2217: an imported application's adoptions, by the alias its
    // seed arrived under, expanded apart from the closing world's.
    let mut imported_adopts: Vec<(&str, Vec<Ident>)> = Vec::new();
    for m in entry.world() {
        let Some((at, index)) = m.index_in() else { continue };
        let Some(TopDecl::Locus(l)) = programs[at].items.get(index) else { continue };
        let alias = imported_main_alias(l);
        for member in &l.members {
            if let LocusMember::Claims(cb) = member {
                match alias {
                    Some(alias) => {
                        // Reported as `alias::claim`, as its adopted
                        // clauses are: two imported applications may each
                        // state a law of one name, each in its own world.
                        claims.extend(cb.entries.iter().cloned().map(|mut c| {
                            in_imported_world(&mut c, alias, false, import_renames);
                            c.name.name = format!("{alias}::{}", c.name.name);
                            c
                        }));
                        imported_adopts.push((alias, cb.adopts.clone()));
                    }
                    None => {
                        claims.extend(cb.entries.iter().cloned());
                        adopts.extend(cb.adopts.iter().cloned());
                    }
                }
            }
        }
    }
    // GH #409: expand adopted constitutions into this main's claim
    // set. Authoring is shared, evaluation is not — every clause is
    // checked HERE, against this entrypoint's closed world.
    let mut adoption = AdoptionInfo::default();
    let mut origins = expand_adoptions(
        &consts,
        &adopts,
        &lib_adopts,
        env,
        &mut claims,
        &mut diags,
        &mut adoption,
    );
    // GH #2217: an imported application's adopted law is its own: judged
    // in its world (`in_imported_world`), and named as a library-tier
    // clause is, `alias::claim`, as its inline clauses are, so the
    // importer adopting the same constitution keeps both, each judged in
    // its own world.
    for (alias, adopts) in imported_adopts {
        let mut adopted: Vec<ClaimDecl> = Vec::new();
        let theirs = expand_adoptions(&consts, &adopts, &[], env, &mut adopted, &mut diags, &mut adoption);
        for mut c in adopted {
            in_imported_world(&mut c, alias, true, import_renames);
            let origin = theirs.get(&c.name.name).cloned();
            c.name.name = format!("{alias}::{}", c.name.name);
            if let Some(o) = origin {
                origins.insert(c.name.name.clone(), o);
            }
            claims.push(c);
        }
    }
    for cb in top_blocks {
        // The seed merge flattens imported items into the closing
        // program, so position cannot tell the tiers apart — the
        // mangle stage's `lib_tier` marker can: it only ever
        // touches imported seeds. An unmarked top-level block in a
        // bundle that closes (declares main) is the closing seed's
        // own — the world-claim surface the tier split forbids.
        if !cb.lib_tier && has_main {
            diags.push(Diag::ty(
                cb.span,
                "a top-level `claims { }` block is the LIBRARY \
                 tier — a seed swearing about itself and its own \
                 boundary. This seed declares `main locus`, the \
                 closed-world gate: state world law inside it"
                    .to_string(),
            ));
            continue;
        }
        // Attribution: the block's own group/topic refs were
        // canonicalized to mangled decl names, which map back to
        // the import alias — so a library claim reports as
        // `alias::name`, never as a mangled symbol.
        let alias = cb.entries.iter().find_map(|e| {
            let name = match &e.form {
                ClaimForm::ForbidReaches { src, .. } => match src {
                    ClaimSet::Group(g) => Some(&g.name),
                    _ => None,
                },
                ClaimForm::OnlyEdges { src, .. } => Some(&src.name),
                ClaimForm::RequireSeparateDomains { left, .. } => {
                    Some(&left.name)
                }
                ClaimForm::Bound { from, .. } => Some(&from.name),
                ClaimForm::Require { group, .. }
                | ClaimForm::RequireSealed { group }
                | ClaimForm::RequireListens { group, .. }
                | ClaimForm::ForbidBuilds { group, .. }
                | ClaimForm::ForbidFlows { sinks: group, .. }
                | ClaimForm::RouteCoverage { group, .. }
                | ClaimForm::RequireNoSilentLossGroup { group }
                | ClaimForm::Cover { group, .. } => Some(&group.name),
                ClaimForm::Count { topic, .. }
                | ClaimForm::RequireNoSilentLossTopic { topic } => {
                    topic.segments.first().map(|s| &s.name)
                }
                // F.69 (LN4): its first group operand, else its first
                // topic.
                ClaimForm::Proof { groups, topics, .. } => groups.first().map(|g| &g.name)
                    .or_else(|| topics.first()?.segments.first().map(|t| &t.name)),
                ClaimForm::Temporal { .. } => {
                    let counts = e.form.temporal_counts();
                    e.form
                        .group_operands()
                        .first()
                        .map(|g| &g.name)
                        .or_else(|| counts.iter().find_map(|c| c.topic.as_ref().and_then(|t| t.segments.first()).map(|s| &s.name)))
                }
                // Names no group: a universal over the whole world.
                ClaimForm::RequireAttributed { .. } => None,
            }?;
            mangled_to_alias.get(name.as_str()).copied()
        });
        for e in &cb.entries {
            let mut c = e.clone();
            if let Some(a) = alias {
                c.name.name = format!("{}::{}", a, c.name.name);
            }
            library.insert(
                c.name.name.clone(),
                alias.map(|a| a.to_string()),
            );
            claims.push(c);
        }
    }
    ClauseUniverse {
        claims,
        origins,
        library,
        group_decls,
        adoption,
        diags,
    }
}

/// The normalized sentence, for the artifact.
/// Kept with SELECTION, not the evaluator: a constitution's
/// identity digest is the normalized text of its clause forms, so
/// rendering a form is part of deciding WHICH laws are adopted.
fn render_form(f: &ClaimForm) -> String {
    // F.69 (GH #2223): a group operand written as an inline difference
    // reads as the author wrote it, never by its synthesized name.
    let g = |i: &hale_syntax::ast::Ident| hale_syntax::ast::inline_difference_display(&i.name);
    // F.69 (LN4): a temporal claim reads through the shared spelling.
    if let ClaimForm::Temporal { form, invariant } = f {
        let count = |c: &hale_syntax::ast::TCount| {
            let word = if c.event { c.kind.event_word().unwrap_or(c.kind.word()) } else { c.kind.word() };
            let topic = c.topic.as_ref().map(|t| t.display());
            let group = c.group.as_ref().map(&g);
            hale_model::claim_form::t_count(word, topic.as_deref(), group.as_deref())
        };
        let lin = |l: &hale_syntax::ast::TLin| {
            let terms: Vec<(i64, String)> = l.terms.iter().map(|(k, c)| (*k, count(c))).collect();
            hale_model::claim_form::t_lin(&terms, l.konst)
        };
        let pred = |p: &hale_syntax::ast::TPred| {
            let atoms: Vec<(String, &str, String)> = p.atoms.iter().map(|a| (lin(&a.lhs), a.cmp.as_str(), lin(&a.rhs))).collect();
            hale_model::claim_form::t_pred(&atoms)
        };
        use hale_syntax::ast::TemporalForm as TF;
        let (word, operands, tail) = match form {
            TF::Always(p) => ("always", pred(p), String::new()),
            TF::Before(a, b) => ("before", format!("{}, {}", count(a), count(b)), String::new()),
            TF::Concurrent(a, b) => ("concurrent", format!("{}, {}", count(a), count(b)), String::new()),
            TF::Eventually { pred: p, fair, decreases } => {
                let mut tail = format!(" under fair({})", g(fair));
                if let Some(v) = decreases {
                    tail.push_str(&format!(" decreases {}", lin(v)));
                }
                ("eventually", pred(p), tail)
            }
            TF::Conserves { count: c, across } => ("conserves", lin(c), format!(" across {}", g(across))),
        };
        return hale_model::claim_form::temporal(word, &operands, &tail, invariant.as_ref().map(&pred).as_deref());
    }
    match f {
        ClaimForm::RequireSealed { group } => {
            format!("require sealed(all {})", g(group))
        }
        ClaimForm::RequireListens { group, class } => {
            hale_model::claim_form::require_listens(&g(group), &class.name)
        }
        ClaimForm::ForbidBuilds { group, ty, fields } => {
            // The type as written, the fields as a sorted set: one
            // sentence for one law, however the author ordered them.
            let mut fs: Vec<String> = fields.iter().map(|f| f.name.clone()).collect();
            fs.sort();
            fs.dedup();
            hale_model::claim_form::forbid_builds(
                &g(group),
                &ty.segments.iter().map(|s| s.name.as_str()).collect::<Vec<_>>().join("::"),
                &fs,
            )
        }
        ClaimForm::ForbidFlows { ty, field, sinks } => hale_model::claim_form::forbid_flows(
            &ty.segments.iter().map(|s| s.name.as_str()).collect::<Vec<_>>().join("::"),
            field.as_ref().map(|f| f.name.as_str()),
            &g(sinks),
        ),
        ClaimForm::RequireAttributed { class_name } => {
            format!("require attributed(all {})", class_name.name)
        }
        ClaimForm::RequireNoSilentLossTopic { topic } => {
            hale_model::claim_form::require_no_silent_loss_topic(
                &topic.display(),
            )
        }
        ClaimForm::RequireNoSilentLossGroup { group } => {
            hale_model::claim_form::require_no_silent_loss_group(
                &g(group),
            )
        }
        ClaimForm::RequireSeparateDomains { left, right } => {
            hale_model::claim_form::require_separate_domains(
                &g(left),
                &g(right),
            )
        }
        ClaimForm::ForbidReaches {
            src,
            dst,
            via_calls,
            via_bus,
            during,
            avoiding,
        } => {
            let mut s = format!(
                "forbid reaches({}, {})",
                src.display(),
                dst.display()
            );
            match (via_calls, via_bus) {
                (true, true) => {}
                (true, false) => s.push_str(" via { calls }"),
                (false, true) => s.push_str(" via { bus }"),
                (false, false) => unreachable!("rejected at parse"),
            }
            if let Some(p) = during {
                s.push_str(&format!(" during {}", p.name));
            }
            if let Some(a) = avoiding {
                s.push_str(&format!(" avoiding {}", g(a)));
            }
            s
        }
        ClaimForm::OnlyEdges { src, dst, grants } => {
            let gs: Vec<String> = grants
                .iter()
                .map(|g| {
                    format!(
                        "{} {}",
                        if g.publish { "publish" } else { "subscribe" },
                        g.topic.display()
                    )
                })
                .collect();
            format!(
                "only edges {} -> {} {{ {} }}",
                g(src),
                g(dst),
                gs.join("; ")
            )
        }
        ClaimForm::Bound {
            class_name,
            limit,
            from,
            ..
        } => format!(
            "bound {} <= {} on paths from {}",
            class_name, limit, g(from)
        ),
        ClaimForm::Require {
            publishers,
            group,
            topic,
        } => format!(
            "require {}(some {}, topic {})",
            if *publishers { "publishes" } else { "subscribes" },
            g(group),
            topic.display()
        ),
        ClaimForm::Cover { alias, group } => format!(
            "cover topic in seed({}): subscribed_by(some {})",
            alias.name, g(group)
        ),
        ClaimForm::RouteCoverage {
            topic,
            range,
            group,
        } => hale_model::claim_form::route_coverage(
            &topic.display(),
            *range,
            &g(group),
        ),
        ClaimForm::Proof { predicate, groups, topics, operand, number, formula, proposition } => {
            let p = match (proposition,formula) {
                (Some(p),_) => crate::proof::proposition::lower(p),
                (None,Some(e)) => crate::proof::formula::lower(&predicate.name, e, *number),
                (None,None) => hale_model::proof::Predicate::decode(
                    &predicate.name, operand.as_ref().map(|x| x.name.as_str()), *number,
                ).expect("parsed proof predicate"),
            };
            let gs: Vec<_> = groups.iter().map(&g).collect();
            let ts: Vec<_> = topics.iter().map(|t| t.display()).collect();
            p.render(&gs.iter().map(|x| x.as_str()).collect::<Vec<_>>(),
                     &ts.iter().map(|x| x.as_str()).collect::<Vec<_>>()).expect("parsed proof operands")
        }
        ClaimForm::Temporal { .. } => unreachable!("a temporal claim is rendered above"),
        ClaimForm::Count {
            publishers,
            topic,
            cmp,
            n,
        } => format!(
            "count {}(topic {}) {} {}",
            if *publishers { "publishers" } else { "subscribers" },
            topic.display(),
            cmp.as_str(),
            n
        ),
    }
}

/// The refusal of a `std::…::*` member naming no stdlib module.
fn unknown_module(written: &str, module: &str) -> String {
    // Compared by the last segment among the modules beside it: every
    // path shares `std::`, which would make any two look close.
    let (parent, last) = module.rsplit_once("::").unwrap_or(("", module));
    let near = crate::stdlib_modules::module_paths().find(|p| {
        p.rsplit_once("::").is_some_and(|(pp, pl)| pp == parent && close(pl, last))
    });
    let hint = match near {
        Some(n) => format!(" Did you mean `{}::*`?", n),
        None => String::new(),
    };
    format!(
        "group member `{written}` names no stdlib module: a module is a \
         namespace the stdlib declares in Hale source (`std::log::*`), \
         and a namespace lowered natively has no declarations to name. \
         Unknown names are errors, never empty sets.{hint}"
    )
}

/// Resolve one group member into `rg`, or push a diagnostic.
/// Kept with SELECTION: resolving a group's members is how the
/// selection decides which laws exist over which entities.
fn resolve_member(
    m: &GroupMember,
    programs: &[&Program],
    may_be_empty: bool,
    locus_names: &BTreeSet<String>,
    free_fn_names: &BTreeSet<String>,
    import_renames: &[(Vec<String>, String)],
    rg: &mut ResolvedGroup,
    diags: &mut Vec<Diag>,
) {
    if m.role {
        // `role R`: the handlers a holder of R may call, one decl each.
        let role = &m.segments[0].name;
        let sel = crate::surfaces::role_handlers(programs, import_renames, role);
        if !sel.is_declared {
            let near = sel.declared.iter().find(|n| close(n, role));
            let hint = match near {
                Some(n) => format!(" Did you mean `{}`?", n),
                None => String::new(),
            };
            diags.push(Diag::ty(
                m.span,
                format!(
                    "group member `{}` names no declared role. Unknown \
                     names are errors, never empty sets.{}",
                    m.display(),
                    hint
                ),
            ));
        } else if !sel.required && !may_be_empty {
            diags.push(Diag::ty(
                m.span,
                format!(
                    "group member `{}`: no surface row requires role \
                     `{role}`, so it names no handler. If that is \
                     intended, say `may_be_empty`",
                    m.display()
                ),
            ));
        } else {
            rg.decl_count += sel.handlers.len();
            rg.handlers.extend(sel.handlers.iter().cloned());
        }
        return;
    }
    if m.glob && m.segments.len() >= 2 && m.segments[0].name == "std" {
        // `std::log::*` — a stdlib module: every fn-bearing
        // declaration of the seed files behind it
        // (`crate::stdlib_modules`).
        let module = m
            .segments
            .iter()
            .map(|s| s.name.as_str())
            .collect::<Vec<_>>()
            .join("::");
        match crate::stdlib_modules::module_decls(&module) {
            Some(decls) => {
                rg.decl_count += decls.len();
                rg.std_modules.insert(module);
            }
            None => diags.push(Diag::ty(m.span, unknown_module(&m.display(), &module))),
        }
        return;
    }
    if m.glob {
        // `alias::*` — enumeration over the imported seed's declared
        // decls, via the same rename table codegen resolves
        // `alias::Name` through. Trailing-only, single-level.
        if m.segments.len() != 1 {
            diags.push(Diag::ty(
                m.span,
                format!(
                    "group member `{}`: a glob expands a single import \
                     alias (`alias::*`); nested globs are not supported",
                    m.display()
                ),
            ));
            return;
        }
        let alias = &m.segments[0].name;
        let mut matched = false;
        for (key, mangled) in import_renames {
            if m.head != GroupHead::Local && key.len() == 2 && &key[0] == alias {
                matched = true;
                // Only fn-bearing decls project into `reaches`;
                // types/topics/consts in the seed are simply not
                // path vertices.
                if locus_names.contains(mangled) {
                    rg.loci.insert(mangled.clone());
                    rg.decl_count += 1;
                } else if free_fn_names.contains(mangled) {
                    rg.free_fns.insert(mangled.clone());
                    rg.decl_count += 1;
                }
            }
        }
        if !matched {
            diags.push(Diag::ty(
                m.span,
                format!(
                    "group member `{}` names no import alias — the \
                     glob form expands `import \"…\" as {}`, which \
                     this bundle does not declare. Unknown names are \
                     errors, never empty sets",
                    m.display(),
                    alias
                ),
            ));
        }
        return;
    }
    if let [owner, method] = m.segments.as_slice() {
        if let Some(raw) = hale_syntax::ast::unbound_group_name(&owner.name) {
            diags.push(Diag::ty(m.span, format!(
                "group member `{raw}::{}` names no declared receiver in this seed",
                method.name
            )));
            return;
        }
        // Qualified declarations have already resolved to one segment.
        // Only an actual method declaration may supply a two-part path.
        // In particular a lifecycle hook is not a method subject.
        if !m.glob && locus_names.contains(&owner.name)
            && (m.head == GroupHead::Local || (m.head == GroupHead::Unbound
                && !import_renames.iter().any(|(path,_)| path.first() == Some(&owner.name))))
        {
            let mut declarations = programs.iter().flat_map(|p| &p.items).filter_map(|item| {
                match item {
                    TopDecl::Locus(l) if l.name.name == owner.name => Some(l),
                    _ => None,
                }
            });
            if let Some(l) = declarations.next() {
                if declarations.next().is_none() && l.members.iter().filter(|member| {
                    matches!(member, LocusMember::Fn(f) if f.name.name == method.name)
                }).count() == 1 {
                    rg.handlers.insert((owner.name.clone(), method.name.clone()));
                    rg.decl_count += 1;
                    return;
                }
            }
            let label = import_renames.iter()
                .find(|(_,raw)| raw == &owner.name)
                .and_then(|(path,_)| path.last())
                .unwrap_or(&owner.name);
            diags.push(Diag::ty(m.span, format!(
                "group member `{label}::{}` does not name a unique declared method", method.name
            )));
            return;
        }
    }
    if m.segments.len() > 1 {
        // Qualified members are canonicalized to the mangled single
        // segment at the mangle stage (the #334 path). Still
        // multi-segment here means no rename entry matched.
        diags.push(Diag::ty(
            m.span,
            format!(
                "group member `{}` does not resolve — no imported \
                 declaration matches this path. Unknown names are \
                 errors, never empty sets",
                m.display()
            ),
        ));
        return;
    }
    let name = &m.segments[0].name;
    // A missing declaration in an imported seed stays missing. Show
    // the spelling at its declaration site, without suggesting a name
    // from the importer.
    if let Some(author) = hale_syntax::ast::unbound_group_name(name) {
        diags.push(Diag::ty(
            m.span,
            format!(
                "group member `{author}` names no declared locus or fn. Unknown names \
                 are errors, never empty sets."
            ),
        ));
        return;
    }
    let mut hit = false;
    if locus_names.contains(name) {
        rg.loci.insert(name.clone());
        rg.decl_count += 1;
        hit = true;
    }
    if free_fn_names.contains(name) {
        rg.free_fns.insert(name.clone());
        rg.decl_count += 1;
        hit = true;
    }
    if !hit {
        let mut near: Vec<&String> = locus_names
            .iter()
            .chain(free_fn_names.iter())
            .filter(|n| close(n, name))
            .collect();
        near.sort();
        near.dedup();
        let hint = match near.first() {
            Some(n) => format!(" Did you mean `{}`?", n),
            None => String::new(),
        };
        diags.push(Diag::ty(
            m.span,
            format!(
                "group member `{}` names no declared locus or fn. \
                 Unknown names are errors, never empty sets.{}",
                m.display(),
                hint
            ),
        ));
    }
}

/// Change 10: selection does not consult the BUS GRAPH — that was
/// the evaluator's input, for counting publishers and walking
/// edges. Deciding WHICH laws exist is a question about clause
/// text, adoption, and group membership, so no entry point takes a
/// graph (their callers built one for nothing until F.40 phase 1's
/// review).
///
/// The clauses come from one enumeration ([`enumerate_clauses`]),
/// which the group resolution below continues; the result is the
/// whole selection, before [`select_laws`] puts its diagnostics in
/// the author's spelling.
fn claims_report_inner(
    programs: &[&Program],
    import_renames: &[(Vec<String>, String)],
    env: &EnvBinding,
) -> LawSelection {
    SELECTIONS.with(|n| n.set(n.get() + 1));
    let ClauseUniverse {
        claims,
        origins,
        library,
        group_decls,
        adoption,
        diags,
    } = enumerate_clauses(programs, import_renames, env);
    let mut diags = diags;
    let nothing_to_resolve = group_decls.is_empty() && claims.is_empty();
    let selection = |claims, diags, groups| LawSelection {
        derive_theorems: false,
        claims,
        origins,
        library,
        adoption,
        diags,
        groups,
        environment: env.name.clone(),
    };
    if nothing_to_resolve {
        return selection(claims, diags, BTreeMap::new());
    }

    // ---- decl indexes for member / topic resolution ----
    let mut locus_names: BTreeSet<String> = BTreeSet::new();
    let mut free_fn_names: BTreeSet<String> = BTreeSet::new();
    let mut topic_names: BTreeSet<String> = BTreeSet::new();
    fn index_items(
        items: &[TopDecl],
        loci: &mut BTreeSet<String>,
        fns: &mut BTreeSet<String>,
        topics: &mut BTreeSet<String>,
    ) {
        for item in items {
            match item {
                TopDecl::Locus(l) => {
                    loci.insert(l.name.name.clone());
                }
                TopDecl::Fn(f) => {
                    fns.insert(f.name.name.clone());
                }
                TopDecl::Topic(t) => {
                    topics.insert(t.name.name.clone());
                }
                _ => {}
            }
        }
    }
    for p in programs {
        index_items(
            &p.items,
            &mut locus_names,
            &mut free_fn_names,
            &mut topic_names,
        );
    }
    let mut alias_topics: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for (key, mangled) in import_renames {
        if key.len() == 2 && topic_names.contains(mangled) {
            alias_topics
                .entry(key[0].clone())
                .or_default()
                .push(mangled.clone());
        }
    }

    // ---- resolve groups ----
    //
    // Each declaration's OUTCOME is recorded as it is decided (GH
    // #476 Change 9, review round 2). Downstream must not
    // re-derive "did selection accept this group?" from the model's
    // member count: an unresolved selector leaves no member behind,
    // so a misspelled name is indistinguishable from an
    // intentionally empty group, a partly-resolved group looks
    // whole, and a duplicated name looks fine while the model keeps
    // the LAST declaration and selection keeps the first.
    let mut groups: BTreeMap<String, ResolvedGroup> = BTreeMap::new();
    let mut group_selection: BTreeMap<String, GroupSelection> =
        BTreeMap::new();
    // `program`: the closing entrypoint's own fn-bearing declarations,
    // which are the bundle's less every imported seed's.
    let imported: BTreeSet<&str> = import_renames.iter().map(|(_, m)| m.as_str()).collect();
    let own_loci: BTreeSet<String> =
        locus_names.iter().filter(|n| !imported.contains(n.as_str())).cloned().collect();
    let own_fns: BTreeSet<String> =
        free_fn_names.iter().filter(|n| !imported.contains(n.as_str())).cloned().collect();
    let own_decls = own_loci.len() + own_fns.len();
    // F.69 (GH #2223): set differences resolve after every plain group,
    // since a base may be one.
    let mut differences: Vec<&GroupDecl> = Vec::new();
    let mut difference_names: BTreeSet<String> = BTreeSet::new();
    // Every name declared more than once, a difference's among them: a
    // difference's name is reserved here, before it resolves, so a
    // second declaration of it is the duplicate it is.
    let mut duplicated: BTreeSet<String> = BTreeSet::new();
    for g in &group_decls {
        let implicit = is_implicit_decl(g);
        if g.name.name == PROGRAM_GROUP && !implicit {
            diags.push(Diag::ty(
                g.name.span,
                format!(
                    "`{PROGRAM_GROUP}` is the built-in group (every fn-bearing \
                     declaration of the entrypoint's own seed) and cannot be \
                     declared: a second meaning under the name would change \
                     every law that cites it. Name this group something else"
                ),
            ));
            continue;
        }
        if implicit {
            // Built in, or a stdlib module written inline: nothing to
            // misspell in a declaration, and an unknown module is
            // refused at the operand that names it (below).
            let mut rg = ResolvedGroup::default();
            if g.name.name == PROGRAM_GROUP {
                rg.decl_count = own_decls;
            }
            let mut quiet = Vec::new();
            for m in &g.members {
                resolve_member(m, programs, false, &locus_names, &free_fn_names, import_renames, &mut rg, &mut quiet);
            }
            let status = if !quiet.is_empty() {
                GroupSelection::SelectorFailed
            } else if rg.decl_count == 0 {
                GroupSelection::Refused
            } else {
                GroupSelection::Resolved
            };
            group_selection.insert(g.name.name.clone(), status);
            groups.insert(g.name.name.clone(), rg);
            continue;
        }
        if groups.contains_key(&g.name.name) || difference_names.contains(&g.name.name) {
            duplicated.insert(g.name.name.clone());
            diags.push(Diag::ty(
                g.name.span,
                format!(
                    "group `{}` is declared more than once",
                    g.name.name
                ),
            ));
            // The NAME is refused, whichever declaration a later
            // stage happens to keep.
            group_selection
                .insert(g.name.name.clone(), GroupSelection::Refused);
            continue;
        }
        if g.is_difference() {
            difference_names.insert(g.name.name.clone());
            differences.push(*g);
            continue;
        }
        let mut rg = ResolvedGroup { may_be_empty: g.may_be_empty, ..Default::default() };
        let mut selector_failed = false;
        for m in &g.members {
            let before = diags.len();
            resolve_member(
                m,
                programs,
                g.may_be_empty,
                &locus_names,
                &free_fn_names,
                import_renames,
                &mut rg,
                &mut diags,
            );
            // `resolve_member` reports an unresolvable selector and
            // contributes nothing — its failure is otherwise
            // invisible by construction.
            selector_failed |= diags.len() > before;
        }
        // Vacuity: judged at the DECL grain. A `forbid` over an
        // empty domain holds trivially — fail-open — so an empty
        // group must say so explicitly.
        if rg.decl_count == 0 && !rg.may_be_empty {
            diags.push(Diag::ty(
                g.span,
                format!(
                    "group `{}` resolves to no declarations. A claim \
                     quantifying over an empty group holds vacuously — \
                     if the group may legitimately be empty, say \
                     `may_be_empty`",
                    g.name.name
                ),
            ));
        }
        let status = if selector_failed {
            // `may_be_empty` authorizes an intentionally empty
            // group; it does not turn a misspelled member into
            // intent.
            GroupSelection::SelectorFailed
        } else if rg.decl_count == 0 {
            if rg.may_be_empty {
                GroupSelection::IntentionallyEmpty
            } else {
                GroupSelection::Refused
            }
        } else {
            GroupSelection::Resolved
        };
        group_selection.insert(g.name.name.clone(), status);
        groups.insert(g.name.name.clone(), rg);
    }
    // F.69 (GH #2223): `group g = base except { … };`. The base is the
    // built-in `program` or a declared group that is itself no
    // difference; every exclusion must name members of the base — a
    // declaration, or a declared group whose members all are — because
    // an exclusion that removes nothing is a misspelling or a stale law,
    // and silently removing nothing would widen the group the law reads.
    // Membership is judged against the base as declared, so two
    // exclusions may share a member; the result is the base less their
    // union, judged for vacuity like any group.
    for g in differences {
        use hale_syntax::ast::GroupBase;
        // The row is keyed by the name as declared (an import's mangled
        // one); its diagnostics spell the group as the author did — an
        // imported one under its alias, an inline one as the set was
        // written.
        let key = &g.name.name;
        let gname = &group_shown(key, import_renames);
        let mut failed = false;
        let refuse = |span: hale_syntax::Span, msg: String, failed: &mut bool, diags: &mut Vec<Diag>| {
            diags.push(Diag::ty(span, msg));
            *failed = true;
        };
        let base: Option<(String, ResolvedGroup)> = match &g.base {
            GroupBase::Program => {
                // An imported application's difference reads `program`
                // as its own seed's declarations (GH #2217), never the
                // importer's.
                let program = difference_program_base(key, import_renames, |n| groups.contains_key(n));
                match groups.get(&program).filter(|_| program != PROGRAM_GROUP) {
                    Some(rg) => Some((
                        PROGRAM_GROUP.to_string(),
                        ResolvedGroup { loci: rg.loci.clone(), free_fns: rg.free_fns.clone(), ..Default::default() },
                    )),
                    None => Some((
                        PROGRAM_GROUP.to_string(),
                        ResolvedGroup { loci: own_loci.clone(), free_fns: own_fns.clone(), ..Default::default() },
                    )),
                }
            }
            GroupBase::Group(b) => {
                let shown = hale_syntax::ast::unbound_group_name(&b.name).unwrap_or(&b.name);
                match groups.get(&b.name) {
                    _ if difference_names.contains(&b.name) => {
                        refuse(
                            b.span,
                            format!(
                                "group `{gname}`: its base `{shown}` is itself a difference. A \
                                 difference starts from `program` or a plain group; fold the two \
                                 exclusion lists into one declaration"
                            ),
                            &mut failed,
                            &mut diags,
                        );
                        None
                    }
                    Some(rg) if !rg.std_modules.is_empty() => {
                        refuse(
                            b.span,
                            format!(
                                "group `{gname}`: its base `{shown}` holds a stdlib module, whose \
                                 bodies are no declarations to subtract from"
                            ),
                            &mut failed,
                            &mut diags,
                        );
                        None
                    }
                    Some(rg) => {
                        // A base selection refused (declared twice, vacuous,
                        // a member that did not resolve) has its own error;
                        // a difference of it is no better defined, so the
                        // laws over it are refused too.
                        if !group_selection.get(&b.name).is_some_and(|s| s.is_judgable()) {
                            failed = true;
                        }
                        Some((
                            shown.to_string(),
                            ResolvedGroup {
                                loci: rg.loci.clone(),
                                free_fns: rg.free_fns.clone(),
                                handlers: rg.handlers.clone(),
                                ..Default::default()
                            },
                        ))
                    }
                    None => {
                        let near = groups.keys().find(|n| close(n, shown));
                        let hint = match near {
                            Some(n) => format!(" Did you mean `{n}`?"),
                            None => String::new(),
                        };
                        refuse(
                            b.span,
                            format!(
                                "group `{gname}`: its base `{shown}` is not a declared group or \
                                 `{PROGRAM_GROUP}`. Unknown names are errors, never empty sets.{hint}"
                            ),
                            &mut failed,
                            &mut diags,
                        );
                        None
                    }
                }
            }
            // The parser refuses `{ … } except { … }` (the base of a
            // difference is named); kept refused here too.
            GroupBase::Members => {
                refuse(
                    g.span,
                    format!(
                        "group `{gname}`: a difference's base is `{PROGRAM_GROUP}` or a declared \
                         group; declare the member list as a group and name it"
                    ),
                    &mut failed,
                    &mut diags,
                );
                None
            }
        };
        let Some((base_name, base)) = base else {
            group_selection.insert(key.clone(), GroupSelection::SelectorFailed);
            groups.entry(key.clone()).or_insert(ResolvedGroup { may_be_empty: g.may_be_empty, ..Default::default() });
            continue;
        };
        // What the exclusions remove, all of it a member of the base.
        let mut removed = ResolvedGroup::default();
        for m in &g.except {
            let written = m.display();
            let single = !m.glob && !m.role && m.segments.len() == 1;
            let as_group = single
                && groups.contains_key(&m.segments[0].name)
                && !is_implicit_group_name(&m.segments[0].name);
            let as_decl = single
                && (locus_names.contains(&m.segments[0].name)
                    || free_fn_names.contains(&m.segments[0].name));
            if as_group && as_decl {
                refuse(
                    m.span,
                    format!(
                        "group `{gname}`: exclusion `{written}` names both a declared group and a \
                         declaration; rename one so the exclusion reads one way"
                    ),
                    &mut failed,
                    &mut diags,
                );
                continue;
            }
            if m.role {
                refuse(
                    m.span,
                    format!(
                        "group `{gname}`: exclusion `{written}`: a role names handler methods, \
                         not declarations; exclude the handlers' loci or functions by name"
                    ),
                    &mut failed,
                    &mut diags,
                );
                continue;
            }
            if m.glob && m.segments.len() >= 2 && m.segments[0].name == "std" {
                refuse(
                    m.span,
                    format!(
                        "group `{gname}`: exclusion `{written}`: a stdlib module's bodies are \
                         absorbed interiors, never members of `{base_name}`, so there is nothing \
                         to subtract"
                    ),
                    &mut failed,
                    &mut diags,
                );
                continue;
            }
            // What the exclusion names: a group's members, or a member's.
            let ex: ResolvedGroup = if as_group {
                let b = &m.segments[0].name;
                if difference_names.contains(b) {
                    refuse(
                        m.span,
                        format!(
                            "group `{gname}`: exclusion `{written}` is itself a difference; name \
                             a plain group or its members"
                        ),
                        &mut failed,
                        &mut diags,
                    );
                    continue;
                }
                // An exclusion group whose own selection was refused (a
                // member that did not resolve, declared twice, vacuous)
                // has its error; what it removes is undefined, so the
                // difference is no better defined and no law over it is
                // judged.
                if !group_selection.get(b).is_some_and(|s| s.is_judgable()) {
                    failed = true;
                    continue;
                }
                let rg = &groups[b];
                if !rg.std_modules.is_empty() {
                    refuse(
                        m.span,
                        format!(
                            "group `{gname}`: exclusion `{written}` holds a stdlib module, whose \
                             bodies are no members of `{base_name}`"
                        ),
                        &mut failed,
                        &mut diags,
                    );
                    continue;
                }
                ResolvedGroup {
                    loci: rg.loci.clone(),
                    free_fns: rg.free_fns.clone(),
                    handlers: rg.handlers.clone(),
                    ..Default::default()
                }
            } else {
                let mut tmp = ResolvedGroup::default();
                let before = diags.len();
                resolve_member(m, programs, false, &locus_names, &free_fn_names, import_renames, &mut tmp, &mut diags);
                if diags.len() > before {
                    failed = true;
                    continue;
                }
                tmp
            };
            // Every excluded declaration is one the base has, as declared:
            // a member an earlier exclusion also removed still counts.
            let stray = ex
                .loci
                .iter()
                .find(|l| !base.loci.contains(*l) && !base.handlers.iter().any(|(hl, _)| hl == *l))
                .or_else(|| {
                    ex.free_fns
                        .iter()
                        .find(|f| !base.free_fns.contains(*f) && !base.handlers.contains(&(String::new(), (*f).clone())))
                })
                .map(String::as_str)
                .or_else(|| {
                    ex.handlers.iter().find(|h| !base.handlers.contains(*h)).map(|(_, m)| m.as_str())
                });
            if let Some(stray) = stray {
                let what = if as_group { format!("its member `{stray}` is") } else { "it is".to_string() };
                refuse(
                    m.span,
                    format!(
                        "group `{gname}`: exclusion `{written}`: {what} not a member of \
                         `{base_name}`. An exclusion that removes nothing is a misspelling or a \
                         stale law, never a no-op"
                    ),
                    &mut failed,
                    &mut diags,
                );
                continue;
            }
            removed.loci.extend(ex.loci);
            removed.free_fns.extend(ex.free_fns);
            removed.handlers.extend(ex.handlers);
        }
        // The base less the union of the exclusions. A locus excluded
        // takes its methods with it, a role's handlers among them, as the
        // model's exclusion rows do; a free fn excluded is its handler
        // row too.
        let mut rg = base;
        rg.loci.retain(|l| !removed.loci.contains(l));
        rg.free_fns.retain(|f| !removed.free_fns.contains(f));
        rg.handlers.retain(|h| {
            !removed.handlers.contains(h)
                && !removed.loci.contains(&h.0)
                && !(h.0.is_empty() && removed.free_fns.contains(&h.1))
        });
        rg.decl_count = rg.loci.len()
            + rg.free_fns.len()
            + rg.handlers.iter().filter(|(l, m)| !(l.is_empty() && rg.free_fns.contains(m))).count();
        rg.may_be_empty = g.may_be_empty;
        if !failed && rg.decl_count == 0 && !rg.may_be_empty {
            diags.push(Diag::ty(
                g.span,
                format!(
                    "group `{gname}` resolves to no declarations: the exclusions leave nothing \
                     of `{base_name}`. A claim quantifying over an empty group holds vacuously — \
                     if the group may legitimately be empty, say `may_be_empty`"
                ),
            ));
        }
        let status = if duplicated.contains(key) {
            // Declared twice: the NAME is refused, whichever declaration
            // resolved.
            GroupSelection::Refused
        } else if failed {
            GroupSelection::SelectorFailed
        } else if rg.decl_count == 0 {
            if rg.may_be_empty {
                GroupSelection::IntentionallyEmpty
            } else {
                GroupSelection::Refused
            }
        } else {
            GroupSelection::Resolved
        };
        group_selection.insert(key.clone(), status);
        groups.entry(key.clone()).or_insert(rg);
    }

    // Each operand naming a stdlib module: the module must exist, and
    // the operand must sit where a stdlib body can count. A module's
    // bodies are absorbed interiors of the paths a walk takes, so a
    // `forbid reaches` target or `avoiding` gate can name one; no other
    // position reads them, and a group there would quantify over
    // nothing the author can see.
    for c in &claims {
        let inline = match &c.form {
            ClaimForm::ForbidReaches { avoiding: Some(a), .. } => Some(a),
            ClaimForm::ForbidFlows { sinks, .. } => Some(sinks),
            _ => None,
        };
        if let Some(a) = inline {
            if let Some(module) = a.name.strip_suffix("::*").filter(|_| a.name.starts_with("std::")) {
                if crate::stdlib_modules::module_decls(module).is_none() {
                    diags.push(Diag::ty(a.span, unknown_module(&a.name, module)));
                }
            }
        }
        let readable: Vec<&Ident> = match &c.form {
            ClaimForm::ForbidReaches { dst, avoiding, .. } => {
                let mut v: Vec<&Ident> = avoiding.iter().collect();
                if let ClaimSet::Group(g) = dst {
                    v.push(g);
                }
                v
            }
            // F.69 (GH #2226): a sink group may hold a stdlib module — a
            // call into it is a call whose arguments the law reads.
            ClaimForm::ForbidFlows { sinks, .. } => vec![sinks],
            _ => Vec::new(),
        };
        for g in c.form.group_operands() {
            let holds_module = groups.get(&g.name).is_some_and(|rg| !rg.std_modules.is_empty());
            if holds_module && !readable.iter().any(|r| std::ptr::eq(*r, g)) {
                diags.push(Diag::ty(
                    g.span,
                    format!(
                        "claim `{}`: group `{}` holds a stdlib module, which \
                         only a `forbid reaches` target or an `avoiding` gate \
                         can name: a stdlib body is no source of a path, and \
                         no other form counts one",
                        c.name.name, g.name
                    ),
                ));
            }
        }
    }

    selection(claims, diags, group_selection)
}

thread_local! {
    static SELECTIONS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// How many times this thread ran law selection: the accounting a test
/// reads to pin that a check, its laws and its artifact read one
/// selection per snapshot (F.40 phase 4, A2), whoever asked for it.
pub fn selections_on_this_thread() -> u64 {
    SELECTIONS.with(|n| n.get())
}


// ===================== only edges =================================


// ===================== bound ======================================





// ===================== require / cover / count ====================



/// The classes `require attributed` can actually check: those carried
/// by a registry row or a syntactic site, so a DIRECT site exists to
/// attribute. `ffi` / `spawn` / `recursion` are structural and have
/// none; a user class would be trivially true.
///
/// Validation and evaluation share this so a form the evaluator would
/// answer with unconditional success can never be accepted.
pub(crate) fn attributed_mask(
    name: &str,
) -> Option<crate::stdlib_surface::EffectSet> {
    use crate::stdlib_surface::EffectSet;
    Some(match name {
        "syscall" => EffectSet::SYSCALL,
        "block" => EffectSet::BLOCK,
        "publish" => EffectSet::PUBLISH,
        "time" => EffectSet::TIME,
        "entropy" => EffectSet::ENTROPY,
        "env" => EffectSet::ENV,
        "alloc" => EffectSet::ALLOC,
        "secret_use" => EffectSet::SECRET_USE,
        "stdio" => EffectSet::STDIO,
        _ => return None,
    })
}


/// The `require attributed` DIRECT-site predicate, extracted so the
/// model builder computes `Function.attribution` with the SAME rule
/// (GH #476 Change 5c) — one definition, never approximated.
pub(crate) fn performs_directly_for(
    summary: &AllocSummary,
    model: &crate::model::Model,
    ffi: &BTreeSet<String>,
    key: &FnKey,
    fs: &crate::alloc_summary::FnSummary,
    mask: crate::stdlib_surface::EffectSet,
) -> bool {
    use crate::stdlib_surface::EffectSet;
    let direct_ffi = mask == EffectSet::SYSCALL
        && key.locus.is_none()
        && ffi.contains(&key.fn_name);
    let directly_classified = summary
        .carries
        .get(key)
        .map_or(false, |eff| eff.contains(mask));
    direct_ffi
        || directly_classified
        || fs.calls.iter().any(|e| match &e.callee {
            Callee::Unresolved(name) => {
                let segs: Vec<&str> = name.split("::").collect();
                crate::stdlib_surface::effects_for(&segs)
                    .map_or(false, |eff| eff.contains(mask))
            }
            Callee::Resolved(callee) => {
                if model.is_bundle_fn(callee) {
                    return false;
                }
                crate::frontier::infer_effects(summary, callee, ffi)
                    .contains(mask)
            }
        })
        || (mask == EffectSet::ALLOC && !fs.sites.is_empty())
        || (mask == EffectSet::PUBLISH
            && fs.effect_sites.iter().any(|s| {
                matches!(
                    s.kind,
                    crate::alloc_summary::EffectSiteKind::Publish(_)
                )
            }))
}

/// The `require attributed` opaque-call predicate (an unresolved
/// callee that is not a frontier path), shared with the model
/// builder for `Function.opaque_call`.
pub(crate) fn has_opaque_unresolved(
    fs: &crate::alloc_summary::FnSummary,
) -> bool {
    fs.calls.iter().any(|e| match &e.callee {
        Callee::Unresolved(n) => {
            let segs: Vec<&str> = n.split("::").collect();
            crate::stdlib_surface::effects_for(&segs).is_none()
        }
        Callee::Resolved(_) => false,
    })
}
