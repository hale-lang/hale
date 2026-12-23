use super::MODEL_DUMP_DEMANDED;
use std::cell::OnceCell;
use std::sync::atomic::Ordering;
use std::path::Path;
use crate::shared::frontend::LoadMode;
use crate::shared::source::Disk;
use crate::verbs::model::diff_lines;
use hale_frontend::snapshot::{Config, Environment, LoadError, Snapshot};
use crate::shared::diag::render_diag_json;
use crate::shared::diag::render_flows;
use crate::shared::diag::render_located;
use crate::shared::frontend::retain_owned_advisories;
use crate::shared::options::{compile_target, configured_target, flag_value_in, parse_target};
/// Resolve a flat list of import directives originating from one
/// importer directory: for each import, locate the target on disk
/// (entry-relative file or dir, workspace-root fallback dir),
/// parse every `.hl` file, mangle each sub-program with the
/// import alias + the file's stem, and merge the mangled items
/// into `merged_items`. Populates `renames` with
/// `(["<alias>", "<TopName>"], mangled_name)` entries so the
/// codegen can resolve `alias::Name` references downstream.
///
/// Imports inside the imported libs ARE followed (A4, G34): for
/// each lib file's own `import` directives, recurse with the lib's
/// directory as the importer_dir. The `visited` canonical-path set
/// breaks cycles. Each lib gets its own alias-prefixed mangled
/// names, so a transitive util lib reached through two different
/// libs lives twice in the binary — no re-export, no dedup, just
/// per-importer scoped resolution.
/// The topology artifact of the snapshot's model, rendered into `cell`
/// the first time a flag asks for it. A program that does not typecheck
/// has no model, so `doing` is refused, with the error kind that
/// blocked it, and the exit code is the error.
fn topology_artifact<'c>(
    cell: &'c OnceCell<String>,
    snap: &Snapshot,
    target: &Path,
    doing: &str,
) -> Result<&'c str, u8> {
    if cell.get().is_none() {
        match snap
            .demand_model()
            .and_then(|model| {
                Ok((model, snap.demand_effect_certificates()?, snap.demand_alloc_summary()?, snap.demand_law_selection()?))
            })
        {
            Ok((model, effects, summary, laws)) => {
                // The artifact's law rows, constitution identities and
                // environment label are the snapshot's law selection, the
                // one the check reported (outside review of #1283,
                // finding 1). Its law evidence reads the check's effects
                // certificate report and the allocation summary the check
                // read.
                let art = hale_types::topology::dump_topology_over(&snap.bundle(), model, effects, summary, laws);
                let _ = cell.set(art);
            }
            Err(b) => return Err(refuse_without_model(target, doing, b)),
        }
    }
    Ok(cell.get().map(String::as_str).unwrap_or_default())
}

/// The refusal every flag that needs the model prints when the
/// program does not typecheck: exit 1, the program named, the kind of
/// the first error.
/// GH #1417 (R1): the document `hale check --api` prints from the
/// surface rows: the inventory; with `--exposure NAME --caller
/// PRINCIPAL [--holds R,…]`, that exposure's description for the caller
/// holding those roles under its role source (the role source is program
/// code the check does not run, so what the caller holds is an input);
/// with `--surface NAME` and one of `--openapi`, `--json-schema`,
/// `--mcp`, `--proto`, that projection of the surface. Law 6's statement of each
/// row the document lists whose error type is `ClosureViolation` goes to
/// stderr as a note.
fn api_document(
    snap: &Snapshot,
    rows: &hale_types::surfaces::SurfaceRows,
    flag_value: &dyn Fn(&str) -> Result<Option<String>, String>,
) -> Result<String, String> {
    use crate::surface_doc;
    let programs: Vec<&hale_syntax::ast::Program> = snap.programs().values().collect();
    let schemas = hale_types::surfaces::Schemas::of(&programs);
    let exposure = flag_value("--exposure")?;
    let caller = flag_value("--caller")?;
    let holds: std::collections::BTreeSet<String> = flag_value("--holds")?
        .map(|v| v.split(',').map(str::trim).filter(|r| !r.is_empty()).map(str::to_string).collect())
        .unwrap_or_default();
    let surface = flag_value("--surface")?;
    let argv: Vec<String> = std::env::args().collect();
    let forms: Vec<&str> =
        ["--openapi", "--json-schema", "--mcp", "--proto"].into_iter().filter(|f| argv.iter().any(|a| a == f)).collect();
    let notes = |surface: Option<&str>, members: Option<&[String]>| {
        for (s, m, note) in hale_types::surfaces::server_error_notes(rows) {
            if surface.is_none_or(|x| x == s) && members.is_none_or(|ms| ms.contains(&m)) {
                eprintln!("note: {note}");
            }
        }
    };
    let doc = match (exposure, surface, forms.as_slice()) {
        (None, None, []) => {
            notes(None, None);
            surface_doc::inventory(rows, &schemas)
        }
        (Some(exposure), None, []) => {
            let caller = caller.ok_or("--exposure takes --caller: the principal the exposure establishes")?;
            let doc = surface_doc::description(rows, &schemas, &exposure, &caller, &holds)?;
            if let surface_doc::J::Obj(pairs) = &doc {
                let surface = pairs.iter().find_map(|(k, v)| match (k.as_str(), v) {
                    ("surface", surface_doc::J::Str(s)) => Some(s.clone()),
                    _ => None,
                });
                let listed: Vec<String> = pairs
                    .iter()
                    .filter(|(k, _)| k == "members")
                    .flat_map(|(_, v)| match v {
                        surface_doc::J::Arr(ms) => ms.clone(),
                        _ => Vec::new(),
                    })
                    .filter_map(|m| match m {
                        surface_doc::J::Obj(p) => p.into_iter().find_map(|(k, v)| match (k.as_str(), v) {
                            ("name", surface_doc::J::Str(n)) => Some(n),
                            _ => None,
                        }),
                        _ => None,
                    })
                    .collect();
                if let Some(s) = surface {
                    notes(Some(&s), Some(&listed));
                }
            }
            doc
        }
        (None, Some(surface), [form]) => {
            notes(Some(&surface), None);
            match *form {
                // the protobuf form is text, not a JSON document
                "--proto" => return surface_doc::proto(rows, &schemas, &surface),
                "--openapi" => surface_doc::openapi(rows, &schemas, &surface)?,
                "--json-schema" => surface_doc::json_schema(rows, &schemas, &surface)?,
                _ => surface_doc::mcp(rows, &schemas, &surface)?,
            }
        }
        (None, Some(_), []) => return Err("--surface takes one of --openapi, --json-schema, --mcp, --proto".to_string()),
        (None, None, [_, ..]) => return Err("--openapi, --json-schema, --mcp and --proto take --surface NAME".to_string()),
        (None, Some(_), [_, _, ..]) => return Err("one form at a time: --openapi, --json-schema, --mcp or --proto".to_string()),
        (Some(_), _, _) => {
            return Err("--exposure describes one exposure; --surface's forms are the surface's, not an exposure's".to_string())
        }
    };
    Ok(doc.pretty())
}

fn refuse_without_model(target: &Path, doing: &str, b: &hale_frontend::snapshot::Blocked) -> u8 {
    eprintln!(
        "refusing to {}: `{}` does not typecheck, so its model \
         is not a truthful description of any program. Fix the \
         {} first.",
        doing,
        target.display(),
        b.because.first().map_or("error", |d| d.kind_str())
    );
    1
}

/// GH #730 / #1048: a borrow must outlive its holder — a handle stored
/// by name into a locus-carrying field, or kept by a method
/// (`Router.add`), is never the holder's to reclaim, so the frame, the
/// dispatch or the binding that owns it must last longer than the
/// holder. Errors, with the witness call site where a parameter carries
/// the handle in. Beside it the GH #737 notice. `build`, `run` and
/// `test` refuse the same through their snapshot (`Config::build_rules`).
/// Which locus accepts which child is the snapshot's ownership graph's
/// (its rows; the bundle's own walk where the graph is blocked).
fn borrow_diags(snap: &Snapshot) -> Vec<hale_syntax::Diag> {
    let bundle = snap.bundle();
    let progs: Vec<&hale_syntax::ast::Program> = bundle.programs.values().copied().collect();
    let own;
    let ownership = match snap.demand_ownership_graph() {
        Ok(graph) => &graph.rows,
        Err(_) => {
            own = hale_types::ownership_graph::OwnershipRows::of(&bundle);
            &own
        }
    };
    hale_types::borrow_lifetime::borrow_lifetime_diags_with_renames(
        &progs,
        &bundle.snapshot,
        &bundle.import_renames,
        ownership,
    )
}

/// GH #2108: a seed whose own `main locus` nothing starts — no `fn main`
/// — is refused at the locus's name, in the build's words: one of the
/// rules a build refuses beside the check (`hale_types::build_rule_diags`),
/// which `hale check` runs itself, as it runs the borrow rule.
fn unstarted_main_diags(snap: &Snapshot) -> Vec<hale_syntax::Diag> {
    match snap.demand_entry() {
        Ok(entry) => hale_types::entry::unstarted_main_diags(&snap.bundle(), entry),
        Err(_) => Vec::new(),
    }
}

/// Where `span` is for `hale check --units`: its file relative to the
/// directory checked, its line and column, and its text on one line. A
/// file outside that directory — a sibling seed imported as
/// `"../common"` — is written with `..` rather than absolute, so a
/// recorded report does not name the machine or the checkout it was
/// made in (review of #1416).
fn unit_report_place(
    span: hale_syntax::Span,
    file_bases: &[(u32, std::path::PathBuf, u32)],
    sources: &std::collections::BTreeMap<std::path::PathBuf, String>,
    root: &Path,
) -> Option<hale_types::unit_report::Place> {
    let off = span.start.as_usize() as u32;
    let (base, path, _) = file_bases.iter().find(|(base, _, len)| hale_syntax::file_owns_offset(*base, *len, off))?;
    let src = sources.get(path)?;
    let local = span.shifted(base.wrapping_neg());
    let (line, col) = local.line_col(src);
    let shown = hale_frontend::diag::display_relative(root, path);
    Some(hale_types::unit_report::Place {
        at: format!("{shown}:{line}:{col}"),
        text: hale_types::unit_report::collapsed(local.slice(src)),
    })
}

/// `--report-unbounded-use`'s lines: `unbounded-use`, the decorator's
/// `path:line` (the path relative to the working directory; a stdlib
/// decorator's, `crates/hale-stdlib/hl/<file>`, as the repository spells
/// it, whatever the working directory), the fn's name as the program
/// spells it, the survey sites and the hot-path warnings it silences, and
/// the decorator (`unbounded`, or `bounded_by(<name>)` with the name as
/// written, GH #1490), tab-separated, sorted by path and line.
fn render_unbounded_use(
    rows: &[hale_types::alloc_summary::UnboundedUse],
    file_bases: &[(u32, std::path::PathBuf, u32)],
    sources: &std::collections::BTreeMap<std::path::PathBuf, String>,
    import_renames: &[(Vec<String>, String)],
) -> String {
    let demangler = hale_types::stdlib_bodies::Demangler::new(import_renames);
    let cwd = std::env::current_dir().unwrap_or_else(|_| std::path::PathBuf::from("."));
    let mut lines: Vec<((String, usize, String), String)> = rows
        .iter()
        .map(|u| {
            let off = u.at.start.as_usize() as u32;
            let own = || {
                file_bases
                    .iter()
                    .find(|(base, _, len)| hale_syntax::file_owns_offset(*base, *len, off))
                    .and_then(|(base, path, _)| {
                        let src = sources.get(path)?;
                        let (line, _) = u.at.shifted(base.wrapping_neg()).line_col(src);
                        Some((hale_frontend::diag::display_relative(&cwd, path), line))
                    })
            };
            let (path, line) = match u.stdlib {
                Some((file, line)) => Some((format!("crates/hale-stdlib/hl/{file}"), line)),
                None => own(),
            }
            .unwrap_or_else(|| ("<unknown>".to_string(), 0));
            let name = demangler.demangle(&u.key.display());
            let deco = match &u.bounded_by {
                Some(bound) => format!("bounded_by({bound})"),
                None => "unbounded".to_string(),
            };
            let text = format!("unbounded-use\t{path}:{line}\t{name}\t{}\t{}\t{deco}\n", u.survey, u.hot_path);
            ((path, line, name), text)
        })
        .collect();
    lines.sort();
    lines.into_iter().map(|(_, l)| l).collect()
}

pub(crate) fn run_check_impl(target: &Path, gate_warnings: bool) -> u8 {
    run_check_impl_env(target, gate_warnings, &[])
}

/// GH #409: `adopt_env` names a constitution the *deployment target*
/// requires, from `[environments.<name>]` in `hale.toml`. It is
/// injected into the main locus's `claims` block exactly as if the
/// source had written `adopt C;` — same evaluation, same closed
/// world, same union with whatever the source already adopts.
///
/// Binding it here rather than in source is what lets ONE entrypoint
/// satisfy different claimsets in different environments: it cannot
/// write two conflicting `adopt` lines, but it can be checked twice.
pub(crate) fn run_check_impl_env(
    target: &Path,
    gate_warnings: bool,
    adopt_env: &[String],
) -> u8 {
    run_check_impl_labelled(target, gate_warnings, adopt_env, None)
}

pub(crate) fn run_check_impl_labelled(
    target: &Path,
    gate_warnings: bool,
    adopt_env: &[String],
    env_label: Option<&str>,
) -> u8 {
    // Phase 4: a fleet seed is checked over its own source and what each
    // import declares, never merged with the seeds it imports (they are
    // its instances, composed as artifacts by `hale fleet check`).
    if crate::deployment::is_fleet_seed(target) {
        return match crate::deployment::check_fleet_seed(target) {
            Ok((fleet, _, _)) => {
                println!(
                    "ok: fleet `{}` checked — {} instance param(s), {} binding(s), {} claim(s)",
                    fleet.name,
                    fleet.instances.len(),
                    fleet.bindings.len(),
                    fleet.claims.len()
                );
                0
            }
            Err(errs) => {
                for e in &errs {
                    eprintln!("{e}");
                }
                1
            }
        };
    }
    match load_for_check(target, adopt_env, env_label) {
        Ok(snap) => check_loaded(target, gate_warnings, &snap),
        Err(code) => code,
    }
}

/// The check's snapshot of `target`, loaded as `hale check` loads it:
/// the `--target` flag and the environment's constitutions. A load that fails has printed why, and `Err` is the exit
/// code. The environment matrix keeps the snapshot its pair's check
/// reads, and reads the identities and the roles from it too (F.40
/// phase 4, A3).
pub(crate) fn load_for_check(
    target: &Path,
    adopt_env: &[String],
    env_label: Option<&str>,
) -> Result<Snapshot, u8> {
    // F.18 / GH #721: the program is checked to what `build` accepts —
    // a call to a bare name nothing binds, or a bare identifier nothing
    // binds, is an error. A FILE target is held to it too: the load
    // reads that file and what its imports reach, never its siblings,
    // exactly as `hale build <file>` loads it, so a name only a sibling
    // declares is unbound in the program both verbs see, and the build
    // refuses it. (A file target used to keep a permissive reading for
    // a sibling's fn, which made `hale check f.hl` accept a call to a
    // fn nobody wrote that `hale build f.hl` refused.) A seed of many
    // files is checked as a seed: `hale check <dir>`.
    let mut config = Config::check(
        true,
        std::env::args().any(|a| a == "--allow-unowned-subscriber"),
    );
    // GH #1948: the hot-path allocation advisory is asked for, never
    // the default: `hale verify` is the discipline gate and reports it,
    // `hale check --warn-hot-path` shows it. A `@hot` fn's findings are
    // errors either way.
    config.derive_theorems = std::env::args().any(|a| a == "--lean-derive");
    config.hot_path_advisory = std::env::args().nth(1).as_deref() == Some("verify")
        || std::env::args().any(|a| a == "--warn-hot-path");
    // GH #1995 S5: the string-match advisory, only when asked for, on
    // `check` and `verify` alike: `verify` fails on any finding, so a
    // style suggestion it always reported would fail every program with
    // such a ladder (dna/ has 150).
    config.string_match_advisory = std::env::args().any(|a| a == "--warn-string-match");
    // `--target`: the target the program is checked for, parsed as
    // `hale build --target` parses it, and the effective target as it
    // is the build's (T1(b)). Without it, a written declaration selects
    // wasm32 and the host is the fallback, as in the build and the
    // editor.
    let args: Vec<String> = std::env::args().collect();
    // `--adopt <constitution>` (repeatable): adopted into the root locus
    // for this check only, as an environment's constitution is
    for (i, a) in args.iter().enumerate() {
        if a == "--adopt" {
            if let Some(v) = args.get(i + 1) {
                if !config.adopt.contains(v) {
                    config.adopt.push(v.clone());
                }
            }
        } else if let Some(v) = a.strip_prefix("--adopt=") {
            if !config.adopt.contains(&v.to_string()) {
                config.adopt.push(v.to_string());
            }
        }
    }
    match flag_value_in(&args, "--target") {
        Ok(None) => {}
        Ok(Some(v)) => match parse_target(&v) {
            Ok(spec) => config.target = configured_target(compile_target(spec), true),
            Err(msg) => {
                eprintln!("{}", msg);
                return Err(2);
            }
        },
        Err(msg) => {
            eprintln!("{}", msg);
            return Err(2);
        }
    }
    // GH #409: an environment binds law to an ENTRYPOINT; the snapshot
    // refuses a seed with no main locus, and adopts the environment's
    // constitutions into the one it has.
    config.environment = env_label.map(|name| Environment {
        name: name.to_string(),
        adopt: adopt_env.to_vec(),
    });
    // F.40 phase 2.2a: one snapshot, and the check demanded from it.
    // `check` resolves cross-seed imports the same way `build` and
    // `run` do (an imported seed's bodies are in the program the
    // analysis walks, so effect assertions, budgets and taint do not
    // stop at a seed boundary), then runs the one sequence before the
    // check: sync inference, the desugars, the mint.
    match Snapshot::load(target, LoadMode::WholeSeed, &Disk, config) {
        Ok(s) => Ok(s),
        // GH #765: a failure that carries diagnostics renders them
        // here, honouring `--json` and resolving each span against
        // the file it lives in — including a file reached only
        // through an `import`.
        Err(LoadError::Load(f)) => Err(f.report()),
        Err(LoadError::Refused(msg)) => {
            eprintln!("{}", msg);
            Err(2)
        }
    }
}

/// The refusals of a name nothing binds (F.18, GH #721, the unknown
/// type and qualifier rules), by the wording each one ends in.
const UNBOUND_NAME_REFUSALS: &[&str] = &[
    "no free fn, generic fn or fn-pointer binding with that name is in scope",
    "no binding, param, const or declaration with that name is in scope",
    "no type, enum, locus, interface or alias with that name is declared",
    "is not an import or a type of this seed",
];

/// A file target is checked alone, as `hale build <file>` builds it:
/// the other `.hl` files of its directory are not loaded. When the
/// check refused a name nothing binds and such files exist, the
/// refusal may be a name one of them declares, so say how to check the
/// seed instead.
fn unloaded_siblings_note(target: &Path, diags: &[hale_syntax::Diag]) -> Option<String> {
    if target.is_dir() {
        return None;
    }
    if !diags.iter().any(|d| d.is_error() && UNBOUND_NAME_REFUSALS.iter().any(|r| d.message.contains(r))) {
        return None;
    }
    let dir = crate::shared::frontend::seed_dir_of(target);
    let own = target.file_name()?;
    let others = std::fs::read_dir(dir)
        .ok()?
        .filter_map(Result::ok)
        .filter(|e| e.path().extension().is_some_and(|x| x == "hl") && e.file_name() != own)
        .count();
    if others == 0 {
        return None;
    }
    Some(format!(
        "note: `{}` was checked alone, as `hale build` builds it; the {} other .hl file(s) beside it \
         are not loaded, so a name only they declare is unbound here — `hale check {}` checks the whole seed",
        target.display(),
        others,
        dir.display()
    ))
}

/// The check over the snapshot [`load_for_check`] loaded: its
/// diagnostics and every flag's dump, and the exit code.
pub(crate) fn check_loaded(target: &Path, gate_warnings: bool, snap: &Snapshot) -> u8 {
    let (sources, file_bases, import_renames, own_files) =
        (snap.sources(), snap.file_bases(), snap.import_renames(), snap.own_files());
    let bundle = snap.bundle();
    // GH #18 item 1 (step 1): dump the per-method allocation summary +
    // call graph and exit. A diagnostic view of the scaffold; no
    // bound-proving yet.
    if std::env::args().any(|a| a == "--dump-alloc-summary") {
        match snap.demand_alloc_summary() {
            Ok(summary) => print!("{}", hale_types::dump_alloc_summary(summary)),
            Err(b) => {
                for d in &b.because {
                    eprintln!("{}", d.message);
                }
                return 1;
            }
        }
        return 0;
    }
    // GH #18 item 5: dump the per-program resource budget (pinned threads,
    // cooperative pools, bus subjects) and exit.
    // GH #265 step 7: the `.hale.effects` manifest — declared
    // contracts + inferred effect sets, stable-sorted. Emit it for
    // review, or DIFF it against a committed copy so an effect
    // regression (a handler that quietly gained a syscall) fails CI
    // the way an API break does.
    // The manifest reads the snapshot's effect rows; a whole seed's load
    // always has a scope, so they are never blocked here.
    let manifest = || match snap.demand_effects() {
        Ok(effects) => hale_types::dump_effects_manifest(&bundle, effects),
        Err(_) => String::new(),
    };
    // A program that does not check has no manifest: its effect rows
    // describe source the compiler refused, and a CI gate diffing them
    // reported "drift" for a program that does not typecheck (a
    // downstream handoff). Either flag says so in one line and falls
    // through to the diagnostics, so the exit code is the check's.
    // Warnings do not block it; any error does, the borrow rule's
    // included, which the check reports further down.
    // The strict secret walk (`--strict-secret`) adds errors of its own
    // further down; the manifest gate counts them too, so the gate and
    // the diagnostics judge the same list (found in review of #1424).
    let strict_secret_diags = || -> Vec<hale_syntax::Diag> {
        if !std::env::args().any(|a| a == "--strict-secret") {
            return Vec::new();
        }
        let progs: Vec<&hale_syntax::ast::Program> = bundle.programs.values().copied().collect();
        hale_types::frontier::secret_taint_strict(&progs)
    };
    let check_failed = || {
        let checked_err = match snap.demand_check() {
            Ok(c) => c.diags.iter().any(|d| d.is_error()),
            Err(_) => true,
        };
        checked_err
            || borrow_diags(snap).iter().any(|d| d.is_error())
            || unstarted_main_diags(snap).iter().any(|d| d.is_error())
            || strict_secret_diags().iter().any(|d| d.is_error())
    };
    let dump_manifest = std::env::args().any(|a| a == "--dump-effects-manifest");
    let manifest_gate = std::env::args()
        .position(|a| a == "--check-effects-manifest")
        .and_then(|i| std::env::args().nth(i + 1));
    let manifest_refused = (dump_manifest || manifest_gate.is_some()) && check_failed();
    if manifest_refused {
        eprintln!("check failed: no effects manifest");
    } else if dump_manifest {
        print!("{}", manifest());
    }
    if let Some(path) = manifest_gate.filter(|_| !manifest_refused) {
        let current = manifest();
        match std::fs::read_to_string(&path) {
            Ok(expected) => {
                if expected != current {
                    eprintln!(
                        "effect manifest changed — {} no longer matches the \
                         program's effects.",
                        path
                    );
                    for line in diff_lines(&expected, &current) {
                        eprintln!("{}", line);
                    }
                    eprintln!(
                        "\nIf the change is intended, regenerate:\n  \
                         hale check <target> --dump-effects-manifest > {}",
                        path
                    );
                    return 1;
                }
            }
            Err(_) => {
                eprintln!(
                    "effect manifest baseline not found: {}\nCreate it:\n  \
                     hale check <target> --dump-effects-manifest > {}",
                    path, path
                );
                return 1;
            }
        }
    }
    if std::env::args().any(|a| a == "--dump-resource-budget") {
        match snap.demand_placement().and_then(|table| Ok((table, snap.demand_alloc_summary()?))) {
            Ok((table, summary)) => print!("{}", hale_types::dump_resource_budget(&bundle, table, summary)),
            Err(b) => {
                for d in &b.because {
                    eprintln!("{}", d.message);
                }
                return 1;
            }
        }
        return 0;
    }
    // GH #382 phase 2: the topology artifact — the serialized model
    // (sorts, relations) + every named claim's result, with a
    // `shape_hash` identity over the model half. Emit for review /
    // third-party re-evaluation, or DIFF against a committed copy so
    // an unreviewed topology or law change fails CI.
    // Dump-mode must not change what `check` MEANS. Returning
    // SUCCESS here made `hale check failing.hl --dump-topology` exit
    // 0 with no diagnostics, so a CI job that added the flag to
    // collect an artifact silently stopped gating — the same file
    // without the flag exits 1 with its witness. Print the artifact,
    // then fall through to the ordinary checker so the exit status
    // and diagnostics are unchanged by observing the program.
    //
    // Flag operands accept both spellings (`--flag value` and
    // `--flag=value`). Previously `--check-topology=base.json` was
    // silently ignored and the command SUCCEEDED — the worst
    // failure mode for a CI gate, since the job looks green while
    // gating nothing. A missing operand is likewise a hard usage
    // error rather than a silent no-op.
    let argv: Vec<String> = std::env::args().collect();
    let flag_value = |flag: &str| -> Result<Option<String>, String> {
        if let Some(eq) = argv.iter().find(|a| {
            a.starts_with(flag) && a.as_bytes().get(flag.len()) == Some(&b'=')
        }) {
            let v = &eq[flag.len() + 1..];
            if v.is_empty() {
                return Err(format!("{}= requires a path", flag));
            }
            return Ok(Some(v.to_string()));
        }
        if let Some(i) = argv.iter().position(|a| a == flag) {
            return match argv.get(i + 1) {
                Some(v) if !v.starts_with('-') => Ok(Some(v.clone())),
                _ => Err(format!(
                    "{} requires a path. Use `{} <path>` or \
                     `{}=<path>`.",
                    flag, flag, flag
                )),
            };
        }
        Ok(None)
    };

    let dump_topology = argv.iter().any(|a| a == "--dump-topology");
    // `=<path>` ONLY, never "consume the next token". Sharing
    // `flag_value` here was destructive: it took the following
    // argument as the destination, so `hale check --dump-topology
    // app.hl` — a flag order this command now accepts — OVERWROTE
    // `app.hl` with the artifact. Losing the file you asked it to
    // inspect is the worst possible reading of an ambiguous
    // argument, and the ambiguity is unresolvable in general
    // because the value is optional. A bare `--dump-topology`
    // writes to stdout.
    let dump_topology_to = argv
        .iter()
        .find_map(|a| a.strip_prefix("--dump-topology="))
        .filter(|v| !v.is_empty())
        .map(|v| v.to_string());
    // One analysis pass, shared by the artifact gate below and the
    // diagnostic report further down: the snapshot computes the check
    // once, and the model with it when the program declares a law.
    // Its whole-load success means nothing blocks it; a block would
    // report what blocked it.
    let checked: Vec<hale_syntax::Diag> = match snap.demand_check() {
        Ok(c) => c.diags.clone(),
        Err(b) => b.because.clone(),
    };
    // F.40 phase 2.3: the artifact projects the snapshot's model — the
    // one the check judged the laws over, so a program with claims
    // derives one model, not two — rendered once for every flag that
    // reads it (the dump and both gates).
    let artifact_cell: OnceCell<String> = OnceCell::new();

    if dump_topology || dump_topology_to.is_some() {
        // The artifact's EXISTENCE means the model is sound.
        //
        // A program that fails to typecheck still produced a full
        // artifact — populated relations, and claims evaluated over a
        // graph derived from source the compiler could not
        // understand. A claim would report `"result": "holds"` for a
        // program that cannot compile: a certificate asserting a
        // property of something that will never run. Worse for a
        // consumer than no artifact, because an admission step
        // looking for "no violated claims" passes it.
        //
        // A VIOLATED claim is the opposite case and still emits: the
        // model is well-defined, the row is a truthful report, and
        // being able to replay a violation independently is the point
        // of publishing the model at all. `DiagKind::Claim` is what
        // separates the two.
        if let Some(d) = checked
            .iter()
            .find(|d| d.is_error() && d.kind != hale_syntax::error::DiagKind::Claim)
        {
            eprintln!(
                "refusing to emit a topology artifact: `{}` does not \
                 typecheck, so its model is not a truthful \
                 description of any program. Fix the {} first.",
                target.display(),
                d.kind_str()
            );
            return 1;
        }
        let artifact = match topology_artifact(&artifact_cell, snap, target, "emit a topology artifact") {
            Ok(a) => a,
            Err(code) => return code,
        };
        match &dump_topology_to {
            Some(path) => {
                if let Err(e) = std::fs::write(path, artifact) {
                    eprintln!("could not write {}: {}", path, e);
                    return 2;
                }
            }
            None => print!("{}", artifact),
        }
    }
    // F.69 (RFC #2332): the generated Lean package — the model as a
    // definition, every certified claim a theorem with the compiler's
    // certificate as its proof, re-checked by HaleCore's verified checker.
    // `--lean <dir>` writes it, `--lean-check <dir>` refuses a directory
    // that is not a fresh emission, `--check-lean <dir>` runs `lake build`
    // and reports a refused certificate at the claim's line.
    let lean_flag = |flag: &str| -> Result<Option<String>, u8> {
        flag_value(flag).map_err(|msg| {
            eprintln!("{}", msg);
            2
        })
    };
    let lean_dir = match lean_flag("--lean") {
        Ok(v) => v,
        Err(code) => return code,
    };
    let lean_check_dir = match lean_flag("--lean-check") {
        Ok(v) => v,
        Err(code) => return code,
    };
    let check_lean_dir = match lean_flag("--check-lean") {
        Ok(v) => v,
        Err(code) => return code,
    };
    let artifact = match lean_flag("--lean-artifact") {
        Ok(v) => v,
        Err(code) => return code,
    };
    if lean_dir.is_some() || lean_check_dir.is_some() || check_lean_dir.is_some() {
        // As the topology artifact: a program that does not typecheck has
        // no model to state, and a theorem about one would be a theorem
        // about nothing.
        if let Some(d) = checked
            .iter()
            .find(|d| d.is_error() && d.kind != hale_syntax::error::DiagKind::Claim)
        {
            eprintln!(
                "refusing to emit a Lean package: `{}` does not typecheck, so \
                 its model is not a truthful description of any program. Fix \
                 the {} first.",
                target.display(),
                d.kind_str()
            );
            return 1;
        }
        // F.69 (LN5): `--lean-derive` states the lower rows and proves the
        // relations are their derivation, inside `--lean-derive-budget <n>`
        // (edges sorted in the kernel; `none` for no budget). Off by default.
        let derive = if argv.iter().any(|a| a == "--lean-derive") {
            match lean_flag("--lean-derive-budget") {
                Ok(None) => Some(Some(super::lean::DERIVE_DEFAULT_BUDGET)),
                Ok(Some(v)) if v == "none" => Some(None),
                Ok(Some(v)) => match v.parse::<usize>() {
                    Ok(n) => Some(Some(n)),
                    Err(_) => {
                        eprintln!("--lean-derive-budget takes a row count or `none`, not `{}`", v);
                        return 2;
                    }
                },
                Err(code) => return code,
            }
        } else {
            None
        };
        let runs_budget = match lean_flag("--lean-runs-budget") {
            Ok(None) => None,
            Ok(Some(v)) => match v.parse::<usize>() {
                Ok(n) => Some(n),
                Err(_) => {
                    eprintln!("--lean-runs-budget takes a number, not `{}`", v);
                    return 2;
                }
            },
            Err(code) => return code,
        };
        let em = match super::lean::emit(snap, target, super::lean::LeanOptions { derive, runs_budget, artifact: artifact.as_deref().map(Path::new) }) {
            Ok(em) => em,
            Err(msg) => {
                eprintln!("{}", msg);
                return 1;
            }
        };
        if let Some(dir) = &lean_dir {
            if let Err(msg) = super::lean::write(&em, Path::new(dir)) {
                eprintln!("{}", msg);
                return 2;
            }
            let label = if em.idempotency.is_some() { "claim " } else { "" };
            super::lean::status(format_args!(
                "wrote the Lean package to {}: {} {label}theorem(s), {} law row(s) not emitted (MANIFEST.json names them)",
                dir, em.theorems, em.not_emitted
            ));
            if artifact.is_some() {
                super::lean::status(format_args!("Artifact.lean contains candidate byte proofs. --check-lean checks them against the supplied module."));
            }
            match &em.derivation {
                super::lean::Derivation::Off => {}
                super::lean::Derivation::Skipped(reason) => super::lean::status(format_args!("derivation not stated: {}", reason)),
                super::lean::Derivation::Emitted { rows, mismatches, runs, runs_skipped } if mismatches.is_empty() => {
                    super::lean::status(format_args!(
                        "derivation stated over {} rows; `derivation_checked` is the kernel's to prove; {} graph theorem(s) read over the executions{}",
                        rows,
                        runs.len(),
                        if runs_skipped.is_empty() { String::new() } else { format!(", {} not ({})", runs_skipped.len(), runs_skipped[0].1) }
                    ))
                }
                super::lean::Derivation::Emitted { rows, mismatches, .. } => {
                    super::lean::status(format_args!(
                        "derivation stated over {} rows, and the compiler's own comparison finds {} mismatch(es) the kernel will refuse — a soundness bug in the derivation or the projection:",
                        rows,
                        mismatches.len()
                    ));
                    for m in mismatches {
                        super::lean::status(format_args!("  {}", m));
                    }
                }
            }
            if let Some(summary) = &em.idempotency {
                super::lean::status(format_args!("Emitted model results for {summary}. Use `--check-lean` to check their roots."));
            }
        }
        if let Some(dir) = &lean_check_dir {
            match super::lean::check_emission(&em, Path::new(dir)) {
                Ok(()) => super::lean::status(format_args!("ok: {} is a fresh emission of `{}`", dir, target.display())),
                Err(problems) => {
                    eprintln!(
                        "--lean-check: {} is not a fresh emission of `{}` — a generated package is regenerated, never edited:",
                        dir,
                        target.display()
                    );
                    for p in &problems {
                        eprintln!("  {}", p);
                    }
                    eprintln!("Regenerate it with `hale verify {} --lean {}`.", target.display(), dir);
                    return 1;
                }
            }
        }
        // The package is checked AS THIS PROGRAM'S: its identities must be
        // the program's now, or its proofs are about something else.
        if let Some(dir) = &check_lean_dir {
            let code = super::lean::check_lean(Path::new(dir), &em, target);
            if code != 0 {
                return code;
            }
        }
    } else if artifact.is_some() {
        eprintln!("--lean-artifact requires --lean, --lean-check or --check-lean");
        return 2;
    }
    // GH #1835 (slice 1): the requirements artifact, beside the topology
    // artifact and refused as it is: what a program that does not
    // typecheck reads describes no program. `=<path>` only, as
    // `--dump-topology`, so a following target is never overwritten.
    let dump_requirements = argv.iter().any(|a| a == "--dump-requirements");
    let dump_requirements_to =
        argv.iter().find_map(|a| a.strip_prefix("--dump-requirements=")).filter(|v| !v.is_empty()).map(str::to_string);
    if dump_requirements || dump_requirements_to.is_some() {
        if let Some(d) = checked.iter().find(|d| d.is_error() && d.kind != hale_syntax::error::DiagKind::Claim) {
            eprintln!(
                "refusing to emit a requirements artifact: `{}` does not typecheck, so what it reads is not what any \
                 program reads. Fix the {} first.",
                target.display(),
                d.kind_str()
            );
            return 1;
        }
        let artifact = super::requirements::artifact(target, snap);
        match &dump_requirements_to {
            Some(path) => {
                if let Err(e) = std::fs::write(path, artifact) {
                    eprintln!("could not write {}: {}", path, e);
                    return 2;
                }
            }
            None => print!("{}", artifact),
        }
    }
    // GH #1417 (R1): the surface rows' documents. Same refusal rule as
    // the artifact; the document is stdout's alone (the check's report is
    // stderr's), so it can be compared byte for byte.
    if argv.iter().any(|a| a == "--api") {
        if let Some(d) = checked.iter().find(|d| d.is_error() && d.kind != hale_syntax::error::DiagKind::Claim) {
            eprintln!(
                "refusing to describe the api: `{}` does not typecheck, so its description would name a \
                 program that does not exist. Fix the {} first.",
                target.display(),
                d.kind_str()
            );
            return 1;
        }
        let rows = match snap.demand_surface_rows() {
            Ok(rows) => rows,
            Err(b) => {
                eprintln!("refusing to describe the api: {}", b.because.first().map_or("blocked", |d| d.message.as_str()));
                return 1;
            }
        };
        match api_document(snap, rows, &flag_value) {
            Ok(text) => print!("{text}"),
            Err(msg) => {
                eprintln!("hale check --api: {msg}");
                return 2;
            }
        }
        // An imported surface is held to its source (spec/api.md § Imported
        // surfaces): each row the source has since added, removed or changed
        // is a line on stderr, the document staying stdout's alone.
        // Every file the load read, the seeds it imports among them, each
        // seed's files judged together: a block's source is relative to
        // its own file and its records are its seed's.
        let files: Vec<std::path::PathBuf> = snap
            .own_files()
            .iter()
            .cloned()
            .chain(snap.file_bases().iter().map(|(_, p, _)| p.clone()))
            .collect();
        match crate::api_import::drift_by_seed(&files) {
            Ok(reports) => {
                if crate::api_import::print_reports(&reports, &mut std::io::stderr()) != 0 {
                    return 1;
                }
            }
            Err(msg) => {
                eprintln!("hale check --api: {msg}");
                return 2;
            }
        }
    }
    // GH #476 Change 2: the canonical-model demand surface. Same
    // refusal rule as the artifact — a model of a program that does
    // not typecheck describes nothing.
    if argv.iter().any(|a| a == "--dump-model")
        || MODEL_DUMP_DEMANDED.load(Ordering::Relaxed)
    {
        if let Some(d) = checked.iter().find(|d| {
            d.is_error()
                && d.kind != hale_syntax::error::DiagKind::Claim
        }) {
            eprintln!(
                "refusing to derive a model: `{}` does not typecheck, \
                 so its model is not a truthful description of \
                 any program. Fix the {} first.",
                target.display(),
                d.kind_str()
            );
            return 1;
        }
        // The check's own model when the program declares a law, so a
        // dump of a claim-bearing program derives it once.
        let model = match snap.demand_model() {
            Ok(m) => m,
            Err(b) => {
                eprintln!(
                    "refusing to derive a model: `{}` does not typecheck, \
                     so its model is not a truthful description of \
                     any program. Fix the {} first.",
                    target.display(),
                    b.because.first().map_or("error", |d| d.kind_str())
                );
                return 1;
            }
        };
        if let Err(e) = model.validate() {
            // A builder bug, never user error: the derivation
            // produced a value that is not a model. Loud, named, and
            // fatal — an invalid model must not print as one.
            eprintln!(
                "internal error: derived model violates a model law: \
                 {:?} (this is a hale bug — please report it)",
                e
            );
            return 2;
        }
        print!(
            "{}",
            hale_types::model_builder::render_internal(model)
        );
    }
    // P2 from the devex review: `--check-topology` compares the
    // ENTIRE artifact text, so a claim rename or a comment-only edit
    // that moves every provenance offset fails the gate and reports
    // that the program's "model" changed — even when `shape_hash`,
    // which is the model's identity, did not. Both gates now exist
    // and are named for what they compare:
    //   --check-topology        exact artifact snapshot (law +
    //                           model + provenance)
    //   --check-topology-shape  the model identity only
    // `shape_hash` was already verified stable across renames and
    // source motion, and sensitive to a real graph change, so it is
    // the right key for the loose gate.
    let shape_gate = match flag_value("--check-topology-shape") {
        Ok(v) => v,
        Err(msg) => {
            eprintln!("{}", msg);
            return 2;
        }
    };
    if let Some(path) = shape_gate {
        // The current side is the model's identity read from the
        // model (`project_shape_hash`, the value the artifact stamps),
        // rendered as the artifact renders it; only the baseline, a
        // file, is read from text (F.40 phase 2.4). A program that
        // does not typecheck has no model to compare, and is refused
        // by name as the artifact gate refuses it.
        let current = match snap.demand_model() {
            Ok(model) => {
                format!("{:016x}", hale_types::topology_projection::project_shape_hash(model))
            }
            Err(b) => return refuse_without_model(target, "compare a topology baseline", b),
        };
        // The hash VALUE, not the raw line — the gate's whole point
        // is that this is the model's identity, and a diagnostic
        // that makes you read past `"shape_hash": ` and a trailing
        // comma to compare two hex strings is working against that.
        let hash_of = |s: &str| -> Option<String> {
            s.lines()
                .find(|l| l.contains("\"shape_hash\""))
                .and_then(|l| l.split(':').nth(1))
                .map(|v| v.trim().trim_matches(',').trim_matches('"').to_string())
        };
        match std::fs::read_to_string(&path) {
            Ok(expected) if matches!(
                hale_types::topology::verify_artifact_digest(&expected),
                Some(false)
            ) =>
            {
                // This gate greps ONE line out of the baseline, so a
                // baseline whose `shape_hash` line was edited to match
                // would pass while the model it claims to describe
                // says otherwise. The whole-body digest is what makes
                // the grepped line trustworthy; a baseline that fails
                // it is not a mismatch to report, it is a file that
                // cannot be reasoned about.
                eprintln!(
                    "topology baseline {} is corrupt: its \
                     `artifact_digest` does not match its contents. \
                     Regenerate it:\n  hale check <target> \
                     --dump-topology > {}",
                    path, path
                );
                return 2;
            }
            Ok(expected) => match (hash_of(&expected), Some(current)) {
                (Some(a), Some(b)) if a != b => {
                    eprintln!(
                        "topology SHAPE changed — the program's \
                         model no longer matches {}.\n  baseline: \
                         {}\n  current:  {}\n\nClaim renames and \
                         source motion do NOT affect this gate; a \
                         changed graph does. Regenerate:\n  hale \
                         check <target> --dump-topology > {}",
                        path, a, b, path
                    );
                    return 1;
                }
                (None, _) | (_, None) => {
                    eprintln!(
                        "topology baseline {} has no shape_hash line",
                        path
                    );
                    return 2;
                }
                _ => {}
            },
            Err(_) => {
                eprintln!(
                    "topology baseline not found: {}\nCreate \
                     it:\n  hale check <target> --dump-topology > {}",
                    path, path
                );
                return 1;
            }
        }
    }
    let check_topology_path = match flag_value("--check-topology") {
        Ok(v) => v,
        Err(msg) => {
            eprintln!("{}", msg);
            return 2;
        }
    };
    if let Some(path) = check_topology_path {
        let current = match topology_artifact(&artifact_cell, snap, target, "compare a topology baseline") {
            Ok(a) => a,
            Err(code) => return code,
        };
        match std::fs::read_to_string(&path) {
            Ok(expected) => {
                if expected != current {
                    eprintln!(
                        "topology artifact changed — {} no longer matches \
                         byte-for-byte. This gate covers law, model AND \
                         provenance, so a claim rename or source motion \
                         trips it even when the model is identical; use \
                         --check-topology-shape to gate the model alone.",
                        path
                    );
                    for line in diff_lines(&expected, current) {
                        eprintln!("{}", line);
                    }
                    eprintln!(
                        "\nIf the change is intended, regenerate:\n  \
                         hale check <target> --dump-topology > {}",
                        path
                    );
                    return 1;
                }
            }
            Err(_) => {
                eprintln!(
                    "topology baseline not found: {}\nCreate it:\n  \
                     hale check <target> --dump-topology > {}",
                    path, path
                );
                return 1;
            }
        }
    }
    // GH #18 item 5: the CI gate. `--check-resource-budget <path>` reads a
    // TOML ceiling file and fails the build if any count exceeds it.
    {
        let cli_args: Vec<String> = std::env::args().collect();
        let ceiling_path = cli_args
            .iter()
            .position(|a| a == "--check-resource-budget")
            .and_then(|i| cli_args.get(i + 1));
        if let Some(path) = ceiling_path {
            #[derive(serde::Deserialize, Default)]
            #[serde(deny_unknown_fields)]
            struct CeilingToml {
                pinned_threads: Option<usize>,
                cooperative_pools: Option<usize>,
                bus_subjects: Option<usize>,
                fd_open_sites: Option<usize>,
            }
            let text = match std::fs::read_to_string(path) {
                Ok(t) => t,
                Err(e) => {
                    eprintln!("--check-resource-budget: cannot read `{}`: {}", path, e);
                    return 1;
                }
            };
            let ct: CeilingToml = match toml::from_str(&text) {
                Ok(c) => c,
                Err(e) => {
                    eprintln!("--check-resource-budget: invalid budget file `{}`: {}", path, e);
                    return 1;
                }
            };
            let ceiling = hale_types::resource_budget::ResourceCeiling {
                pinned_threads: ct.pinned_threads,
                cooperative_pools: ct.cooperative_pools,
                bus_subjects: ct.bus_subjects,
                fd_open_sites: ct.fd_open_sites,
            };
            let (table, summary) =
                match snap.demand_placement().and_then(|table| Ok((table, snap.demand_alloc_summary()?))) {
                    Ok(both) => both,
                    Err(b) => {
                        for d in &b.because {
                            eprintln!("{}", d.message);
                        }
                        return 1;
                    }
                };
            let violations = hale_types::check_resource_ceiling(&bundle, table, summary, &ceiling);
            if violations.is_empty() {
                println!("resource budget OK (within `{}`)", path);
                return 0;
            }
            for v in &violations {
                eprintln!(
                    "resource budget exceeded: {} — raise the ceiling in `{}` if intentional",
                    v, path
                );
            }
            return 1;
        }
    }
    let mut diags = checked;
    // Advisories about code the target does not own are dropped.
    //
    // `check` resolving imports is what makes cross-seed ERRORS
    // visible, and that is the point — a soundness violation reached
    // through an import is still your violation. But the same change
    // drags every advisory lint in every imported seed into the
    // target's output: checking one downstream app began reporting 47
    // hot-path warnings from `lib/` and `pond/`, and since `hale
    // verify` gates on ANY finding, 10 of 12 apps that passed it
    // started failing. A gate that goes red for library internals
    // you cannot edit from here is a gate people switch off.
    //
    // Nothing is lost: an advisory about a seed is reported when that
    // seed is checked, which is how a multi-seed project is checked
    // anyway — a real multi-seed project checks every seed directly).
    // Errors are NEVER filtered, wherever they originate.

    // GH #18 item 1 → M3 stage 5 (2026-07-02): unbounded-allocation
    // warnings are DEFAULT-ON (the flip call after the 402-warning
    // audit: every audited true positive preserved, every residual FP
    // in a documented accepted class — see
    // notes/unbounded-alloc-audit-2026-07-02.md). The analysis itself
    // spares run-to-exit programs (a `main` with no run loop and no
    // bus handler warns nothing), so scripts still owe nothing.
    //
    // Surfaces:
    //  - default: the whole-program survey, every site.
    //  - `--no-warn-unbounded-alloc` — the opt-OUT.
    //  - `--warn-unbounded-alloc` — accepted-and-ignored (former
    //    opt-in spelling).
    //  - `@unbounded fn` carves a fn out; `@bounded locus` is now
    //    redundant with the default but still accepted.
    // Warnings print but never fail the build (only errors do).
    let survey_all =
        !std::env::args().any(|a| a == "--no-warn-unbounded-alloc");
    // Over the snapshot's summary: the one the check's certificate
    // engine read, blocked only with the scope.
    if let Ok(summary) = snap.demand_alloc_summary() {
        diags.extend(hale_types::unbounded_alloc_warnings(&bundle, summary, survey_all));
    }
    // GH #1490: which `@unbounded` / `@bounded_by` decorators silence
    // anything. One line per decorated fn or hook of the program (its
    // imported seeds' included), with the survey sites and hot-path
    // warnings it drops, on stdout, so a script can aggregate across
    // every program that compiles a shared seed. It changes nothing the
    // check reports or its exit code.
    if std::env::args().any(|a| a == "--report-unbounded-use") {
        match (snap.demand_alloc_summary(), snap.demand_scope()) {
            (Ok(summary), Ok(top)) => {
                let rows = hale_types::unbounded_use_report(&bundle, summary, top);
                print!("{}", render_unbounded_use(&rows, file_bases, sources, import_renames));
            }
            _ => eprintln!("unbounded-use: not reported: the program does not resolve"),
        }
    }
    // GH #18 item 5: opt-in fd-resource-leak warnings.
    if std::env::args().any(|a| a == "--warn-resource-leak") {
        if let Ok(summary) = snap.demand_alloc_summary() {
            diags.extend(hale_types::resource_leak_warnings(summary));
        }
    }
    // GH #436: opt-in fail-closed `@secret` containment. The default
    // `@secret` pass is a LINT (warnings, narrow traversal). This one
    // walks every branch, propagates aliases, and reports
    // `uncertified` for anything it cannot follow — it newly fails
    // programs that compile today, which is why it is a flag and not
    // the default. See spec/verification.md § "Secrets".
    // GH #436: which loci could be `@sealed` today, and what it would
    // cost. `@sealed` is opt-in, so adopting it across an existing
    // codebase is otherwise a question you can only answer by reading.
    // The survey reads the param-access rows of the snapshot's typed
    // bodies, the ones the sealed rule judged: blocked only with the
    // scope, whose errors were reported above.
    if std::env::args().any(|a| a == "--sealable") {
        match snap.demand_typed_bodies() {
            Ok(typed) => {
                let progs: Vec<&hale_syntax::ast::Program> =
                    bundle.programs.values().copied().collect();
                let rows = hale_types::sealability::survey(&progs, typed);
                eprint!("{}", hale_types::sealability::render(&rows));
            }
            Err(_) => eprintln!("sealability: not surveyed: the program does not resolve, so no access was typed"),
        }
    }
    // GH #1076 (U5): the unit dialect's witness report, a query over the
    // snapshot's unit rows and the conversions its check recorded: every
    // scalar declaration's denomination, policy, headroom and width, and
    // every narrowing with its factor and the policy that discharged it.
    // On stdout, so it can be recorded and diffed; `--json` makes it one
    // object. It changes nothing the check reports or its exit code.
    if std::env::args().any(|a| a == "--units") {
        match (snap.demand_units(), snap.demand_typed_bodies()) {
            (Ok(units), Ok(typed)) => {
                let root = match target.parent() {
                    _ if target.is_dir() => target,
                    Some(dir) if !dir.as_os_str().is_empty() => dir,
                    _ => Path::new("."),
                };
                let place = |span: hale_syntax::Span| unit_report_place(span, file_bases, sources, root);
                let report = hale_types::unit_report::report(units, typed, &place);
                if std::env::args().any(|a| a == "--json") {
                    println!("{}", hale_types::unit_report::render_json(&report));
                } else {
                    print!("{}", hale_types::unit_report::render(&report));
                }
            }
            _ => eprintln!("units: not reported: the program does not resolve, so no conversion was typed"),
        }
    }
    // GH #736: which `release` clause makes a locus type a flow. Whether
    // `T` is a flow is decided over the whole program, imported seeds
    // included, so a child still reclaimed when its `run()` returns after
    // its own owner dropped the hook is answered here: every clause that
    // names its type, with the file and line.
    // The rows are the snapshot's, the ones the check judged with.
    if std::env::args().any(|a| a == "--flows") {
        let flows = snap.demand_flows().expect("a whole seed has no hole, so its flow rows are never blocked");
        eprint!("{}", render_flows(flows, file_bases, sources, import_renames));
    }
    diags.extend(strict_secret_diags());
    // GH #730 / #1048: a borrow must outlive its holder.
    diags.extend(borrow_diags(snap));
    diags.extend(unstarted_main_diags(snap));
    // #8 LSP groundwork (2026-07-02): `hale check --json` emits
    // NDJSON diagnostics on STDOUT (one object per line: file,
    // line, col, severity, kind, message) for editor/LSP
    // consumption. The human rendering stays on stderr otherwise.
    // With `hale check` at ~10 ms on the largest apps, an
    // on-save/on-keystroke loop needs nothing more than this.
    let json_mode = std::env::args().any(|a| a == "--json");
    // Every diagnostic renders in the spelling the author wrote.
    // Effect witnesses were demangled at their source, but any other
    // check that names a type or method — the no-locus-return rule,
    // for one — still emitted `__lib_lib_a_b_OrderBook.query_bulk`,
    // a symbol that appears nowhere in their program. Doing it once
    // here covers every pass rather than each remembering.
    hale_types::stdlib_bodies::demangle_imports(&mut diags, import_renames);
    retain_owned_advisories(&mut diags, own_files, file_bases);
    // GH #1835 (slice 1): the secrets the program reads against the
    // manifest's `[dna.secrets]`. After the ownership filter: a read in an
    // imported seed is still this program's read.
    let (at_reads, at_manifest) = super::requirements::drift(target, snap);
    diags.extend(at_reads);
    // A deferred theorem is informational. Every ordinary advisory
    // and every failed proof still counts against the verify gate.
    let unchecked = diags.iter().filter(|d| !d.is_error()
        && d.proof.as_ref().is_some_and(|p| p.kind == "unchecked")).count();
    if !diags.is_empty() || !at_manifest.is_empty() {
        for d in &diags {
            if json_mode {
                println!("{}", render_diag_json(d, file_bases, sources));
            } else {
                eprintln!("{}", render_located(d, file_bases, sources));
            }
        }
        for w in &at_manifest {
            if json_mode {
                println!("{}", w.render_json());
            } else {
                eprintln!("{}", w.render());
            }
        }
        // check: warnings print but don't fail; only errors do.
        if gate_warnings && diags.len() + at_manifest.len() > unchecked {
            if !json_mode {
                eprintln!(
                    "verify: {} finding(s) — the discipline gate \
                     fails on advisories too",
                    diags.len() + at_manifest.len() - unchecked
                );
            }
            return 1;
        }
        if diags.iter().any(|d| d.is_error()) {
            if !json_mode {
                if let Some(note) = unloaded_siblings_note(target, &diags) {
                    eprintln!("{note}");
                }
            }
            return 1;
        }
    }
    // T4: the link libraries a build of this program would take —
    // `--link`, and each imported package's `[ffi] link` — held to the
    // `LinkLibrary` cell, as `hale build` holds them before any tool is
    // looked up: a record against the manifest's line, or the flag.
    if let Ok(row) = snap.demand_target() {
        let args: Vec<String> = std::env::args().collect();
        let links: Vec<String> =
            args.windows(2).filter(|w| w[0] == "--link").map(|w| w[1].clone()).collect();
        let entry_dir = if target.is_dir() {
            target.to_path_buf()
        } else {
            target.parent().unwrap_or(Path::new(".")).to_path_buf()
        };
        let inputs = crate::shared::options::link_inputs(
            &links,
            snap.entry_imports(),
            &entry_dir,
            crate::shared::workspace::find_workspace_root(target).as_deref(),
        );
        let refused = crate::shared::options::link_refusals(row, &inputs);
        if !refused.is_empty() {
            for r in &refused {
                if json_mode {
                    println!("{}", serde_json::json!({ "severity": "error", "kind": "capability", "message": r }));
                } else {
                    eprintln!("{r}");
                }
            }
            return 1;
        }
    }
    if !json_mode {
        // Count the target's own files, not `programs` entries — a
        // multi-file seed merges into one program before checking.
        let n_files = own_files
            .len()
            .max(snap.programs().keys().filter(|p| !hale_frontend::snapshot::is_std_law_program(p)).count());
        if unchecked > 0 {
            eprintln!("checked: {n_files} file(s), {unchecked} unchecked theorem(s)");
        } else if gate_warnings {
            eprintln!("verified: {} file(s), 0 findings", n_files);
        } else {
            eprintln!("ok: {} file(s) typechecked", n_files);
        }
    }
    0
}
