//! The Hale-source stdlib, parsed once, for *analysis*.
//!
//! `hale-stdlib` holds the `.hl` modules that implement part of the
//! standard library in Hale itself (`std::io::file::File`,
//! `std::cli::Resolver`, `std::log::Logger`, …). Codegen has always
//! appended them to the user program before lowering. The analyzer
//! never saw them, and that was a soundness hole: a call through a
//! stdlib handle (`f.read_all()`) had no body to walk, so it
//! contributed no effects and `@no_syscall` passed over real I/O.
//!
//! Feeding these bodies to the callgraph makes those effects
//! **inferred from the implementation** — the alternative was
//! hand-classifying 216 stdlib methods into the registry, which is
//! exactly the kind of transcription that drifts out of sync.
//!
//! Analysis-only: these items are never added to the *typecheck*
//! bundle, so this cannot introduce diagnostics against stdlib
//! source itself. Roots (annotated fns) are still collected from
//! user programs alone; the stdlib only ever appears as callee
//! bodies reached from a user root.

use std::collections::HashMap;
use std::sync::OnceLock;

use hale_syntax::ast::Program;

use crate::form_rows::FormRows;
use crate::snapshot::Snapshot;

/// The stdlib the analyses read, and its own identities: a copy of
/// [`crate::desugar_sequence::bundled_stdlib`] minted under
/// [`crate::snapshot::STDLIB_SEED`], once per process. A copy, because
/// the resolved program appends the bundled one to a user program and
/// mints the two together, which an id of the stdlib's own counter
/// would collide with; the analyses read the stdlib beside a bundle and
/// never merge it, so each side reads its own identities.
fn analysis() -> Option<&'static (Program, Snapshot)> {
    static MINTED: OnceLock<Option<(Program, Snapshot)>> = OnceLock::new();
    MINTED
        .get_or_init(|| {
            let mut stdlib = crate::desugar_sequence::bundled_stdlib().ok()?.clone();
            let ids = crate::snapshot::mint([(crate::snapshot::STDLIB_SEED, &mut stdlib)], &[]);
            Some((stdlib, ids))
        })
        .as_ref()
}

/// The parsed Hale-source stdlib, after the desugar sequence user
/// programs go through before their check — the program the resolved
/// program appends ([`crate::desugar_sequence::bundled_stdlib`]),
/// minted ([`identities`]) — or `None` if it fails to parse.
///
/// A parse failure here is a compiler bug, but it must not take the
/// user's build down: the analyzer degrades to the pre-existing
/// behaviour (stdlib bodies invisible) rather than refusing to
/// check the program. `stdlib_bodies_parse` in the test suite is
/// what turns that silent degradation into a red build.
pub fn program() -> Option<&'static Program> {
    analysis().map(|(p, _)| p)
}

/// The identities of [`program`]: which declaration each of its uses
/// names, for a walk over a stdlib body.
pub fn identities() -> Option<&'static Snapshot> {
    analysis().map(|(_, ids)| ids)
}

/// The form rows of [`program`], once per process: the stdlib analysis
/// universe's own, found by the identities [`identities`] minted. Each is
/// its written configuration ([`FormRows::configured`]): nothing infers
/// over the copy, which no user call site reaches as a form's accessor.
pub fn forms() -> Option<&'static FormRows> {
    static FORMS: OnceLock<Option<FormRows>> = OnceLock::new();
    FORMS.get_or_init(|| program().map(|p| FormRows::configured(&p.items))).as_ref()
}

/// The bus rows of [`program`], once per process (F.40 phase 4, S9): the
/// stdlib's publish and subscribe sites (the logger's `log.**` and its
/// three sinks'), each with what the dispatch gate reads of it, answered
/// over the copy and the scope of no program, which holds the stdlib's
/// declarations alone (every scope registers them). The dispatch gates
/// join them to each program's rows
/// ([`crate::bus_graph::derive_dispatch_gates`]): lowering merges the
/// whole bundled stdlib into every program, so these sites are in every
/// program's dispatch, whatever it uses. A row's facts read only the
/// stdlib's own declarations; a program could reach one only by declaring
/// a topic whose wire subject is `log.**` or a locus that spells a
/// stdlib locus's mangled name.
pub fn bus_rows() -> Option<&'static crate::bus_graph::BusRows> {
    static ROWS: OnceLock<Option<crate::bus_graph::BusRows>> = OnceLock::new();
    ROWS.get_or_init(|| {
        let program = program()?;
        let bundle = crate::Bundle::new(std::iter::once((crate::snapshot::STDLIB_SEED.to_string(), program)).collect());
        let (top, _) = crate::resolve::build_top_scope(&crate::Bundle::new(Default::default()));
        Some(crate::bus_graph::stdlib_bus_rows(&bundle, &top, &program.items))
    })
    .as_ref()
}

/// The `views` column of the stdlib's analysis copy (GH #1554): the
/// checker's walk of its bodies ([`crate::check::walk_bundle_by_declaration`]),
/// over the scope of no program, which holds the stdlib's declarations
/// alone, once per process. The owned-view pass reads it for the stdlib's
/// bodies as it reads a bundle's walk for the program's: the checker's
/// types, never a spelling resolved again. The walk's diagnostics are
/// dropped (the stdlib is not the user's code to fix, as the scope drops
/// its own); a site it could not type is `Unknown`, which costs a copy.
pub fn view_types() -> Option<&'static [std::sync::Arc<crate::typed_bodies::ViewTypes>]> {
    stdlib_walk().map(|(views, _)| views.as_slice())
}

/// The monomorph shapes the stdlib's walk typed ([`view_types`]'s walk).
pub fn mono_shapes() -> Option<&'static crate::typed_bodies::MonoShapes> {
    stdlib_walk().map(|(_, monos)| monos)
}

/// GH #2111: the rows [`view_types`]' walk typed on the walks the `views`
/// column does not record, by the copy's body
/// ([`crate::typed_bodies::TypingRecord::scoped_rows`]): a default the
/// stdlib's bodies leave to a literal, typed where the literal evaluates
/// it, which lowering reads there.
pub fn scoped_rows() -> Option<&'static [StdlibScopedRow]> {
    stdlib_walk()?;
    STDLIB_SCOPED.get().map(Vec::as_slice)
}

/// A body, a walk's scope and its rows ([`scoped_rows`]).
pub type StdlibScopedRow =
    (hale_syntax::ast::NodeId, crate::typed_bodies::ExprScope, crate::typed_bodies::ScopedRows);

#[allow(clippy::type_complexity)]
static STDLIB_WALK: OnceLock<
    Option<(Vec<std::sync::Arc<crate::typed_bodies::ViewTypes>>, crate::typed_bodies::MonoShapes)>,
> = OnceLock::new();

static STDLIB_SCOPED: OnceLock<Vec<StdlibScopedRow>> = OnceLock::new();

#[allow(clippy::type_complexity)]
fn stdlib_walk() -> Option<&'static (Vec<std::sync::Arc<crate::typed_bodies::ViewTypes>>, crate::typed_bodies::MonoShapes)> {
    STDLIB_WALK
        .get_or_init(|| {
            walk_copy(&|_, _| None).map(|(views, monos, scoped)| {
                let _ = STDLIB_SCOPED.set(scoped);
                (views, monos)
            })
        })
        .as_ref()
}

/// The checker's walk of the copy over the scope of no program, the
/// declarations `reuse` answers for stood in: each item's `views` table,
/// in item order, and the monomorph shapes the walk typed.
#[allow(clippy::type_complexity)]
fn walk_copy(
    reuse: &dyn Fn(&str, usize) -> Option<crate::check::DeclChecked>,
) -> Option<(Vec<std::sync::Arc<crate::typed_bodies::ViewTypes>>, crate::typed_bodies::MonoShapes, Vec<StdlibScopedRow>)> {
    let walk = typing_walk(reuse)?;
    let scoped = walk.record.scoped_rows();
    let mut views = walk.record.views;
    let monos = (*walk.record.mono_shapes).clone();
    views.remove(crate::snapshot::STDLIB_SEED).map(|v| (v, monos, scoped))
}

/// F.66: what the checker's walk of the stdlib copy says of its lists'
/// operations — each method call it resolved as one, which the shaping
/// left unwritten (`receiver_calls::rewrite_stdlib_bounded` missed its
/// list), and each refusal of one the shaping wrote on something that is
/// no list. Both are empty while the shaping and the check agree
/// (`stdlib_bounded_calls_are_written`).
pub fn bounded_call_disagreements() -> (usize, Vec<String>) {
    let Some(walk) = typing_walk(&|_, _| None) else { return (0, Vec::new()) };
    let wrong = walk
        .diags
        .iter()
        .filter(|d| d.message.contains("was written as a `bounded` list's operation"))
        .map(|d| d.message.clone())
        .collect();
    (walk.record.bounded_calls.len(), wrong)
}

/// The checker's walk of the copy over the scope of no program, the
/// declarations `reuse` answers for stood in.
fn typing_walk(reuse: &dyn Fn(&str, usize) -> Option<crate::check::DeclChecked>) -> Option<crate::check::TypingWalk> {
    let program = program()?;
    let bundle = crate::Bundle::new(std::iter::once((crate::snapshot::STDLIB_SEED.to_string(), program)).collect());
    let (top, _) = crate::resolve::build_top_scope(&crate::Bundle::new(Default::default()));
    let handlers = crate::bundle_handler_rows(&bundle);
    let bindings = crate::binding_rows::derive_binding_rows(&bundle, &top);
    let units = crate::units::derive_unit_rows(&bundle);
    let target = crate::capability::target_row(&bundle);
    let inputs =
        crate::check::WalkInputs { top: &top, handlers: &handlers, bindings: &bindings, units: &units, target: &target };
    Some(crate::check::walk_bundle_for_record(&bundle, &inputs, reuse))
}

/// The `views` column of the items of the copy a program reaches
/// ([`crate::stdlib_reach`]), each item's table as [`view_types`] holds
/// it, and the monomorph shapes the walks typed. An item outside the
/// reach has an empty table. Each item is walked once per process,
/// however many reaches ask for it: the first time one does, by a walk of
/// the copy that checks the items no walk has checked yet and stands the
/// rest in (the reuse hook of
/// [`crate::check::walk_bundle_by_declaration`]). A declaration's table
/// is what its own walk records, so it is the same whichever walk checked
/// it (`reached_walk_is_the_whole_walk` pins it). Once the whole copy's
/// walk has run, it answers.
pub fn view_types_within(reach: &crate::stdlib_reach::StdlibReach) -> Option<ReachedViews> {
    use std::sync::{Arc, Mutex};
    let program = program()?;
    if reach.is_whole() || STDLIB_WALK.get().is_some() {
        static WHOLE: OnceLock<Option<ReachedViews>> = OnceLock::new();
        return WHOLE
            .get_or_init(|| {
                let (views, monos) = stdlib_walk()?;
                Some(ReachedViews { views: views.clone(), monos: Arc::new(monos.clone()) })
            })
            .clone();
    }
    struct Walked {
        views: Vec<Arc<crate::typed_bodies::ViewTypes>>,
        walked: Vec<bool>,
        monos: Arc<crate::typed_bodies::MonoShapes>,
    }
    static WALKED: Mutex<Option<Walked>> = Mutex::new(None);
    let mut held = WALKED.lock().unwrap_or_else(|e| e.into_inner());
    let held = held.get_or_insert_with(|| Walked {
        views: vec![Arc::default(); program.items.len()],
        walked: vec![false; program.items.len()],
        monos: Arc::default(),
    });
    let missing: std::collections::BTreeSet<usize> = reach.items().filter(|&i| !held.walked[i]).collect();
    if !missing.is_empty() {
        let (views, monos, _) = walk_copy(&|_, i| {
            (!missing.contains(&i)).then(|| crate::check::DeclChecked {
                typing: Vec::new(),
                reveal: Vec::new(),
                views: Arc::default(),
            })
        })?;
        for &i in &missing {
            if let Some(v) = views.get(i) {
                held.views[i] = v.clone();
            }
            held.walked[i] = true;
        }
        if monos.keys().any(|n| !held.monos.contains_key(n)) {
            let mut all = (*held.monos).clone();
            for (n, m) in monos {
                all.entry(n).or_insert(m);
            }
            held.monos = Arc::new(all);
        }
    }
    let empty: Arc<crate::typed_bodies::ViewTypes> = Arc::default();
    Some(ReachedViews {
        views: (0..program.items.len()).map(|i| if reach.contains(i) { held.views[i].clone() } else { empty.clone() }).collect(),
        monos: held.monos.clone(),
    })
}

/// What [`view_types_within`] answers: each item's `views` table, in item
/// order, and the monomorph shapes the walks typed.
#[derive(Clone)]
pub struct ReachedViews {
    pub views: Vec<std::sync::Arc<crate::typed_bodies::ViewTypes>>,
    pub monos: std::sync::Arc<crate::typed_bodies::MonoShapes>,
}

/// `["std","io","file","File"]` → `"__StdIoFileFile"`, the mangled
/// name the bodies actually declare. Struct-literal paths in user
/// code are written in the public spelling, so resolving a
/// handle-method call needs this hop.
pub fn mangled_locus_name(segs: &[&str]) -> Option<&'static str> {
    hale_stdlib::PATH_RENAMES
        .iter()
        .find(|(path, _)| *path == segs)
        .map(|(_, name)| *name)
}

/// Rewrite merged cross-seed symbols back to the spelling the user
/// wrote (`__lib_foo_bar_Baz` -> `alias::Baz`).
///
/// A diagnostic naming a mangled symbol points at something that
/// appears nowhere in their source and cannot be searched for.
/// Longest-mangled-first so a symbol that is a prefix of another
/// cannot partially rewrite it.
///
/// Builds the [`Demangler`] for this one call; a caller that demangles
/// again for the same table keeps one.
pub fn demangle_imports(
    diags: &mut [hale_syntax::Diag],
    import_renames: &[(Vec<String>, String)],
) {
    Demangler::new(import_renames).demangle_diags(diags);
}

/// One rename table's demangling, indexed (F.40 phase 3, X3): the table
/// [`demangle_imports`] applies, and an index from each mangled name to
/// its rows.
///
/// The table is applied as a scan applies it, row by row, longest
/// mangled name first, each row rewriting every occurrence of its
/// mangled name in the text as it stands after the rows before it. The
/// scan tested every row against every string (dna/host's 224 messages
/// against the 58,005 rows its table held before X3 1 of 3: 1.1 to
/// 3.5 s per editor publication). Every
/// mangled name starts `__`, so the rows a string contains are found
/// from the string instead: at each `__` in it, each length a mangled
/// name has, looked up in the index. The next row applied is the first
/// row, after the one applied last, whose name the text contains; the
/// rows between them are rows the scan would test against that same
/// text and skip. So a string comes out exactly as the scan leaves it,
/// a rewrite that makes a new occurrence (or a later row of the same
/// mangled name) included, at the price of its own length.
///
/// Shared with the model builder's stdlib-absorption displays (GH #476
/// Change 5a), so witness spellings cannot drift.
pub struct Demangler {
    /// `(mangled, public)`, `__`-prefixed only, longest mangled first,
    /// ties in table order: the order the rows apply in.
    table: Vec<(String, String)>,
    /// Each mangled name's rows, as positions in `table`, ascending.
    rows: HashMap<String, Vec<usize>>,
    /// The lengths the mangled names have, each once.
    lengths: Vec<usize>,
}

impl Demangler {
    /// The demangling of `import_renames` and the stdlib's
    /// `PATH_RENAMES`.
    pub fn new(import_renames: &[(Vec<String>, String)]) -> Demangler {
        // GH #436 follow-up: the stdlib table applies unconditionally.
        // This used to return early when a program had no imports, so a
        // diagnostic naming a Hale-source stdlib locus rendered its
        // MANGLED name — `__StdSecretSigner::sign` — a symbol that
        // appears nowhere in the author's program. Claims witnesses hit
        // this the moment `secret_use` became findable.
        // Only genuinely MANGLED spellings are rewritten. Some stdlib
        // renames alias a BARE name (`ParseError`, `IoError` — the
        // injected error types); substring-replacing those corrupts any
        // message that legitimately contains the word ("MyParseError" →
        // "Mystd::str::ParseError"). A `__` prefix is what makes a name
        // unspeakable in user source, and unspeakable names are the
        // entire reason this pass exists.
        Demangler::from_rows(
            import_renames
                .iter()
                // GH #746: a key's head may be a SCOPED alias (`u$0`); a
                // diagnostic shows the alias the author wrote.
                .map(|(segs, mangled)| (mangled.clone(), display_path(segs)))
                .chain(hale_stdlib::PATH_RENAMES.iter().map(
                    |(segs, mangled)| (mangled.to_string(), segs.join("::")),
                ))
                .filter(|(mangled, _)| mangled.starts_with("__"))
                .collect(),
        )
    }

    /// The demangling of `(mangled, public)` rows, each mangled name
    /// `__`-prefixed, applied longest first.
    fn from_rows(mut table: Vec<(String, String)>) -> Demangler {
        table.sort_by_key(|(m, _)| std::cmp::Reverse(m.len()));
        let mut rows: HashMap<String, Vec<usize>> = HashMap::new();
        for (at, (mangled, _)) in table.iter().enumerate() {
            rows.entry(mangled.clone()).or_default().push(at);
        }
        let mut lengths: Vec<usize> = table.iter().map(|(m, _)| m.len()).collect();
        lengths.dedup();
        Demangler { table, rows, lengths }
    }

    /// `s` in the author's spelling.
    pub fn demangle(&self, s: &str) -> String {
        let mut out = s.to_string();
        let mut from = 0;
        while let Some(at) = self.next_row(&out, from) {
            let (mangled, public) = &self.table[at];
            out = out.replace(mangled.as_str(), public);
            from = at + 1;
        }
        out
    }

    /// Every message of `diags` in the author's spelling.
    pub fn demangle_diags(&self, diags: &mut [hale_syntax::Diag]) {
        for d in diags.iter_mut() {
            if d.message.contains("__") {
                d.message = self.demangle(&d.message);
            }
        }
    }

    /// The first row at or after `from` whose mangled name `s` contains.
    fn next_row(&self, s: &str, from: usize) -> Option<usize> {
        let bytes = s.as_bytes();
        let mut next: Option<usize> = None;
        for start in 0..bytes.len().saturating_sub(1) {
            if bytes[start] != b'_' || bytes[start + 1] != b'_' {
                continue;
            }
            for &len in &self.lengths {
                let Some(name) = s.get(start..start + len) else { continue };
                let Some(rows) = self.rows.get(name) else { continue };
                let after = rows.partition_point(|&r| r < from);
                if let Some(&row) = rows.get(after) {
                    next = Some(next.map_or(row, |n| n.min(row)));
                }
            }
        }
        next
    }
}

/// One path-rename key as the author wrote it: the head unscoped
/// (GH #746), the rest verbatim.
fn display_path(segs: &[String]) -> String {
    let mut out = String::new();
    for (i, seg) in segs.iter().enumerate() {
        if i > 0 {
            out.push_str("::");
        }
        if i == 0 {
            out.push_str(hale_syntax::ast::unscoped_alias(seg));
        } else {
            out.push_str(seg);
        }
    }
    out
}

/// Demangle ONE string through the same table. Builds the
/// [`Demangler`] for that one string: a caller with many strings builds
/// it once (GH #1159 — the model builder built the table per absorbed
/// edge, and the table was 92% of `hale check` on a generated
/// organization).
pub fn demangle_str(
    s: &str,
    import_renames: &[(Vec<String>, String)],
) -> String {
    Demangler::new(import_renames).demangle(s)
}

/// Where a STDLIB-origin span sits, as `<file>:<line>:<col>` in the
/// embedded stdlib source (GH #856).
///
/// A span raised from a stdlib body is an offset into
/// `hale_stdlib::AP_SOURCE`, which parses at base 0 in a space of
/// its own. It is not a bundle offset, so no seed file's window may
/// be asked about it — but it IS a real position in a real file, and
/// the renderers name it instead of inventing a seed location: the
/// language server materializes those files to a read-only cache for
/// exactly this reason, so `io_tcp.hl:118` is something a reader can
/// open.
///
/// `None` when the offset falls outside the concatenation (a
/// synthetic span, or the separator byte between two files).
pub fn stdlib_span_location(span: hale_syntax::Span) -> Option<String> {
    let off = span.start.as_usize();
    let (name, content, local) = hale_stdlib::ap_file_at(off)?;
    let (line, col) =
        hale_syntax::Span::new(local, local).line_col(content);
    Some(format!("{}:{}:{}", name, line, col))
}

/// The note a renderer prints in place of a position for a
/// stdlib-origin span: the sentence every channel says, plus the
/// stdlib file and line when the offset resolves to one.
pub fn stdlib_span_note(span: hale_syntax::Span) -> String {
    match stdlib_span_location(span) {
        Some(at) => {
            format!("{}, {}", hale_syntax::Diag::STDLIB_NOTE, at)
        }
        None => hale_syntax::Diag::STDLIB_NOTE.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::Demangler;

    /// The scan the index replaced: every row, in order, tested against
    /// the text as the rows before it left it.
    fn scan(d: &Demangler, s: &str) -> String {
        let mut out = s.to_string();
        for (mangled, public) in &d.table {
            if out.contains(mangled.as_str()) {
                out = out.replace(mangled.as_str(), public);
            }
        }
        out
    }

    fn rows(rows: &[(&str, &str)]) -> Demangler {
        Demangler::from_rows(rows.iter().map(|(m, p)| (m.to_string(), p.to_string())).collect())
    }

    #[test]
    fn the_index_spells_what_the_scan_spells() {
        let cases: &[(&[(&str, &str)], &str, &str)] = &[
            // a name that is a prefix of another: the longer first
            (&[("__a_b", "x::b"), ("__a_bc", "x::bc")], "use __a_bc and __a_b", "use x::bc and x::b"),
            // one mangled name under two aliases: the first row's spelling
            (&[("__l_T", "a::T"), ("__l_T", "b::T")], "`__l_T`", "`a::T`"),
            // a rewrite that makes another row's name: applied, as the scan applies it
            (&[("__long_name", "__x"), ("__x", "done")], "see __long_name", "see done"),
            // two names of one length overlapping: the earlier row wins
            (&[("__b_cd", "B"), ("__a__b", "A")], "__a__b_cd", "__aB"),
            // Unicode before and inside a name keeps byte boundaries intact.
            (&[("__café", "café::T"), ("__😀", "emoji::T")], "é `__café` 😀 __😀", "é `café::T` 😀 emoji::T"),
            // A replacement can complete an adjacent later name.
            (&[("__long", "_"), ("__x", "done")], "__long_x", "done"),
            // a name the text does not hold, and a name recurring
            (&[("__q", "Q")], "nothing mangled", "nothing mangled"),
            (&[("__q", "Q")], "__q__q___q", "QQ_Q"),
        ];
        for (table, input, spelled) in cases {
            let d = rows(table);
            assert_eq!(scan(&d, input), *spelled, "the scan, over {input:?}");
            assert_eq!(d.demangle(input), *spelled, "the index, over {input:?}");
        }
    }

    /// Random tables and texts over a small alphabet, so names overlap,
    /// nest and recur: the index spells every text as the scan does.
    #[test]
    fn the_index_equals_the_scan_over_random_tables() {
        let mut state: u64 = 0x9e37_79b9_7f4a_7c15;
        let mut next = |n: u64| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state % n
        };
        const ALPHABET: &[u8] = b"__ab:";
        fn word(next: &mut dyn FnMut(u64) -> u64, max: u64) -> String {
            (0..next(max) + 1).map(|_| ALPHABET[next(ALPHABET.len() as u64) as usize] as char).collect()
        }
        for _ in 0..3000 {
            let table: Vec<(String, String)> = (0..next(6) + 1)
                .map(|_| (format!("__{}", word(&mut next, 4)), word(&mut next, 5)))
                .collect();
            let d = Demangler::from_rows(table);
            for _ in 0..10 {
                let text = word(&mut next, 24);
                assert_eq!(d.demangle(&text), scan(&d, &text), "{:?} over {text:?}", d.table);
            }
        }
    }
}

#[cfg(test)]
mod reached_walk {
    use std::sync::Arc;

    /// A walk of some of the copy's items, the rest stood in: each item it
    /// checked has the table the whole copy's walk gives it, and every
    /// monomorph shape it typed is the whole walk's. So an item's table is
    /// the same whichever walk checked it, and the reached views
    /// ([`super::view_types_within`]) are the whole copy's where a program
    /// reaches.
    #[test]
    fn reached_walk_is_the_whole_walk() {
        let (whole, whole_monos) = super::stdlib_walk().expect("the stdlib parses");
        let n = whole.len();
        let hello = hale_syntax::parse_source("fn main() { println(\"hi\"); }").expect("parses");
        let reach = crate::stdlib_reach::StdlibReach::of(&[&hello]);
        let mut parts: Vec<Vec<bool>> = (0..3).map(|k| (0..n).map(|i| i % 3 == k).collect()).collect();
        parts.push((0..n).map(|i| reach.contains(i)).collect());
        parts.push((0..n).map(|i| i >= n / 2).collect());
        for (p, part) in parts.iter().enumerate() {
            let (views, monos, _) = super::walk_copy(&|_, i| {
                (!part[i]).then(|| crate::check::DeclChecked {
                    typing: Vec::new(),
                    reveal: Vec::new(),
                    views: Arc::default(),
                })
            })
            .expect("the stdlib parses");
            for i in (0..n).filter(|&i| part[i]) {
                assert!(views[i] == whole[i], "part {p}: item {i}'s table is not the whole walk's");
            }
            for (name, shape) in &monos {
                assert_eq!(whole_monos.get(name), Some(shape), "part {p}: monomorph `{name}`");
            }
        }
    }

    /// The copy reads no method as a value, so no item outside a reach
    /// holds the flag the owned-view pass reads for every program
    /// (`crate::stdlib_reach` reaches no item for one).
    #[test]
    fn the_copy_reads_no_method_as_a_value() {
        let views = super::view_types().expect("the stdlib parses");
        let reading: Vec<usize> = (0..views.len()).filter(|&i| views[i].method_values()).collect();
        assert!(reading.is_empty(), "items {reading:?} read a method as a value: reach them always in `stdlib_reach`");
    }
}
