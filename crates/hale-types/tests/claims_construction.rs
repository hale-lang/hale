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
