//! GH #2219: a stdlib path call (`std::http::get(…)`) enters its module,
//! so a group naming `std::m::*` is reached by it.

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

/// Three fns that each reach a stdlib module only through a path call,
/// and one that reaches none. `CLAIMS` goes in the main locus.
const PATH_CALLERS: &str = r#"
    fn fetch() -> Int {
        let r = std::http::get("http://127.0.0.1:9/") or { return 0; };
        return r.status;
    }

    fn shell() -> Int {
        let out = std::process::run("true") or { return 0; };
        return out.code;
    }

    fn dial() -> Int {
        let s = std::io::tcp::connect("127.0.0.1", 9) or { return 0; };
        return 1;
    }

    fn note(l: std::log::Logger) { l.info("hello"); }

    fn add(n: Int) -> Int { return n + 1; }

    group fetcher = { fetch };
    group sheller = { shell };
    group dialer = { dial };
    group noter = { note };
    group adder = { add };
    group http = { std::http::* };
    group process = { std::process::* };
    group tcp = { std::io::tcp::* };
    group clock = { std::time::* };

    main locus App {
        params { n: Int = 0; }
        claims { c0: forbid reaches(adder, clock); }
    }

    fn main() { App { }; println(fetch() + shell() + dial() + add(1)); }
"#;

/// The claim `PATH_CALLERS` holds until a test replaces it: a template that
/// parses, so the corpus scraper reads a program, not a fragment.
const PATH_CALLERS_CLAIM: &str = "c0: forbid reaches(adder, clock);";

/// The issue's three shapes: each path call reaches its module. They
/// used to hold: the call was classified at the effect frontier and
/// left no edge for the walk to enter the module by.
#[test]
fn a_stdlib_path_call_reaches_its_module() {
    let ds = diags(&PATH_CALLERS.replace(
        PATH_CALLERS_CLAIM,
        "a: forbid reaches(fetcher, http);
         b: forbid reaches(sheller, process);
         c: forbid reaches(dialer, tcp);",
    ));
    for (claim, witness) in [
        ("a", "`fetch` -> `std::http::get`"),
        ("b", "`shell` -> `std::process::run`"),
        ("c", "`dial` -> `std::io::tcp::connect`"),
    ] {
        let hit = ds
            .iter()
            .find(|m| m.contains(&format!("claim `{claim}` violated")))
            .unwrap_or_else(|| panic!("{claim}: {ds:?}"));
        assert!(hit.contains(witness), "{hit}");
    }
}

/// A stdlib body's own path call enters its module too: the logger
/// stamps an event with `std::time::now()`.
#[test]
fn a_stdlib_body_s_path_call_reaches_its_module() {
    let ds = diags(&PATH_CALLERS.replace(PATH_CALLERS_CLAIM, "c: forbid reaches(noter, clock);"));
    let hit = ds
        .iter()
        .find(|m| m.contains("claim `c` violated"))
        .unwrap_or_else(|| panic!("{ds:?}"));
    assert!(hit.contains("`note` -> `std::log::Logger::info`"), "{hit}");
    assert!(hit.contains("`std::time::now`"), "{hit}");
}

/// The controls: a path call reaches its own module and no other, and a
/// fn making none reaches none.
#[test]
fn a_stdlib_path_call_reaches_no_other_module() {
    let ds = diags(&PATH_CALLERS.replace(
        PATH_CALLERS_CLAIM,
        "a: forbid reaches(fetcher, process);
         b: forbid reaches(sheller, http);
         c: forbid reaches(adder, clock);",
    ));
    assert!(!ds.iter().any(|m| m.contains("claim `")), "{ds:?}");
}

/// GH #2239: a path call's own effects are its vertex's, so a gate over
/// its module masks them: `fetch`'s only effect is `std::http::get`'s,
/// and `avoiding std::http::*` holds the claim. It used to be violated:
/// the call's effects stayed `fetch`'s, which no gate masks. Ungated,
/// the effects are reached at the call's vertex.
#[test]
fn a_module_gate_masks_a_path_call_s_effects() {
    let ds = diags(&PATH_CALLERS.replace(
        PATH_CALLERS_CLAIM,
        "a: forbid reaches(fetcher, effects(syscall)) avoiding std::http::*;
         b: forbid reaches(fetcher, effects(syscall));",
    ));
    assert!(!ds.iter().any(|m| m.contains("claim `a`")), "{ds:?}");
    let hit = ds
        .iter()
        .find(|m| m.contains("claim `b` violated"))
        .unwrap_or_else(|| panic!("b: {ds:?}"));
    assert!(hit.contains("`fetch` -> `std::http::get`"), "{hit}");
}

/// The control: a gate over one module masks nothing of another's, so
/// `shell`'s `std::process::run` still reaches `syscall` past
/// `avoiding std::http::*`.
#[test]
fn a_module_gate_masks_no_other_module_s_path_call() {
    let ds = diags(&PATH_CALLERS.replace(
        PATH_CALLERS_CLAIM,
        "a: forbid reaches(sheller, effects(syscall)) avoiding std::http::*;",
    ));
    assert!(ds.iter().any(|m| m.contains("claim `a` violated")), "{ds:?}");
}
