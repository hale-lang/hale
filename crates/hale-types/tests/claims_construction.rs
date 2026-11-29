//! GH #2220: a locus literal reaches what building it runs: its
//! `params` defaults, its `birth` and `run`, and what they reach.

#[path = "support/entries.rs"]
mod entries;
use hale_syntax::parse_source;

fn diags(src: &str) -> Vec<String> {
    let program = parse_source(src).expect("parse");
    entries::check_program(&program)
        .into_iter()
        .map(|d| d.message)
        .collect()
}

/// Fns that each build a locus, and what each build runs: a `birth`
/// that reads the environment, a `run` that prints, a `params` default
/// that reads it, a default that builds another locus, a stdlib locus
/// whose `birth` reads it, and a locus whose build runs nothing of
/// note. `CLAIMS` goes in the main locus.
const BUILDERS: &str = r#"
    fn home() -> String { return std::env::var("HOME"); }

    locus Reads {
        params { v: String = ""; }
        birth() { self.v = home(); }
    }

    locus Talks {
        params { n: Int = 0; }
        run() { println("run"); }
    }

    locus Defaults {
        params { v: String = home(); }
    }

    locus Nests {
        params { r: Reads = Reads { }; }
    }

    locus Plain {
        params { n: Int = 0; }
        fn get() -> Int { return self.n; }
    }

    fn build_reads() -> Int { let r = Reads { }; return 1; }
    fn build_talks() { let t = Talks { }; }
    fn build_defaults() -> String { let d = Defaults { }; return d.v; }
    fn build_nests() { let n = Nests { }; }
    fn build_cred() { let c = std::secret::Credential { env_var: "TOKEN" }; }
    fn build_plain() -> Int { let p = Plain { n: 2 }; return p.get(); }

    group reads = { build_reads };
    group talks = { build_talks };
    group defaults = { build_defaults };
    group nests = { build_nests };
    group cred = { build_cred };
    group plain = { build_plain };
    group reader = { Reads };

    main locus App {
        params { n: Int = 0; }
        claims { c0: forbid reaches(plain, effects(env)); }
    }

    fn main() {
        App { };
        build_talks();
        build_nests();
        build_cred();
        println(build_reads() + build_plain());
        println(build_defaults());
    }
"#;

/// The claim `BUILDERS` holds until a test replaces it: a template that
/// parses, so the corpus scraper reads a program, not a fragment.
const BUILDERS_CLAIM: &str = "c0: forbid reaches(plain, effects(env));";

fn violation(ds: &[String], claim: &str) -> String {
    ds.iter()
        .find(|m| m.contains(&format!("claim `{claim}` violated")))
        .cloned()
        .unwrap_or_else(|| panic!("`{claim}` not violated: {ds:?}"))
}

/// The issue's shape: building `Reads` runs its `birth`, which reads the
/// environment. It used to hold: a literal added no edge to its `birth`.
#[test]
fn a_locus_literal_reaches_its_birth() {
    let ds = diags(&BUILDERS.replace(BUILDERS_CLAIM, "c: forbid reaches(reads, effects(env));"));
    let hit = violation(&ds, "c");
    assert!(hit.contains("`build_reads` -> `Reads { }` -> `Reads::birth`"), "{hit}");
}

/// The build runs the locus's `run` too.
#[test]
fn a_locus_literal_reaches_its_run() {
    let ds = diags(&BUILDERS.replace(BUILDERS_CLAIM, "c: forbid reaches(talks, effects(stdio));"));
    let hit = violation(&ds, "c");
    assert!(hit.contains("`build_talks` -> `Talks { }` -> `Talks::run`"), "{hit}");
}

/// What the literal's `params` defaults evaluate is reached, a default
/// that builds another locus included.
#[test]
fn a_locus_literal_reaches_what_its_defaults_evaluate() {
    let ds = diags(&BUILDERS.replace(
        BUILDERS_CLAIM,
        "a: forbid reaches(defaults, effects(env));
         b: forbid reaches(nests, reader);",
    ));
    let hit = violation(&ds, "a");
    assert!(hit.contains("`build_defaults` -> `Defaults { }` -> `home`"), "{hit}");
    let hit = violation(&ds, "b");
    assert!(hit.contains("`build_nests` -> `Nests { }` -> `Reads { }` -> `Reads::birth`"), "{hit}");
}

/// A stdlib locus's build runs its `birth` as a program's does.
#[test]
fn a_stdlib_locus_literal_reaches_its_birth() {
    let ds = diags(&BUILDERS.replace(BUILDERS_CLAIM, "c: forbid reaches(cred, effects(env));"));
    let hit = violation(&ds, "c");
    assert!(hit.contains("`build_cred` -> `std::secret::Credential { }`"), "{hit}");
}

/// The case `spec/stdlib.md` used to admit: a reader's `bearer` is
/// presented at the reader's `birth`, so a fn that builds one reaches
/// `secret_use`.
#[test]
fn a_reader_s_bearer_presented_at_birth_is_reached() {
    let ds = diags(
        r#"
        fn open_stream() -> Int {
            let r = std::http::BodyReader {
                req: std::http::ClientRequest {
                    url: std::http::Url { scheme: "http", host: "127.0.0.1", port: 9, path: "/" },
                    body: b"",
                },
                bearer: std::secret::Credential { env_var: "TOKEN" },
            };
            return 1;
        }

        group opener = { open_stream };

        main locus App {
            params { n: Int = 0; }
            claims {
                c: forbid reaches(opener, effects(secret_use));
            }
        }

        fn main() { App { }; println(open_stream()); }
    "#,
    );
    let hit = violation(&ds, "c");
    assert!(
        hit.contains("`open_stream` -> `std::http::BodyReader { }` -> `std::http::BodyReader::birth`"),
        "{hit}"
    );
    assert!(hit.contains("`std::secret::Credential::__send_in_head`"), "{hit}");
}

/// The shape found in use: a fn whose only statement builds a locus
/// whose `birth` prints. The program prints "birth executed" every
/// call, so the claim is refused.
#[test]
fn a_locus_literal_whose_birth_prints_reaches_stdio() {
    let ds = diags(
        r#"
        locus Writes {
            birth() { println("birth executed"); }
        }

        fn build_one() { let r = Writes { }; }

        group builders = { build_one };

        main locus App {
            claims {
                builders_never_print:
                    forbid reaches(builders, effects(stdio));
            }
        }

        fn main() { App { }; build_one(); }
    "#,
    );
    let hit = violation(&ds, "builders_never_print");
    assert!(hit.contains("`build_one` -> `Writes { }` -> `Writes::birth`"), "{hit}");
}

/// The controls: a build that runs nothing that reads or prints holds
/// both claims.
#[test]
fn a_locus_literal_whose_build_does_nothing_holds() {
    let ds = diags(&BUILDERS.replace(
        BUILDERS_CLAIM,
        "a: forbid reaches(plain, effects(env));
         b: forbid reaches(plain, effects(stdio));",
    ));
    assert!(!ds.iter().any(|m| m.contains("claim `")), "{ds:?}");
}

// ---- GH #2238: inferred effects, `bound` and an owner's `accept` ----

/// A locus whose `birth` reads the environment and another whose build
/// runs nothing, each built by a fn with an effect certificate.
const CERTIFIED: &str = r#"
    fn home() -> String { return std::env::var("HOME"); }

    locus Reads {
        params { v: String = ""; }
        birth() { self.v = home(); }
    }

    locus Plain {
        params { n: Int = 0; }
    }

    @effects(none: {env})
    fn build_reads() -> Int { let r = Reads { }; return 1; }

    @effects(none: {env})
    fn build_plain() -> Int { let p = Plain { n: 2 }; return p.n; }

    main locus App {
        params { n: Int = 0; }
    }

    fn main() { App { }; println(build_reads() + build_plain()); }
"#;

fn certificate_violations(ds: &[String], f: &str) -> Vec<String> {
    ds.iter()
        .filter(|m| m.contains("effect assertion violated") && m.contains(&format!("`{f}`")))
        .cloned()
        .collect()
}

/// A fn's inferred effects follow its literals: `@effects(none: {env})`
/// on a fn that only builds `Reads` is violated through `Reads::birth`.
/// It used to certify: the certificate's walk followed calls alone.
#[test]
fn an_effect_certificate_follows_a_locus_literal() {
    let ds = diags(CERTIFIED);
    let hits = certificate_violations(&ds, "build_reads");
    let hit = hits.first().unwrap_or_else(|| panic!("`build_reads` certified: {ds:?}"));
    assert!(hit.contains("Reads { }") && hit.contains("Reads::birth"), "{hit}");
    // The control: a build that reads nothing still certifies.
    assert!(certificate_violations(&ds, "build_plain").is_empty(), "{ds:?}");
}

/// The effects manifest's inferred set (`does={…}`) is the same walk's:
/// a fn that builds `Reads` does `env`, and one that builds `Plain` does
/// not.
#[test]
fn the_manifest_s_inferred_set_follows_a_locus_literal() {
    use hale_frontend::snapshot::{Config, Snapshot};
    let src = CERTIFIED.replace("@effects(none: {env})\n", "");
    let program = parse_source(&src).expect("parse");
    let Ok(snap) = Snapshot::from_program(program, Vec::new(), Config::check(false, false)) else {
        panic!("a bare program's snapshot is not refused");
    };
    let Ok(effects) = snap.demand_effects() else { panic!("a parsed program has effect rows") };
    let bundle = snap.bundle();
    let programs: Vec<&hale_syntax::ast::Program> = bundle.programs.values().copied().collect();
    let rows = hale_types::effects::effect_manifest_with_inference(&programs, effects);
    let rendered = |f: &str| {
        let row = rows.iter().find(|r| r.func == f).unwrap_or_else(|| panic!("`{f}` is in the manifest"));
        format!("{row:?}")
    };
    assert!(rendered("build_reads").contains("\"env\""), "{}", rendered("build_reads"));
    assert!(!rendered("build_plain").contains("\"env\""), "{}", rendered("build_plain"));
}

/// A user class carried once by a `birth`, and fns that build the locus
/// beside a direct carrier call.
fn bound_over(body: &str) -> String {
    format!(
        r#"
        effect money;
        @effects(is: {{money}})
        fn charge(n: Int) -> Int {{ return n; }}

        locus Pays {{
            params {{ n: Int = 0; }}
            birth() {{ self.n = charge(1); }}
        }}

        locus Plain {{
            params {{ n: Int = 0; }}
        }}

        fn pay() -> Int {{ {body} }}

        group payers = {{ pay }};

        main locus App {{
            params {{ n: Int = 0; }}
            claims {{ one_charge: bound money <= 1 on paths from payers; }}
        }}

        fn main() {{ App {{ }}; println(pay()); }}
    "#
    )
}

/// `bound` counts what a literal's build carries: a fn that charges once
/// and builds a locus whose `birth` charges carries 2. It used to count
/// 1: the count walked calls alone.
#[test]
fn a_bound_counts_what_a_locus_literal_s_build_carries() {
    let ds = diags(&bound_over("let p = Pays { }; return charge(p.n);"));
    let hit = violation(&ds, "one_charge");
    assert!(hit.contains("carries 2"), "{hit}");
    assert!(hit.contains("Pays { }"), "{hit}");
}

/// The control: a build that carries nothing adds nothing to the count.
#[test]
fn a_bound_over_a_build_that_carries_nothing_holds() {
    let ds = diags(&bound_over("let p = Plain { }; return charge(p.n);"));
    assert!(!ds.iter().any(|m| m.contains("claim `one_charge`")), "{ds:?}");
}

/// A `Child` built in `Mid`, which does not accept it, bubbles to its
/// owner `Owner`; `ACCEPT` is the body of `Owner`'s `accept`.
fn accepted(accept: &str) -> String {
    format!(
        r#"
        fn home() -> String {{ return std::env::var("HOME"); }}

        locus Child {{
            params {{ n: Int = 0; }}
        }}

        locus Mid {{
            params {{ n: Int = 0; }}
            fn make() -> Int {{ let c = Child {{ }}; return c.n; }}
        }}

        locus Owner {{
            params {{ m: Mid = Mid {{ }}; v: String = ""; }}
            accept(c: Child) {{ {accept} }}
        }}

        group mids = {{ Mid }};

        main locus App {{
            params {{ o: Owner = Owner {{ }}; }}
            claims {{ mid_reads_nothing: forbid reaches(mids, effects(env)); }}
        }}

        fn main() {{ App {{ }}; }}
    "#
    )
}

/// Building a child runs its owner's `accept`: `Mid::make` builds a
/// `Child` that bubbles to `Owner`, whose `accept` reads the environment.
/// It used to hold: the build's vertex reached the child's own hooks
/// alone.
#[test]
fn a_locus_literal_reaches_its_owner_s_accept() {
    let ds = diags(&accepted("self.v = home();"));
    let hit = violation(&ds, "mid_reads_nothing");
    assert!(hit.contains("`Mid::make` -> `Child { }` -> `Owner::accept`"), "{hit}");
}

/// The control: an owner whose `accept` reads nothing holds the claim.
#[test]
fn an_owner_s_accept_that_reads_nothing_holds() {
    let ds = diags(&accepted("self.v = \"seen\";"));
    assert!(!ds.iter().any(|m| m.contains("claim `mid_reads_nothing`")), "{ds:?}");
}

/// A recursion through a literal a `params` default builds is a cycle:
/// `build_nests` builds `Nests`, whose default builds a `Reads` whose
/// `birth` calls `build_nests`. The control builds `Reads` directly.
#[test]
fn a_recursion_through_a_default_s_literal_is_a_cycle() {
    let src = |body: &str| {
        format!(
            r#"
            locus Reads {{
                params {{ n: Int = 0; }}
                birth() {{ build_nests(); }}
            }}

            locus Nests {{
                params {{ r: Reads = Reads {{ }}; }}
            }}

            @no_recursion
            fn build_nests() {{ {body} }}

            fn main() {{ build_nests(); }}
        "#
        )
    };
    for body in ["let n = Nests { };", "let r = Reads { };"] {
        let ds = diags(&src(body));
        assert!(ds.iter().any(|m| m.contains("recursive cycle")), "{body}: {ds:?}");
    }
}
