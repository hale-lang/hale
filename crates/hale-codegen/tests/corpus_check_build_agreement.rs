//! A program the checker accepts must also build.
//!
//! `hale check` passing and `hale build` failing is the worst
//! failure mode the toolchain has: the error arrives late, from a
//! different layer, usually without a source location, and it tells
//! the author their *working* program is unbuildable.
//!
//! Three of these were found in a single afternoon, by accident,
//! while writing ordinary example code:
//!
//!   * `restart(c) for N` — checked, modelled in the artifact, and
//!     refused by codegen ("recovery modifier not lowered")
//!   * `handler: u` naming a sibling param — checked, then "unknown
//!     identifier `u`" with no location
//!   * `std::http::Server { port: 9100 }` — checked, then "param
//!     `handler` is required"
//!
//! They shared a hiding place. The 92 fixtures under
//! `tests/fixtures/examples/` are compiled and RUN by
//! `corpus_oracle`, but the ~1400 programs embedded in Rust test
//! strings were only ever typechecked — and all three lived there.
//!
//! So this closes the gap: every embedded program the checker
//! accepts is put through codegen. Two exclusions, both principled:
//!
//!   * programs the checker REJECTS are diagnostic fixtures; being
//!     unbuildable is their purpose;
//!   * programs that `import` a sibling seed, because the harvester
//!     takes one seed at a time — the other half is not present, so
//!     "unknown qualified name `t::Intent`" is the harvester
//!     speaking, not the compiler.
//!
//! ## The third exclusion, removed (GH #829)
//!
//! There used to be a third: "programs with no entry point cannot be
//! built by definition". That was wrong, and it was a hole in the
//! gate exactly the shape of the programs this file exists to catch.
//! Codegen synthesizes the C `main` itself and lowers every
//! declaration whether or not a user `fn main` calls it, so an
//! entry-point-less program compiles fine — and the checks that
//! DIVERGE (a stdlib call with a wrong-typed argument, a construct
//! codegen never learned to lower) live in those declarations, not
//! in the entry point. A `locus`-only snippet embedded in a Rust
//! test — the harvester's staple, since `program_like` admits any
//! literal with a top-level `locus` — was therefore typechecked and
//! never compiled.
//!
//! `crates/hale-types/tests/bus_graph.rs`'s
//! `std::io::tcp::recv_into(0, 0, 64)` was one such program: check
//! clean, build refused. So every harvested program now goes through
//! codegen; one with no entry point gets a synthetic `fn main() { }`
//! appended ([`with_synthetic_main`]) and is built like any other.
//!
//! Slow (it lowers and links each one), so it is `#[ignore]`d like
//! the oracle's sanitizer sweep and run explicitly in CI. The
//! programs are independent, so the sweep hands them out to worker
//! threads and aggregates by index — see `sweep_threads`, and
//! `HALE_CORPUS_SWEEP_THREADS=1` to walk it serially.
//!
//! ## The other direction (GH #779)
//!
//! `strict_check_refuses_nothing_the_build_accepts` walks the same
//! corpus for the converse failure: `hale check <dir>` refusing a
//! program `hale build` accepts. It is NOT ignored, because it only
//! builds the programs the strict rule refuses — a handful, not 1400.

#[path = "../../hale-types/tests/support/entries.rs"]
mod entries;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicUsize, Ordering};

use hale_syntax::ast::TopDecl;

#[path = "support/harness.rs"]
mod harness;
#[path = "support/build.rs"]
mod build_opts;

// The loaded-seed harness held to the bare-program harness over the same
// corpus (F.40 phase 4, T1), built in this binary.
#[path = "loaded_seed_agreement.rs"]
mod loaded_seed_agreement;

/// Does something in this program start it?
fn has_entry_point(program: &hale_syntax::ast::Program) -> bool {
    program.items.iter().any(|i| match i {
        TopDecl::Fn(f) => f.name.name == "main",
        TopDecl::Locus(l) => l.is_main,
        _ => false,
    })
}

/// Does the program have the top-level `fn main` a build starts at?
fn has_fn_main(program: &hale_syntax::ast::Program) -> bool {
    program.items.iter().any(|i| matches!(i, TopDecl::Fn(f) if f.name.name == "main"))
}

/// GH #829: a program with no `fn main`, with `fn main() { }`
/// appended — the smallest thing that makes it a program without
/// changing what codegen must lower. Every declaration it carries is
/// still lowered (codegen walks the decls, not the call graph), so
/// the divergences that hide in a library-shaped snippet are reached.
///
/// That includes a library APPLICATION seed: a `main locus` with no
/// `fn main`, which an importer starts. Alone, `hale check` and the build
/// refuse it at the locus's name ("a `main locus` is started by `fn main`
/// ...", GH #2108), a build rule the check's own diagnostics, which the
/// sweep compares, do not hold; built as a library it reaches every
/// declaration the same way.
///
/// A program that already has a `fn main` is returned untouched: a
/// second one would be the harness inventing a compile error.
fn with_synthetic_main(
    program: &hale_syntax::ast::Program,
) -> std::borrow::Cow<'_, hale_syntax::ast::Program> {
    if has_fn_main(program) {
        return std::borrow::Cow::Borrowed(program);
    }
    let stub = hale_syntax::parse_source("fn main() { }\n")
        .expect("the synthetic entry point must parse");
    let mut wrapped = program.clone();
    wrapped.items.extend(stub.items);
    std::borrow::Cow::Owned(wrapped)
}

/// Whether the program's effective target, checked with no `--target`,
/// is wasm32: the effective-target row over it, as `hale check` derives
/// it.
fn declares_wasm32(program: &hale_syntax::ast::Program) -> bool {
    let mut programs: BTreeMap<String, &hale_syntax::ast::Program> = BTreeMap::new();
    programs.insert(String::new(), program);
    hale_types::capability::target_row(&hale_types::Bundle::new(programs)).is_wasm32()
}

/// Whether this box builds wasm32: wasm-ld, and a clang with the wasm32
/// backend (bare or `-18`), probed once.
fn wasm32_toolchain() -> bool {
    static HAS: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *HAS.get_or_init(|| {
        let runs = |n: &str| std::process::Command::new(n).arg("--version").output().is_ok_and(|o| o.status.success());
        if !(runs("wasm-ld") || runs("wasm-ld-18")) {
            return false;
        }
        let c = harness::unique_bin("hale_cb_wasm_probe").with_extension("c");
        let _ = std::fs::write(&c, "int x;\n");
        let ok = ["clang", "clang-18"].iter().any(|cc| {
            std::process::Command::new(cc)
                .args(["--target=wasm32", "-c"])
                .arg(&c)
                .arg("-o")
                .arg(c.with_extension("o"))
                .output()
                .is_ok_and(|o| o.status.success())
        });
        let _ = std::fs::remove_file(&c);
        let _ = std::fs::remove_file(c.with_extension("o"));
        ok
    })
}

/// The sweep's verdict on one harvested program.
#[derive(Debug, PartialEq)]
enum Verdict {
    /// Not the sweep's business (see the exclusions in the module
    /// doc); it carries the reason so a test can say which.
    Skipped(&'static str),
    Built,
    /// `hale check` accepted it and `hale build` refused it — the
    /// divergence this file exists to catch. Carries the codegen
    /// error, rendered.
    Refused(String),
}

/// One program, decided the way the sweep decides it.
///
/// A function rather than the body of the loop so the coverage can
/// be pinned by a fast test: `an_entry_point_less_program_is_built`
/// asks this for its verdict on a program with no entry point, and
/// restoring the GH #829 skip makes that test fail immediately
/// instead of quietly shrinking the ~1500-program sweep.
fn sweep_verdict(source: &str, bin_tag: &str) -> Verdict {
    let Ok(program) = hale_syntax::parse_source(source) else {
        return Verdict::Skipped("does not parse");
    };
    // Diagnostic fixtures are SUPPOSED to fail; their being
    // unbuildable is not a divergence.
    //
    // `check_program` holds the whole-program rules since GH #911 B1,
    // so this reads the corpus exactly as `hale check <dir>` reads a
    // seed — which is the comparison the ratchet is for.
    if entries::check_program(&program).iter().any(|d| d.is_error()) {
        return Verdict::Skipped("the checker rejects it");
    }
    // Cross-seed: the sibling seed is not in this fragment.
    // Matched on the source because an import is not a
    // `TopDecl` — it is consumed before the AST.
    if source.contains("import \"") {
        return Verdict::Skipped("imports a sibling seed");
    }
    // An `@ffi` declaration names a symbol the program's HOST side
    // provides (a C object the test compiles beside it, a wasm loader's
    // import); the sweep links none of those, so such a program cannot
    // build here whatever the checker says, and its link failure would
    // only shout in the log as if something broke. Matched on the source
    // like the import above: the annotation is on the declaration.
    if source.contains("@ffi(") {
        return Verdict::Skipped("declares an @ffi host import, whose host side is the test's");
    }
    // GH #829: no entry point is not a reason to skip; it is a
    // reason to add one.
    let program = with_synthetic_main(&program);
    // The program is built for the target it was checked for, its
    // effective target (T1(b)): a `target wasm { }` declaration selects
    // wasm32, so comparing its check with a native build compared
    // unlike things.
    let mut options = build_opts::options();
    if declares_wasm32(&program) {
        if !wasm32_toolchain() {
            return Verdict::Skipped("declares wasm32, and this box has no wasm32 clang or wasm-ld");
        }
        options.target = hale_codegen::CompileTarget::Wasm32;
    }
    let bin = harness::unique_bin(bin_tag);
    // `program` is the swept AST with a synthetic entry point added, which no source text spells: built from the AST
    match build_opts::build_program(&program, &bin, &[], &options) {
        Ok(()) => {
            let _ = std::fs::remove_file(&bin);
            Verdict::Built
        }
        Err(e) => Verdict::Refused(format!("{:?}", e)),
    }
}

/// How many programs the sweep decides at once.
///
/// `HALE_CORPUS_SWEEP_THREADS=1` restores the serial walk, which is
/// what to reach for when a failure needs to be read without
/// interleaving — the verdicts are per-program and the aggregation
/// is by index, so the two runs report identically.
fn sweep_threads() -> usize {
    if let Ok(v) = std::env::var("HALE_CORPUS_SWEEP_THREADS") {
        if let Ok(n) = v.parse::<usize>() {
            if n > 0 {
                return n;
            }
        }
    }
    // Capped like `corpus_oracle`'s pool: each worker runs a clang
    // link, so the useful width is bounded well before the core
    // count on a big machine, and CI runners have four.
    std::thread::available_parallelism()
        .map(|n| n.get().min(8))
        .unwrap_or(4)
}

#[test]
#[ignore = "compiles ~1500 programs; run explicitly (see corpus_oracle)"]
fn every_check_clean_corpus_program_also_builds() {
    let mut checked = 0usize;
    let mut built = 0usize;
    // origin -> the codegen error, deduplicated by message so a
    // single unlowered construct reports once with its sites rather
    // than a hundred times.
    let mut failures: BTreeMap<String, Vec<String>> = BTreeMap::new();

    // One program's verdict does not depend on another's, and
    // `build_executable` is already driven from eight threads of one
    // process by `corpus_oracle`: the LLVM `Context` is created per
    // call, the object path derives from the caller's
    // `harness::unique_bin` (pid + an atomic process-local counter),
    // and the cached runtime objects are written to a per-call temp
    // path and renamed into place precisely so concurrent same-process
    // builds cannot clobber each other. So the sweep is handed out
    // across workers rather than walked.
    //
    // The ORDER is preserved deliberately: each verdict is stored at
    // its program's index and aggregated afterwards in corpus order,
    // so `checked`, `built` and the ratchet's rendered list are
    // byte-identical to the serial run. Nothing here may depend on
    // completion order.
    let programs =
        hale_corpus::parseable(|s| hale_syntax::parse_source(s).is_ok());
    let next = AtomicUsize::new(0);
    let n_workers = sweep_threads().min(programs.len().max(1));
    let programs = &programs;
    let per_worker: Vec<Vec<(usize, Verdict)>> = std::thread::scope(|scope| {
        let handles: Vec<_> = (0..n_workers)
            .map(|_| {
                let next = &next;
                scope.spawn(move || {
                    let mut mine: Vec<(usize, Verdict)> = Vec::new();
                    loop {
                        let i = next.fetch_add(1, Ordering::Relaxed);
                        let Some(p) = programs.get(i) else { break };
                        // The tag is the program's index rather than a
                        // running count of checked programs: it only
                        // names a temp file, and an index is unique
                        // without a shared counter.
                        mine.push((
                            i,
                            sweep_verdict(&p.source, &format!("hale_cb_{}", i)),
                        ));
                    }
                    mine
                })
            })
            .collect();
        handles
            .into_iter()
            // Re-raise a worker's panic as its own panic rather than
            // burying the message in a join error.
            .map(|h| h.join().unwrap_or_else(|e| std::panic::resume_unwind(e)))
            .collect()
    });

    let mut verdicts: Vec<Option<Verdict>> =
        (0..programs.len()).map(|_| None).collect();
    for (i, v) in per_worker.into_iter().flatten() {
        verdicts[i] = Some(v);
    }

    for (p, v) in programs.iter().zip(verdicts) {
        let v = v.expect("every swept program is handed out exactly once");
        match v {
            Verdict::Skipped(_) => continue,
            Verdict::Built => {
                checked += 1;
                built += 1;
            }
            Verdict::Refused(e) => {
                checked += 1;
                failures.entry(e).or_default().push(p.origin.clone());
            }
        }
    }

    // The sweep must actually cover something: a harvester change
    // that silently matched nothing would otherwise pass forever.
    assert!(
        checked > 200,
        "only {} check-clean buildable programs found — the corpus \
         sweep is broken, not the compiler",
        checked
    );

    // A RATCHET, not a clean bill of health. Each recorded divergence
    // is a check the compiler performs in codegen that the checker
    // could perform earlier, with a span. 2026-10-14 closed fourteen
    // of the twenty-one recorded then; the seven that remain are one
    // shape, a `main locus` with no `fn main` ("program has no `fn
    // main()`": five check_rules.rs programs and the two
    // imported-main-claims seeds), whose check-side refusal is its own
    // change. They are recorded so that:
    //
    //   * a NEW divergence fails immediately — that is the point;
    //   * a FIXED one also fails, so the list cannot quietly rot
    //     into a list of things that are no longer true.
    //
    // Shrinking it is the work. Regenerate with
    // HALE_REGEN_CHECK_BUILD=1 only after reading the diff.
    let mut current: Vec<String> = failures
        .iter()
        .flat_map(|(_, origins)| origins.iter().cloned())
        .collect();
    current.sort();
    current.dedup();
    let rendered = current.join("\n") + "\n";

    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/check_build_divergences.txt");
    if std::env::var("HALE_REGEN_CHECK_BUILD").as_deref() == Ok("1") {
        std::fs::write(&path, &rendered).expect("write baseline");
        return;
    }
    let expected = std::fs::read_to_string(&path).unwrap_or_default();
    if rendered == expected {
        return;
    }

    let exp: std::collections::BTreeSet<&str> =
        expected.lines().filter(|l| !l.is_empty()).collect();
    let cur: std::collections::BTreeSet<&str> =
        current.iter().map(|s| s.as_str()).collect();
    let new_divergences: Vec<&&str> =
        cur.difference(&exp).collect();
    let fixed: Vec<&&str> = exp.difference(&cur).collect();

    let mut msg = String::new();
    if !new_divergences.is_empty() {
        msg.push_str(&format!(
            "\n{} NEW check/build divergence(s) — `hale check` accepts \
             what `hale build` refuses, which tells an author their \
             working program is broken, late, from another layer:\n",
            new_divergences.len()
        ));
        for o in &new_divergences {
            let err = failures
                .iter()
                .find(|(_, v)| v.iter().any(|x| x == **o))
                .map(|(k, _)| k.as_str())
                .unwrap_or("?");
            msg.push_str(&format!("  {}\n    {}\n", o, err));
        }
    }
    if !fixed.is_empty() {
        msg.push_str(&format!(
            "\n{} recorded divergence(s) now build — good. Regenerate \
             the baseline so it keeps meaning what it says:\n",
            fixed.len()
        ));
        for o in &fixed {
            msg.push_str(&format!("  {}\n", o));
        }
    }
    panic!(
        "{}\n{} of {} check-clean programs do not build.\n\
         Regenerate: HALE_REGEN_CHECK_BUILD=1 cargo test --release \
         -p hale-codegen --test corpus_check_build_agreement -- --ignored",
        msg,
        checked - built,
        checked
    );
}

/// GH #829 — the coverage the sweep gained, pinned cheaply.
///
/// Locus-only programs, none with an entry point, all check-clean.
/// Before #829 the sweep skipped them on "no entry point", so a
/// check-accepts/build-refuses divergence in one — the exact thing
/// this file is the gate for — was invisible to it. Each must now be
/// BUILT by the sweep.
///
/// This test also pinned the refused half with a program the check
/// accepted and codegen refused (`std::process::run(…) or discard;`,
/// then `accept(c: Interface)`). Each such program is a divergence the
/// work is closing — the first builds since a statement `or discard`
/// drops a value (friction sweep 2026-10-12), the second is being moved
/// to the check — so a pinned example only lives until its fix lands.
/// The sweep's own ratchet (`check_build_divergences.txt`) holds the
/// divergences that remain; this test holds that an entry-point-less
/// program reaches the build at all. The second program is the
/// divergence the friction sweep closed in codegen: a method whose
/// `match` returns in every arm was refused as falling through.
///
/// The verdicts come from [`sweep_verdict`], which is the sweep's
/// own decision procedure, so restoring the skip fails here in
/// seconds rather than silently shrinking an `#[ignore]`d sweep
/// nobody runs by hand.
///
/// The programs are deliberately PLAIN string literals: the corpus
/// harvester scrapes `r#"…"#` literals out of test sources, and a
/// program written to be unbuildable would otherwise harvest itself
/// into the sweep's own ratchet baseline. Do not "tidy" them into
/// raw strings.
#[test]
fn an_entry_point_less_program_is_built() {
    let lowers = "locus Counter {\n\
                  params { n: Int = 0; }\n\
                  fn bump() { self.n = self.n + 1; }\n\
                  }\n";
    let match_returns = "locus Namer {\n\
                         fn name(n: Int) -> String {\n\
                         match n {\n\
                         0 -> { return \"zero\"; },\n\
                         _ -> { return \"many\"; },\n\
                         }\n\
                         }\n\
                         }\n";

    for (src, tag) in [(lowers, "hale_cb_ep_lowers"), (match_returns, "hale_cb_ep_match")] {
        let program = hale_syntax::parse_source(src).expect("parses");
        assert!(
            !has_entry_point(&program),
            "this test is about programs with NO entry point; this one \
             has one, so it proves nothing:\n{}",
            src
        );
        let errors: Vec<String> = entries::check_program(&program)
            .into_iter()
            .filter(|d| d.is_error())
            .map(|d| d.message)
            .collect();
        assert!(
            errors.is_empty(),
            "a program the checker rejects is a diagnostic fixture and \
             is skipped for that reason instead — this one must check \
             clean to test what it claims to: {:?}\n{}",
            errors,
            src
        );
        assert_eq!(
            sweep_verdict(src, tag),
            Verdict::Built,
            "an entry-point-less program that lowers must be BUILT by the \
             sweep, not skipped:\n{}",
            src
        );
    }
}

/// A library application seed — a `main locus` with no `fn main`, which
/// an importer starts — passes the check's own rules, and `hale check`
/// and `hale build` of it alone refuse it at the locus's name, by the
/// build rule beside the check (GH #2108, `entry_point_placement`). The
/// sweep builds it as the library it is, with the synthetic `fn main()
/// { }` it gives every seed without one, so its declarations are lowered
/// and its being unstarted is not counted as a divergence.
///
/// Plain string literals, for the reason given above.
#[test]
fn a_library_application_seed_is_built_as_a_library() {
    let library = "main locus App {\n\
                   run { println(\"hi\"); }\n\
                   }\n";
    let program = hale_syntax::parse_source(library).expect("parses");
    assert!(!has_fn_main(&program));
    let errors: Vec<String> =
        entries::check_program(&program).into_iter().filter(|d| d.is_error()).map(|d| d.message).collect();
    assert!(errors.is_empty(), "the check's own rules pass it: {errors:?}");
    let programs = std::iter::once(("main.hl".to_string(), &program)).collect();
    let refused: Vec<String> = entries::check_bundle_for_build(&hale_types::Bundle::new(programs), false)
        .into_iter()
        .filter(|d| d.is_error())
        .map(|d| d.message)
        .collect();
    assert_eq!(
        refused,
        vec!["a `main locus` is started by `fn main`, and this seed has none: add `fn main() { App { }; }`".to_string()],
        "alone, the build rule beside the check refuses it, as `hale check` does"
    );
    assert_eq!(sweep_verdict(library, "hale_cb_library_application"), Verdict::Built);
}

/// GH #1076 (U1, review): a quantity literal in a default checked clean
/// and was refused by the build. A parameter's default is typed at the
/// invocation in a walk whose findings the check discards, which took
/// the not-yet boundary's error with them; a field's default was not
/// typed at all. The check refuses each now, at the literal, so the
/// build is never reached. U3: the literal's unit has no quantity here,
/// and the quantity rules' errors survive the discarded walk.
///
/// Plain string literals, for the reason given above.
#[test]
fn a_unit_value_in_a_default_is_refused_by_the_check_not_the_build() {
    let param = "unit cent;\n\
                 fn take(n: Int = 3cent) { println(n); }\n\
                 fn main() { take(); }\n";
    let field = "unit cent;\n\
                 type S { n: Int = 3cent; }\n\
                 fn main() { let s = S {}; println(s.n); }\n";
    for src in [param, field] {
        let program = hale_syntax::parse_source(src).expect("parses");
        let errors: Vec<hale_syntax::Diag> =
            entries::check_program(&program).into_iter().filter(|d| d.is_error()).collect();
        assert_eq!(errors.len(), 1, "one error from the check: {:?}\n{}", errors, src);
        assert_eq!(errors[0].span.slice(src), "3cent", "located at the literal:\n{}", src);
        assert!(errors[0].message.starts_with("`3cent`: the units of `cent` have no quantity"), "{}", errors[0].message);
        assert_eq!(
            sweep_verdict(src, "hale_cb_unit_default"),
            Verdict::Skipped("the checker rejects it"),
            "the check refuses it, so the build is never reached:\n{}",
            src
        );
    }
}

/// GH #1076 (U5): a quantity named `Bytes` checked clean and was refused
/// by the build. A type position reads `Bytes` as the buffer type before
/// any declaration, so `let n: Bytes = 4B;` checked against the buffer
/// while lowering found no row for `4B` ("quantity literal `4B` has no
/// required `expression_typing` row"). Law 12 refuses the declaration at
/// its name, so the build is never reached.
///
/// Plain string literals, for the reason given above.
#[test]
fn a_quantity_named_like_a_builtin_type_is_refused_by_the_check_not_the_build() {
    let src = "unit B;\n\
               type Bytes = quantity Int in B;\n\
               fn main() { let n: Bytes = 4B; println(f\"{len(n)}\"); }\n";
    let program = hale_syntax::parse_source(src).expect("parses");
    let errors: Vec<hale_syntax::Diag> =
        entries::check_program(&program).into_iter().filter(|d| d.is_error()).collect();
    assert_eq!(errors.len(), 1, "one error from the check: {:?}", errors);
    assert_eq!(errors[0].span.slice(src), "Bytes", "located at the name");
    assert_eq!(
        sweep_verdict(src, "hale_cb_unit_builtin_name"),
        Verdict::Skipped("the checker rejects it"),
        "the check refuses it, so the build is never reached"
    );
}

/// GH #1076 (U1, review): the not-yet boundary refused `Money(1)` as a
/// cast to the scalar type `Money` before the callee was resolved, so a
/// local of that name holding a fn was refused too. The local is the
/// callee: the program checks, builds and runs it, as it does when
/// `Money` is an alias. With no local, a quantity's cast of an `Int` is
/// refused by the check before the build (U3: a count becomes a quantity
/// by a unit); an identity's is a conversion (U2), which builds and
/// prints 1.
///
/// U2 (fix): lowering decided a conversion by the callee's name, so the
/// shadowing local of an identity's or a range's name, which the checker
/// resolves as the callee and records no conversion row for, was refused
/// by the build as a cast with no row. A call is a conversion when its
/// row says so; the local is the callee for every kind of type.
///
/// Plain string literals, for the reason given above.
#[test]
fn a_local_that_shadows_a_unit_type_is_the_callee() {
    let shadows = |ty: &str| {
        format!(
            "unit cent;\n\
             type Money = {};\n\
             fn id(n: Int) -> Int {{ return n; }}\n\
             fn main() {{ let Money = id; println(Money(1)); }}\n",
            ty
        )
    };
    for ty in ["quantity Int in cent", "Int", "distinct Int", "Int { range: 0..64; }"] {
        let src = shadows(ty);
        assert_eq!(build_and_run_probe(&src, "unit_shadow"), Ok("1\n".to_string()), "{}", src);
    }
    let cast = "unit cent;\n\
                type Money = quantity Int in cent;\n\
                fn main() { println(Money(1)); }\n";
    assert_eq!(
        sweep_verdict(cast, "hale_cb_unit_cast"),
        Verdict::Skipped("the checker rejects it"),
        "the check refuses the cast, so the build is never reached"
    );
    let identity = cast.replace("quantity Int in cent", "distinct Int");
    assert_eq!(build_and_run_probe(&identity, "unit_identity_cast"), Ok("1\n".to_string()), "{}", identity);
}

/// A fn value bound in scope shadows a fn of the same name in a call:
/// the call runs the binding, as the code reads, in the check and the
/// build alike (the desugar sequence calls the binding as a value). The
/// call ran the top-level fn: `apply(g, 2)` beside `fn f` printed 3, and
/// `{ let helper = zero; helper() }` printed 1. A binding declared as a
/// fn value (a parameter or a `let` of a `fn(..)` type, a `let` of a fn's
/// name, a `for` over fns' names) shadows a fn, a generic fn among them;
/// one the declaration does not show to be a fn value is refused.
///
/// Plain string literals, for the reason given above.
#[test]
fn a_fn_value_in_scope_shadows_a_fn_in_a_call() {
    let rows: [(&str, &str); 4] = [
        (
            "fn f(n: Int) -> Int { return n + 1; }\n\
             fn g(n: Int) -> Int { return n * 10; }\n\
             fn apply(f: fn(Int) -> Int, x: Int) -> Int { return f(x); }\n\
             fn main() { println(apply(g, 2)); }\n",
            "20\n",
        ),
        (
            "fn helper() -> Int { return 1; }\n\
             fn zero() -> Int { return 0; }\n\
             fn main() { let helper = zero; println(helper()); }\n",
            "0\n",
        ),
        (
            "fn helper() -> Int { return 1; }\n\
             fn zero() -> Int { return 0; }\n\
             fn main() { for helper in [zero, zero] { println(helper()); } }\n",
            "0\n0\n",
        ),
        (
            "fn helper<T>(x: T) -> T { return x; }\n\
             fn plus(x: Int) -> Int { return x + 100; }\n\
             fn main() { let helper = plus; println(helper(5)); }\n",
            "105\n",
        ),
    ];
    for (i, (src, wanted)) in rows.iter().enumerate() {
        assert_eq!(build_and_run_probe(src, &format!("shadowing_fn_value_{i}")), Ok(wanted.to_string()), "{src}");
    }
    // A variant's binding is declared as its payload is: a fn-typed
    // payload's binding shadows (it was refused, "cannot type", and a
    // pattern can carry no annotation).
    let variant = "type Op = enum { Use(fn(Int) -> Int), Pair(fn(Int) -> Int, Int), Nothing };\n\
                   fn f(n: Int) -> Int { return n + 1; }\n\
                   fn ten(n: Int) -> Int { return n * 10; }\n\
                   fn main() {\n\
                       let o = Op::Use(ten);\n\
                       let r = match o { Op::Use(f) -> f(2), Op::Pair(f, k) -> f(k), Op::Nothing -> 0, };\n\
                       println(r);\n\
                       let p = Op::Pair(ten, 3);\n\
                       let q = match p { Op::Pair(f, k) -> f(k), _ -> 0, };\n\
                       println(q);\n\
                   }\n";
    assert_eq!(build_and_run_probe(variant, "shadowing_variant_payload"), Ok("20\n30\n".to_string()), "{variant}");
    // A binding the desugar cannot see as a fn value (a tuple pattern's
    // part, whose declaration does not show it to be one) would read as
    // the callee and is not: refused at the call, rather than called past.
    // Since GH #2016 the check knows the part's type, a fn type, and says
    // so.
    assert_refused_by_the_check(
        &[(
            "fn helper() -> Int { return 1; }\n\
             fn zero() -> Int { return 0; }\n\
             fn main() {\n\
                 let pair = (zero, 5);\n\
                 match pair {\n\
                     (helper, n) -> println(helper() + n),\n\
                     _ -> println(\"none\"),\n\
                 }\n\
             }\n",
            "helper()",
            "`helper` is a fn value bound here, and a call of the name runs the fn `helper`",
        )],
        "shadowing_unseen",
    );
}

/// A binding named like a builtin is what a call of the name runs, as one
/// named like a program's fn is, when it is declared as a fn value: a
/// parameter `len`, a local `min`, a local named like a `bounded`
/// intrinsic (`count`). A call the compiler wrote is the compiler's: an
/// f-string's `to_string` and `__fmt` beside bindings of those names. A
/// binding of a type that is no fn (`let max = 10`) leaves the builtin
/// the callee, and calling a value that is no fn is refused.
///
/// Plain string literals, for the reason given above.
#[test]
fn a_fn_value_in_scope_shadows_a_builtin_in_a_call() {
    let rows: [(&str, &str); 6] = [
        // an f-string's rendering is the compiler's, beside a binding of
        // `to_string` (it called the binding)
        (
            "fn ts(n: Int) -> String { return \"captured\"; }\n\
             fn main() { let to_string = ts; let n = 7; println(f\"n={n}\"); }\n",
            "n=7\n",
        ),
        // a binding of a known type that is no fn leaves the builtin the
        // callee (it was a call through an `Int`, refused by the build)
        (
            "fn main() { let max = 10; println(max(1, 2), \" \", max); let len = 4; println(len(\"abc\"), \" \", len); }\n",
            "2 10\n3 4\n",
        ),
        (
            "fn seven(s: String) -> Int { return 7; }\n\
             fn run(len: fn(String) -> Int) -> Int { return len(\"abc\"); }\n\
             fn main() { println(run(seven)); }\n",
            "7\n",
        ),
        (
            "fn lower(a: Int, b: Int) -> Int { return a * 100 + b; }\n\
             fn main() { let min = lower; println(min(1, 2)); }\n",
            "102\n",
        ),
        (
            "type Buf { vals: bounded[Int; 4]; }\n\
             fn noop(b: Buf) -> Int { return 42; }\n\
             fn main() { let b = Buf { }; let count = noop; println(count(b)); }\n",
            "42\n",
        ),
        (
            "fn zero(x: Int) -> String { return \"zero\"; }\n\
             fn main() { let __fmt = zero; let n = 3; println(f\"{n:>4}|\"); }\n",
            "   3|\n",
        ),
    ];
    for (i, (src, wanted)) in rows.iter().enumerate() {
        assert_eq!(build_and_run_probe(src, &format!("shadowing_builtin_{i}")), Ok(wanted.to_string()), "{src}");
    }
    // A call through a value that is no fn, refused at the callee.
    assert_refused_by_the_check(
        &[("fn main() { let x = 3; println(x(2)); }\n", "x", "this is a value of type `Int`, not a fn")],
        "call_through_int",
    );
}

/// The rule holds in every expression a program holds, not only in
/// bodies: a block that binds a fn value in a const, a record field's
/// default, a locus param's default or a fn param's default calls the
/// binding (each printed 3, the top-level `f`'s answer).
///
/// Plain string literals, for the reason given above.
#[test]
fn a_fn_value_shadows_a_fn_outside_bodies_too() {
    let src = "fn f(n: Int) -> Int { return n + 1; }\n\
               fn g(n: Int) -> Int { return n * 10; }\n\
               const C: Int = { let f = g; f(2) };\n\
               type R { v: Int = { let f = g; f(3) }; }\n\
               locus L {\n\
                   params { p: Int = { let f = g; f(4) }; }\n\
               }\n\
               fn d(x: Int = { let f = g; f(5) }) -> Int { return x; }\n\
               fn main() {\n\
                   let l = L { };\n\
                   let r = R { };\n\
                   println(C, \" \", r.v, \" \", l.p, \" \", d());\n\
               }\n";
    assert_eq!(build_and_run_probe(src, "shadowing_outside_bodies"), Ok("20 30 40 50\n".to_string()), "{src}");
}

/// A store into an element of an array held in an array (`kk[1][0] = s`)
/// and into a part of a tuple (`t.0 = s`), at a local or under a record's
/// field, checked clean and the build refused them ("lvalue: cannot step
/// into non-struct array element", "non-addressable type"): they are
/// ordinary places, and lowering walks to them now. A copy made before the
/// store (`let copy = kk;`, `let u = t;`) keeps its value.
///
/// Plain string literals, for the reason given above.
#[test]
fn a_store_into_a_nested_element_or_a_tuple_part_lowers() {
    let src = "type R { s: String = \"\"; pair: (String, Int); grid: [[Int; 2]; 2]; }\n\
               fn main() {\n\
                   let s = std::str::upper(\"x\");\n\
                   let mut kk = [[\"a\", \"b\"], [\"c\", \"d\"]];\n\
                   let copy = kk;\n\
                   kk[1][0] = s;\n\
                   println(kk[1][0], kk[0][1], copy[1][0]);\n\
                   let mut t = (\"p\", 1);\n\
                   let u = t;\n\
                   t.0 = s;\n\
                   t.1 = 7;\n\
                   println(t.0, t.1, u.0, u.1);\n\
                   let mut r = R { pair: (\"q\", 4), grid: [[1, 2], [3, 4]] };\n\
                   r.pair.1 = 8;\n\
                   r.grid[1][1] = 9;\n\
                   println(r.pair.1, r.grid[1][1]);\n\
               }\n";
    assert_eq!(build_and_run_probe(src, "nested_lvalues"), Ok("Xbc\nX7p1\n89\n".to_string()), "{src}");
}

/// A variant's pattern takes a binding, `_` or a literal for each value:
/// a nested pattern there (`Op::Pair((a, b))`) checked clean and the build
/// refused it, unlocated ("constructor pattern arg must be a binding, `_`,
/// or literal at v0.1"). The check refuses it at the nested pattern; the
/// neighbour that binds the value and reads its parts builds.
///
/// Plain string literals, for the reason given above.
#[test]
fn a_nested_pattern_in_a_variants_pattern_is_refused_by_the_check() {
    assert_refused_by_the_check(
        &[(
            "type Op = enum { Pair((Int, Int)), Nothing };\n\
             fn main() { let o = Op::Pair((1, 2)); let r = match o { Op::Pair((a, b)) -> a + b, Op::Nothing -> 0, }; println(r); }\n",
            "(a, b)",
            "a variant's pattern takes a binding, `_` or a literal for each of its values",
        )],
        "nested_variant_pattern",
    );
    assert_built(
        "type Op = enum { Pair((Int, Int)), Nothing };\n\
         fn main() { let o = Op::Pair((1, 2)); let r = match o { Op::Pair(t) -> t.0 + t.1, Op::Nothing -> 0, }; println(r); }\n",
        "hale_cb_nested_variant_pattern_neighbour",
    );
}

/// GH #2023: a path through a concrete alias of a generic enum (`type I
/// = E<Int>;`) to a variant the enum does not declare, as a constructor
/// call, a unit variant and a match pattern, checked clean and the build
/// refused it ("enum `E_Int` has no variant `Wrok`"). The check refuses it
/// at the path; the right spellings through the alias build.
///
/// Plain string literals, for the reason given above.
#[test]
fn a_variant_a_generic_enums_alias_does_not_declare_is_refused_by_the_check() {
    assert_refused_by_the_check(
        &[
            (
                "type E<T> = enum { Work(T), Home };\n\
                 type I = E<Int>;\n\
                 fn main() { let x: I = I::Wrok(1); }\n",
                "I::Wrok",
                "enum `E<Int>` has no variant `Wrok` — did you mean `Work`?",
            ),
            (
                "type E<T> = enum { Work(T), Home };\n\
                 type I = E<Int>;\n\
                 fn main() { let x: I = I::Hme; }\n",
                "I::Hme",
                "enum `E<Int>` has no variant `Hme` — did you mean `Home`?",
            ),
            (
                "type E<T> = enum { Work(T), Home };\n\
                 type I = E<Int>;\n\
                 fn f(x: I) -> Int { return match x { I::Wrok(n) -> n, _ -> 0, }; }\n\
                 fn main() { println(f(I::Home)); }\n",
                "I::Wrok(n)",
                "enum `E<Int>` has no variant `Wrok` — did you mean `Work`?",
            ),
        ],
        "generic_alias_variant",
    );
    assert_built(
        "type E<T> = enum { Work(T), Home };\n\
         type I = E<Int>;\n\
         fn f(x: I) -> Int { return match x { I::Work(n) -> n, I::Home -> 0, }; }\n\
         fn main() { let a: I = I::Work(3); let b: I = I::Home; println(f(a) + f(b)); }\n",
        "hale_cb_generic_alias_variant_neighbour",
    );
}

/// GH #1995 E3: `if let` and `let … else` are matches the parser writes,
/// so the check judges them before any build: an `else` that can complete
/// (F.48's judgment), a pattern a plain `let` cannot always bind, an
/// or-pattern whose alternatives bind other names, and an `if let` value
/// with no `else`. Before this a plain `let` of a pattern did not parse.
#[test]
fn if_let_and_let_else_are_judged_by_the_check() {
    assert_refused_by_the_check(
        &[
            (
                "type S = enum { A, B(Int) };
                 fn f(s: S) -> Int { let S::B(n) = s else { let k = 1; }; return n; }
                 fn main() { println(f(S::A)); }
",
                "{ let k = 1; }",
                "the `else` of a `let … else` must leave",
            ),
            (
                "type S = enum { A, B(Int) };
                 fn f(s: S) -> Int { let S::B(n) = s; return n; }
                 fn main() { println(f(S::A)); }
",
                "S::B(n)",
                "`S::B(n)` can fail to match a `S`, so a plain `let` cannot bind it: add `else { … }`",
            ),
            (
                "type S = enum { A, B(Int) };
                 fn f(s: S) -> Int { if let S::B(n) | S::A = s { return 1; } return 0; }
                 fn main() { println(f(S::A)); }
",
                "S::A",
                "the alternative `S::A` does not bind `n`",
            ),
            (
                "type S = enum { A, B(Int) };
                 fn f(s: S) -> Int { let n = if let S::B(v) = s { 1 }; return n; }
                 fn main() { println(f(S::A)); }
",
                "if let S::B(v) = s { 1 }",
                "`if let` arms have mismatched types: then=`Int`, else=`()`",
            ),
        ],
        "if_let",
    );
    assert_built(
        "type S = enum { A, B(Int) };
         type M = enum { M(Int) };
         fn f(s: S, m: M) -> Int {
             let M::M(k) = m;
             let S::B(n) = s else { return k; };
             let v = if let S::B(w) = s { w } else { 0 };
             if let S::A = s { return 0; }
             return n + v;
         }
         fn main() { println(f(S::B(2), M::M(1))); }
",
        "hale_cb_if_let_neighbour",
    );
}

/// GH #1995 S6: a byte literal is an Int literal, so every place one is
/// legal builds; and what it refuses (no byte, several, a non-ASCII
/// character) is refused by the lexer, which `hale check` and `hale
/// build` share, so neither verb ever sees the program.
#[test]
fn a_byte_literal_builds_where_an_int_literal_does_and_its_refusals_are_the_lexers() {
    for (src, head) in [
        ("fn main() { println(b''); }\n", "a byte literal holds exactly one byte, and `b''` holds none"),
        ("fn main() { println(b'ab'); }\n", "a byte literal holds exactly one byte, and `b'ab'` holds 2"),
        ("fn main() { println(b'é'); }\n", "`é` is not one byte (2 in UTF-8)"),
    ] {
        let errors = hale_syntax::parse_source(src).expect_err("the lexer refuses it");
        assert!(errors.iter().any(|d| d.message.starts_with(head)), "{errors:?}\n{src}");
        assert_eq!(sweep_verdict(src, "hale_cb_byte_literal_refused"), Verdict::Skipped("does not parse"));
    }
    assert_built(
        "const SLASH: Int = b'/';\n\
         fn class(c: Int) -> Int { return match c { b'a' | b'A' -> 1, b'\\n' -> 2, _ -> 0, }; }\n\
         fn main() {\n\
             let v = std::str::bytes_view(\"a/b\");\n\
             let seps = [b',', b'\\'', b'\\xff'];\n\
             println(std::str::byte_at(v, 1) == SLASH, class(b'A'), seps[1], b'z' - b'a');\n\
         }\n",
        "hale_cb_byte_literal_neighbour",
    );
}

/// The check refuses, before any build, what a default would read of the
/// scope that leaves it (spec/types.md § Locus params: a default reads
/// only its own fields and constants): each program's errors carry the
/// rule's words.
fn refused_by_the_default_rule(src: &str) -> bool {
    let program = hale_syntax::parse_source(src).expect("parses");
    entries::check_program(&program)
        .into_iter()
        .any(|d| d.is_error() && d.message.starts_with("a default reads only its own fields and constants"))
}

/// GH #1076 (U1, review 2): a struct field's default `Money(1)` is the
/// scalar's cast, judged where the default is declared. A constructing
/// fn's local `Money` would be read in its place where the literal leaves
/// the field, so the check refuses that literal; with no local, the check
/// refuses the cast itself before the build.
///
/// Plain string literals, for the reason given above.
#[test]
fn a_struct_default_cast_is_judged_where_it_is_declared() {
    let shadows = "unit cent;\n\
                   type Money = quantity Int in cent;\n\
                   type S { n: Int = Money(1); }\n\
                   fn id(n: Int) -> Int { return n; }\n\
                   fn main() { let Money = id; let s = S {}; println(s.n); }\n";
    assert!(refused_by_the_default_rule(shadows), "{}", shadows);
    let cast = "unit cent;\n\
                type Money = quantity Int in cent;\n\
                type S { n: Int = Money(1); }\n\
                fn main() { let s = S {}; println(s.n); }\n";
    assert_eq!(
        sweep_verdict(cast, "hale_cb_unit_default_cast"),
        Verdict::Skipped("the checker rejects it"),
        "the check refuses the cast, so the build is never reached"
    );
}

/// GH #1076 (U3): a quantity in a default converts into its field's or
/// its parameter's type where the default is evaluated, as a value does
/// wherever it flows: `3USD` into a `Money` counted in cents is 300, and
/// a build that lowered the literal at its own unit would print 3.
///
/// Plain string literals, for the reason given above.
#[test]
fn a_quantity_default_converts_into_its_fields_and_parameters_type() {
    let decls = "unit cent;\n\
                 unit USD = 100 cent;\n\
                 type Money = quantity Int in cent;\n";
    let field = format!("{decls}type S {{ m: Money = 3USD; }}\nfn main() {{ let s = S {{}}; println(s.m); }}\n");
    let param = format!("{decls}fn take(m: Money = 3USD) -> Money {{ return m; }}\nfn main() {{ println(take()); }}\n");
    for (src, tag) in [(field, "unit_quantity_field_default"), (param, "unit_quantity_param_default")] {
        assert_eq!(build_and_run_probe(&src, tag), Ok("300cent\n".to_string()), "{}", src);
    }
}

/// GH #1076 (U1, review 3): an omitted struct default is typed where it
/// is evaluated, so the check follows the scopes it opens: a block of the
/// default binding `Money` itself checks, builds and prints 1. A caller's
/// `Money` that the default, a parameter default its call leaves, or a
/// nested literal's default would read in place of the scalar is refused
/// at the literal or call (a default reads only its own fields and
/// constants). With nothing shadowing the nested literal's cast, the
/// check refuses it once, at `Inner`'s default, before the build.
///
/// Plain string literals, for the reason given above.
#[test]
fn an_omitted_struct_default_is_checked_where_it_is_evaluated() {
    let block = "unit cent;\n\
                 type Money = quantity Int in cent;\n\
                 fn id(n: Int) -> Int { return n; }\n\
                 type S { n: Int = { let Money = id; Money(1) }; }\n\
                 fn main() { let s = S {}; println(s.n); }\n";
    assert_eq!(build_and_run_probe(block, "unit_block_default"), Ok("1\n".to_string()), "{}", block);
    let through_fn = "unit cent;\n\
                      type Money = quantity Int in cent;\n\
                      fn id(n: Int) -> Int { return n; }\n\
                      fn take(n: Int = Money(1)) -> Int { return n; }\n\
                      type S { n: Int = take(); }\n\
                      fn main() { let Money = id; let s = S {}; println(s.n); }\n";
    let nested = "unit cent;\n\
                  type Money = quantity Int in cent;\n\
                  fn id(n: Int) -> Int { return n; }\n\
                  type Inner { n: Int = Money(1); }\n\
                  type Outer { inner: Inner = Inner {}; }\n\
                  fn main() { let Money = id; let o = Outer {}; println(o.inner.n); }\n";
    for src in [through_fn, nested] {
        assert!(refused_by_the_default_rule(src), "{}", src);
    }
    let cast = "unit cent;\n\
                type Money = quantity Int in cent;\n\
                type Inner { n: Int = Money(1); }\n\
                type Outer { inner: Inner = Inner {}; }\n\
                fn main() { let o = Outer {}; println(o.inner.n); }\n";
    let program = hale_syntax::parse_source(cast).expect("parses");
    let errors: Vec<hale_syntax::Diag> =
        entries::check_program(&program).into_iter().filter(|d| d.is_error()).collect();
    assert_eq!(errors.len(), 1, "one error from the check: {:?}", errors);
    assert_eq!(errors[0].span.start.as_usize(), cast.find("Money(1)").expect("the cast"), "at `Inner`'s default");
    assert!(errors[0].message.starts_with("`Money(…)` of an `Int`: "), "{}", errors[0].message);
    assert_eq!(
        sweep_verdict(cast, "hale_cb_unit_nested_default_cast"),
        Verdict::Skipped("the checker rejects it"),
        "the check refuses the cast, so the build is never reached"
    );
}

/// U2 (fix): an identity's or a range's cast in an omitted struct
/// default checked clean and the build refused it as a cast with no row.
/// Two causes: the walk that types an omitted default at the literal ran
/// only when the program declared a quantity or a point, and it put the
/// typed-body record back as it found it, conversion rows included. The
/// default is typed at the literal whenever the program declares any
/// scalar type, and its casts' rows are kept in the constructing
/// declaration's body, so each program below checks, builds and prints
/// 1: an identity's default, a range's narrowing under its `or`, the
/// nested `Outer {}` → `Inner {}`, two literals leaving the field, and
/// the identity beside a declared quantity (the walk ran there before
/// the fix; only its rows were lost).
///
/// Plain string literals, for the reason given above.
#[test]
fn a_scalars_cast_in_an_omitted_struct_default_is_lowered_from_its_row() {
    let identity = "type Money = distinct Int;\n\
                    type S { n: Money = Money(1); }\n\
                    fn main() { let s = S {}; println(s.n); }\n";
    let range = "type Money = Int { range: 0..64; }\n\
                 type S { n: Money = Money(1) or clamp; }\n\
                 fn main() { let s = S {}; println(s.n); }\n";
    let nested = "type Money = distinct Int;\n\
                  type Inner { n: Money = Money(1); }\n\
                  type Outer { inner: Inner = Inner {}; }\n\
                  fn main() { let o = Outer {}; println(o.inner.n); }\n";
    let two_literals = "type Money = distinct Int;\n\
                        type S { n: Money = Money(1); }\n\
                        fn one() -> Money { let s = S {}; return s.n; }\n\
                        fn main() { let s = S {}; println(Int(s.n) * Int(one())); }\n";
    let beside_a_quantity = "unit cent;\n\
                             type Cents = quantity Int in cent;\n\
                             type Money = distinct Int;\n\
                             type S { n: Money = Money(1); }\n\
                             fn main() { let s = S {}; println(s.n); }\n";
    for (src, tag) in [
        (identity, "scalar_default_identity"),
        (range, "scalar_default_range"),
        (nested, "scalar_default_nested"),
        (two_literals, "scalar_default_two"),
        (beside_a_quantity, "scalar_default_quantity"),
    ] {
        assert_eq!(build_and_run_probe(src, tag), Ok("1\n".to_string()), "{}", src);
    }
}

/// U2 (reviews 2 and 3): a default read in two scopes would have two
/// answers, so a scope that would change its meaning is refused. A local
/// that shadows the type `ItemId` where a literal or call leaves the
/// default (`ItemId(1)` would call the local), in a fn's body or in
/// another default's own block, is refused at that literal or call (a
/// default reads only its own fields and constants). Both orders of two
/// constructions, the shadowed one alone, a parameter's default, and the
/// nested forms. Two nested evaluations in one scope, which nothing
/// shadows, have two paths and two rows, equal, and print `1` twice.
///
/// Plain string literals, for the reason given above.
#[test]
fn a_default_evaluated_in_a_shadowing_scope_is_refused() {
    let shadowed_second = "type ItemId = distinct Int;\n\
                           type S { n: ItemId = ItemId(1); }\n\
                           fn bump(n: Int) -> ItemId { return ItemId(n + 10); }\n\
                           fn main() {\n\
                           let a = S {};\n\
                           { let ItemId = bump; let b = S {}; println(Int(b.n)); }\n\
                           println(Int(a.n));\n\
                           }\n";
    let shadowed_first = "type ItemId = distinct Int;\n\
                          type S { n: ItemId = ItemId(1); }\n\
                          fn bump(n: Int) -> ItemId { return ItemId(n + 10); }\n\
                          fn main() {\n\
                          { let ItemId = bump; let b = S {}; println(Int(b.n)); }\n\
                          let a = S {};\n\
                          println(Int(a.n));\n\
                          }\n";
    let shadowed_alone = "type ItemId = distinct Int;\n\
                          type S { n: ItemId = ItemId(1); }\n\
                          fn bump(n: Int) -> ItemId { return ItemId(n + 10); }\n\
                          fn main() { let ItemId = bump; let b = S {}; println(Int(b.n)); }\n";
    let parameter = "type ItemId = distinct Int;\n\
                     fn bump(n: Int) -> ItemId { return ItemId(n + 10); }\n\
                     fn take(n: ItemId = ItemId(1)) -> Int { return Int(n); }\n\
                     fn main() {\n\
                     let a = take();\n\
                     { let ItemId = bump; println(take()); }\n\
                     println(a);\n\
                     }\n";
    let nested = "type ItemId = distinct Int;\n\
                  fn bump(n: Int) -> ItemId { return ItemId(n + 10); }\n\
                  type Inner { n: ItemId = ItemId(1); }\n\
                  type Outer {\n\
                  a: Inner = Inner {};\n\
                  b: Inner = { let ItemId = bump; Inner {} };\n\
                  }\n\
                  fn main() { let o = Outer {}; println(Int(o.a.n)); println(Int(o.b.n)); }\n";
    let nested_parameter = "type ItemId = distinct Int;\n\
                            fn bump(n: Int) -> ItemId { return ItemId(n + 10); }\n\
                            fn take(n: ItemId = ItemId(1)) -> ItemId { return n; }\n\
                            type Outer {\n\
                            a: ItemId = take();\n\
                            b: ItemId = { let ItemId = bump; take() };\n\
                            }\n\
                            fn main() { let o = Outer {}; println(Int(o.a)); println(Int(o.b)); }\n";
    for src in [shadowed_second, shadowed_first, shadowed_alone, parameter, nested, nested_parameter] {
        assert!(refused_by_the_default_rule(src), "{}", src);
    }
    let same_scope = "type ItemId = distinct Int;\n\
                      type Inner { n: ItemId = ItemId(1); }\n\
                      type Outer { a: Inner = Inner {}; b: Inner = Inner {}; }\n\
                      fn main() { let o = Outer {}; println(Int(o.a.n)); println(Int(o.b.n)); }\n";
    assert_eq!(build_and_run_probe(same_scope, "nested_scopes_same"), Ok("1\n1\n".to_string()), "{}", same_scope);
}

/// GH #1076 (U3 polish A): every conversion in a default is the
/// evaluation's, not only a cast's: the default's `Bucket(2000msec)` is
/// the cast, and its literal flows into `sec` (2); a value converted where
/// it stands (`milli()`, in `msec`) is converted once (2, not 2000). A
/// local `Bucket` beside the literal would make the default a call of it,
/// so that literal is refused (a default reads only its own fields and
/// constants).
///
/// Plain string literals, for the reason given above.
#[test]
fn a_literal_and_a_value_in_a_default_convert_per_evaluation() {
    let decls = "unit msec;\n\
                 unit sec = 1_000 msec;\n\
                 type Span = quantity Int in msec;\n\
                 type Bucket = Span in sec { round: floor; }\n\
                 fn fake(d: Span) -> Bucket { return Bucket(d + 5000msec); }\n\
                 type L { b: Bucket = Bucket(2000msec); }\n";
    let literal = format!("{decls}fn main() {{\nlet l = L {{}};\nprintln(l.b);\n}}\n");
    let value = "unit usec;\n\
                 unit msec = 1_000 usec;\n\
                 unit sec = 1_000 msec;\n\
                 type Span = quantity Int in usec;\n\
                 type Milli = Span in msec;\n\
                 type Bucket = Span in sec { round: floor; }\n\
                 fn milli() -> Milli { return 2000msec; }\n\
                 type L { b: Bucket = Bucket(milli()); }\n\
                 fn main() {\n\
                 let l = L {};\n\
                 println(l.b);\n\
                 }\n";
    for (src, tag) in [(literal.clone(), "default_literal"), (value.to_string(), "default_value")] {
        assert_eq!(build_and_run_probe(&src, tag), Ok("2sec\n".to_string()), "{}", src);
    }
    let shadowed = format!("{decls}fn main() {{\n{{ let Bucket = fake; let m = L {{}}; println(m.b); }}\n}}\n");
    assert!(refused_by_the_default_rule(&shadowed), "{}", shadowed);
}

/// GH #1076 (U3, review 1): a default's value flows into its declared type
/// as a binding's initializer does, whatever the type's shape. The default
/// walks converted a default only when the field's or parameter's type, or
/// the default, was itself a quantity, so `[3USD, 2USD]` into `[Money; 2]`
/// kept its literals' counts in `USD` and each program below printed
/// `3cent` and `2cent`. Each element now has its row on the evaluation's
/// path: the reviewer's field and parameter defaults, and the field's
/// default reached through a nested one.
///
/// Plain string literals, for the reason given above.
#[test]
fn a_quantity_in_an_array_default_converts_into_the_element_type() {
    let decls = "unit cent;\n\
                 unit USD = 100 cent;\n\
                 type Money = quantity Int in cent;\n";
    let field = format!(
        "{decls}type S {{ p: [Money; 2] = [3USD, 2USD]; }}\n\
         fn main() {{ let s = S {{}}; println(s.p[0]); println(s.p[1]); }}\n"
    );
    let param = format!(
        "{decls}fn take(p: [Money; 2] = [3USD, 2USD]) -> [Money; 2] {{ return p; }}\n\
         fn main() {{ let p = take(); println(p[0]); println(p[1]); }}\n"
    );
    let nested = format!(
        "{decls}type S {{ p: [Money; 2] = [3USD, 2USD]; }}\n\
         type Outer {{ s: S = S {{}}; }}\n\
         fn main() {{ let o = Outer {{}}; println(o.s.p[0]); println(o.s.p[1]); }}\n"
    );
    for (src, tag) in [
        (field, "unit_array_field_default"),
        (param, "unit_array_param_default"),
        (nested, "unit_array_nested_default"),
    ] {
        assert_eq!(build_and_run_probe(&src, tag), Ok("300cent\n200cent\n".to_string()), "{}", src);
    }
}

/// GH #1076 (U3, review 1): a constant's initializer is its own
/// evaluation. It is lowered again at each use, and a use inside a default
/// looked its rows up on the default's evaluation path, where the checker,
/// which types the constant once in its own body with no path, recorded
/// none: `Money(3USD)` was lowered as a call and the build refused each
/// program below ("call to `Money`: no free fn …") after the check
/// accepted it. A struct field's default, a parameter's, and a nested
/// struct default reading the constant each print `300cent`.
///
/// Plain string literals, for the reason given above.
#[test]
fn a_constant_read_in_a_default_is_lowered_from_its_own_rows() {
    let decls = "unit cent;\n\
                 unit USD = 100 cent;\n\
                 type Money = quantity Int in cent;\n\
                 const AMOUNT: Money = Money(3USD);\n";
    let field = format!("{decls}type S {{ m: Money = AMOUNT; }}\nfn main() {{ let s = S {{}}; println(s.m); }}\n");
    let param = format!("{decls}fn take(m: Money = AMOUNT) -> Money {{ return m; }}\nfn main() {{ println(take()); }}\n");
    let nested = format!(
        "{decls}type Inner {{ m: Money = AMOUNT; }}\n\
         type Outer {{ i: Inner = Inner {{}}; }}\n\
         fn main() {{ let o = Outer {{}}; println(o.i.m); }}\n"
    );
    for (src, tag) in [
        (field, "unit_const_field_default"),
        (param, "unit_const_param_default"),
        (nested, "unit_const_nested_default"),
    ] {
        assert_eq!(build_and_run_probe(&src, tag), Ok("300cent\n".to_string()), "{}", src);
    }
}

/// GH #1076 (U3, review 2): each element of an array literal converts from
/// its own type. The literal was typed by its first element, so in
/// `[3cent, 2USD]` into `[Money; 2]` the whole array was already a `Money`
/// array and `2USD` stored `2`; in `[3USD, 2cent]` every element converted
/// as a `USD` and `2cent` stored `200`. Each order as a field's default, a
/// parameter's and an annotated binding; a constant beside a literal in
/// each of the three; and an array nothing types, whose elements meet at
/// the finer denomination.
///
/// Plain string literals, for the reason given above.
#[test]
fn an_array_literals_elements_each_convert_from_their_own_type() {
    let decls = "unit cent;\n\
                 unit USD = 100 cent;\n\
                 type Money = quantity Int in cent;\n";
    for (array, want, order) in [("[3cent, 2USD]", "3cent\n200cent\n", "cent_usd"), ("[3USD, 2cent]", "300cent\n2cent\n", "usd_cent")] {
        let field =
            format!("{decls}type S {{ a: [Money; 2] = {array}; }}\nfn main() {{ let s = S {{}}; println(s.a[0]); println(s.a[1]); }}\n");
        let param = format!(
            "{decls}fn take(a: [Money; 2] = {array}) -> [Money; 2] {{ return a; }}\n\
             fn main() {{ let a = take(); println(a[0]); println(a[1]); }}\n"
        );
        let binding = format!("{decls}fn main() {{ let a: [Money; 2] = {array}; println(a[0]); println(a[1]); }}\n");
        for (src, shape) in [(field, "field"), (param, "param"), (binding, "binding")] {
            let tag = format!("unit_mixed_array_{shape}_{order}");
            assert_eq!(build_and_run_probe(&src, &tag), Ok(want.to_string()), "{}", src);
        }
    }
    let constant = format!(
        "{decls}const AMOUNT: Money = Money(3USD);\n\
         type S {{ a: [Money; 2] = [AMOUNT, 2USD]; }}\n\
         fn take(a: [Money; 2] = [AMOUNT, 2USD]) -> [Money; 2] {{ return a; }}\n\
         fn main() {{ let s = S {{}}; println(s.a[0]); println(s.a[1]); let t = take(); println(t[0]); println(t[1]); \
         let b: [Money; 2] = [AMOUNT, 2USD]; println(b[0]); println(b[1]); }}\n"
    );
    assert_eq!(
        build_and_run_probe(&constant, "unit_mixed_array_constant"),
        Ok("300cent\n200cent\n300cent\n200cent\n300cent\n200cent\n".to_string()),
        "{}",
        constant
    );
    let meet = "unit msec;\nunit sec = 1_000 msec;\ntype Span = quantity Int in msec;\n\
                fn main() { let a = [1sec, 1_500msec]; println(a[0]); println(a[1]); }\n";
    assert_eq!(build_and_run_probe(meet, "unit_mixed_array_meet"), Ok("1000msec\n1500msec\n".to_string()), "{}", meet);
}

/// `Decimal<S>` (review of #1532): a composite literal holding a Decimal
/// flows element by element into its place. Two divergences: the check
/// accepted `[1.0d]` where `[Decimal; 2]` is expected (adopting the
/// elements' scale skipped the length, and the build read past a
/// one-element allocation), and refused nothing but built nothing for
/// `[a, 2.34d]` into `[Decimal<2>; 2]` (the literal kept scale 9 because
/// its neighbour was typed, and the build refused the element type).
/// The first is now the check's refusal; the second, and the nested,
/// tuple, repeated, bounded, generic-field, `if` and `match` shapes,
/// check, build and print.
///
/// Plain string literals, for the reason given above.
#[test]
fn a_decimal_composite_literal_flows_element_by_element() {
    let short = "fn main() { let values: [Decimal; 2] = [1.0d]; println(values[1]); }\n";
    let program = hale_syntax::parse_source(short).expect("parses");
    let errors: Vec<hale_syntax::Diag> =
        entries::check_program(&program).into_iter().filter(|d| d.is_error()).collect();
    assert_eq!(errors.len(), 1, "one error from the check: {:?}", errors);
    assert_eq!(errors[0].span.slice(short), "[1.0d]");
    assert_eq!(sweep_verdict(short, "hale_cb_decimal_short_array"), Verdict::Skipped("the checker rejects it"));
    let mixed = "type Box<T> { value: T; }\n\
                 type W { s: bounded[Decimal<2>; 4]; }\n\
                 fn main() {\n\
                     let a: Decimal<2> = 1.23d;\n\
                     let xs: [Decimal<2>; 2] = [a, 2.34d];\n\
                     let ys: [Decimal<2>; 2] = [2.35d, a];\n\
                     let n: [[Decimal<2>; 2]; 2] = [[a, 0.01d], [0.02d, 0.03d]];\n\
                     let t: (Decimal<18>, Int, Decimal<2>) = (0.000000000000000001d, 3, a);\n\
                     let w = W { };\n\
                     w.s.push(0.04d) or raise;\n\
                     let b: Box<Decimal<18>> = Box { value: 0.000000000000000005d };\n\
                     let r: [Decimal<2>; 3] = [0.07d; 3];\n\
                     let k = 1;\n\
                     let y = if k > 0 { 0.06d } else { a };\n\
                     let m = match k { 0 -> a, _ -> 0.08d, };\n\
                     println(xs[1]); println(ys[0]); println(n[0][1]); println(n[1][0]);\n\
                     println(t.0); println(t.2); println(f\"{w.s}\"); println(b.value);\n\
                     println(r[2]); println(y); println(m);\n\
                 }\n";
    assert_eq!(
        build_and_run_probe(mixed, "decimal_mixed_composites"),
        Ok("2.34\n2.35\n0.01\n0.02\n0.000000000000000001\n1.23\n[0.04]\n0.000000000000000005\n0.07\n0.06\n0.08\n".to_string()),
        "{}",
        mixed
    );
}

/// GH #1076 (U4, review 1): a literal is its quantity at the quantity's
/// denomination when its count there is whole, whatever its unit's factor
/// alone is. The rule tested the factor, so `1000mg` of a `Mass` counted
/// in grams stayed a `Mass in mg`, and `1000tick` of a unit a thousandth
/// of a nanosecond a `Duration in tick`: both arms below were refused as
/// two types by the check and the build alike. Each checks, builds and
/// prints its one whole count.
///
/// Plain string literals, for the reason given above.
#[test]
fn a_whole_count_literal_of_a_finer_unit_is_its_quantity() {
    let mass = "unit g;\n\
                unit mg = 1/1000 g;\n\
                type Mass = quantity Int in g;\n\
                fn main() { let x = if true { 1000mg } else { 1g }; println(x); println(5mg); }\n";
    assert_eq!(build_and_run_probe(mass, "unit_whole_count_mass"), Ok("1g\n5mg\n".to_string()), "{}", mass);
    let tick = "unit tick = 1/1000 ns;\n\
                fn main() { let x = if true { 1000tick } else { 1ns }; println(x); }\n";
    assert_eq!(build_and_run_probe(tick, "unit_whole_count_tick"), Ok("1ns\n".to_string()), "{}", tick);
}

/// GH #1076 (U4, review 2): a quantity's negation is the quantity, and
/// lowering negated only an `Int`, a `Float` and a `Decimal`. The rule
/// above made `-2000tick` the stdlib's `Duration`, so it checked and the
/// build refused it ("unop Neg on Duration"), where before it printed
/// `-2000tick`. A `Duration`'s negation is its count's, still a
/// `Duration`, a literal's and a value's alike; a program's own quantity,
/// an `Int` underneath, negated before and still does.
///
/// Plain string literals, for the reason given above.
#[test]
fn a_negated_quantity_checks_builds_and_keeps_its_unit() {
    let tick = "unit tick = 1/1000 ns;\n\
                fn main() { println(-2000tick); println(-5tick); println(-(1s)); let d = 3s; println(-d); }\n";
    assert_eq!(
        build_and_run_probe(tick, "unit_negated_tick"),
        Ok("-2ns\n-5tick\n-1000000000ns\n-3000000000ns\n".to_string()),
        "{}",
        tick
    );
    let mass = "unit g;\n\
                unit mg = 1/1000 g;\n\
                type Mass = quantity Int in g;\n\
                fn main() { println(-2000mg); let m = 2000mg; println(-m); let n = 5mg; println(-n); }\n";
    assert_eq!(build_and_run_probe(mass, "unit_negated_mass"), Ok("-2g\n-2g\n-5mg\n".to_string()), "{}", mass);
}

/// The check with the whole-program rules OFF — what a caller holding
/// a fragment gets, and what `check_program` was before GH #911 B1.
///
/// One caller below needs it: a sweep whose subject is "the programs
/// the strict rule refuses" cannot use the strict rule to decide which
/// programs to consider.
fn permissive_check(
    program: &hale_syntax::ast::Program,
) -> Vec<hale_syntax::Diag> {
    let mut programs: BTreeMap<String, &hale_syntax::ast::Program> =
        BTreeMap::new();
    programs.insert(String::new(), program);
    entries::check_bundle_opts(&hale_types::Bundle::new(programs), false)
}

/// The bare name in ``call to `X`: no free fn, generic fn or
/// fn-pointer binding with that name is in scope``, if that is what
/// this diagnostic is.
fn strict_callee_name(message: &str) -> Option<&str> {
    let rest = message.strip_prefix("call to `")?;
    let (name, tail) = rest.split_once('`')?;
    tail.starts_with(
        ": no free fn, generic fn or fn-pointer binding with that name \
         is in scope",
    )
    .then_some(name)
}

/// GH #779 — the admission gate must not refuse a program the build
/// accepts.
///
/// `hale check <dir>` checked a WHOLE seed, so it turns on F.18's
/// strict-callee rule: a call to a bare name nothing binds is an
/// error. The rule exempts the names codegen answers itself, read
/// from `hale_types`' `BARE_BUILTIN_CALLEES` — a hand-maintained
/// table standing in for a dispatch spread across a dozen match arms
/// in three lowering positions (expression, statement, and the
/// fallible `or` path). It drifted, silently: `starts_with`,
/// `contains`, `eprint`, `check_closures` and `mean` were all
/// missing, so `hale check` refused four corpus fixtures that build
/// and run — the worst thing an admission gate can do, because the
/// author's program is correct and the gate is the thing that is
/// wrong.
///
/// So the table is not trusted; it is checked. Every corpus program
/// goes through the strict rule, and any program the rule refuses is
/// BUILT. If codegen accepts it, the table is missing a name and this
/// test says which. Only refused programs are compiled, which is why
/// this one runs in the ordinary suite while its sibling above is
/// `#[ignore]`d.
#[test]
fn strict_check_refuses_nothing_the_build_accepts() {
    let mut swept = 0usize;
    let mut refused = 0usize;
    // bare name -> the origins whose build succeeded anyway
    let mut divergences: BTreeMap<String, Vec<String>> = BTreeMap::new();

    for p in hale_corpus::parseable(|s| hale_syntax::parse_source(s).is_ok())
    {
        let Ok(program) = hale_syntax::parse_source(&p.source) else {
            continue;
        };
        // Diagnostic fixtures already fail the permissive check; the
        // strict rule's opinion of them is beside the point.
        //
        // PERMISSIVE on purpose, and load-bearing: this test asks
        // "which programs does the strict rule refuse, and does the
        // build accept any of them", so a prefilter that already holds
        // the strict rule would skip exactly the programs the test
        // exists to compile and pass forever on an empty set. That is
        // why it cannot be `check_program`, which has held the
        // whole-program rules since GH #911 B1.
        if permissive_check(&program).iter().any(|d| d.is_error()) {
            continue;
        }
        if !has_entry_point(&program) {
            continue;
        }
        // Cross-seed: the sibling seed is not in this fragment, so a
        // name it defines reads as unbound here for a reason that is
        // the harvester's, not the compiler's.
        if p.source.contains("import \"") {
            continue;
        }
        swept += 1;

        // What `hale check <dir>` runs: whole-seed strictness, both
        // flags on.
        let mut programs: BTreeMap<String, &hale_syntax::ast::Program> =
            BTreeMap::new();
        programs.insert(String::new(), &program);
        let bundle = hale_types::Bundle::new(programs);
        let names: BTreeSet<String> =
            entries::check_bundle_opts_scoped(&bundle, false, true, true)
                .iter()
                .filter(|d| d.is_error())
                .filter_map(|d| strict_callee_name(&d.message))
                .map(|n| n.to_string())
                .collect();
        if names.is_empty() {
            continue;
        }
        refused += 1;

        // The rule refused it. Does codegen answer these names anyway?
        let bin = harness::unique_bin(&format!("hale_strict_{}", refused));
        if build_opts::build_source(&p.source, &bin, &build_opts::options()).is_ok() {
            let _ = std::fs::remove_file(&bin);
            for n in names {
                divergences.entry(n).or_default().push(p.origin.clone());
            }
        }
    }

    // A corpus walk that silently matched nothing would pass forever.
    assert!(
        swept > 200,
        "only {} check-clean buildable programs swept — the corpus walk \
         is broken, not the compiler",
        swept
    );

    // And a walk that refuses NOTHING builds nothing, so it proves
    // nothing. This is the vacuity the prefilter above can cause: hold
    // the strict rule there and every program the rule would refuse is
    // skipped before it is reached, leaving an empty set that passes
    // forever.
    assert!(
        refused > 0,
        "{} programs swept and the strict rule refused none of them — \
         the prefilter is holding the rule this test exists to isolate, \
         so nothing was built and nothing was proven",
        swept
    );

    assert!(
        divergences.is_empty(),
        "`hale check <dir>` refuses {} bare name(s) that codegen answers \
         itself, so the admission gate rejects programs `hale run` \
         executes (GH #779):\n{:#?}\n\n\
         Add each name to `BARE_BUILTIN_CALLEES` in \
         `crates/hale-types/src/check.rs` — it is the checker's copy of \
         codegen's bare-callee dispatch, and this is the test that keeps \
         the copy honest. ({} of {} swept programs are refused by the \
         strict rule.)",
        divergences.len(),
        divergences,
        refused,
        swept
    );
}

/// One whole program per entry of `BARE_BUILTIN_CALLEES`, calling
/// that name in the position its dispatch site serves.
///
/// Keep it sorted the way the table is grouped, so the two read
/// against each other.
const BARE_BUILTIN_PROGRAMS: &[(&str, &str)] = &[
    // lower_expr's `Expr::Call` arms.
    ("len", "fn main() { println(len(\"ab\")); }\n"),
    ("to_string", "fn main() { println(to_string(7)); }\n"),
    ("Int", "fn main() { println(Int(3.9)); }\n"),
    ("Float", "fn main() { println(Float(3)); }\n"),
    ("abs", "fn main() { println(abs(0 - 2)); }\n"),
    ("min", "fn main() { println(min(1, 2)); }\n"),
    ("max", "fn main() { println(max(1, 2)); }\n"),
    // lower_str_predicate_builtin.
    (
        "starts_with",
        "fn main() { println(starts_with(\"ab\", \"a\")); }\n",
    ),
    ("contains", "fn main() { println(contains(\"ab\", \"b\")); }\n"),
    ("ends_with", "fn main() { println(ends_with(\"ab\", \"b\")); }\n"),
    // lower_print_call's four printers.
    ("println", "fn main() { println(\"x\"); }\n"),
    ("print", "fn main() { print(\"x\"); }\n"),
    ("eprintln", "fn main() { eprintln(\"x\"); }\n"),
    ("eprint", "fn main() { eprint(\"x\"); }\n"),
    // The explicit-epoch closure surface, statement position.
    (
        "check_closures",
        "locus Ledger { params { debits: Int = 0; credits: Int = 0; }\n\
         closure balanced { self.debits ~~ self.credits within 0; epoch explicit; }\n\
         fn post() { self.debits = self.debits + 1; self.credits = self.credits + 1; check_closures(); } }\n\
         main locus M { params { l: Ledger = Ledger { }; } run() { self.l.post(); } }\n\
         fn main() { M { }; }\n",
    ),
    // Accumulator vocabulary inside a closure assertion.
    (
        "count",
        "main locus T { params { delta: Float = 0.0; }\n\
         closure counted { count() ~~ 1 within 0; epoch tick; }\n\
         run() { self.delta = 1.0; } }\n\
         fn main() { T { }; }\n",
    ),
    (
        "mean",
        "main locus T { params { delta: Float = 0.0; }\n\
         closure mean_in_band { mean(self.delta) ~~ 0.0 within 100.0; epoch tick; }\n\
         run() { self.delta = 1.0; } }\n\
         fn main() { T { }; }\n",
    ),
    // (A `bounded[T; N]` list's operations are its methods since F.66,
    // and no bare callee: `bounded_collections.rs` builds them.)
    // lower_fmt_builtin. Both spellings: the f-string the author
    // writes, and the desugared call the table actually names.
    (
        "__fmt",
        "fn main() { println(f\"{255:x}\"); println(__fmt(255, \"x\")); }\n",
    ),
];

/// GH #800 — the mirror of the sweep above: a bare name the table
/// ADMITS must be one codegen can lower.
///
/// #779 tested one direction (a name codegen answers must be
/// listed) and deliberately left the other alone, so the table kept
/// ten names with no codegen arm anywhere: `hex`, `panic`, `exit`,
/// the six primitive-type spellings `Float` / `String` / `Bool` /
/// `Bytes` / `Decimal` / `Duration`, and `prod`. `hale check <dir>`
/// accepted a call to each of them and `hale build` refused it, at
/// lowering, with no span — the check-accepts/build-refuses
/// divergence this whole file exists to catch, sitting inside the
/// table the file's other test reads.
///
/// So the table is now exact in both directions, and this is the
/// half that keeps it exact: every entry gets a whole program that
/// calls it, and every program must BUILD. A name added to the
/// table without a program here fails on the set comparison; a name
/// whose arm is removed or narrowed fails on the build.
#[test]
fn every_bare_builtin_callee_lowers() {
    let tabled: BTreeSet<&str> =
        hale_types::check::BARE_BUILTIN_CALLEES.iter().copied().collect();
    let covered: BTreeSet<&str> =
        BARE_BUILTIN_PROGRAMS.iter().map(|(n, _)| *n).collect();
    assert_eq!(
        covered.len(),
        BARE_BUILTIN_PROGRAMS.len(),
        "two programs for one name in BARE_BUILTIN_PROGRAMS"
    );
    assert_eq!(
        tabled,
        covered,
        "\n`BARE_BUILTIN_CALLEES` and this file's program table name \
         different sets.\nIn the table only (needs a program here, or \
         it is a name `hale check` admits and nothing proves \
         buildable): {:?}\nIn the programs only (needs an entry in \
         `crates/hale-types/src/check.rs`): {:?}",
        tabled.difference(&covered).collect::<Vec<_>>(),
        covered.difference(&tabled).collect::<Vec<_>>(),
    );

    let mut failures: Vec<String> = Vec::new();
    for (i, (name, src)) in BARE_BUILTIN_PROGRAMS.iter().enumerate() {
        // Guards the vacuous pass: a program that lost its call
        // during an edit would build happily and prove nothing.
        assert!(
            src.contains(name),
            "the program for `{}` does not mention it:\n{}",
            name,
            src
        );
        if let Err(ds) = hale_syntax::parse_source(src) {
            let msgs: Vec<&str> =
                ds.iter().map(|d| d.message.as_str()).collect();
            failures.push(format!(
                "  `{}` does not parse: {}",
                name,
                msgs.join("; ")
            ));
            continue;
        }
        let bin = harness::unique_bin(&format!("hale_bbc_{}", i));
        match build_opts::build_source(src, &bin, &build_opts::options()) {
            Ok(()) => {
                let _ = std::fs::remove_file(&bin);
            }
            Err(e) => {
                failures.push(format!("  `{}` — {:?}", name, e));
            }
        }
    }

    assert!(
        failures.is_empty(),
        "{} bare name(s) that `BARE_BUILTIN_CALLEES` exempts from the \
         F.18 strict-callee rule cannot be lowered, so `hale check \
         <dir>` accepts a call `hale build` refuses (GH #800):\n{}\n\n\
         Either give codegen the arm, or drop the name from \
         `BARE_BUILTIN_CALLEES` in `crates/hale-types/src/check.rs` so \
         the call gets the located unknown-callee diagnostic instead.",
        failures.len(),
        failures.join("\n")
    );
}

/// GH #800 — the fourth parallel list. `IMPURE_BARE_BUILTINS`
/// (`crates/hale-types/src/purity.rs`) is consulted only for an
/// `Expr::Ident` in callee position, so a name it lists that the
/// compiler does not answer as a bare callee describes the purity
/// of a call that cannot compile. Nothing forced the two to agree;
/// this does.
#[test]
fn purity_bare_builtins_are_bare_callees() {
    let callees: BTreeSet<&str> =
        hale_types::check::BARE_BUILTIN_CALLEES.iter().copied().collect();
    let orphans: Vec<&&str> = hale_types::purity::impure_bare_builtins()
        .iter()
        .filter(|n| !callees.contains(**n))
        .collect();
    assert!(
        orphans.is_empty(),
        "`IMPURE_BARE_BUILTINS` names {:?}, which `BARE_BUILTIN_CALLEES` \
         does not — a bare call to those is refused, so their purity is \
         the purity of a program that does not compile.",
        orphans
    );
}

/// The names a free `fn` may not take: every bare builtin the
/// compiler answers at a call site ahead of the program's own fns.
///
/// Mirrors `BUILTIN_CALL_FORMS` in `crates/hale-syntax/src/parser.rs`
/// (private to that crate) and is kept honest against
/// `BARE_BUILTIN_CALLEES` by `every_bare_builtin_name_is_classified`.
const CLAIMED_BUILTIN_NAMES: &[&str] = &[
    // GH #863: claimed by the parser (`sum` / `prod`) or by
    // codegen's math-builtin arm (`min` / `max`).
    "sum",
    "prod",
    "min",
    "max",
    // GH #880: the rest of codegen's unconditional `Expr::Call` arms
    // plus the statement-position printers and closure surface.
    "abs",
    "to_string",
    "Int",
    "Float",
    "len",
    "starts_with",
    "contains",
    "print",
    "println",
    "eprint",
    "eprintln",
    "check_closures",
    hale_syntax::parser::FMT_BUILTIN,
];

/// The bare-builtin names a free `fn` may still take, because no call
/// site claims them unconditionally.
///
/// The first eight are spec/tokens.md's built-in identifier table
/// minus the claimed names — framework spellings and two
/// conventionally reserved words that nothing dispatches on. The rest
/// are the `bounded[T; N]` intrinsics and the accumulator vocabulary,
/// whose codegen arms fire only when the argument IS a bounded
/// receiver or a closure assertion is being evaluated. `count` is the
/// load-bearing one: `dna/tests/books_slice_test.hl` declares a free
/// `fn count(app, kind, entity, needle)` and calls it.
///
/// GH #892: "may take the name" has to mean at the bounded receiver
/// too, or the six intrinsic names are only half free — see
/// [`BOUNDED_INTRINSIC_NAMES`] and the third column of the probe.
///
/// GH #1995 S3: `ends_with` is the bare predicate that came after the
/// name was free. Its codegen arm yields to a declared `fn ends_with`,
/// so a program that had one keeps it.
const UNCLAIMED_BUILTIN_NAMES: &[&str] = &[
    "B",
    "c",
    "sigma",
    "phi",
    "k_max",
    "span_max",
    "length",
    "empty",
    "count",
    "mean",
    "clear",
    "truncate",
    "push",
    "at",
    "set",
    "ends_with",
];

/// The `bounded[T; N]` intrinsic names, each with the arity its
/// intrinsic takes — the third column of the probe (GH #892).
///
/// These are the names whose codegen arms are GUARDED on the argument
/// type rather than unconditional, so #880's two columns (declared,
/// and declared-under-a-free-name) both passed for them while the one
/// argument shape the guard admits still hijacked the declaration.
/// Every name here must also be in [`UNCLAIMED_BUILTIN_NAMES`] —
/// `the_bounded_intrinsics_are_probed_as_unclaimed` holds that.
const BOUNDED_INTRINSIC_NAMES: &[(&str, usize)] = &[
    ("count", 1),
    ("clear", 1),
    ("truncate", 2),
    ("push", 2),
    ("at", 2),
    ("set", 3),
];

/// The sentinel the probe's user body returns. A hijacked call
/// returns the BUILTIN's answer instead, so its absence from stdout
/// is the hijack.
const PROBE_SENTINEL: i64 = 8801;

/// `fn NAME(params) -> Int { return 8801; }` plus a `main` that
/// prints the call.
///
/// Built from a template rather than by renaming the claimed spelling
/// out of a finished program: `src.replace("println(", …)` would also
/// rewrite `main`'s own printer and quietly turn the control into a
/// different test.
fn builtin_probe_source(decl: &str, arity: usize) -> String {
    let (params, args) = if arity == 1 {
        ("a: Int", "1")
    } else {
        ("a: Int, b: Int", "1, 2")
    };
    format!(
        "fn {d}({params}) -> Int {{\n    return {s};\n}}\n\n\
         fn main() {{\n    println(\"v=\", {d}({args}));\n}}\n",
        d = decl,
        params = params,
        args = args,
        s = PROBE_SENTINEL,
    )
}

/// The same probe, called with a BOUNDED RECEIVER — the one argument
/// shape the guarded arms claim (GH #892).
///
/// The declaration takes the receiver's own `bounded[Int; 4]` as its
/// first parameter, which is exactly the shape the shadow rule
/// recognizes, and the remaining parameters fill out the intrinsic's
/// arity so the declaration is the natural spelling a reader would
/// reach for.
fn bounded_probe_source(decl: &str, arity: usize) -> String {
    let (params, args) = match arity {
        1 => ("", ""),
        2 => (", i: Int", ", 0"),
        _ => (", i: Int, x: Int", ", 0, 9"),
    };
    format!(
        "type ProbeBuf {{ vals: bounded[Int; 4]; }}\n\n\
         fn {d}(xs: bounded[Int; 4]{params}) -> Int {{\n    \
         return {s};\n}}\n\n\
         fn main() {{\n    let b = ProbeBuf {{ }};\n    \
         println(\"v=\", {d}(b.vals{args}));\n}}\n",
        d = decl,
        params = params,
        args = args,
        s = PROBE_SENTINEL,
    )
}

/// Build and run `src`, returning its stdout — or the reason it never
/// produced any.
fn build_and_run_probe(src: &str, tag: &str) -> Result<String, String> {
    let program = hale_syntax::parse_source(src).map_err(|ds| {
        let msgs: Vec<&str> = ds.iter().map(|d| d.message.as_str()).collect();
        format!("does not parse: {}", msgs.join("; "))
    })?;
    let errs: Vec<String> = entries::check_program(&program)
        .iter()
        .filter(|d| d.is_error())
        .map(|d| d.message.clone())
        .collect();
    if !errs.is_empty() {
        return Err(format!("`hale check` refuses it: {}", errs.join("; ")));
    }
    let bin = harness::unique_bin(&format!("hale_builtin_probe_{}", tag));
    build_opts::build_source(src, &bin, &build_opts::options())
        .map_err(|e| format!("`hale build` refuses it: {:?}", e))?;
    let out = std::process::Command::new(&bin)
        .output()
        .map_err(|e| format!("could not run the built binary: {}", e));
    let _ = std::fs::remove_file(&bin);
    let out = out?;
    if !out.status.success() {
        return Err(format!("the built binary exited {}", out.status));
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// GH #863 / GH #880 — a name the compiler claims at a bare call site
/// cannot also be DECLARED, and a name it does not claim must run the
/// declaration.
///
/// The same divergence this file exists for, entered from the
/// declaration side. A free `fn sum(a: Int) -> Int { … }` passed
/// `hale check` and was refused by `hale build` with `unsupported in
/// codegen v0: 'sum(...)' outside a closure assertion`, unlocated —
/// the parser gives `sum(` its own production, so the user's fn was
/// never the callee. A two-arg `fn min(a: Int, b: Int)` was worse
/// than a divergence: it BUILT, and ran codegen's math builtin
/// instead of the body, silently. GH #880 probed the whole
/// bare-builtin table the same way and found four more of the silent
/// kind (`abs`, `to_string`, `Int`, `Float`) and six of the late kind
/// (`len`, `starts_with`, `contains`, `print`, `eprintln`, `__fmt`).
///
/// Neither corpus sweep above can see the silent kind, because those
/// programs BUILD. That is what the third column here is for: the
/// probe's body returns a sentinel and the built binary is RUN, so a
/// hijack shows up as the sentinel missing from stdout rather than as
/// a green build.
///
/// Three assertions per name, at one and two arguments:
///
///   * a CLAIMED name is refused at parse, by the declaration rule —
///     so `hale check` and `hale build` refuse the same program with
///     the same located sentence;
///   * its control, the identical program under `NAME_of`, checks,
///     builds and prints the sentinel, so the refusal is about the
///     name and not the shape;
///   * an UNCLAIMED name checks, builds and prints the sentinel —
///     the rule must not widen onto a name that works today.
///
/// ## The fourth, on a bounded receiver (GH #892)
///
/// The three above call the declaration with `Int` arguments, which
/// is precisely the argument shape the `bounded[T; N]` arms do NOT
/// claim — so all three passed for `count` / `clear` / `truncate` /
/// `push` / `at` / `set` while the argument shape those arms DO claim
/// still took the call. `fn count(xs: bounded[Int; 8]) -> Int` beside
/// `count(w.samples)` printed the live count, silently, in exactly
/// the way #880's `abs` and `min` did.
///
/// So each of the six is probed a fourth time, declared over the
/// receiver's own bounded type and called with it. Same sentinel,
/// same meaning: its absence is the hijack.
#[test]
fn a_fn_named_after_a_bare_builtin_agrees_and_runs_its_own_body() {
    let want = format!("v={}", PROBE_SENTINEL);
    let mut failures: Vec<String> = Vec::new();

    for (i, word) in CLAIMED_BUILTIN_NAMES.iter().enumerate() {
        for arity in [1usize, 2] {
            let src = builtin_probe_source(word, arity);
            match hale_syntax::parse_source(&src) {
                // Say what the unrefused declaration then DOES, so
                // the failure separates the two classes without a
                // second run: a silent hijack (it builds and prints
                // the builtin's answer), a late unlocated refusal,
                // or the codegen backstop catching it.
                Ok(_) => {
                    let then = match build_and_run_probe(
                        &src,
                        &format!("h{}_{}", i, arity),
                    ) {
                        Ok(stdout) if stdout.contains(&want) => {
                            "builds and runs the body".to_string()
                        }
                        Ok(stdout) => format!(
                            "BUILDS and prints {:?}, not {:?} — the \
                             builtin answered, silently",
                            stdout, want
                        ),
                        Err(why) => why,
                    };
                    failures.push(format!(
                        "  `fn {}` / {} arg(s) still parses, so \
                         `hale check` accepts it; it then {}",
                        word, arity, then
                    ));
                }
                Err(ds) => {
                    let msgs: Vec<&str> =
                        ds.iter().map(|d| d.message.as_str()).collect();
                    if !msgs.iter().any(|m| {
                        m.contains(
                            "is a built-in call form and cannot name a fn",
                        )
                    }) {
                        failures.push(format!(
                            "  `fn {}` / {} arg(s) is refused, but not by \
                             the declaration rule: {}",
                            word,
                            arity,
                            msgs.join("; ")
                        ));
                    }
                }
            }

            // The control: the same shape under a name nothing
            // claims must check, build AND run its own body.
            let control = format!("{}_of", word);
            let src = builtin_probe_source(&control, arity);
            match build_and_run_probe(&src, &format!("c{}_{}", i, arity)) {
                Ok(stdout) if stdout.contains(&want) => {}
                Ok(stdout) => failures.push(format!(
                    "  control `fn {}` / {} arg(s) built but printed {:?}, \
                     not {:?} — the body did not run",
                    control, arity, stdout, want
                )),
                Err(why) => failures.push(format!(
                    "  control `fn {}` / {} arg(s) {}",
                    control, arity, why
                )),
            }
        }
    }

    for (i, word) in UNCLAIMED_BUILTIN_NAMES.iter().enumerate() {
        for arity in [1usize, 2] {
            let src = builtin_probe_source(word, arity);
            match build_and_run_probe(&src, &format!("u{}_{}", i, arity)) {
                Ok(stdout) if stdout.contains(&want) => {}
                Ok(stdout) => failures.push(format!(
                    "  `fn {}` / {} arg(s) built but printed {:?}, not \
                     {:?} — a builtin answered the call instead of the \
                     declaration",
                    word, arity, stdout, want
                )),
                Err(why) => failures.push(format!(
                    "  `fn {}` / {} arg(s) {} — this name is supposed to \
                     stay available to a free fn",
                    word, arity, why
                )),
            }
        }
    }

    // GH #892: the same declaration, handed the bounded receiver the
    // guarded arms dispatch on.
    for (i, (word, arity)) in BOUNDED_INTRINSIC_NAMES.iter().enumerate() {
        let src = bounded_probe_source(word, *arity);
        // Guards the vacuous pass, as above: the generated program
        // must actually carry a bounded receiver.
        assert!(
            src.contains("bounded[Int; 4]") && src.contains("b.vals"),
            "the bounded probe for `{}` lost its receiver:\n{}",
            word,
            src
        );
        match build_and_run_probe(&src, &format!("b{}_{}", i, arity)) {
            Ok(stdout) if stdout.contains(&want) => {}
            Ok(stdout) => failures.push(format!(
                "  `fn {}({} arg(s), first one bounded)` built but \
                 printed {:?}, not {:?} — the bounded intrinsic \
                 answered the call instead of the declaration",
                word, arity, stdout, want
            )),
            Err(why) => failures.push(format!(
                "  `fn {}({} arg(s), first one bounded)` {} — a \
                 declaration over its own receiver type is supposed \
                 to answer the call",
                word, arity, why
            )),
        }
    }

    assert!(
        failures.is_empty(),
        "{} bare-builtin name(s) disagree between `hale check`, \
         `hale build` and what the built program actually runs \
         (GH #863, GH #880, GH #892):\n{}\n\n\
         The rule lives in `BUILTIN_CALL_FORMS` / \
         `reject_builtin_call_form_as_fn` in \
         `crates/hale-syntax/src/parser.rs`, with \
         `reject_builtin_over_user_fn` in \
         `crates/hale-codegen/src/codegen.rs` as the backstop; the \
         bounded-receiver column is \
         `user_fn_shadows_bounded_intrinsic`, held in \
         `crates/hale-codegen/src/form/bounded.rs` and in \
         `crates/hale-types/src/check.rs`.",
        failures.len(),
        failures.join("\n")
    );
}

/// The bounded column probes names the other columns call UNCLAIMED,
/// so the two lists must agree — otherwise a name moved into
/// `CLAIMED_BUILTIN_NAMES` would be asserted both refusable and
/// runnable, and the failure would read as a compiler bug.
#[test]
fn the_bounded_intrinsics_are_probed_as_unclaimed() {
    let unclaimed: BTreeSet<&str> =
        UNCLAIMED_BUILTIN_NAMES.iter().copied().collect();
    let stray: Vec<&str> = BOUNDED_INTRINSIC_NAMES
        .iter()
        .map(|(n, _)| *n)
        .filter(|n| !unclaimed.contains(n))
        .collect();
    assert!(
        stray.is_empty(),
        "{:?} are probed on a bounded receiver but are not in \
         `UNCLAIMED_BUILTIN_NAMES` — a free `fn` of that name is \
         refused at the declaration, so the bounded probe cannot \
         build it (GH #892).",
        stray
    );
}

/// Every bare-name builtin the checker knows about is classified —
/// either a free `fn` may not take the name, or the probe above
/// proves it may.
///
/// Without this, adding a codegen arm (and its `BARE_BUILTIN_CALLEES`
/// row) would quietly reopen GH #880 for the new name: nothing else
/// notices a name that is in neither list.
#[test]
fn every_bare_builtin_name_is_classified() {
    let classified: BTreeSet<&str> = CLAIMED_BUILTIN_NAMES
        .iter()
        .chain(UNCLAIMED_BUILTIN_NAMES.iter())
        .copied()
        .collect();
    let unclassified: Vec<&str> = hale_types::check::BARE_BUILTIN_CALLEES
        .iter()
        .copied()
        .filter(|n| !classified.contains(n))
        .collect();
    assert!(
        unclassified.is_empty(),
        "{:?} are bare-name builtins that this file does not classify. \
         Decide for each whether a free `fn` of that name is claimed \
         (add it to `BUILTIN_CALL_FORMS` in \
         `crates/hale-syntax/src/parser.rs` and to \
         `CLAIMED_BUILTIN_NAMES` here) or stays free (add it to \
         `UNCLAIMED_BUILTIN_NAMES`, where the probe proves it runs \
         its own body) — GH #880.",
        unclassified
    );
}

/// A shape `hale check` accepted and `hale build` refused, with a
/// message that named lowering rather than the program and, for most,
/// no file or line (downstream handoff), now refused by the check: its
/// one error, the source it points at, the head of its message, and
/// the sweep's verdict. Each case is `(program, located at, message
/// head)`; the programs are plain string literals, for the reason given
/// above.
fn assert_refused_by_the_check(cases: &[(&str, &str, &str)], tag: &str) {
    for (i, (src, at, head)) in cases.iter().enumerate() {
        let program = hale_syntax::parse_source(src).expect("parses");
        let errors: Vec<hale_syntax::Diag> =
            entries::check_program(&program).into_iter().filter(|d| d.is_error()).collect();
        assert_eq!(errors.len(), 1, "one error from the check: {:?}\n{}", errors, src);
        assert_eq!(errors[0].span.slice(src), *at, "located at the construct:\n{}", src);
        assert!(errors[0].message.starts_with(head), "{}\n{}", errors[0].message, src);
        assert_eq!(
            sweep_verdict(src, &format!("hale_cb_{tag}_{i}")),
            Verdict::Skipped("the checker rejects it"),
            "the check refuses it, so the build is never reached:\n{}",
            src
        );
    }
}

/// The neighbour of a refused shape that does lower, so the rule stays
/// exactly as wide as the build's refusal.
fn assert_built(src: &str, tag: &str) {
    assert_eq!(sweep_verdict(src, tag), Verdict::Built, "check-clean and buildable:\n{}", src);
}

/// A `type` holding a locus, as a field or an enum variant's payload:
/// lowering looked the locus up as a type ("unknown type name `M` in
/// signature"). A `type` holding an interface (a fat pointer) lowers.
#[test]
fn a_locus_in_a_type_is_refused_by_the_check_not_the_build() {
    assert_refused_by_the_check(
        &[
            (
                "locus M { params { n: Int = 1; } }\n\
                 type Layer { w: M; }\n\
                 fn main() { let l = Layer { w: M { } }; println(l.w.n); }\n",
                "M",
                "`type Layer`: field `w` holds the locus `M`. A `type` is plain data",
            ),
            (
                "locus M { params { n: Int = 1; } }\n\
                 type Layer { ws: [M; 2]; }\n\
                 fn main() { println(\"x\"); }\n",
                "[M; 2]",
                "`type Layer`: field `ws` holds the locus `M`.",
            ),
            (
                "locus M { params { n: Int = 1; } }\n\
                 type Pick = enum { One(M), Neither };\n\
                 fn main() { println(\"x\"); }\n",
                "M",
                "`type Pick`: variant `One` holds the locus `M`.",
            ),
            (
                "locus M<T> { params { n: Int = 1; } }\n\
                 type Layer { w: M<Int>; }\n\
                 fn main() { println(\"x\"); }\n",
                "M<Int>",
                "`type Layer`: field `w` holds the locus `M<Int>`.",
            ),
        ],
        "locus_in_type",
    );
    assert_built(
        "interface Sized { fn size() -> Int; }\n\
         locus Box { params { v: Int = 1; } fn size() -> Int { return self.v; } }\n\
         type Holder { item: Sized; }\n\
         fn main() { let h = Holder { item: Box { } }; println(h.item.size()); }\n",
        "hale_cb_interface_in_type",
    );
}

/// A topic whose payload the bus cannot carry, subscribed ("m60
/// requires a TypeRef...") or sent ("bus send payload must be a
/// user-type"). A topic declared `publish` and never sent lowers.
#[test]
fn an_uncarried_topic_payload_is_refused_by_the_check_not_the_build() {
    assert_refused_by_the_check(
        &[
            (
                "topic Chunk { payload: String; }\n\
                 locus Sub {\n\
                 bus { subscribe Chunk as on_chunk; }\n\
                 fn on_chunk(s: String) { println(s); }\n\
                 }\n\
                 fn main() { let s = Sub { }; }\n",
                "subscribe Chunk as on_chunk;",
                "subscribe `Chunk`: topic `Chunk` declares `payload: String`, which the bus cannot carry.",
            ),
            (
                "topic Chunk { payload: Int; }\n\
                 locus Pub { bus { publish Chunk; } run() { Chunk <- 4; } }\n\
                 fn main() { Pub { }; }\n",
                "Chunk <- 4;",
                "`Chunk <- ...`: topic `Chunk` declares `payload: Int`, which the bus cannot carry.",
            ),
        ],
        "uncarried_topic",
    );
    assert_built(
        "topic Chunk { payload: String; }\n\
         locus Pub { bus { publish Chunk; } run() { } }\n\
         fn main() { Pub { }; }\n",
        "hale_cb_publish_only_topic",
    );
}

/// The recovery modifiers lowering does not implement: `quarantine(c)
/// for d` (spec/semantics.md § `quarantine(child) [for d]`) and
/// `until`, refused by codegen with no span.
#[test]
fn an_unlowered_recovery_modifier_is_refused_by_the_check_not_the_build() {
    let desk = |stmt: &str| {
        format!(
            "locus Book {{\n\
             params {{ credits: Int = 0; debits: Int = 0; }}\n\
             closure balanced {{ self.credits ~~ self.debits within 0; }}\n\
             }}\n\
             locus Desk {{\n\
             params {{ n: Int = 0; }}\n\
             on_failure(c: Book, err: ClosureViolation) {{ {stmt} }}\n\
             run() {{ Book {{ credits: 100, debits: 93 }}; }}\n\
             }}\n\
             fn main() {{ let d = Desk {{ }}; }}\n"
        )
    };
    let quarantine = desk("quarantine(c) for 5s;");
    let until = desk("restart(c) until self.n < 3;");
    let bubble = desk("bubble(err) for 2;");
    assert_refused_by_the_check(
        &[
            (
                &quarantine,
                "quarantine(c) for 5s;",
                "`quarantine(c) for d` (an automatic restart after a duration) is specified but not implemented",
            ),
            (&until, "restart(c) until self.n < 3;", "`until` (restart while a condition holds) is specified but not implemented"),
            (&bubble, "bubble(err) for 2;", "`for` bounds how many times a child is restarted"),
        ],
        "recovery_modifier",
    );
    assert_built(&desk("restart(c) for 2;"), "hale_cb_restart_for_n");
}

/// A bare expression statement: codegen refused it with no file or
/// line ("expression statement other than locus literal or builtin
/// call"). A call in statement position lowers.
#[test]
fn an_unused_expression_statement_is_refused_by_the_check_not_the_build() {
    assert_refused_by_the_check(
        &[
            ("fn main() { let a = 1; a + 2; println(\"x\"); }\n", "a + 2", "this expression's value is unused"),
            (
                "type T { a: Int = 0; }\n\
                 fn main() { let t = T { }; t.a; println(\"x\"); }\n",
                "t.a",
                "this expression's value is unused",
            ),
        ],
        "unused_expression",
    );
    assert_built("fn ping() -> Int { return 1; }\nfn main() { ping(); println(\"x\"); }\n", "hale_cb_discarded_call");
}

/// `return;` in an `on_failure` body checked clean and the build
/// refused it ("`return` outside a user fn"), though the same statement
/// lowered in `accept()` and `drain()`. It is lowered now, as the
/// handler's fall-through taken early; `tests/hale/on_failure_return_test.hl`
/// runs it. A `return` carrying a value has nowhere to go, and the
/// check says so.
#[test]
fn a_return_in_an_on_failure_body_is_built() {
    let desk = |stmt: &str| {
        format!(
            "locus Book {{\n\
             params {{ credits: Int = 0; debits: Int = 0; }}\n\
             closure balanced {{ self.credits ~~ self.debits within 0; }}\n\
             }}\n\
             locus Desk {{\n\
             params {{ seen: Int = 0; }}\n\
             on_failure(c: Book, err: ClosureViolation) {{ {stmt} }}\n\
             run() {{ Book {{ credits: 100, debits: 93 }}; }}\n\
             }}\n\
             fn main() {{ let d = Desk {{ }}; }}\n"
        )
    };
    assert_built(&desk("if self.seen > 2 { return; } self.seen = self.seen + 1;"), "hale_cb_on_failure_return");
    let valued = desk("return 5;");
    assert_refused_by_the_check(
        &[(&valued, "5", "`return` in an `on_failure` body carries no value")],
        "on_failure_return_value",
    );
}

/// `accept(c: T)` with `T` neither a locus nor an interface (a
/// primitive or a `type`): lowering refused it with no
/// span ("accept() param must be a locus type"). Accepting a locus
/// lowers; an interface-typed `accept` is the spec's accept bubbling and
/// is not judged by the check.
#[test]
fn a_non_locus_accept_param_is_refused_by_the_check_not_the_build() {
    let prim = "locus H { params { n: Int = 0; } accept(c: Int) { self.n = c; } }\n\
                fn main() { let h = H { }; println(h.n); }\n";
    let record = "type T { a: Int = 0; }\n\
                  locus H { params { n: Int = 0; } accept(c: T) { self.n = c.a; } }\n\
                  fn main() { let h = H { }; println(h.n); }\n";
    assert_refused_by_the_check(
        &[
            (prim, "Int", "`accept(c: Int)`: `accept()` takes a locus or an interface"),
            (record, "T", "`accept(c: T)`: `accept()` takes a locus or an interface"),
        ],
        "non_locus_accept",
    );
    assert_built(
        "locus Kid { params { n: Int = 1; } }\n\
         main locus H { params { n: Int = 0; } accept(c: Kid) { self.n = c.n; } birth() { Kid { }; } run() { println(self.n); } }\n\
         fn main() { H { }; }\n",
        "hale_cb_locus_accept",
    );
}

/// `return <value>;` in a body that declares no return type (a fn with
/// no `-> T`, a lifecycle hook): lowering refused it with no span ("fn
/// declared with no return type but `return e;` carries a value").
/// `fn main`'s `return n;` is the exit code and builds.
#[test]
fn a_value_returned_from_a_body_that_returns_nothing_is_refused_by_the_check_not_the_build() {
    assert_refused_by_the_check(
        &[
            (
                "locus D { params { n: Int = 0; } run() { if self.n == 0 { return 5; } } }\n\
                 fn main() { let d = D { }; }\n",
                "5",
                "`return` carries a value, but this body returns nothing",
            ),
            (
                "locus D { params { n: Int = 0; } fn bump() { return self.n + 1; } }\n\
                 fn main() { let d = D { }; d.bump(); }\n",
                "self.n + 1",
                "`return` carries a value, but this body returns nothing",
            ),
            (
                "fn note(n: Int) { if n > 0 { return n; } println(n); }\n\
                 fn main() { note(1); }\n",
                "n",
                "`return` carries a value, but this body returns nothing",
            ),
        ],
        "unit_return_value",
    );
    assert_built("fn main() { println(\"x\"); return 3; }\n", "hale_cb_main_exit_code");
}

/// A topic whose payload is `BytesView`, the raw-frame path, used where
/// no ring carries raw frames: subscribed or sent with no binding
/// ("no serializer synthesized for bus payload type `BytesView`" / "bus
/// send payload must be a user-type"), or bound to a native `shm_ring`
/// with no `layout:` ("only single-segment struct payloads are
/// supported"). Bound to a `layout:` ring, it builds.
#[test]
fn a_raw_frame_topic_off_a_layout_ring_is_refused_by_the_check_not_the_build() {
    let program = |main_body: &str| {
        format!(
            "topic Recs {{ payload: BytesView; }}\n\
             ring_layout ForeignRing {{\n\
             magic 0x52494E47464D5431;\n\
             version 1 at 8 : u32;\n\
             buffer_size at 12 : u32;\n\
             data_at 128;\n\
             cursor published {{ at 64; repr atomic_u64; load acquire; unit bytes; }}\n\
             framing byte_records {{ len_prefix u32; align 8; pad_sentinel 0xFFFFFFFF; }}\n\
             overflow lap_detect;\n\
             }}\n\
             locus Reader {{ params {{ n: Int = 0; }} bus {{ subscribe Recs as on_rec; }} fn on_rec(v: BytesView) {{ self.n = self.n + 1; }} }}\n\
             main locus App {{ params {{ r: Reader = Reader {{ }}; }} {main_body} }}\n\
             fn main() {{ App {{ }}; }}\n"
        )
    };
    let unbound = program("");
    let native = program("bindings { Recs: shm_ring(\"/hale.cb.recs.native\", on_overflow: drop); }");
    let sent = "topic Recs { payload: BytesView; }\n\
                locus Feed { bus { publish Recs; } run() { let b = std::bytes::BytesBuilder { initial_cap: 64 }; b.append_u8(2); Recs <- b.view(); } }\n\
                fn main() { Feed { }; }\n";
    assert_refused_by_the_check(
        &[
            (&unbound, "subscribe Recs as on_rec;", "subscribe `Recs`: topic `Recs` declares `payload: BytesView`, the raw-frame path"),
            (&native, "Recs: shm_ring(\"/hale.cb.recs.native\", on_overflow: drop);", "`Recs: shm_ring(...)`: topic `Recs` declares `payload: BytesView`"),
            (sent, "Recs <- b.view();", "`Recs <- ...`: topic `Recs` declares `payload: BytesView`, the raw-frame path"),
        ],
        "raw_frame_topic",
    );
    assert_built(
        &program("bindings { Recs: shm_ring(\"/hale.cb.recs.layout\", on_overflow: drop, layout: ForeignRing); }"),
        "hale_cb_raw_frame_layout_ring",
    );
}

/// The 2026-10-12 friction sweep's shapes, each held to the sweep's own
/// verdict: what the check now accepts builds, and what it refuses is
/// refused by the check, never first by the build. In particular an
/// interface-typed parameter's field read passed the check (the local
/// typed `Unknown`) and was refused by codegen ("field access `.v` on
/// non-record type Interface"), the divergence this file exists for.
///
/// Plain string literals, for the reason given above.
#[test]
fn the_friction_sweep_shapes_agree() {
    let builds = [
        // F.43: the framework vocabulary names fields, params, locals, fns.
        ("type Job { run: Int; epoch: Int; restart: Bool = false; }\n\
          fn run(capacity: Int) -> Int { let where = capacity + 1; return where; }\n\
          locus W { params { tier: Int = 1; } fn restart() -> Int { return self.tier; } }\n\
          fn main() { let j = Job { run: 1, epoch: 2 }; let w = W { }; println(run(j.run + j.epoch) + w.restart()); }\n",
         "hale_cb_fs_words"),
        // `or discard` drops a value-bearing fallible as a statement.
        ("type Oops { why: String = \"\"; }\n\
          fn parse(s: String) -> Int fallible(Oops) { if s == \"bad\" { fail Oops { why: s }; } return 7; }\n\
          fn main() { parse(\"bad\") or discard; parse(\"ok\") or discard; }\n",
         "hale_cb_fs_discard"),
        // A literal const takes the literal's type; a trailing comma.
        ("const LIMIT = 100;\nfn add(a: Int, b: Int) -> Int { return a + b; }\n\
          fn main() { println(add(LIMIT, 2,)); }\n",
         "hale_cb_fs_const"),
        // `@unbounded` before a locus fn.
        ("@form(vec)\nlocus V { capacity { heap items of String; } }\n\
          locus L { params { v: V = V { }; n: Int = 3; }\n\
          @unbounded\n fn bulk() { let mut i = 0; while i < self.n { self.v.push(\"x\"); i = i + 1; } }\n\
          run() { self.bulk(); } }\n\
          fn main() { let l = L { }; }\n",
         "hale_cb_fs_unbounded_method"),
        // An interface parameter's methods are callable.
        ("interface T { fn x() -> Int; }\n\
          locus A { params { v: Int = 1; } fn x() -> Int { return self.v; } }\n\
          fn f(c: T) -> Int { let d = c; return d.x() + c.x(); }\n\
          fn main() { let a = A { }; println(f(a)); }\n",
         "hale_cb_fs_iface_ok"),
    ];
    for (src, tag) in builds {
        assert_eq!(sweep_verdict(src, tag), Verdict::Built, "{}", src);
    }
    let refused_by_check = [
        "type Oops { why: String = \"\"; }\n\
         fn parse(s: String) -> Int fallible(Oops) { return 7; }\n\
         fn main() { let x = parse(\"1\") or discard; println(x); }\n",
        "interface T { fn x() -> Int; }\n\
         locus A { params { v: Int = 1; } fn x() -> Int { return self.v; } }\n\
         fn f(c: T) -> Int { return c.v; }\n\
         fn main() { let a = A { }; println(f(a)); }\n",
        "interface T { fn x() -> Int; }\n\
         locus A { params { v: Int = 1; } fn x() -> Int { return self.v; } }\n\
         locus H { fn m(c: T) -> Int { return c.y(); } }\n\
         fn main() { let a = A { }; let h = H { }; println(h.m(a)); }\n",
        "locus F { params { ps: [Decimal; 2] = [1.5d, 2.0d]; } run { println(self.ps.sum(0.0d)); } }\n\
         fn main() { let f = F { }; }\n",
    ];
    for src in refused_by_check {
        assert_eq!(
            sweep_verdict(src, "hale_cb_fs_refused"),
            Verdict::Skipped("the checker rejects it"),
            "the check refuses it, so the build is never reached:\n{}",
            src
        );
    }
}

/// `bounded[Time; N]` checked clean and the build refused its element
/// type ("element type Time not supported"): a `Time` is the i64 a
/// `Duration` is, so it lowers as a scalar element, in a type's field and
/// in a locus's params. Behaviour: tests/hale/bounded_time_test.hl.
///
/// Plain string literals, for the reason given above.
#[test]
fn a_bounded_of_time_checks_and_builds() {
    let builds = [
        ("type W { seen: bounded[Time; 3]; }\n\
          fn main() { let mut w = W { }; w.seen.push(`2026-05-08T12:00:00Z`) or { }; println(w.seen.count()); }\n",
         "hale_cb_bounded_time_field"),
        ("locus L {\n\
          params { marks: bounded[Time; 2]; }\n\
          run() { self.marks.push(`2026-05-08T12:00:00Z`) or { }; for x in self.marks { println(x); } }\n\
          }\n\
          fn main() { L { }; }\n",
         "hale_cb_bounded_time_param"),
    ];
    for (src, tag) in builds {
        assert_eq!(sweep_verdict(src, tag), Verdict::Built, "{}", src);
    }
}

/// An expression that produces no value, put where a value is taken by
/// its type rather than checked against a declared one: a `let`, a
/// tuple or array element, an operand, a generic fn's argument. `let
/// full = push(self.marks, t) or { };` checked clean and the build
/// refused it ("`or` expression in value position has Unit success
/// type"), as did `let u = g();` for a fn returning nothing ("fn `g`
/// returns no value but is used in expression position"). There is no
/// `()` value to bind or compute with, so the check refuses each at the
/// expression; the same call written as a statement builds.
///
/// Plain string literals, for the reason given above.
#[test]
fn a_unit_value_in_a_value_position_is_refused_by_the_check_not_the_build() {
    let marks = |stmt: &str| {
        format!(
            "locus L {{\n\
             params {{ marks: bounded[Time; 2]; }}\n\
             run() {{ let t = `2026-05-08T12:00:00Z`; {stmt} println(self.marks.count()); }}\n\
             }}\n\
             fn main() {{ L {{ }}; }}\n"
        )
    };
    let or_block = marks("let full = self.marks.push(t) or { };");
    let or_discard = marks("let full = self.marks.push(t) or discard;");
    assert_refused_by_the_check(
        &[
            (&or_block, "self.marks.push(t) or { }", "let `full` needs a value, and this expression produces none"),
            (&or_discard, "self.marks.push(t) or discard", "let `full` needs a value, and this expression produces none"),
            ("fn g() { println(\"g\"); }\nfn main() { let u = g(); }\n", "g()", "let `u` needs a value, and this expression produces none"),
            (
                "fn main() { let c = true; let x = if c { println(\"a\"); } else { println(\"b\"); }; }\n",
                "if c { println(\"a\"); } else { println(\"b\"); }",
                "let `x` needs a value, and this expression produces none",
            ),
            ("fn g() { println(\"g\"); }\nfn main() { let (a, b) = (g(), 1); println(b); }\n", "g()", "a tuple element needs a value, and this expression produces none"),
            ("fn g() { println(\"g\"); }\nfn main() { let a = [g()]; }\n", "g()", "an array element needs a value, and this expression produces none"),
            ("fn g() { println(\"g\"); }\nfn main() { let n = -g(); }\n", "g()", "the operand of a unary operator needs a value, and this expression produces none"),
            (
                "fn g() { println(\"g\"); }\nfn id<T>(x: T) -> T { return x; }\nfn main() { id(g()); }\n",
                "g()",
                "an argument to generic fn `id` needs a value, and this expression produces none",
            ),
        ],
        "unit_value",
    );
    assert_built(&marks("self.marks.push(t) or { };"), "hale_cb_unit_or_block_statement");
}

/// An operator over operands it does not apply to: the check held the
/// two sides to one type and asked nothing more, so `true < false`, two
/// structs compared with `==`, `b"a" + b"b"`, an enum ordered or `!` of
/// an `Int` checked clean and the build refused each ("binop Lt on
/// Bool", "binop Eq on TypeRef(..)", "unop Not on Int"). The table the
/// check now holds is the one lowering implements (spec/semantics.md §
/// "Operators and their operand types").
///
/// Plain string literals, for the reason given above.
#[test]
fn an_operator_over_operands_it_does_not_apply_to_is_refused_by_the_check_not_the_build() {
    let bin = |decl: &str, ty: &str, v: &str, op: &str| {
        format!("{decl}fn main() {{ let x: {ty} = {v}; let y: {ty} = {v}; let e = x {op} y; println(\"ok\"); }}\n")
    };
    let p = "type P { a: Int; }\n";
    let c = "type Color = enum { Red, Green };\n";
    let cases = [
        (bin("", "Bool", "true", "<"), "x < y", "`<` does not apply to `Bool`"),
        (bin(p, "P", "P { a: 1 }", "=="), "x == y", "`==` does not apply to a struct (`P`)"),
        (bin("", "(Int, Int)", "(1, 2)", "=="), "x == y", "`==` does not apply to a tuple"),
        (bin("", "Bytes", "b\"a\"", "+"), "x + y", "`+` does not apply to a byte string"),
        (bin(c, "Color", "Color::Red", "<"), "x < y", "`<` does not apply to `Color`"),
        (bin("", "Float", "1.5", "%"), "x % y", "`%` does not apply to `Float`"),
        (bin("", "String", "\"a\"", "-"), "x - y", "`-` does not apply to `String`"),
        (bin("", "Int", "1", "&&"), "x && y", "`&&` does not apply to `Int`"),
        ("fn main() { let x = 1; let e = !x; println(\"ok\"); }\n".to_string(), "!x", "`!` does not apply to `Int`"),
        (
            "fn main() { let mut x = true; x += false; println(\"ok\"); }\n".to_string(),
            "x += false;",
            "`+` does not apply to `Bool`",
        ),
    ];
    let cases: Vec<(&str, &str, &str)> = cases.iter().map(|(s, a, h)| (s.as_str(), *a, *h)).collect();
    assert_refused_by_the_check(&cases, "operator");
    for (i, src) in [
        bin(c, "Color", "Color::Red", "!="),
        bin("", "String", "\"a\"", "<"),
        bin("", "Decimal", "1.5d", "%"),
        bin("", "Bool", "true", "&&"),
    ]
    .iter()
    .enumerate()
    {
        assert_built(src, &format!("hale_cb_operator_ok_{i}"));
    }
}

/// The places that took a value's type on trust: the values an enum
/// variant carries, a literal in a pattern, a `bounded` buffer's element
/// type, a generic fn's type argument, a hashmap's key field, a topic
/// payload's fields. Each checked clean and the build refused the
/// program ("`Wr::One` arg 0: expected type Int, got String", "match arm
/// pattern type String doesn't match scrutinee type Int", "bounded[T;
/// N]: element type Tuple(..) not supported", "generic type argument
/// `Money` not supported", "key type Bool unsupported", "bus payload
/// field `x: Tuple(..)`"). The neighbours that lower are built, a
/// payload-free enum on the wire among them (its tag, since 2026-10-13).
///
/// Plain string literals, for the reason given above.
#[test]
fn a_value_where_its_place_cannot_hold_it_is_refused_by_the_check_not_the_build() {
    assert_refused_by_the_check(
        &[
            (
                "type Wr = enum { One(Int), No };\nfn main() { let w = Wr::One(\"s\"); println(\"ok\"); }\n",
                "\"s\"",
                "`Wr::One` value 0: expected `Int`, got `String`",
            ),
            (
                "type Wr = enum { One(Int), No };\nfn main() { let w = Wr::One(1, 2); println(\"ok\"); }\n",
                "Wr::One(1, 2)",
                "`Wr::One` carries 1 value, and this passes 2",
            ),
            (
                "fn main() { let x = 3; match x { \"a\" -> { println(\"a\"); }, _ -> { println(\"o\"); }, } }\n",
                "\"a\"",
                "this pattern is of type `String`, and the value matched is of type `Int`",
            ),
            (
                "fn main() { let x = (1, \"s\"); match x { (1, 2) -> { println(\"a\"); }, _ -> { println(\"o\"); }, } }\n",
                "2",
                "this pattern is of type `Int`, and the value matched is of type `String`",
            ),
            (
                "type W { xs: bounded[(Int, Int); 2]; }\nfn main() { let w = W { }; println(w.xs.count()); }\n",
                "bounded[(Int, Int); 2]",
                "`bounded[(Int, Int); N]`: a tuple",
            ),
            (
                "unit cent;\ntype Money = quantity Int in cent;\nfn id<G>(x: G) -> G { return x; }\n\
                 fn main() { let m: Money = 3cent; let y = id(m); println(\"ok\"); }\n",
                "id",
                "generic fn `id`: `G` would be `Money`, a quantity",
            ),
            (
                "type Row { k: Bool; n: Int = 0; }\n@form(hashmap)\nlocus M { capacity { pool rows of Row indexed_by k; } }\n\
                 fn main() { let m = M { }; println(\"ok\"); }\n",
                "k",
                "@form(hashmap) key `Row.k` is a `Bool`",
            ),
            // GH #1951 item 4: every value a record holds is carried but
            // one no frame can hold, here a type that reaches itself
            (
                "type Node { n: Int = 0; kids: bounded[Node; 2]; }\ntype Msg { root: Node; n: Int = 0; }\n\
                 topic Ev { payload: Msg; subject: \"ev.x\"; }\n\
                 locus Sub { bus { subscribe Ev as on_ev; } fn on_ev(m: Msg) { println(m.n); } }\n\
                 fn main() { let s = Sub { }; }\n",
                "subscribe Ev as on_ev;",
                "subscribe `Ev`: topic `Ev` declares `payload: Msg`, whose field `root.kids[]` is a recursive type",
            ),
        ],
        "place",
    );
    for (i, src) in [
        "type Fee = enum { Flat(Decimal<2>), Waived };\nfn main() { let f = Fee::Flat(1.25d); println(\"ok\"); }\n",
        "fn main() { let d = 60s; match d { 1min -> { println(\"m\"); }, _ -> { println(\"o\"); }, } }\n",
        "type Color = enum { Red, Green };\ntype W { xs: bounded[Color; 2]; }\n\
         fn main() { let mut w = W { }; w.xs.push(Color::Green) or { }; println(w.xs.count()); }\n",
        "type OrderId = distinct Int;\nfn id<G>(x: G) -> G { return x; }\nfn main() { let o = id(OrderId(7)); println(Int(o)); }\n",
        "type Color = enum { Red, Green };\n\
         locus Q { params { x: Color = Color::Red; } fn put(v: Color) { self.x = v; } }\n\
         fn main() { let q = Q { }; q.put(Color::Green); println(\"ok\"); }\n",
        "type Oops { why: String = \"\"; }\n\
         fn parse(s: String) -> Int fallible(Oops) { if s == \"bad\" { fail Oops { why: s }; } return 7; }\n\
         fn main() { parse(\"bad\") or { println(err.why); }; parse(\"bad\") or 0; }\n",
        "type Status = enum { Up, Down };\ntype Msg { key: Status = Status::Up; n: Int = 0; }\n\
         topic Ev { payload: Msg; subject: \"ev.x\"; keyed_by key; }\n\
         locus Sub { bus { subscribe Ev as on_ev; } fn on_ev(m: Msg) { println(m.n); } }\n\
         main locus App { params { s: Sub = Sub { }; } bus { publish Ev; } run() { Ev <- Msg { key: Status::Down }; } }\n\
         fn main() { App { }; }\n",
    ]
    .iter()
    .enumerate()
    {
        assert_built(src, &format!("hale_cb_place_ok_{i}"));
    }
}

/// A program's type named like a builtin error type stands in for the
/// builtin wherever lowering builds one, and the stdlib's own bodies,
/// merged into every program, build them: `std::cli`'s `parse_int`
/// reaches `ParseError`, `std::crypto` `CryptoError`, a `bounded` push
/// `CapacityError`, a closure `ClosureViolation`. The check gated the
/// shape rule on the program's own reach, so `type ParseError { code:
/// Int; }` in a program calling no parser checked clean and the build
/// refused it (an `IndexError`, a `KeyError` or a `CapacityError`
/// panicked lowering). The stdlib's reach counts now; a type of the
/// builtin's shape builds.
///
/// Plain string literals, for the reason given above.
#[test]
fn a_builtin_error_name_of_another_shape_is_refused_by_the_check_not_the_build() {
    let shadow = |name: &str| format!("type {name} {{ code: Int; }}\nfn main() {{ let x = {name} {{ code: 1 }}; println(x.code); }}\n");
    let cases: Vec<(String, String, String)> = ["ParseError", "CryptoError", "IndexError", "KeyError", "CapacityError", "ClosureViolation"]
        .iter()
        .map(|n| (shadow(n), format!("type {n} {{ code: Int; }}"), format!("user-declared `type {n}` shadows the stdlib's `{n}`")))
        .collect();
    let cases: Vec<(&str, &str, &str)> = cases.iter().map(|(s, a, h)| (s.as_str(), a.as_str(), h.as_str())).collect();
    assert_refused_by_the_check(&cases, "builtin_error_shadow");
    assert_built(
        "type ParseError { kind: String; input: String; }\n\
         fn main() { let p = ParseError { kind: \"k\", input: \"i\" }; println(p.kind); println(std::str::parse_int(\"x\") or 3); }\n",
        "hale_cb_builtin_error_same_shape",
    );
    // `EmptyError` is reached by no stdlib body: a program that reaches
    // none of its own keeps the name.
    assert_built("type EmptyError { code: Int; }\nfn main() { let e = EmptyError { code: 1 }; println(e.code); }\n", "hale_cb_empty_error_free");
}

/// F.22 capacity slots: the method-shaped dispatch (`acquire` /
/// `release` on a pool, `alloc` / `free` on a heap), a cell released
/// into another slot than its own, a cell printed, a field of a
/// primitive cell, and an `as_parent_for` whose child slot is another
/// kind: each checked clean (a slot read typed `Unknown`, and a cell
/// with it) and the build refused it with no location. The valid
/// round trips, a struct cell's field read and a matching
/// `as_parent_for` build.
///
/// Plain string literals, for the reason given above.
#[test]
fn a_capacity_slot_misuse_is_refused_by_the_check_not_the_build() {
    assert_refused_by_the_check(
        &[
            (
                "locus L { capacity { pool entries of Int; } birth { let p = self.entries.alloc(); } }\nfn main() { L { }; }\n",
                "alloc",
                "pool slot `entries`: method `alloc` is not available",
            ),
            (
                "locus L { capacity { heap reg of Int; } birth { let c = self.reg.acquire(); } }\nfn main() { L { }; }\n",
                "acquire",
                "heap slot `reg`: method `acquire` is not available",
            ),
            (
                "locus L { capacity { pool a of Int; pool b of Int; } birth { let c = self.a.acquire(); self.b.release(c); } }\n\
                 fn main() { L { }; }\n",
                "c",
                "slot `b`.release: this cell came from `L.a`",
            ),
            (
                "locus L { capacity { pool entries of Int; } birth { let c = self.entries.acquire(); println(\"cell=\", c); } }\n\
                 fn main() { L { }; }\n",
                "c",
                "`println` cannot render a cell of `L.entries`",
            ),
            (
                "locus L { capacity { pool entries of Int; } birth { let c = self.entries.acquire(); let n = c.foo; } }\n\
                 fn main() { L { }; }\n",
                "foo",
                "`.foo` on a cell of `L.entries`: its cell type `Int` has no fields",
            ),
            (
                "locus Kid { capacity { heap entries of Int; } }\n\
                 locus P { capacity { pool entries of Int as_parent_for Kid; } accept(c: Kid) { } run() { Kid { }; } }\n\
                 fn main() { P { }; }\n",
                "Kid",
                "capacity slot `pool entries` declared `as_parent_for Kid`, but `Kid`'s `entries` is a `heap` slot",
            ),
        ],
        "capacity_slot",
    );
    for (i, src) in [
        "type Row { n: Int; }\n\
         locus L { capacity { pool rows of Row; heap ints of Int; }\n\
         birth { let c = self.rows.acquire(); c.n = 4; let k = c.n; println(k); self.rows.release(c); \
         let d = self.ints.alloc(); let e = d; self.ints.free(e); } }\n\
         fn main() { L { }; }\n",
        "locus Kid { capacity { pool entries of Int; } }\n\
         locus P { capacity { pool entries of Int as_parent_for Kid; } accept(c: Kid) { } run() { Kid { }; } }\n\
         fn main() { P { }; }\n",
    ]
    .iter()
    .enumerate()
    {
        assert_built(src, &format!("hale_cb_capacity_slot_ok_{i}"));
    }
}

/// `@form(hashmap)`'s `bump(key)` increments the cell's one counter;
/// a cell holding more than the key and one `Int` checked clean and the
/// build refused the call ("cell `Triple` must have exactly two
/// fields"). The counter cell builds.
///
/// Plain string literals, for the reason given above.
#[test]
fn a_hashmap_bump_over_a_richer_cell_is_refused_by_the_check_not_the_build() {
    assert_refused_by_the_check(
        &[(
            "type Triple { k: String; a: Int; b: Int; }\n@form(hashmap)\nlocus M { capacity { pool entries of Triple indexed_by k; } }\n\
             fn main() { let m = M { }; m.bump(\"x\"); }\n",
            "bump",
            "`M.bump`: `bump(key)` increments the cell's one counter",
        )],
        "hashmap_bump",
    );
    assert_built(
        "type Hits { k: String; n: Int; }\n@form(hashmap)\nlocus M { capacity { pool entries of Hits indexed_by k; } }\n\
         fn main() { let m = M { }; m.bump(\"x\"); m.bump(\"x\"); println(m.len()); }\n",
        "hale_cb_hashmap_bump_ok",
    );
}

/// A generic declaration's `T: Numeric` bound, and a bound that is not
/// `Numeric`: the check held neither, and the build refused the
/// instantiation ("type arg for `T` must satisfy `Numeric` bound",
/// "unrecognized bound `Eq`"). Refused at the type argument, at the
/// generic fn's callee, and at the bound; a numeric argument, a
/// parameter of an enclosing template, and an identity build.
///
/// Plain string literals, for the reason given above.
#[test]
fn a_generic_bound_is_held_by_the_check_not_the_build() {
    assert_refused_by_the_check(
        &[
            (
                "type Box<T: Numeric> { value: T; }\ntype Holder { b: Box<String>; }\nfn main() { println(\"x\"); }\n",
                "String",
                "generic type `Box`: `T` is bounded `Numeric`, and `String` is not one of",
            ),
            (
                "fn twice<T: Numeric>(x: T) -> T { return x + x; }\nfn main() { println(twice(\"ab\")); }\n",
                "twice",
                "generic fn `twice`: `T` is bounded `Numeric`, and this call makes it `String`",
            ),
            (
                "type OrderId = distinct Int;\nfn twice<T: Numeric>(x: T) -> T { return x + x; }\n\
                 fn main() { println(Int(twice(OrderId(3)))); }\n",
                "twice",
                "generic fn `twice`: `T` is bounded `Numeric`, and this call makes it `OrderId`",
            ),
            (
                "type Box<T: Eq> { value: T; }\nfn main() { let b: Box<Int> = Box { value: 1 }; println(b.value); }\n",
                "Eq",
                "generic type `Box`: `T` is bounded by something other than `Numeric`",
            ),
        ],
        "generic_bound",
    );
    assert_built(
        "type Box<T: Numeric> { value: T; }\ntype Outer<U: Numeric> { b: Box<U>; }\n\
         fn twice<T: Numeric>(x: T) -> T { return x + x; }\n\
         fn main() { let o: Outer<Int> = Outer { b: Box { value: 1 } }; let f: Box<Float> = Box { value: 1.5 }; \
         println(o.b.value); println(f.value); println(twice(2)); println(twice(1.25d)); }\n",
        "hale_cb_generic_bound_ok",
    );
}

/// A locus param's default reading `self.<param>` of a param declared
/// after it, or its own: defaults run in declaration order, and the
/// build refused the read ("param default reads `self.b` before it is
/// initialized"). A read of an earlier param builds.
///
/// Plain string literals, for the reason given above.
#[test]
fn a_param_default_read_before_its_param_is_set_is_refused_by_the_check_not_the_build() {
    assert_refused_by_the_check(
        &[
            (
                "locus L { params { a: Int = self.b; b: Int = 1; } }\nfn main() { L { }; }\n",
                "self.b",
                "param `a`'s default reads `self.b` before it is initialized",
            ),
            (
                "locus L { params { a: Int = self.a + 1; } }\nfn main() { L { }; }\n",
                "self.a",
                "param `a`'s default reads `self.a`, its own value",
            ),
        ],
        "param_default_order",
    );
    assert_built(
        "locus L { params { a: Int = 1; b: Int = self.a + 1; } run() { println(self.b); } }\nfn main() { L { }; }\n",
        "hale_cb_param_default_order_ok",
    );
}

/// A method written as a value (`apply(self.dbl, 1)`): a method is
/// called on its locus, and a `fn(..)` value carries none, so the build
/// refused it ("no field `dbl` on locus self"). The check refuses it at
/// the method's name; a free fn passed the same way, and the method
/// called, build.
///
/// Plain string literals, for the reason given above.
#[test]
fn a_method_written_as_a_value_is_refused_by_the_check_not_the_build() {
    assert_refused_by_the_check(
        &[(
            "fn apply(f: fn(Int) -> Int, v: Int) -> Int { return f(v); }\n\
             main locus App { params { n: Int = 0; } fn dbl(v: Int) -> Int { return v * 2; } run() { self.n = apply(self.dbl, 1); } }\n\
             fn main() { App { }; }\n",
            "dbl",
            "`.dbl` is a method of the locus `App`, written as a value",
        )],
        "method_value",
    );
    assert_built(
        "fn apply(f: fn(Int) -> Int, v: Int) -> Int { return f(v); }\nfn dbl(v: Int) -> Int { return v * 2; }\n\
         main locus App { params { n: Int = 0; } fn twice(v: Int) -> Int { return v * 2; } run() { self.n = apply(dbl, 1) + self.twice(2); println(self.n); } }\n\
         fn main() { App { }; }\n",
        "hale_cb_method_value_ok",
    );
}

/// A topic send in an `on_failure` body checked clean and the build
/// refused it ("unknown identifier `Evt`"): the topic rewrite that turns
/// a send into its subject walked hooks, modes and fns, and not failure
/// handlers. It is lowered now; tests/hale/on_failure_publish_test.hl
/// runs it.
///
/// Plain string literals, for the reason given above.
#[test]
fn an_on_failure_send_builds() {
    assert_built(
        "type T { n: Int = 0; }\ntopic Evt { payload: T; subject: \"cb.evt\"; }\n\
         locus Child { params { k: Int = 0; } closure c { captures: k; epoch inline; } fn poke() { violate c; } }\n\
         locus Parent { params { c: Child = Child { }; } bus { publish Evt; } on_failure(c: Child, err: ClosureViolation) { Evt <- T { n: 1 }; } run() { self.c.poke(); } }\n\
         fn main() { Parent { }; }\n",
        "hale_cb_on_failure_send",
    );
}

/// The converse divergence: a `match` of scale-less Decimal arms flowing
/// into a `Decimal<S>` was refused by the check ("`Decimal` is not
/// `Decimal<2>`") where an `if` of the same arms took the place's scale.
/// The arms adopt it now, and the program builds;
/// tests/hale/decimal_match_scale_test.hl runs it.
///
/// Plain string literals, for the reason given above.
#[test]
fn a_decimal_match_takes_its_places_scale() {
    assert_built(
        "fn main() { let n = 1; let y: Decimal<2> = match n { 1 -> 1.25d, _ -> { 0.5d }, }; println(y); }\n",
        "hale_cb_decimal_match",
    );
}

/// A `std::` path read as a value checked clean and the build refused it
/// ("unresolved path `std::math::abs`"), with no location. A stdlib fn
/// with a Hale body is merged into the program under its rename, so its
/// path lowers as that fn's pointer, the way a program's own fn's name
/// does: `apply(std::url::encode, s)` builds and runs. A builtin the
/// stdlib answers at a call has no fn behind it; the check refuses it
/// at the path and names a wrapper.
///
/// Plain string literals, for the reason given above.
#[test]
fn a_stdlib_fn_value_lowers_or_is_refused_by_the_check() {
    let bodied = "fn apply(f: fn(String) -> String, s: String) -> String { return f(s); }\n\
                  fn main() { println(apply(std::url::encode, \"a b&c\")); let g = std::url::decode; println(g(\"a%20b\")); }\n";
    assert_eq!(build_and_run_probe(bodied, "stdlib_fn_value"), Ok("a%20b%26c\na b\n".to_string()), "{}", bodied);
    assert_refused_by_the_check(
        &[
            (
                "fn apply(f: fn(Int) -> Int, x: Int) -> Int { return f(x); }\nfn main() { println(apply(std::math::abs, 0 - 3)); }\n",
                "std::math::abs",
                "`std::math::abs` is not a fn value: the stdlib answers it at a call",
            ),
            (
                "fn apply(f: fn(String) -> String, s: String) -> String { return f(s); }\nfn main() { println(apply(std::str::upper, \"x\")); }\n",
                "std::str::upper",
                "`std::str::upper` is not a fn value: the stdlib answers it at a call",
            ),
        ],
        "stdlib_fn_value",
    );
}

/// A `fallible` fn read as a value, the stdlib's (`std::hex::decode`) or
/// a program's own: a fn value's call reads a plain result, and the
/// fallible ABI returns the failure beside the value (an `i1` and two
/// out-slots), so the built call wrote through an indeterminate pointer
/// (a SIGSEGV natively, a signature mismatch on wasm32) after the check
/// accepted it. The check refuses each at the name and names a wrapper
/// that handles the error; the wrappers, passed instead, build and run,
/// and so does an infallible stdlib fn's value. (An imported seed's:
/// hale-cli's `check_build_refusals`.)
///
/// Plain string literals, for the reason given above.
#[test]
fn a_fallible_fn_read_as_a_value_is_refused_by_the_check_not_the_build() {
    let user = "type Oops { why: String = \"\"; }\n\
                fn parse(s: String) -> Int fallible(Oops) { if s == \"bad\" { fail Oops { why: s }; } return 7; }\n\
                fn apply(f: fn(String) -> Int, s: String) -> Int { return f(s); }\n";
    let by_value = format!("{user}fn main() {{ println(apply(parse, \"ok\")); }}\n");
    let by_let = format!("{user}fn main() {{ let g = parse; println(g(\"ok\")); }}\n");
    let hex = "fn apply(f: fn(String) -> Bytes, s: String) -> Bytes { return f(s); }\n";
    let hex_value = format!("{hex}fn main() {{ println(len(apply(std::hex::decode, \"61\"))); }}\n");
    let hex_let = format!("{hex}fn main() {{ let f = std::hex::decode; println(len(f(\"61\"))); }}\n");
    assert_refused_by_the_check(
        &[
            (&hex_value, "std::hex::decode", "`std::hex::decode` is `fallible"),
            (&hex_let, "std::hex::decode", "`std::hex::decode` is `fallible"),
            (&by_value, "parse", "`parse` is `fallible(Oops)`, and a fn value has no error channel"),
            (&by_let, "parse", "`parse` is `fallible(Oops)`, and a fn value has no error channel"),
        ],
        "fallible_fn_value",
    );
    let wrapped = format!(
        "{user}{hex}\
         fn parse_or(a0: String) -> Int {{ return parse(a0) or 0; }}\n\
         fn decode_or(a0: String) -> Bytes {{ return std::hex::decode(a0) or b\"\"; }}\n\
         fn apply_s(f: fn(String) -> String, s: String) -> String {{ return f(s); }}\n\
         fn main() {{ println(apply(parse_or, \"ok\")); println(len(apply(decode_or, \"6162\"))); println(apply_s(std::url::encode, \"a b\")); }}\n"
    )
    .replace("fn apply(f: fn(String) -> Bytes", "fn apply_b(f: fn(String) -> Bytes")
    .replace("len(apply(decode_or", "len(apply_b(decode_or");
    assert_eq!(build_and_run_probe(&wrapped, "fallible_fn_wrapped"), Ok("7\n2\na%20b\n".to_string()), "{}", wrapped);
}

/// A codegen refusal names things as the author wrote them. Lowering
/// works over the merged program, where an imported seed's locus is
/// `__lib_<alias>_…` and a Hale-source stdlib one `__Std…`, names that
/// appear nowhere in the author's source; `build_resolved` renders its
/// errors through the table the check renders its diagnostics through.
/// Built with the harness, which lowers without the check, so these are
/// lowering's own messages: an imported locus prints `lib::Kid`, a
/// stdlib one `std::bytes::BytesBuilder`.
#[test]
fn a_codegen_refusal_names_imported_and_stdlib_declarations_as_written() {
    let dir = harness::unique_bin("hale_cb_demangled_seed");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("lib")).unwrap();
    std::fs::write(dir.join("lib/kid.hl"), "locus Kid { params { n: Int = 1; } fn size() -> Int { return self.n; } }\n").unwrap();
    std::fs::write(
        dir.join("main.hl"),
        "import \"./lib\" as lib;\n\nlocus L { params { k: lib::Kid = lib::Kid { }; } fn f() { self.k.nope(); } }\n\nfn main() { L { }; }\n",
    )
    .unwrap();
    let imported = build_opts::build_seed_dir(&dir.join("main.hl"), &dir.join("bin"), &build_opts::options())
        .expect_err("lowering refuses an unknown method")
        .to_string();
    let _ = std::fs::remove_dir_all(&dir);
    assert!(imported.contains("locus `lib::Kid` has no method `nope`") && !imported.contains("__lib_"), "{imported}");
    let stdlib = build_opts::build_source(
        "locus L { params { b: std::bytes::BytesBuilder = std::bytes::BytesBuilder { initial_cap: 4 }; } fn f() { self.b.nope(); } }\n\
         fn main() { L { }; }\n",
        &harness::unique_bin("hale_cb_demangled_std"),
        &build_opts::options(),
    )
    .expect_err("lowering refuses an unknown method")
    .to_string();
    assert!(stdlib.contains("locus `std::bytes::BytesBuilder` has no method `nope`") && !stdlib.contains("__Std"), "{stdlib}");
}

/// GH #1566 follow-up: a param with no type ascription whose default is
/// an array or a tuple literal checked clean and was refused by the build
/// ("non-literal default requires a type ascription"). The build types
/// it by its literal now: an array of one type's literals, a tuple of
/// literals, a locus or record literal.
///
/// Plain string literals, for the reason given above.
#[test]
fn an_unascribed_composite_default_is_typed_by_its_literal() {
    let src = "locus C { params { name: String = \"c\"; } }\n\
               locus P { params { cs = [C { name: \"a\" }, C { name: \"b\" }]; t = (C { }, 1); n = [1, 2, 3]; c = C { }; } }\n\
               main locus App { params { q: P = P { }; } run() { println(len(self.q.n)); } }\n\
               fn main() { App { }; }\n";
    assert_eq!(sweep_verdict(src, "hale_cb_unascribed_composite"), Verdict::Built, "{src}");
}

/// GH #1566 follow-up: a call through a fn value returning a locus hands
/// its caller a fresh instance to own (a binding's, a holder's, or the
/// frame's). So only a fn that builds every instance it returns may be
/// taken as a value: one that may hand back an instance it was given
/// (`id`) is refused at the name, as a fallible fn is. A builder taken
/// as a value builds, runs, and its instance is torn down once by
/// whoever holds the call's result — it was nobody's before, a leak.
///
/// Plain string literals, for the reason given above.
#[test]
fn a_locus_returning_fn_value_must_build_what_it_returns() {
    let lib = "locus W { params { name: String = \"w\"; } dissolve() { println(\"bye \", self.name); } }\n\
               fn id(w: W) -> W { return w; }\n\
               fn apply(f: fn(W) -> W, w: W) -> W { return f(w); }\n";
    let by_value = format!("{lib}fn main() {{ let w = W {{ }}; let v = apply(id, w); }}\n");
    let by_let = format!("{lib}fn main() {{ let g = id; let w = W {{ }}; let v = g(w); }}\n");
    assert_refused_by_the_check(
        &[
            (&by_value, "id", "`id` may hand back a `W` it did not build"),
            (&by_let, "id", "`id` may hand back a `W` it did not build"),
        ],
        "unfresh_fn_value",
    );
    let built = "locus W { params { name: String = \"w\"; } dissolve() { println(\"bye \", self.name); } }\n\
                 fn mk(n: String) -> W { return W { name: n }; }\n\
                 fn make(f: fn(String) -> W, n: String) -> W { return f(n); }\n\
                 fn main() {\n\
                     let a = make(mk, \"a\");\n\
                     let g: fn(String) -> W = mk;\n\
                     let b = g(\"b\");\n\
                     println(a.name, b.name);\n\
                 }\n";
    assert_eq!(build_and_run_probe(built, "fresh_fn_value"), Ok("ab\nbye b\nbye a\n".to_string()), "{built}");
}

/// GH #1569: a fn value returning a locus is a fresh factory however the
/// binding holding it was bound — only a fresh factory may be taken as a
/// value at all — and a call through one is owned as a factory call is.
/// One a top-level fn's call hands back (`let f = pick(); f()`) checked
/// clean and failed the build with "no required `ownership` row"; so did
/// one bound from an `if` or a method's call, by a tuple pattern, or as a
/// loop variable. Each builds, and runs.
///
/// Plain string literals, for the reason given above.
#[test]
fn a_fn_value_from_a_call_is_a_fresh_factory() {
    let lib = "locus W { params { name: String = \"w\"; } dissolve() { println(\"bye \", self.name); } }\n\
               fn mkw() -> W { return W { name: \"made\" }; }\n\
               fn pick() -> fn() -> W { return mkw; }\n";
    let picked = format!(
        "{lib}fn main() {{\n\
             let f = pick();\n\
             let w = f();\n\
             f();\n\
             let g: fn() -> W = if true {{ mkw }} else {{ pick() }};\n\
             let v = g();\n\
             println(w.name, v.name);\n\
         }}\n"
    );
    assert_eq!(
        build_and_run_probe(&picked, "fn_value_from_call"),
        Ok("bye made\nmademade\nbye made\nbye made\n".to_string()),
        "{picked}"
    );
    let shapes = [
        ("by_if", format!("{lib}fn main() {{ let f = if true {{ mkw }} else {{ mkw }}; let w = f(); println(w.name); }}\n")),
        (
            "by_method",
            format!(
                "{lib}main locus App {{ fn pk() -> fn() -> W {{ return mkw; }} run() {{ let f = self.pk(); let w = f(); println(w.name); }} }}\n\
                 fn main() {{ App {{ }}; }}\n"
            ),
        ),
        ("by_tuple", format!("{lib}fn main() {{ let (f, n) = (mkw, 1); let w = f(); println(w.name); }}\n")),
        (
            "by_loop",
            format!("{lib}fn main() {{ let fs: [fn() -> W; 2] = [mkw, mkw]; for f in fs {{ let w = f(); println(w.name); }} }}\n"),
        ),
        (
            "by_param",
            format!("{lib}fn each(fs: [fn() -> W; 2]) {{ for f in fs {{ let h: fn() -> W = f; h(); }} }}\nfn main() {{ each([mkw, mkw]); }}\n"),
        ),
    ];
    for (tag, src) in shapes {
        assert!(build_and_run_probe(&src, tag).is_ok_and(|out| out.contains("bye made")), "{tag}:\n{src}");
    }
}

/// GH #1569: the fresh-factory rule holds wherever a fn's name is read as
/// a value. A record field's default (`f: fn(W) -> W = id`) escaped it,
/// since the walk types a default only at a literal that leaves it; and a
/// record field whose fn type names a locus cannot be laid out at all, so
/// it is refused at its type, whatever its default. And a
/// fn handing back a tuple or an array of loci is a value only when it
/// builds every locus part (`fn pass(w: W) -> (W, Int) { return (w, 1);
/// }` hands one back it was given), or hands back a call of a fn that
/// does, transitively (`mk3` of `mk2` is one; `fwd` of `pass` is not).
///
/// Plain string literals, for the reason given above.
#[test]
fn a_fn_value_is_a_fresh_factory_at_every_position() {
    // (a record field's default escaped the rule; such a field is now
    // refused at its type, whose signature names a locus a `type` cannot
    // lay out: it checked clean and failed the build, even with a fresh
    // factory as its default)
    let field = "locus W { params { name: String = \"w\"; } }\n\
                 fn mkw() -> W { return W { }; }\n\
                 type R { f: fn() -> W = mkw; n: Int = 1; }\n\
                 fn main() { let r = R { }; println(r.n); }\n";
    let aggregate = "locus W { params { name: String = \"w\"; } }\n\
                     fn pass(w: W) -> (W, Int) { return (w, 1); }\n\
                     fn apply(f: fn(W) -> (W, Int), w: W) -> (W, Int) { return f(w); }\n\
                     fn main() { let w = W { }; let t = apply(pass, w); }\n";
    let forwarded = "locus W { params { name: String = \"w\"; } }\n\
                     fn pass(w: W) -> (W, Int) { return (w, 1); }\n\
                     fn fwd(w: W) -> (W, Int) { return pass(w); }\n\
                     fn main() { let g = fwd; }\n";
    // through type aliases, transitively, in a field and in a variant
    let aliased = "locus W { params { name: String = \"w\"; } }\n\
                   fn mkw() -> W { return W { }; }\n\
                   type Maker = fn() -> W;\n\
                   type Maker2 = Maker;\n\
                   type T { f: Maker2 = mkw; n: Int = 1; }\n\
                   fn main() { let t = T { }; println(t.n); }\n";
    let variant = "locus W { params { name: String = \"w\"; } }\n\
                   type Maker = fn() -> W;\n\
                   type E = enum { A(Maker), B };\n\
                   fn main() { println(1); }\n";
    // a forwarder to a fn that may hand back what it was given
    let id_forwarder = "locus W { params { name: String = \"w\"; } }\n\
                        fn id(w: W) -> W { return w; }\n\
                        fn fwd(w: W) -> W { return id(w); }\n\
                        fn main() { let f = fwd; }\n";
    assert_refused_by_the_check(
        &[
            (field, "fn() -> W", "`type R`: field `f` is a fn value whose signature names the locus `W`"),
            (aliased, "Maker2", "`type T`: field `f` is a fn value whose signature names the locus `W`"),
            (variant, "Maker", "`type E`: variant `A` is a fn value whose signature names the locus `W`"),
            (id_forwarder, "fwd", "`fwd` may hand back a `W` it did not build"),
            (aggregate, "pass", "`pass` may hand back a `W` it did not build"),
            (forwarded, "fwd", "`fwd` may hand back a `W` it did not build"),
        ],
        "unfresh_everywhere",
    );
    // a fn handing back a fresh builder's call is one, through any number
    // of them
    let chained = "locus W { params { name: String = \"w\"; } dissolve() { println(\"bye \", self.name); } }\n\
                   fn mk2(n: String) -> (W, Int) { return (W { name: n }, 1); }\n\
                   fn mk3(n: String) -> (W, Int) { return mk2(n); }\n\
                   fn mk4(n: String) -> (W, Int) { return mk3(n); }\n\
                   fn main() { let g = mk3; let b = g(\"b\"); g(\"c\"); let h = mk4; let d = h(\"d\"); println(b.0.name, d.0.name); }\n";
    assert_eq!(build_and_run_probe(chained, "fresh_forwarder_fn_value"), Ok("bye c\nbd\nbye d\nbye b\n".to_string()), "{chained}");
    let built = "locus W { params { name: String = \"w\"; } dissolve() { println(\"bye \", self.name); } }\n\
                 fn mk2(n: String) -> (W, Int) { return (W { name: n }, 1); }\n\
                 fn apply(f: fn(String) -> (W, Int), n: String) -> (W, Int) { return f(n); }\n\
                 fn main() { let t = apply(mk2, \"a\"); println(t.0.name, t.1); }\n";
    assert_eq!(build_and_run_probe(built, "fresh_aggregate_fn_value"), Ok("a1\nbye a\n".to_string()), "{built}");
}

/// A record that holds its own kind by value, directly or around a ring
/// of records: `hale check` said ok and the build expanded the default
/// until the compiler's stack ran out (downstream handoff). The check
/// refuses it at the field that closes the ring, so the build is never
/// reached. A record holding its own kind through a `bounded` builds.
///
/// Plain string literals, for the reason given above.
#[test]
fn a_record_holding_itself_by_value_is_refused_by_the_check_not_the_build() {
    assert_refused_by_the_check(
        &[
            (
                "type Cfg { limit: String = \"\"; has_child: Bool = false; child: Cfg = Cfg { }; }\n\
                 fn main() { let c = Cfg { limit: \"1\" }; std::test::assert_eq_str(c.limit, \"1\", \"r\"); }\n",
                "child: Cfg = Cfg { };",
                "a record cannot contain itself by value: `Cfg.child: Cfg` puts a whole `Cfg` inside every `Cfg`",
            ),
            (
                "type A { n: Int = 0; b: B = B { }; }\n\
                 type B { a: A = A { }; }\n\
                 fn main() { let a = A { }; println(to_string(a.n)); }\n",
                "a: A = A { };",
                "a record cannot contain itself by value: the ring `A.b: B` → `B.a: A`",
            ),
        ],
        "self_containing_record",
    );
    assert_built(
        "type Cfg { limit: String = \"\"; kids: bounded[Cfg; 4]; }\n\
         fn main() { let mut c = Cfg { limit: \"1\" }; c.kids.push(Cfg { limit: \"2\" }) or { return; }; println(c.kids.count()); }\n",
        "hale_cb_record_holding_itself_through_a_bounded",
    );
}

/// A `bounded[T; N]` intrinsic called on a first argument that is not a
/// `bounded`, with no `fn` of the name declared: `count(b)` on a record
/// checked clean (`count` is a bare callee the check admits for the
/// accumulator vocabulary) and the build refused it as a call to an
/// unknown free fn, with no file or line (downstream handoff). The check
/// refuses it at the call, as it refuses `len` on a `bounded`, and points
/// at the record's `bounded` field when it has one. A program's own `fn
/// count` over the record still answers the call, and the field's count
/// lowers.
///
/// Plain string literals, for the reason given above.
#[test]
fn a_bounded_intrinsic_on_a_non_bounded_argument_is_refused_by_the_check_not_the_build() {
    assert_refused_by_the_check(
        &[
            (
                "type Bag { items: bounded[String; 4]; }\n\
                 fn main() { let b = Bag { }; std::test::assert_eq_int(count(b), 0, \"count on a record\"); }\n",
                "count(b)",
                "`count` does not apply to a `Bag`: no `fn count` is declared, and `count` is an operation of a \
                 `bounded[T; N]` list, called on the list (`xs.count()`, decisions F.66) — its field `items` is a \
                 `bounded[String; 4]`: `b.items.count()`",
            ),
            (
                "type Bag { items: bounded[String; 4]; }\n\
                 fn main() { let b = Bag { }; clear(b); println(\"x\"); }\n",
                "clear(b)",
                "`clear` does not apply to a `Bag`",
            ),
            (
                "fn main() { let s = \"abc\"; println(to_string(count(s))); }\n",
                "count(s)",
                "`count` does not apply to a `String`: no `fn count` is declared, and `count` is an operation of a \
                 `bounded[T; N]` list, called on the list (`xs.count()`, decisions F.66) — a `String`'s length is \
                 `len(s)`",
            ),
        ],
        "bounded_intrinsic_misapplied",
    );
    assert_built(
        "type Bag { items: bounded[String; 4]; }\n\
         fn count(b: Bag) -> Int { return 7; }\n\
         fn main() { let b = Bag { }; println(to_string(count(b))); }\n",
        "hale_cb_count_declared_for_record",
    );
    assert_built(
        "type Bag { items: bounded[String; 4]; }\n\
         fn main() { let b = Bag { }; println(to_string(b.items.count())); }\n",
        "hale_cb_count_of_bounded_field",
    );
}

/// A record field's default that produces no value: `meta: Meta = { };`
/// parses `{ }` as an empty block, whose type is `()`. The default was
/// typed and its findings discarded but for a quantity's, so the check
/// said ok and the build refused it ("block used as expression has no
/// trailing expression") with no file or line (downstream handoff). The
/// check refuses it at the default, spelling the record literal.
///
/// Plain string literals, for the reason given above.
#[test]
fn a_valueless_field_default_is_refused_by_the_check_not_the_build() {
    assert_refused_by_the_check(
        &[
            (
                "type Meta { count: Int = 0; }\n\
                 type Page { meta: Meta = { }; }\n\
                 fn main() { let p = Page { }; println(to_string(p.meta.count)); }\n",
                "{ }",
                "field `meta`: declared `Meta`, default is `()`: `{ ... }` alone is a block, and a block with no tail \
                 value produces nothing; a record literal names its type: `Meta { }`",
            ),
            (
                "type Page { n: Int = { }; }\n\
                 fn main() { let p = Page { }; println(to_string(p.n)); }\n",
                "{ }",
                "field `n`: declared `Int`, default is `()`",
            ),
        ],
        "valueless_field_default",
    );
    assert_built(
        "type Meta { count: Int = 0; }\n\
         type Page { meta: Meta = Meta { }; }\n\
         fn main() { let p = Page { }; println(to_string(p.meta.count)); }\n",
        "hale_cb_record_literal_field_default",
    );
}

/// GH #1942, the half compiled: shapes the check accepted and lowering
/// refused as a feature it had not learned. Each now checks, builds and
/// runs, printing what it computed: a call through the fn value any
/// callee expression evaluates to (a call's result, an array element, a
/// tuple part, an `if`), zero-length arrays (`[x; 0]`, `[T; 0]`, `[]`
/// under a declared type), a view returned through an interface or a fn
/// value, a generic fn at a locus or an interface, and a compound
/// assignment to an element of a locus's array field.
///
/// Plain string literals, for the reason given above.
#[test]
fn the_codegen_feature_gaps_check_build_and_run() {
    let cases: &[(&str, &str, &str)] = &[
        (
            "fn dbl(n: Int) -> Int { return n * 2; }\n\
             fn pick() -> fn(Int) -> Int { return dbl; }\n\
             fn main() { println(pick()(21)); }\n",
            "call_of_call",
            "42\n",
        ),
        (
            "fn dbl(n: Int) -> Int { return n * 2; }\n\
             fn tri(n: Int) -> Int { return n * 3; }\n\
             fn main() { let fs = [dbl, tri]; let t = (dbl, 1); let c = false; println(fs[1](2), t.0(3), (if c { dbl } else { tri })(4)); }\n",
            "computed_callees",
            "6612\n",
        ),
        (
            "fn dbl(n: Int) -> Int { return n * 2; }\n\
             locus A { fn get() -> fn(Int) -> Int { return dbl; } }\n\
             fn main() { let a = A { }; println(a.get()(4)); }\n",
            "method_call_of_call",
            "8\n",
        ),
        (
            "fn size(xs: [Int; 0]) -> Int { return len(xs); }\n\
             fn main() { let a = [7; 0]; let b: [String; 0] = []; println(len(a), size([1; 0]), len(b), a); }\n",
            "zero_length_arrays",
            "000[]\n",
        ),
        (
            "interface Source { fn text() -> StringView; }\n\
             locus Holder { params { b: std::bytes::BytesBuilder = std::bytes::BytesBuilder { }; } fn put(s: String) { self.b.append_str(s); } fn text() -> StringView { return self.b.text_view(); } }\n\
             fn show(s: Source) { println(s.text()); }\n\
             fn view_of(b: std::bytes::BytesBuilder) -> StringView { return b.text_view(); }\n\
             fn main() { let h = Holder { }; h.put(\"abc\"); show(h); let b = std::bytes::BytesBuilder { }; b.append_str(\"xyz\"); let f: fn(std::bytes::BytesBuilder) -> StringView = view_of; println(f(b)); }\n",
            "view_through_dispatch",
            "abc\nxyz\n",
        ),
        (
            "interface Named { fn name() -> String; }\n\
             locus Dog { fn name() -> String { return \"rex\"; } }\n\
             locus Counter { params { n: Int = 7; } }\n\
             fn id<T>(x: T) -> T { return x; }\n\
             fn show(n: Named) { let m = id(n); println(m.name()); }\n\
             fn main() { let c = id(Counter { n: 3 }); println(c.n); show(Dog { }); }\n",
            "generic_at_a_locus_and_an_interface",
            "3\nrex\n",
        ),
        (
            "locus L { params { xs: [Int; 3] = [1, 2, 3]; } fn bump() { self.xs[1] += 5; self.xs[2] *= 3; } }\n\
             fn main() { let l = L { }; l.bump(); println(l.xs[0], l.xs[1], l.xs[2]); }\n",
            "self_element_compound_assign",
            "179\n",
        ),
    ];
    for (src, tag, want) in cases {
        let out = build_and_run_probe(src, &format!("gap_{tag}")).unwrap_or_else(|e| panic!("{tag}: {e}\n{src}"));
        assert_eq!(out, *want, "{tag}: what it computed\n{src}");
    }
}

/// GH #1942, the half refused: a construct lowering cannot compile yet,
/// which the check accepted, is refused by the check, at the construct,
/// in the program's terms and with a way forward; the build is never
/// reached. One program per refusal site.
///
/// Plain string literals, for the reason given above.
#[test]
fn the_codegen_feature_gaps_are_refused_by_the_check_not_the_build() {
    assert_refused_by_the_check(
        &[
            (
                "fn id<T>(x: T) -> T { return x; }\n\
                 fn main() { let a = id([1, 2]); println(a[1]); }\n",
                "id",
                "generic fn `id`: this call makes `T` `[Int; 2]`, an array, and hale can't compile a generic fn specialized at one yet",
            ),
            (
                "fn id<T>(x: T) -> T { return x; }\n\
                 fn main() { let t = id((1, \"a\")); println(t.0); }\n",
                "id",
                "generic fn `id`: this call makes `T` `(Int, String)`, a tuple",
            ),
            (
                "fn id<T>(x: T) -> T { return x; }\n\
                 fn dbl(n: Int) -> Int { return n * 2; }\n\
                 fn main() { let f = id(dbl); println(f(3)); }\n",
                "id",
                "generic fn `id`: this call makes `T` `fn(Int) -> Int`, a fn type",
            ),
            (
                "locus Util { params { n: Int = 0; } fn twice<T>(x: T) -> T { return x; } }\n\
                 fn main() { let u = Util { }; println(u.n); }\n",
                "twice",
                "locus `Util` method `twice` is generic (`<T>`), and hale can't compile a generic locus method yet",
            ),
            (
                "type W { xs: [Int]; }\n\
                 fn main() { println(\"x\"); }\n",
                "[Int]",
                "`[Int]` has no length, and hale can't compile an unsized array yet",
            ),
            (
                "fn total(xs: [Int]) -> Int { return 0; }\n\
                 fn main() { println(\"x\"); }\n",
                "[Int]",
                "`[Int]` has no length",
            ),
            (
                "const N: Int = 3;\n\
                 type W { xs: [Int; N]; }\n\
                 fn main() { println(\"x\"); }\n",
                "N",
                "`[Int; …]`: an array's length is an integer literal",
            ),
            (
                "fn main() { let t = ((1, 2), 3); match t { ((1, 2), 3) -> { println(\"a\"); }, _ -> { println(\"b\"); } } }\n",
                "(1, 2)",
                "a tuple pattern takes a binding, `_` or a literal for each of its parts",
            ),
            (
                "type Light = enum { Red, Green };\n\
                 fn main() { let t = (Light::Red, 3); match t { (Light::Red, 3) -> { println(\"a\"); }, _ -> { println(\"b\"); } } }\n",
                "Light::Red",
                "a tuple pattern takes a binding, `_` or a literal for each of its parts",
            ),
            (
                "fn main() { let a = [1, 2, 3, 4]; let b = a[1..3]; println(b); }\n",
                "a[1..3]",
                "`a[lo..hi]`: a range index slices a `String`, and hale can't compile a slice of a `[Int; 4]` yet",
            ),
            (
                // GH #1995: the open forms close at parse, so they meet
                // the same refusal
                "fn main() { let a = [1, 2, 3, 4]; let b = a[1..]; println(b); }\n",
                "a[1..]",
                "`a[lo..hi]`: a range index slices a `String`, and hale can't compile a slice of a `[Int; 4]` yet",
            ),
            (
                "fn main() { let s = \"abc\"; println(s[\"a\"..]); }\n",
                "\"a\"",
                "a slice's bounds are `Int` byte offsets, and this one is a `String`",
            ),
            (
                "fn main() { let s = \"abc\"; println(s[..1.5]); }\n",
                "1.5",
                "a slice's bounds are `Int` byte offsets, and this one is a `Float`",
            ),
            (
                "fn main() { let t = (1, 2); println(len(t)); }\n",
                "len(t)",
                "`len` does not apply to a value of type `(Int, Int)`",
            ),
            (
                "fn main() { println(Int(true)); }\n",
                "true",
                "`Int(…)` takes an `Int` or a `Float`, and `Bool` is neither",
            ),
            (
                "fn main() { println(Int(\"3\")); }\n",
                "\"3\"",
                "`Int(…)` takes an `Int` or a `Float`, and `String` is neither: a `String` is parsed, not cast",
            ),
            (
                "fn main() { println(Float(3s)); }\n",
                "3s",
                "`Float(…)` takes an `Int` or a `Float`, and `Duration` is neither",
            ),
            (
                "fn main() { let a = [1, 2, 3]; println(sum(a)); }\n",
                "sum(a)",
                "`sum(…)` is a closure assertion's accumulator",
            ),
            (
                "fn main() { println(count()); }\n",
                "count()",
                "`count(…)` is a closure assertion's accumulator",
            ),
            (
                "locus T {\n\
                 params { a: Int = 0; b: Int = 0; }\n\
                 closure band { sum(self.a + self.b) ~~ 0 within 100; epoch birth; }\n\
                 }\n\
                 fn main() { T { }; }\n",
                "self.a + self.b",
                "`sum(…)` accumulates one field of the locus",
            ),
            (
                "locus T {\n\
                 params { a: Int = 1; }\n\
                 closure band { prod(self.a) ~~ 1 within 100; epoch birth; }\n\
                 }\n\
                 fn main() { T { }; }\n",
                "prod(self.a)",
                "hale can't compile the `prod(…)` accumulator yet",
            ),
            (
                "locus T {\n\
                 params { a: Int = 1; }\n\
                 closure band { mean(self.a) ~~ 1.0 within 100; epoch birth; }\n\
                 }\n\
                 fn main() { T { }; }\n",
                "100",
                "closure `band`: the band is a `Float` (the other side is one), and its tolerance is an `Int`",
            ),
            (
                "@form(vec)\n\
                 locus Flags { capacity { heap xs of Bool; } }\n\
                 fn main() { let f = Flags { }; f.push(true); f.sort(); }\n",
                "f.sort",
                "`f.sort()`: `Flags` holds `Bool` cells, which have no default ordering",
            ),
            (
                "type R { k: Float; v: Int; }\n\
                 @form(lru_cache, cap = 3)\n\
                 locus M { capacity { pool rows of R indexed_by k; } }\n\
                 fn main() { let m = M { }; m.put(R { k: 1.5, v: 2 }); }\n",
                "k",
                "@form(lru_cache) key `R.k` is a `Float`",
            ),
            (
                "fn main() { println(\"x\"); }\n\
                 fn take(xs: [Int; 0]) -> Int { return len(xs); }\n\
                 fn go() -> Int { return take([]); }\n",
                "[]",
                "an empty array literal `[]` names no element type",
            ),
            (
                // GH #1995 (G12): a String is no sequence; the build said
                // "for-loop iterator must be an array"
                "fn main() { let s = \"abc\"; for c in s { println(c); } }\n",
                "s",
                "`for` over a `String`: a string is not a sequence. Iterate `std::str::split/lines/words`, or a `bytes_view` by index",
            ),
            (
                // the build said "indexing a non-array value"
                "fn main() { let s = \"abc\"; let i = 1; println(s[i]); }\n",
                "s[i]",
                "`s[i]`: a `String` has no element to index",
            ),
            (
                // GH #1995 S2: a text source is a `for` source, not a value
                "fn main() { let xs = std::str::split(\"a,b\", \",\"); }\n",
                "std::str::split(\"a,b\", \",\")",
                "`std::str::split` is a `for` source and a chain's source, not a value",
            ),
            (
                "fn main() { for w in std::str::words(\"a\", \"b\") { println(w); } }\n",
                "std::str::words(\"a\", \"b\")",
                "`std::str::words(s)` takes 1 argument, got 2",
            ),
            (
                // a chain over a source of the wrong arity is refused as
                // the loop is, its extra argument never dropped (review of
                // #2060: the scan took the source by name alone)
                "fn more() -> String { return \"x\"; }\nfn main() { println(std::str::words(\"a b\", more()).filter(len(it) > 0).count()); }\n",
                "std::str::words(\"a b\", more())",
                "`std::str::words(s)` takes 1 argument, got 2",
            ),
            (
                "fn main() { println(std::str::split(\"a,b\").filter(len(it) > 0).count()); }\n",
                "std::str::split(\"a,b\")",
                "`std::str::split(s, sep)` takes 2 arguments, got 1",
            ),
        ],
        "codegen_gap",
    );
    // the neighbours that lower, so each rule is as wide as the refusal
    assert_built("fn main() { let s = \"abcd\"; println(s[1..3]); }\n", "hale_cb_gap_string_slice");
    assert_built(
        "fn main() { let s = \"abcd\"; println(s[1..], s[..2], s[..=2], s[..]); }\n",
        "hale_cb_gap_string_open_slice",
    );
    assert_built(
        "fn main() { let s = \"a,b\\nc d\"; let v = std::str::bytes_view(s); for i in 0..v.n { println(std::str::byte_at(v, i)); }\n\
         for p in std::str::split(s, \",\") { println(p); } for l in std::str::lines(s) { println(l); }\n\
         for w in std::str::words(s) { println(w); } }\n",
        "hale_cb_gap_string_sources",
    );
    // GH #1995 S2: a source starts a chain, the same scan; a stage-less
    // terminal, an element-valued one under `or`, and one under `!`
    assert_built(
        "fn main() { let s = \"a,bb\\nccc d\"; println(std::str::split(s, \",\").filter(len(it) > 1).count(), std::str::lines(s).count());\n\
         println(std::str::words(s).max(len(it)) or \"\", !std::str::words(s).any(it == \"zz\")); }\n",
        "hale_cb_gap_string_chain_sources",
    );
    assert_built("fn main() { let a = [1, 2]; println(len(a), Int(2.5), Float(2)); }\n", "hale_cb_gap_casts");
    assert_built(
        "@form(vec)\n\
         locus Nums { capacity { heap xs of Int; } }\n\
         fn main() { let n = Nums { }; n.push(2); n.push(1); n.sort(); println(n.len()); }\n",
        "hale_cb_gap_vec_sort_int",
    );
    assert_built(
        "locus T {\n\
         params { a: Int = 1; }\n\
         closure band { sum(self.a) ~~ 1 within 100; epoch birth; }\n\
         }\n\
         fn main() { T { }; }\n",
        "hale_cb_gap_sum_of_a_field",
    );
}

/// The parity gate's generics family (GH #1963, #1965, #1966, #1974,
/// #1975, #1976), the half compiled: `or` over a generic fallible fn, a
/// generic fn at a stdlib record's field, at an interface-typed field,
/// and at an interface whose value is the locus behind it (a `release`), a
/// bounded intrinsic over a generic fn's result, a specialization first
/// reached inside a method's `return` of a record, and a bare `0`
/// substituted for a Duration. Each checks, builds and runs. (The seed-boundary half, GH #1964, is
/// `tests/hale/generics_parity_test.hl`, a two-seed program.)
///
/// Plain string literals, for the reason given above.
#[test]
fn the_generics_divergences_check_build_and_run() {
    let cases: &[(&str, &str, &str)] = &[
        (
            "fn parse<T>(s: T, ok: Bool) -> Int fallible(String) { if !ok { fail \"no\"; } return 42; }\n\
             fn main() { let a = parse(\"42\", true) or 0; let b = parse(1.5, false) or 9; println(a, b); }\n",
            "or_generic_fallible",
            "429\n",
        ),
        (
            "fn id<T>(x: T) -> T { return x; }\n\
             fn main() { let out = std::process::run(\"true\") or raise; println(len(id(out.stderr))); }\n",
            "generic_at_a_stdlib_field",
            "0\n",
        ),
        (
            "interface Router { fn health() -> Int; }\n\
             locus V1 { fn health() -> Int { return 7; } }\n\
             locus App { params { r: Router = V1 { }; } fn probe() -> Int { return id(self.r).health(); } }\n\
             fn id<T>(x: T) -> T { return x; }\n\
             fn main() { let a = App { }; println(a.probe()); }\n",
            "generic_at_an_interface_field",
            "7\n",
        ),
        (
            "interface Job { fn w() -> Int; }\n\
             locus Big { params { v: Int = 2; ran: Int = 0; } fn w() -> Int { return self.v * self.ran; } run() { self.ran = 1; } }\n\
             locus Pool { params { n: Int = 0; } accept(c: Job) { } release(c: Job) { self.n = self.n + id(c).w(); } run() { Big { v: 3 }; Big { v: 4 }; } }\n\
             fn id<T>(x: T) -> T { return x; }\n\
             fn main() { let p = Pool { }; println(p.n); }\n",
            "generic_at_an_interface_in_a_release",
            "7\n",
        ),
        (
            "type R { xs: bounded[Int; 4]; }\n\
             fn id<T>(x: T) -> T { return x; }\n\
             fn main() { let r = R { }; r.xs.push(5) or discard; println(id(r).xs.count(), id(r).xs.at(0) or 0); }\n",
            "bounded_over_a_generic_result",
            "15\n",
        ),
        (
            // a specialization first reached inside a method's `return`
            // of a record allocates through its own caller arena, not
            // the method's return redirection (the parity sweep's crash)
            "type Box<T> { v: T; }\n\
             type Out { n: Int; }\n\
             fn mk<T>(x: T) -> Box<T> { return Box { v: x }; }\n\
             locus C { params { hits: Int = 4; } fn get() -> Out { return Out { n: mk(self.hits).v }; } }\n\
             fn main() { let c = C { }; println(c.get().n); }\n",
            "specialized_inside_a_methods_return",
            "4\n",
        ),
        (
            // a bare `0` is a quantity's zero, as the check admits it
            "fn main() { let d = 1day / 4 or 0; println(d == 6h); }\n",
            "zero_substitute_for_a_duration",
            "true\n",
        ),
    ];
    for (src, tag, want) in cases {
        let out = build_and_run_probe(src, &format!("generics_{tag}")).unwrap_or_else(|e| panic!("{tag}: {e}\n{src}"));
        assert_eq!(out, *want, "{tag}: what it computed\n{src}");
    }
}

/// The parity gate's generics family, the half refused: a generic call's
/// argument the check gives no type (GH #1963), a template literal no
/// declared type supplies arguments to (GH #1965), an `or` on no call and
/// a substitute of another type (GH #1966), a generic fn named as a
/// value (GH #1976), and a generic `type` at a locus (the parity sweep).
/// Each is refused by the check at the construct; the build is never
/// reached.
///
/// Plain string literals, for the reason given above.
#[test]
fn the_generics_divergences_are_refused_by_the_check_not_the_build() {
    assert_refused_by_the_check(
        &[
            (
                "locus Host { capacity { heap registry of Int; } birth { let c = id(self.registry).acquire(); } }\n\
                 fn id<T>(x: T) -> T { return x; }\n\
                 fn main() { }\n",
                "self.registry",
                "`self.registry` is a capacity slot, not a value",
            ),
            (
                "fn id<T>(x: T) -> T { return x; }\n\
                 fn main() { id(println(\"x\")); }\n",
                "println(\"x\")",
                "generic fn `id` takes `T` from this argument, and hale can't name the type of this call's result",
            ),
            (
                "fn id<T>(x: T) -> T { return x; }\n\
                 fn main() { id(time::sleep(5ms)); }\n",
                "time::sleep(5ms)",
                // the unprefixed spelling is `std::time::sleep`, which gives
                // no value (GH #2111)
                "an argument to generic fn `id` needs a value",
            ),
            (
                "type Box<T> { v: T; }\n\
                 fn main() { let x = Box { v: 3 }.v; println(x); }\n",
                "Box { v: 3 }",
                "`Box` is a generic type: a literal spelled with the template name takes its type arguments",
            ),
            (
                "type Box<T> { v: T; }\n\
                 fn id<T>(x: T) -> T { return x; }\n\
                 fn main() { let b = id(Box { v: 3 }); }\n",
                "Box { v: 3 }",
                "`Box` is a generic type",
            ),
            (
                "type Box<T> { v: Bool; }\n\
                 fn main() { while Box { v: false }.v { } }\n",
                "Box { v: false }",
                "`Box` is a generic type",
            ),
            (
                "locus H { capacity { heap r of Int; } birth { let x = self.r or 0; } }\n\
                 fn main() { H { }; }\n",
                "self.r",
                "`or` handles the failure of the call it follows, and this is a field read",
            ),
            (
                "fn main() { let out = std::process::run(\"true\") or false; }\n",
                "std::process::run(\"true\") or false",
                "`or <substitute>`: fallback type `Bool` does not match success type",
            ),
            (
                "fn get<T>(x: T) -> T { return x; }\n\
                 fn main() { let g = get; println(g(1)); }\n",
                "get",
                "`get` is a generic fn, and a generic fn has no single type to be a value",
            ),
            (
                "locus L { params { n: Int = 1; } }\n\
                 type Box<T> { v: T; }\n\
                 fn main() { let b: Box<L> = Box { v: L { } }; }\n",
                "L",
                "`Box<L>` would make `type Box` hold the locus `L`",
            ),
            (
                // a generic locus's instantiation is a locus too: the build
                // failed on `Box_Cache_Int_String` with no location
                "locus Cache<K, V> { params { cap: Int = 1; } }\n\
                 type Box<T> { value: T; }\n\
                 fn main() { let b: Box<Cache<Int, String>> = Box { value: Cache { cap: 2 } }; }\n",
                "Cache<Int, String>",
                "`Box<Cache<Int, String>>` would make `type Box` hold the locus `Cache<Int, String>`",
            ),
            (
                "locus L { params { n: Int = 1; } }\n\
                 type Box<T> { v: T; }\n\
                 fn bx<T>(x: T) -> Box<T> { return Box { v: x }; }\n\
                 fn main() { let a = bx(L { }).v; }\n",
                "bx",
                "generic fn `bx`: this call makes `T` the locus `L`, and its signature's `Box<T>` would be a `type` holding it",
            ),
        ],
        "generics_gap",
    );
    // the neighbours that lower, so each rule is as wide as the refusal
    assert_built(
        "type Box<T> { v: T; }\n\
         fn tail() -> Box<Int> { Box { v: 4 } }\n\
         fn main() { let b: Box<Int> = Box { v: 3 }; println(b.v + tail().v); }\n",
        "hale_cb_generics_declared_literal",
    );
    assert_built(
        "fn id<T>(x: T) -> T { return x; }\n\
         fn main() { std::time::sleep(1ms); let n = id(3); println(n); }\n",
        "hale_cb_generics_typed_argument",
    );
}

/// A `bounded[T; N]` whose element is a type parameter: the monomorph's
/// synthesis substituted `T` in an array's element but passed a
/// `bounded`'s through, so a generic `type`'s field failed the build
/// ("generic-type dependency cycle or unresolvable dep among synthesized
/// monomorphs: Page_Int") and a generic locus's param did too ("unknown
/// type name `T` in signature"), after a clean check. A literal spelled
/// with a template's name as an element of such a list takes the
/// element's arguments, as an array's element does.
#[test]
fn a_bounded_of_a_type_parameter_checks_builds_and_runs() {
    let cases: &[(&str, &str, &str)] = &[
        (
            "type Page<T> { items: bounded[T; 50]; }\n\
             fn main() { let p: Page<Int> = Page { }; p.items.push(3) or raise; p.items.push(4) or raise; \
             let q: Page<String> = Page { items: [\"a\", \"b\", \"c\"] }; \
             println(p.items.count(), \" \", p.items.at(1) or 0, \" \", q.items.count(), q.items.at(2) or \"\"); }\n",
            "record_field",
            "2 4 3c\n",
        ),
        (
            "locus Ring<T> { params { items: bounded[T; 8]; } run() { self.items.push(5) or discard; println(self.items.count(), \" \", self.items.at(0) or 0); } }\n\
             fn main() { let r: Ring<Int> = Ring { }; }\n",
            "locus_param",
            "1 5\n",
        ),
        (
            "type Row<T> { v: T; }\n\
             type Page<T> { rows: bounded[Row<T>; 4]; }\n\
             fn main() { let p: Page<Int> = Page { rows: [Row { v: 7 }] }; for r in p.rows { println(r.v); } }\n",
            "nested_instantiation",
            "7\n",
        ),
        (
            // a literal spelled with the template's name in an array literal
            // at a `bounded` site takes the element's arguments, as it does
            // at an array site (the check refused it, naming `Row` and
            // `Row_Int`)
            "type Row<T> { v: T; }\n\
             type Page { rows: bounded[Row<Int>; 4]; }\n\
             fn total(rs: bounded[Row<Int>; 4]) -> Int { let mut n = 0; for r in rs { n = n + r.v; } return n; }\n\
             fn main() { let p: Page = Page { rows: [Row { v: 7 }] }; let a: bounded[Row<Int>; 4] = [Row { v: 1 }, Row { v: 2 }]; \
             println(total(p.rows), \" \", total(a), \" \", total([Row { v: 5 }])); }\n",
            "template_literal_elements",
            "7 3 5\n",
        ),
    ];
    for (src, tag, want) in cases {
        let out = build_and_run_probe(src, &format!("bounded_param_{tag}")).unwrap_or_else(|e| panic!("{tag}: {e}\n{src}"));
        assert_eq!(out, *want, "{tag}: what it computed\n{src}");
    }
}

/// The latent gaps the parity gate's stable draw surfaced (GH #2005),
/// the half compiled: a specialization first reached inside a locus
/// literal's field, an array literal for a `bounded` parameter through a
/// fn value, `Time + Duration` and a Decimal literal in a generic body,
/// a fn type returning `()` in a signature, an anchor nested in another
/// anchor's params reading a binding of `fn main`, the success of an `or`
/// called as a fn value, and a `() fallible(E)` body whose tail is an
/// `or`. Each checks, builds and runs.
///
/// Plain string literals, for the reason given above.
#[test]
fn the_latent_parity_divergences_check_build_and_run() {
    let cases: &[(&str, &str, &str)] = &[
        (
            // the specialization's own locus birth names no parent of the
            // caller's (`Mid.self.returned`, an instruction of `make_mid`)
            "locus Quick { params { n: Int = 0; } }\n\
             locus Mid { params { quick: Quick = Quick { n: 0 }; } }\n\
             fn make_quick<T>(n: T) -> Quick { return Quick { n: n }; }\n\
             fn make_mid() -> Mid { return Mid { quick: make_quick(1) }; }\n\
             fn main() { let m = make_mid(); println(m.quick.n); }\n",
            "specialized_inside_a_locus_literal",
            "1\n",
        ),
        (
            "fn take(xs: bounded[Int; 4]) -> Int { return xs.count(); }\n\
             fn main() { let f: fn(bounded[Int; 4]) -> Int = take; println(f([1, 2]) + f([])); }\n",
            "array_literal_through_a_fn_value",
            "2\n",
        ),
        (
            "fn later<T>(t: Time, d: T) -> Time { return t + d; }\n\
             fn since<T>(a: T, b: T) -> Duration { return a - b; }\n\
             fn main() { println(later(Time(1ns), 5s) == Time(1ns) + 5s, since(Time(9ns), Time(4ns))); }\n",
            "time_and_duration_in_a_generic_body",
            "true5ns\n",
        ),
        (
            "fn half<T>(x: T) -> T { return x / 2d; }\n\
             fn main() { let w: Decimal<18> = 0.000000000000000004d; let c: Decimal<2> = 1.50d; println(half(w), \" \", half(c)); }\n",
            "decimal_literal_in_a_generic_body",
            "0.000000000000000002 0.75\n",
        ),
        (
            "type Row { n: Int = 1; }\n\
             fn show(r: Row) { println(r.n); }\n\
             fn apply(g: fn(Row) -> (), r: Row) { g(r); }\n\
             fn main() { apply(show, Row { n: 4 }); }\n",
            "fn_type_returning_unit",
            "4\n",
        ),
        (
            // the inner anchor's init is lowered inside the outer one's: `s`
            // is captured into each in turn
            "interface Part { fn tag() -> String; }\n\
             locus Ear { params { tag: String = \"?\"; } birth() { println(self.tag); } }\n\
             locus Leaf { params { x: Int = 0; } fn tag() -> String { return \"leaf\"; } }\n\
             locus Hold { params { e: Ear = Ear { }; sub: Part = Leaf { }; } }\n\
             main locus App {\n\
             params { h: Hold = Hold { }; }\n\
             placement { h: pinned(core = 0); }\n\
             fn tag() -> String { return \"app\"; }\n\
             }\n\
             fn main() { let s = \"inner\"; App { h: Hold { e: Ear { tag: \"outer\" }, sub: App { h: Hold { e: Ear { tag: s } } } } }; }\n",
            "binding_read_in_an_init_of_an_init",
            "outer\ninner\n",
        ),
        (
            // the callee is the success of an `or`
            "fn dbl(n: Int) -> Int { return n * 2; }\n\
             const NEVER: Bool = false;\n\
             fn pick(big: Bool) -> fn(Int) -> Int fallible(String) { if NEVER { fail \"never\"; } return dbl; }\n\
             fn main() { println((pick(true) or raise)(4)); (pick(false) or raise)(1); }\n",
            "or_success_called",
            "8\n",
        ),
        (
            // a `() fallible(E)` body ending in an `or` with no `;`
            "const NEVER: Bool = false;\n\
             fn touch() -> () fallible(String) { if NEVER { fail \"never\"; } println(\"touched\"); }\n\
             fn fwd() -> () fallible(String) { touch() or fail err }\n\
             fn main() { fwd() or raise; }\n",
            "unit_or_as_the_tail",
            "touched\n",
        ),
        (
            // a match arm's binding in a generic body's specialization is
            // of its variant's value type (GH #2016): until then it was
            // unnamed, and the call that passes it was refused
            "type Link = enum { End, Next(Chain) };\n\
             type Chain { next: Link = Link::End; v: Int = 3; }\n\
             fn id<U>(u: U) -> U { return u; }\n\
             fn get<T>(c: T) -> Int { match c.next { Link::Next(n) -> { return id(n).v; }, _ -> { }, } return 0; }\n\
             fn main() { println(get(Chain { next: Link::Next(Chain { v: 5 }) })); }\n",
            "match_binding_into_a_generic_call",
            "5\n",
        ),
    ];
    for (src, tag, want) in cases {
        let out = build_and_run_probe(src, &format!("latent_{tag}")).unwrap_or_else(|e| panic!("{tag}: {e}\n{src}"));
        assert_eq!(out, *want, "{tag}: what it computed\n{src}");
    }
}

/// The latent gaps the parity gate's stable draw surfaced (GH #2005),
/// the half refused: a call that leaves out a generic fn's defaulted
/// parameter (in another fn's default too, whose walk drops what it
/// finds), a method returning nothing handed to a
/// generic fn in a specialization only, a generic `type` at a generic locus, a return a specialization does not type, a value of
/// one interface passed where another is expected (read from an array
/// element, a `let` or a stdlib interface's parameter, all of which the
/// check typed as unknown), a locus assigned to an interface place, and
/// an argument to a parameter typed by a builtin error type.
/// Each is refused by the check at the construct; the build is never
/// reached.
///
/// Plain string literals, for the reason given above.
#[test]
fn the_latent_parity_divergences_are_refused_by_the_check_not_the_build() {
    assert_refused_by_the_check(
        &[
            (
                "fn read<T>(n: T = 42) -> T { return n; }\n\
                 fn nested(n: Int = read()) -> Int { return n; }\n\
                 fn main() { println(nested()); }\n",
                "read",
                "generic fn `read` takes 1 argument, got 0: hale can't compile a call that leaves out a generic fn's defaulted parameter yet",
            ),
            (
                "fn read<T>(n: T = 42) -> T { return n; }\n\
                 fn main() { println(read()); }\n",
                "read",
                "generic fn `read` takes 1 argument, got 0: hale can't compile",
            ),
            (
                "locus Cache<K, V> { params { cap: Int = 1; } }\n\
                 type Box<T> { v: T; }\n\
                 fn bx<T>(x: T) -> Box<T> { return Box { v: x }; }\n\
                 fn main() { let cs: [Cache<Int, String>; 2] = [Cache { cap: 2 }, Cache { cap: 3 }]; println(bx(cs[0]).v.cap); }\n",
                "bx",
                "generic fn `bx`: this call makes `T` the locus `Cache<Int, String>`",
            ),
            (
                "fn scale<T>(x: T) -> T { return x * 1.5; }\n\
                 fn main() { let s = scale(8); println(s); }\n",
                "x * 1.5",
                "return: expected `Int`, got `Float`, where a call makes `T` = `Int`",
            ),
            (
                // only the specialization at `Beta` calls a method that
                // returns nothing
                "locus Beta { fn go() { println(\"go\"); } }\n\
                 fn id<T>(x: T) -> T { return x; }\n\
                 locus Supervisor<T> { params { child: T; } run() { id(self.child.go()); } }\n\
                 fn main() { let b: Supervisor<Beta> = Supervisor { child: Beta { } }; }\n",
                "self.child.go()",
                "an argument to generic fn `id` needs a value, and this expression produces none (its type is `()`, where a call makes `T` = `Beta`)",
            ),
            (
                "interface Greeter { fn greet() -> String; }\n\
                 interface Other { fn greet() -> String; }\n\
                 locus Hi { fn greet() -> String { return \"hi\"; } }\n\
                 fn via(x: Other) -> String { return x.greet(); }\n\
                 fn main() { let gs: [Greeter; 2] = [Hi { }, Hi { }]; println(via(gs[0])); }\n",
                "gs[0]",
                "a value of interface `Greeter` where interface `Other` is expected",
            ),
            (
                "interface Greeter { fn greet() -> String; }\n\
                 interface Other { fn greet() -> String; }\n\
                 locus Hi { fn greet() -> String { return \"hi\"; } }\n\
                 fn via(x: Other) -> String { return x.greet(); }\n\
                 fn main() { let g: Greeter = Hi { }; println(via(g)); }\n",
                "g",
                "a value of interface `Greeter` where interface `Other` is expected",
            ),
            (
                "interface Other { fn handle(req: std::http::Request) -> std::http::Response; }\n\
                 fn via(x: Other, req: std::http::Request) -> Int { return x.handle(req).status; }\n\
                 fn poke(h: std::http::Handler) -> Int { return via(h, std::http::Request { method: \"GET\", path: \"/\", version: \"\", headers: \"\", body: \"\" }); }\n\
                 fn main() { }\n",
                "h",
                "a value of interface `std::http::Handler` where interface `Other` is expected",
            ),
            (
                // a signature naming a builtin error type resolved it to
                // unknown; an `or` hands the handler a `String` error
                "fn default_port(e: ParseError) -> Int { return 8080; }\n\
                 const NEVER: Bool = false;\n\
                 fn try_it(n: Int) -> Int fallible(String) { if NEVER { fail \"never\"; } return n; }\n\
                 fn main() { println(try_it(1) or default_port(err)); }\n",
                "default_port",
                "argument 0 type mismatch: expected `ParseError`, got `String`",
            ),
            (
                "interface Greeter { fn greet() -> String; }\n\
                 locus Hi { fn greet() -> String { return \"hi\"; } }\n\
                 locus Hey { fn greet() -> String { return \"hey\"; } }\n\
                 fn main() { let mut g: Greeter = Hi { }; g = Hey { }; println(g.greet()); }\n",
                "Hey { }",
                "assignment: target type `Greeter` not assignable from `Hey`: hale can't assign a locus to a place of an interface yet",
            ),
        ],
        "latent_gap",
    );
    // the neighbours that lower, so each rule is as wide as the refusal
    assert_built(
        "fn read<T>(n: T = 42) -> T { return n; }\n\
         fn nested(n: Int = read(3)) -> Int { return n; }\n\
         fn main() { println(nested()); }\n",
        "hale_cb_latent_generic_default_passed",
    );
    assert_built(
        "type Chain { v: Int = 3; }\n\
         fn depth<T>(c: T, k: Int) -> Int { if k == 0 { return c.v; } return depth(c, k - 1); }\n\
         fn main() { println(depth(Chain { v: 5 }, 3)); }\n",
        "hale_cb_latent_generic_recursion",
    );
    assert_built(
        "fn scale<T>(x: T) -> T { return x * 1.5; }\n\
         fn main() { println(scale(2.0)); }\n",
        "hale_cb_latent_generic_return_at_float",
    );
    assert_built(
        "locus Cache<K, V> { params { cap: Int = 1; } }\n\
         fn id<T>(x: T) -> T { return x; }\n\
         fn main() { let c: Cache<Int, String> = Cache { cap: 2 }; println(id(c).cap); }\n",
        "hale_cb_latent_generic_locus_through_a_generic_fn",
    );
    assert_built(
        "interface Greeter { fn greet() -> String; }\n\
         locus Hi { fn greet() -> String { return \"hi\"; } }\n\
         locus Hey { fn greet() -> String { return \"hey\"; } }\n\
         fn same(x: Greeter) -> String { return x.greet(); }\n\
         fn pick(gs: [Greeter; 2]) -> String { return same(gs[1]); }\n\
         fn id<T>(x: T) -> T { return x; }\n\
         fn main() { let gs: [Greeter; 2] = [Hi { }, Hey { }]; let t: (Greeter, Int) = (Hey { }, 1); let g: Greeter = Hi { }; \
         println(pick(gs), same(t.0), same(id(g))); for x in gs { println(x.greet()); } }\n",
        "hale_cb_latent_interface_value_as_its_own_interface",
    );
    assert_built(
        "fn poke(h: std::http::Handler) -> Int { return h.handle(std::http::Request { method: \"GET\", path: \"/\", version: \"\", headers: \"\", body: \"\" }).status; }\n\
         locus C { fn handle(req: std::http::Request) -> std::http::Response { return std::http::Response { status: 201, body: \"\" }; } }\n\
         fn main() { println(poke(C { })); }\n",
        "hale_cb_latent_stdlib_interface_param",
    );
}

/// GH #1942: the codegen feature gaps a declaration's foreign or bus
/// boundary reaches. An `@ffi` parameter with a default or of an enum
/// type, a bus payload with a field the wire format has no form for, a
/// cross-pool child whose params the spawn cannot marshal or which keeps
/// work the far side would schedule, an enum in a native `shm_ring`, and
/// a `Drain<T>` handler on a `layout:` ring: each checked clean and the
/// build refused it (some with no place at all).
///
/// Plain string literals, for the reason given above.
#[test]
fn the_codegen_feature_gaps_at_a_boundary_are_refused_by_the_check() {
    let xpool = |ship: &str| {
        format!(
            "{ship}\n\
             locus Driver {{ run() {{ Ship {{ }}; }} }}\n\
             main locus World {{\n\
             params {{ driver: Driver = Driver {{ }}; }}\n\
             placement {{ driver: cooperative(pool = workers); }}\n\
             accept(s: Ship) {{ }}\n\
             run() {{ }}\n\
             }}\n\
             fn main() {{ World {{ }}; }}\n"
        )
    };
    let xpool_tuple = xpool("locus Ship { params { t: (Int, Int) = (1, 2); } }");
    let xpool_run = xpool("locus Ship { params { n: Int = 0; } run() { println(self.n); } }");
    let layout_drain = "topic Recs { payload: BytesView; }\n\
         ring_layout ForeignRing {\n\
         magic 0x52494E47464D5431;\n\
         version 1 at 8 : u32;\n\
         buffer_size at 12 : u32;\n\
         data_at 128;\n\
         cursor published { at 64; repr atomic_u64; load acquire; unit bytes; }\n\
         framing byte_records { len_prefix u32; align 8; pad_sentinel 0xFFFFFFFF; }\n\
         overflow lap_detect;\n\
         }\n\
         locus Reader { params { n: Int = 0; } bus { subscribe Recs as on_rec; } fn on_rec(v: Drain<BytesView>) { self.n = self.n + 1; } }\n\
         main locus App { params { r: Reader = Reader { }; } bindings { Recs: shm_ring(\"/hale.cb.gap.recs\", on_overflow: drop, layout: ForeignRing); } }\n\
         fn main() { App { }; }\n";
    assert_refused_by_the_check(
        &[
            (
                "@ffi(\"c\") fn ext_add(a: Int, b: Int = 1) -> Int;\n\
                 fn main() { println(ext_add(1, 2)); }\n",
                "1",
                "`@ffi` fn `ext_add`: parameter `b` has a default, and a C function has a fixed arity",
            ),
            (
                "type Color = enum { Red, Green };\n\
                 @ffi(\"c\") fn ext_c(c: Color) -> Int;\n\
                 fn main() { println(ext_c(Color::Red)); }\n",
                "Color",
                "`@ffi` fn `ext_c` parameter `c` has type Color — `Color` is an enum, which has no C layout at Stage 1",
            ),
            (
                "type Tree = enum { Leaf(Int), Fork(Tree) };\ntype M { xs: [String; 2]; t: Tree; }\n\
                 locus Rx { bus { subscribe \"m\" as on_m of type M; } fn on_m(m: M) { println(m.xs[0]); } }\n\
                 locus Tx { bus { publish \"m\" of type M; } birth() { \"m\" <- M { xs: [\"a\", \"b\"], t: Tree::Leaf(1) }; } }\n\
                 fn main() { Rx { }; Tx { }; }\n",
                "M",
                "subscribe `m`: the payload `M`, whose field `t.Fork.0` is a recursive type",
            ),
            (
                xpool_tuple.as_str(),
                "Ship { }",
                "cross-pool spawn `Ship{ }`: it is born on `World`'s thread from a marshaled copy of its params, and hale \
                 can't compile this child that way yet: its param `t` is `(Int, Int)`, a tuple",
            ),
            (
                xpool_run.as_str(),
                "Ship { }",
                "cross-pool spawn `Ship{ }`: it is born on `World`'s thread from a marshaled copy of its params, and hale \
                 can't compile this child that way yet: it keeps a non-empty `run()`",
            ),
            (
                "type Ev = enum { A(Int), B };\n\
                 topic Evs { payload: Ev; }\n\
                 locus Reader { params { n: Int = 0; } bus { subscribe Evs as on_ev; } fn on_ev(e: Ev) { self.n = self.n + 1; } }\n\
                 main locus App { params { r: Reader = Reader { }; } bindings { Evs: shm_ring(\"/hale.cb.gap.evs\", on_overflow: drop); } }\n\
                 fn main() { App { }; }\n",
                "Evs: shm_ring(\"/hale.cb.gap.evs\", on_overflow: drop);",
                "`Evs: shm_ring(...)`: topic `Evs` carries the enum `Ev`, and hale can't put an enum in a native ring yet",
            ),
            (
                layout_drain,
                "subscribe Recs as on_rec;",
                "subscribe `Recs`: the topic is bound to a `layout:` ring, which hands its subscriber one record at a time",
            ),
        ],
        "codegen_gap_boundary",
    );
    // the neighbours that lower
    assert_built(
        "type C = enum { A, B };\n\
         type M { c: C; xs: [Int; 2]; }\n\
         locus Rx { bus { subscribe \"m\" as on_m of type M; } fn on_m(m: M) { println(m.c); } }\n\
         locus Tx { bus { publish \"m\" of type M; } birth() { \"m\" <- M { c: C::A, xs: [1, 2] }; } }\n\
         fn main() { Rx { }; Tx { }; }\n",
        "hale_cb_gap_wire_enum_field",
    );
    assert_built(&xpool("locus Ship { params { n: Int = 0; } }"), "hale_cb_gap_xpool_params");
}

/// GH #2016: a match arm's binding is a local of its pattern's type, so
/// one used at another type is refused where it is used (`let t: String
/// = v` with `v` an `Int` checked and built); a match expression's arms
/// are one type, a block arm's value its tail and `()` without one (`S::B(v)
/// -> v, _ -> "s"` and `1 -> 5, _ -> {}` checked, and the build refused
/// them as mismatched or as a block with no trailing expression). The
/// neighbours, a binding used at its type, arms of one type, a block arm
/// with a tail and one that leaves, build.
///
/// Plain string literals, for the reason given above.
#[test]
fn a_match_bindings_type_and_its_arms_types_are_held_by_the_check() {
    assert_refused_by_the_check(
        &[
            (
                "type S = enum { A, B(Int) };\n\
                 fn main() { let s = S::B(4); match s { S::B(v) -> { let t: String = v; println(t); }, _ -> {} } }\n",
                "v",
                "let `t`: expected `String`, got `Int`",
            ),
            (
                "type P = enum { Pair(Int, String), Nothing };\n\
                 fn main() { let p = P::Pair(1, \"a\"); let n = match p { P::Pair(a, b) -> b, P::Nothing -> 0 }; println(n); }\n",
                "match p { P::Pair(a, b) -> b, P::Nothing -> 0 }",
                "match expression arms have mismatched types: `String` vs `Int`",
            ),
            (
                "fn main() { let t = (1, \"a\"); match t { (n, s) -> { let k: Int = s; println(k + n); }, _ -> {} } }\n",
                "s",
                "let `k`: expected `Int`, got `String`",
            ),
            (
                "type S = enum { A, B(Int) };\n\
                 fn main() { let s = S::B(4); let x = match s { S::B(v) -> v, _ -> \"s\" }; println(x); }\n",
                "match s { S::B(v) -> v, _ -> \"s\" }",
                "match expression arms have mismatched types: `Int` vs `String`",
            ),
            (
                "fn main() { let c = 1; let x = match c { 1 -> 5, _ -> {} }; println(x); }\n",
                "match c { 1 -> 5, _ -> {} }",
                "match expression arms have mismatched types: `Int` vs `()`",
            ),
            (
                "type S = enum { A, B(Int) };\n\
                 fn main() { let s = S::B(4); let S::B(v) = s else { return; }; let t: String = v; println(t); }\n",
                "v",
                "let `t`: expected `String`, got `Int`",
            ),
            (
                "type S = enum { A, B(Int) };\n\
                 fn main() { let s = S::B(4); if let S::B(v) = s { let t: String = v; println(t); } }\n",
                "v",
                "let `t`: expected `String`, got `Int`",
            ),
            (
                "fn main() { let c = 1; let x = match c { 1 -> { let k = 2; println(k); }, _ -> 5 }; println(x); }\n",
                "match c { 1 -> { let k = 2; println(k); }, _ -> 5 }",
                "match expression arms have mismatched types: `()` vs `Int`",
            ),
        ],
        "match_binding_types",
    );
    assert_built(
        "type S = enum { A, B(Int) };\n\
         fn main() { let s = S::B(4); match s { S::B(v) -> { let t: Int = v; println(t); }, _ -> {} } }\n",
        "hale_cb_match_binding_at_its_type",
    );
    assert_built(
        "type S = enum { A, B(Int) };\n\
         fn main() { let s = S::B(4); let x = match s { S::B(v) -> f\"{v}\", _ -> \"s\" }; println(x); }\n",
        "hale_cb_match_arms_one_type",
    );
    assert_built(
        "fn pick(c: Int) -> Int { let x = match c { 1 -> 5, 2 -> { let k = c * 2; k }, _ -> { return 0; } }; return x; }\n\
         fn main() { println(pick(2)); }\n",
        "hale_cb_match_block_arms_valued_and_leaving",
    );
}

/// GH #2046: a match expression's block arm that leaves on every path
/// before its end is a diverging arm, by F.48's judgment, whatever
/// unreachable statements follow: `0 -> { return 2; println("x"); }` was
/// judged by its last statement, called a unit arm, and the match refused
/// in both the check and the build as mixing `()` and `Int` (v0.34.0; v0.33.0
/// built it). They check, build and run; a block arm whose leaving is
/// conditional is still a unit arm, refused as one.
///
/// Plain string literals, for the reason given above.
#[test]
fn a_match_arm_that_leaves_before_its_end_diverges() {
    let cases: &[(&str, &str, &str)] = &[
        (
            "fn f(n: Int) -> Int {\n\
                 return match n {\n\
                     0 -> { return 2; println(\"unreachable\"); },\n\
                     _ -> 1,\n\
                 };\n\
             }\n\
             fn main() { println(f(0)); println(f(3)); }\n",
            "arm_returns_then_dead_code",
            "2\n1\n",
        ),
        (
            "fn g(n: Int) -> Int {\n\
                 let x = match n { 0 -> { if n == 0 { return 20; } else { return 30; } println(\"x\"); }, _ -> n + 1 };\n\
                 return x;\n\
             }\n\
             fn main() { println(g(0)); println(g(4)); }\n",
            "arm_if_else_returns_then_dead_code",
            "20\n5\n",
        ),
        (
            "fn h(xs: [Int; 3]) -> Int {\n\
                 let mut t = 0;\n\
                 for x in xs { let v = match x { 2 -> { continue; t = 100; }, _ -> x * 10 }; t = t + v; }\n\
                 return t;\n\
             }\n\
             fn main() { println(h([1, 2, 3])); }\n",
            "arm_continues_then_dead_code",
            "40\n",
        ),
        (
            // a `while true` whose only `break` leaves a nested loop never
            // completes (F.48), so the arm diverges
            "fn f(n: Int) -> Int {\n\
                 let x = match n { 0 -> { while true { for i in 0..3 { break; } } }, _ -> n + 1 };\n\
                 return x;\n\
             }\n\
             fn main() { println(f(1)); }\n",
            "arm_endless_loop_with_a_nested_break",
            "2\n",
        ),
    ];
    for (src, tag, want) in cases {
        let out = build_and_run_probe(src, &format!("arm_leaves_{tag}")).unwrap_or_else(|e| panic!("{tag}: {e}\n{src}"));
        assert_eq!(out, *want, "{tag}:\n{src}");
    }
    assert_refused_by_the_check(
        &[(
            "fn f(n: Int) -> Int {\n\
                 let x = match n { 0 -> { if n > 0 { return 2; } println(\"x\"); }, _ -> 1 };\n\
                 return x;\n\
             }\n\
             fn main() { println(f(0)); }\n",
            "match n { 0 -> { if n > 0 { return 2; } println(\"x\"); }, _ -> 1 }",
            "match expression arms have mismatched types: `()` vs `Int`",
        )],
        "arm_leaves_conditionally",
    );
}

/// GH #2016: a block used as a statement ending in a call with no `;`
/// is the call statement (spec/semantics.md § "Expressions — `if` and
/// block tails"): `if c { println("x") }` and a statement match's arm
/// `P -> { println("x") }` checked, and the build refused the call as
/// having no binding. They build, with a user fn that returns nothing,
/// and a value-returning call whose value is discarded.
///
/// Plain string literals, for the reason given above.
#[test]
fn a_statement_blocks_tail_call_is_built_as_a_statement() {
    assert_built("fn main() { let c = true; if c { println(\"x\") } }\n", "hale_cb_if_tail_println");
    assert_built(
        "type P = enum { A, B };\n\
         fn main() { let p = P::A; match p { P::A -> { println(\"x\") }, P::B -> { println(\"y\"); } } }\n",
        "hale_cb_match_arm_tail_println",
    );
    assert_built(
        "fn note(s: String) { println(s); }\n\
         fn ping() -> Int { return 1; }\n\
         fn main() { let c = 2; while c > 3 { note(\"w\") } if c > 1 { note(\"a\") } else { ping(); } if c > 5 { ping() } }\n",
        "hale_cb_statement_tail_user_calls",
    );
    // a trailing `if … else …` whose arms end in calls is the block's tail
    // (a value-shaped `if`), and in a body that returns nothing it is the
    // statement it reads as; so is an `if let`, and a match arm's block
    assert_built(
        "fn main() { let c = true; if c { println(\"a\") } else { println(\"b\") } }\n",
        "hale_cb_trailing_if_else_tail_calls",
    );
    assert_built(
        "type S = enum { A, B(Int) };\n\
         fn main() { let s = S::B(1); if let S::B(v) = s { println(v) } else { println(\"none\") } }\n",
        "hale_cb_trailing_if_let_tail_calls",
    );
    assert_built(
        "type S = enum { A, B(Int) };\n\
         fn show(s: S) { match s { S::B(v) -> { if v > 0 { println(v) } else { println(\"neg\") } }, _ -> { println(\"a\") } } }\n\
         fn main() { show(S::B(1)); }\n",
        "hale_cb_nested_statement_tails",
    );
}

/// GH #1818: an `http::Rest` held below the main locus mounts the main
/// locus's hub, passed down to a `ws::Hub` param with no default. Before
/// it, the check refused every held mount; now it refuses the ones the
/// build could not wire (a param the main locus passes no hub of its own,
/// and a hub the holder builds itself), and the neighbour, the main
/// locus's hub passed down, builds.
#[test]
fn a_held_rest_mounts_the_hub_main_passes_down_and_nothing_else() {
    let program = |hub_param: &str, pass: &str| {
        format!(
            "role operator;
type Fill {{ qty: Int; }}
topic Fills {{ payload: Fill; subject: \"desk.fills\"; }}
type Health {{ status: String; }}
api Desk {{ rpc Probe::live at \"GET /healthz\"; }}
locus Tokens {{
    fn principal(token: String) -> std::api::Principal {{ return std::api::Principal {{ mode: \"bearer\", name: \"\" }}; }}
    fn refused() -> String {{ return \"no\"; }}
}}
locus Probe {{ fn live() -> Health {{ return Health {{ status: \"live\" }}; }} }}
locus Maker {{ bus {{ publish Fills; }} fn make() {{ Fills <- Fill {{ qty: 1 }}; }} }}
locus Front {{
    params {{
        {hub_param}
        tokens: Tokens = Tokens {{ }};
        probe: Probe = Probe {{ }};
        web: api::Exposure = api::serve(Desk, http::Rest {{ bind: \"127.0.0.1:0\", codec: json, principals: self.tokens, hubs: [(\"/hub\", self.hub)] }}, as: \"web\", bound: 8, on_full: refuse);
    }}
}}
main locus App {{
    params {{
        tokens: Tokens = Tokens {{ }};
        hub: ws::Hub = ws::Hub {{ principals: self.tokens, as: \"fills\" }};
        maker: Maker = Maker {{ }};
        front: Front = {pass};
    }}
    bindings {{ Fills: self.hub requires: [operator], bound: 8, on_full: drop_old; }}
    placement {{ front: cooperative(pool = edge) where async_io; }}
    run() {{ }}
}}
fn main() {{ App {{ }}; }}
"
        )
    };
    for (i, (hub_param, pass, head)) in [
        ("hub: ws::Hub;", "Front { }", "exposure `web` held by `Front` mounts `self.hub`, which `App` does not pass a hub of its own"),
        (
            "hub: ws::Hub = ws::Hub { principals: self.tokens, as: \"own\" };",
            "Front { }",
            "exposure `web` held by `Front` mounts `self.hub`, a hub `Front` gives a value of its own",
        ),
    ]
    .into_iter()
    .enumerate()
    {
        let src = program(hub_param, pass);
        let parsed = hale_syntax::parse_source(&src).expect("parses");
        let errors: Vec<hale_syntax::Diag> =
            entries::check_program(&parsed).into_iter().filter(|d| d.is_error()).collect();
        assert!(errors.iter().any(|e| e.message.starts_with(head)), "{head}: {errors:#?}");
        assert_eq!(
            sweep_verdict(&src, &format!("hale_cb_held_mount_{i}")),
            Verdict::Skipped("the checker rejects it"),
            "the check refuses it, so the build is never reached:\n{src}"
        );
    }
    assert_built(&program("hub: ws::Hub;", "Front { hub: self.hub }"), "hale_cb_held_mount_neighbour");
    // passed down through a locus between: each forwarding param is the
    // main locus's hub too (review of #2056: `Mid.h` was left unexpanded)
    let two_step = program("hub: ws::Hub;", "Mid { h: self.hub }")
        .replace("front: Front = Mid", "front: Mid = Mid")
        .replace("main locus App {", "locus Mid {\n    params {\n        h: ws::Hub;\n        front: Front = Front { hub: self.h };\n    }\n}\nmain locus App {");
    assert_built(&two_step, "hale_cb_held_mount_two_step");
    let three_step = two_step
        .replace("front: Mid = Mid { h: self.hub };", "front: Top = Top { t: self.hub };")
        .replace("locus Mid {", "locus Top {\n    params {\n        t: ws::Hub;\n        mid: Mid = Mid { h: self.t };\n    }\n}\nlocus Mid {");
    assert_built(&three_step, "hale_cb_held_mount_three_step");
}

/// RFC #2035 (F.54): the `@display` refusals the check makes. A template
/// on a record that is not printable, a hole whose field cannot render,
/// and a spec that does not fit its field are each refused by the check at
/// the template, so the build is never reached. (A hole that names no
/// field, a template on a locus, a set, an enum as a whole or a generic
/// type are refused by the parser, which both share.)
#[test]
fn display_template_refusals_are_the_checks() {
    let cases = [
        (
            "@display(\"{x}\") type A { x: Int; b: Bytes; }\n\
             fn main() { let a = A { x: 1, b: b\"\" }; println(a.x); }\n",
            "@display(\"{x}\")",
            "takes no `@display`",
        ),
        (
            "@display(\"{b}\") type A { b: Bytes; }\n\
             fn main() { let a = A { b: b\"\" }; println(len(a.b)); }\n",
            "{b}",
            "a `@display` hole cannot render",
        ),
        (
            "@display(\"{s:x}\") type A { s: String; }\n\
             fn main() { let a = A { s: \"q\" }; println(a.s); }\n",
            "{s:x}",
            "hexadecimal formatting applies to an integer (`Int`",
        ),
    ];
    for (i, (src, at, says)) in cases.iter().enumerate() {
        let program = hale_syntax::parse_source(src).expect("parses");
        let errors: Vec<hale_syntax::Diag> =
            entries::check_program(&program).into_iter().filter(|d| d.is_error()).collect();
        let hit = errors
            .iter()
            .find(|d| d.message.contains(says))
            .unwrap_or_else(|| panic!("the check refuses it with `{says}`: {:?}\n{}", errors, src));
        assert_eq!(hit.span.slice(src), *at, "located at the template:\n{}", src);
        assert_eq!(
            sweep_verdict(src, &format!("hale_cb_display_{i}")),
            Verdict::Skipped("the checker rejects it"),
            "the check refuses it, so the build is never reached:\n{}",
            src
        );
    }
}

/// GH #2111: `for x in s.items` (or `.entries`) over a locus with no form,
/// whose `items` is a `bounded` param of its own, is a loop over the
/// field, as an element chain anchored on it is (GH #1984). The check read
/// the name as a form's pseudo-field and bound `x` `Unknown`, so a missing
/// field read through it passed the check and the build refused it ("no
/// field `nosuch` on type `Rec`"). A `@form(vec)`'s `items` stays the
/// form's.
#[test]
fn a_loop_over_a_locus_field_named_items_is_typed_by_the_field() {
    assert_refused_by_the_check(
        &[
            (
                "type Rec { id: Int = 0; }\n\
                 locus Store {\n\
                 params { items: bounded[Rec; 4]; }\n\
                 run() { for x in self.items { println(x.nosuch); } }\n\
                 }\n\
                 fn main() { Store { }; }\n",
                "x.nosuch",
                "no field `nosuch` on `Rec`",
            ),
            (
                "type Rec { id: Int = 0; }\n\
                 locus Store {\n\
                 params { entries: bounded[Rec; 4]; }\n\
                 fn total() -> Int { let mut n = 0; for e in self.entries { n = n + e.nosuch; } return n; }\n\
                 }\n\
                 fn main() { let s = Store { }; println(s.total()); }\n",
                "e.nosuch",
                "no field `nosuch` on `Rec`",
            ),
        ],
        "locus_field_loop",
    );
    assert_built(
        "type Rec { id: Int = 0; }\n\
         locus Store {\n\
         params { items: bounded[Rec; 4]; }\n\
         run() { self.items.push(Rec { id: 7 }) or discard; for x in self.items { println(x.id + 1); } }\n\
         }\n\
         fn main() { Store { }; }\n",
        "hale_cb_locus_field_loop_built",
    );
    assert_built(
        "type Rec { id: Int = 0; }\n\
         @form(vec)\n\
         locus Recs { capacity { heap xs of Rec; } }\n\
         fn main() { let v = Recs { }; v.push(Rec { id: 7 }); for x in v.items { println(x.id + 1); } }\n",
        "hale_cb_form_items_loop_built",
    );
    // a quantity field read through the loop variable keeps its unit, as
    // every other read of it does: this printed `125cent`
    let src = "unit cent;\n\
               type Money = quantity Int in cent;\n\
               type Rec { amount: Money = 0cent; }\n\
               locus Store {\n\
               params { items: bounded[Rec; 4]; }\n\
               run() { self.items.push(Rec { amount: 125cent }) or discard; for x in self.items { println(x.amount / 1cent, \" \", x.amount); } }\n\
               }\n\
               fn main() { Store { }; }\n";
    let out = build_and_run_probe(src, "locus_field_loop_unit").unwrap_or_else(|e| panic!("{e}\n{src}"));
    assert_eq!(out, "125 125cent\n", "what it computed:\n{src}");
}

/// GH #2111: a bounded intrinsic's receiver and a `for` iterand are the
/// checker's type of the expression, whatever its shape. Lowering typed
/// them with a walk of its own that stopped at an `if`, a `match` or a
/// block, so these checked and the build refused them ("call to `count`:
/// no free fn …", "for-loop iterator must be an array", "`or` over call
/// to unknown fn `at`").
#[test]
fn a_bounded_receiver_of_any_shape_the_checker_types_builds() {
    let pre = "type R { xs: bounded[Int; 4]; }\n\
               fn main() {\n\
               let mut a = R { };\n\
               a.xs.push(1) or discard;\n\
               a.xs.push(2) or discard;\n\
               let b = R { };\n";
    let cases: &[(&str, &str)] = &[
        ("println((if true { a.xs } else { b.xs }).count());", "2\n"),
        ("println(({ a.xs }).count());", "2\n"),
        ("println((match 1 { 1 -> b.xs, _ -> a.xs }).count());", "0\n"),
        ("for x in (if false { b.xs } else { a.xs }) { println(x); }", "1\n2\n"),
        ("println((if true { a.xs } else { b.xs }).at(1) or 9);", "2\n"),
    ];
    for (i, (body, want)) in cases.iter().enumerate() {
        let src = format!("{pre}{body}\n}}\n");
        let out = build_and_run_probe(&src, &format!("receiver_shape_{i}")).unwrap_or_else(|e| panic!("{e}\n{src}"));
        assert_eq!(out, *want, "what it computed:\n{src}");
    }
}

/// GH #2111: a builtin call the shadowing desugar leaves as written calls
/// the builtin whatever binding of its name is in scope, and the check
/// types it by the builtin's signature row there too. It left the call
/// untyped beside such a binding, so `len(5)` beside `let len = 4`
/// checked and the build refused it ("`len` not supported for argument
/// type Int").
#[test]
fn a_builtin_call_beside_a_binding_of_its_name_is_checked() {
    assert_refused_by_the_check(
        &[(
            "fn main() { let len = 4; println(len(5), \" \", len); }\n",
            "len(5)",
            "`len` does not apply to a value of type `Int`",
        )],
        "builtin_beside_binding",
    );
    assert_built(
        "fn ts(n: Int) -> String { return \"c\"; }\n\
         fn main() { let to_string = ts; let len = 4; let n = 7; println(f\"n={n}\", \" \", len(\"abc\") + len); }\n",
        "hale_cb_builtin_beside_binding_built",
    );
}

/// GH #2111: a subscription's `where key == EXPR` was never typed by the
/// check. The build lowered it where the locus is born and refused a field
/// the locus does not have. The check types it in the locus's body now, as
/// it types the locus's `birth_check`.
#[test]
fn a_subscription_s_key_filter_is_checked() {
    assert_refused_by_the_check(
        &[(
            "type Tick { lane: Int = 0; }\n\
             topic Ticks { payload: Tick; subject: \"t.ticks\"; keyed_by lane; }\n\
             locus Lane {\n\
             params { lane: Int = 0; }\n\
             bus { subscribe Ticks as on_tick where key == self.nosuch; }\n\
             fn on_tick(t: Tick) { println(t.lane); }\n\
             }\n\
             fn main() { Lane { lane: 1 }; }\n",
            "self.nosuch",
            "no field `nosuch` on `Lane`",
        )],
        "key_filter",
    );
    assert_built(
        "type Tick { lane: Int = 0; }\n\
         topic Ticks { payload: Tick; subject: \"t.ticks\"; keyed_by lane; }\n\
         locus Lane {\n\
         params { lane: Int = 0; }\n\
         bus { subscribe Ticks as on_tick where key == self.lane; }\n\
         fn on_tick(t: Tick) { println(t.lane); }\n\
         }\n\
         fn main() { Lane { lane: 1 }; }\n",
        "hale_cb_key_filter_built",
    );
}

/// GH #2111 (phase 1, family 6): an `if` expression whose `then` arm leaves
/// (a block ending in a `match` whose every arm returns) is the `else`
/// arm's value, as a match expression's join skips such an arm. The check
/// typed the whole `if` `Unknown`, so nothing held its value to a type: an
/// `Int` into a `String` local checked and built (and printed as the
/// `Int`), and an `Int` returned from a `String` fn checked and the build
/// refused it.
#[test]
fn an_if_whose_then_arm_leaves_is_its_else_arm_s_value() {
    let leaving = "let v = if n > 5 {\n\
                   match n {\n\
                   6 -> { return \"six\"; },\n\
                   _ -> { return \"seven\"; },\n\
                   }\n\
                   } else {\n";
    assert_refused_by_the_check(
        &[
            (
                &format!(
                    "fn f(n: Int) -> String {{\n{leaving}8\n}};\nlet s: String = v;\nreturn s;\n}}\n\
                     fn main() {{ println(f(1)); }}\n"
                ),
                "v",
                "let `s`: expected `String`, got `Int`",
            ),
            (
                &format!(
                    "fn f(n: Int) -> String {{\n{leaving}8\n}};\nreturn v;\n}}\n\
                     fn main() {{ println(f(1)); }}\n"
                ),
                "v",
                "return: expected `String`, got `Int`",
            ),
        ],
        "if_then_leaves",
    );
    assert_built(
        &format!(
            "fn f(n: Int) -> String {{\n{leaving}\"small\"\n}};\nreturn v + \"!\";\n}}\n\
             fn main() {{ println(f(1)); println(f(6)); }}\n"
        ),
        "hale_cb_if_then_leaves_built",
    );
}

/// GH #2111 (phase 1): a field written through a capacity cell is a field
/// of the record the cell holds, its slot's element, and is typed as one.
/// The cell had no value-level type in the check (F.22; it is a
/// `Ty::Cell` of its slot's element now), and the field written through it
/// had none either, so a write of the wrong type, or of a field the record
/// does not declare, checked and the build refused it.
#[test]
fn a_field_written_through_a_capacity_cell_is_the_element_s_field() {
    let program = |write: &str| {
        format!(
            "type Entry {{ key: Int; value: Int; }}\n\
             locus MapL {{\n\
             capacity {{ pool entries of Entry; }}\n\
             birth {{\n\
             let cell = self.entries.acquire();\n\
             {write}\n\
             println(\"key=\", cell.key);\n\
             }}\n\
             }}\n\
             fn main() {{ let _ = MapL {{ }}; }}\n"
        )
    };
    assert_refused_by_the_check(
        &[
            (&program("cell.key = \"x\";"), "\"x\"", "assignment: target type `Int` not assignable from `String`"),
            (&program("cell.nosuch = 1;"), "nosuch", "no field `nosuch` on `Entry`"),
        ],
        "cell_field",
    );
    assert_built(&program("cell.key = 42;"), "hale_cb_cell_field_built");
}

/// GH #2111 (phase 1): an assignment's target in a generic fn has its type
/// in each monomorph, as an expression there does: the template's walk
/// types `q.x` through a `T` (`Unknown`), the monomorph's walk through the
/// argument's type, and lowering reads the monomorph's. The monomorph's
/// walk recorded no place row, so lowering, which reads the target's type
/// from the checker, refused a program the check accepted
/// (`let_write_refused.rs`'s locus monomorph).
#[test]
fn an_assignment_in_a_monomorph_has_its_target_s_type() {
    assert_built(
        "locus L { params { x: Int = 0; } }\n\
         type P { x: Int; }\n\
         fn touch<T>(x: T) -> Int {\n\
         let mut q = x;\n\
         q.x = 2;\n\
         return q.x;\n\
         }\n\
         fn main() { println(touch(L { })); println(touch(P { x: 1 })); }\n",
        "hale_cb_monomorph_place_built",
    );
}

/// GH #2204: a generic fn called in a record field's default checked
/// clean and the build refused it ("this call has no typed-body row: the
/// checker did not walk it"). The checker types a default at each literal
/// that leaves it, in a walk whose rows it discards (they are not the
/// caller's), and the generic call's row and its specialization went with
/// them. They are kept now, as the walk's conversions are: a call in a
/// default is one expression whatever literal evaluates it.
#[test]
fn a_generic_call_in_a_field_default_builds() {
    // the issue's program, with a literal that evaluates the default
    let issue = r#"fn wrap<T>(x: T) -> T { return x; }
type Box { n: Int = wrap(1); }
fn main() { let b = Box { }; println(b.n); }
"#;
    assert_eq!(build_and_run_probe(issue, "gh2204_issue"), Ok("1\n".to_string()), "{issue}");
    // two specializations, a generic call nested in another, the default
    // evaluated in two bodies, under a nested literal's default, and in a
    // locus's params default
    let wider = r#"fn wrap<T>(x: T) -> T { return x; }
fn first<A, B>(a: A, b: B) -> A { return a; }
type Box { n: Int = wrap(1); s: String = wrap("s"); m: Int = first(wrap(2), "x"); }
type Outer { b: Box = Box { }; k: Int = 3; }
locus Holder {
    params { b: Box = Box { }; o: Outer = Outer { }; }
    fn show() -> String { return to_string(self.b.n) + self.b.s + to_string(self.o.b.m); }
}
fn other() -> Int { let b = Box { n: 5 }; return b.n + b.m; }
fn main() {
    let b = Box { };
    println(b.n, b.s, b.m);
    println(other());
    let h = Holder { };
    println(h.show());
    let o = Outer { };
    println(o.b.n + o.k);
}
"#;
    assert_eq!(build_and_run_probe(wider, "gh2204_wider"), Ok("1s2\n7\n1s2\n4\n".to_string()), "{wider}");
    // the literal in a generic fn: its specialization's walk evaluates the
    // default again, and lowering the specialization reads that walk's
    // row, though the template's walk already holds the call's plain one
    let in_generic = r#"fn wrap<U>(x: U) -> U { return x; }
type Box { n: Int = wrap(1); }
fn make<T>(x: T) -> Int { let b = Box { }; return b.n; }
fn main() { println(make(1)); println(make("s")); }
"#;
    assert_eq!(build_and_run_probe(in_generic, "gh2204_in_generic"), Ok("1\n1\n".to_string()), "{in_generic}");
}
