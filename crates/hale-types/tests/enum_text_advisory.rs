//! GH #2450: an enum value rendered as text whose enum has a payload-free
//! variant with no text of its own (no `@display`, and no `@wire_case` on
//! the enum to give it one, #2451) prints `Enum::Variant` where a word was
//! likely meant. `hale check` advises at the render, and `hale verify`
//! fails on it as on any advisory. The structural form asked for by name
//! (`{x:?}`), an enum whose every word has a text, the wire name
//! (`E::name(x)`) and a payload variant are not advised on.

#[path = "support/entries.rs"]
mod entries;
use entries::check_program;
use hale_frontend::frontend::LoadMode;
use hale_frontend::snapshot::{Config, Snapshot};
use hale_frontend::source::Disk;
use hale_syntax::parse_source;

const ADVICE: &str = "has no text of its own";

fn advised(src: &str) -> Vec<String> {
    let prog = parse_source(src).expect("parse");
    check_program(&prog).into_iter().map(|d| d.message).filter(|m| m.contains(ADVICE)).collect()
}

fn program(decl: &str, body: &str) -> String {
    format!("{decl}\nfn show(m: Mode) -> String {{ {body} }}\nfn main() {{ println(show(Mode::Goal)); }}\n")
}

#[test]
fn every_way_of_rendering_a_bare_variant_is_advised() {
    let decl = "type Mode = enum { Goal, Concern };";
    for body in [
        "return \"mode: \" + m;",
        "return to_string(m);",
        "return f\"mode {m}\";",
        "println(m); return \"\";",
    ] {
        let got = advised(&program(decl, body));
        assert_eq!(got.len(), 1, "{body}: {got:?}");
        assert!(got[0].contains("prints `Mode::Goal`"), "{body}: {}", got[0]);
        assert!(got[0].contains("`Mode::name(x)`") && got[0].contains("@wire_case") && got[0].contains("@display"), "{}", got[0]);
    }
}

#[test]
fn an_enum_whose_words_have_text_is_not_advised() {
    for decl in [
        "@wire_case(snake) type Mode = enum { Goal, Concern };",
        "type Mode = enum { @display(\"goal\") Goal, @display(\"concern\") Concern };",
        // a payload variant keeps its structural form by design
        "@wire_case(snake) type Mode = enum { Goal, Concern, Other(String) };",
    ] {
        let got = advised(&program(decl, "return \"mode: \" + m;"));
        assert!(got.is_empty(), "{decl}: {got:?}");
    }
}

#[test]
fn one_bare_word_among_templated_ones_is_advised() {
    let got = advised(&program("type Mode = enum { @display(\"goal\") Goal, Concern };", "return to_string(m);"));
    assert_eq!(got.len(), 1, "{got:?}");
    assert!(got[0].contains("prints `Mode::Concern`"), "{}", got[0]);
}

#[test]
fn the_structural_form_and_the_wire_name_are_not_advised() {
    let decl = "type Mode = enum { Goal, Concern };";
    for body in ["return f\"{m:?}\";", "return \"mode: \" + Mode::name(m);"] {
        let got = advised(&program(decl, body));
        assert!(got.is_empty(), "{body}: {got:?}");
    }
}

/// #2509 review: a value written as its variant renders as that variant
/// alone, so a templated or payload variant is not advised on because a
/// sibling is bare; the bare one written directly still is.
#[test]
fn a_value_written_as_its_variant_is_judged_by_that_variant() {
    let decl = "type Mode = enum { Goal, @display(\"ready\") Ready, Other(String) };";
    let src = |body: &str| format!("{decl}\nfn main() {{ {body} }}\n");
    assert!(advised(&src("println(Mode::Ready);")).is_empty());
    assert!(advised(&src("println(Mode::Other(\"x\"));")).is_empty());
    let got = advised(&src("println(Mode::Goal);"));
    assert_eq!(got.len(), 1, "{got:?}");
    assert!(got[0].contains("prints `Mode::Goal`"), "{}", got[0]);
}

/// #2509 review: taking `T::display` as a value makes the desugar write a
/// wrapper that renders its argument; it is no render of the program's.
#[test]
fn the_display_wrapper_the_desugar_writes_is_not_advised_on() {
    // the wrapper exists for an enum with a template, here beside a bare word
    let src = "type Mode = enum { Goal, @display(\"ready\") Ready };\nfn main() { let f = Mode::display; }\n";
    let prog = parse_source(src).expect("parse");
    let all: Vec<String> = check_program(&prog).into_iter().map(|d| d.message).collect();
    assert!(all.is_empty(), "taking `Mode::display` checks clean: {all:?}");
}

/// #2509 review: a call is a variant only when the path before its last
/// segment names the enum. An imported fn named like a payload variant
/// (`lib::custom(0)`, returning the bare `standard`) is any value of the
/// enum, and advised on; the variant spelled through the import
/// (`lib::Mode::custom(0)`) is that variant, and is not.
#[test]
fn only_a_path_naming_the_enum_is_judged_as_its_variant() {
    let d = std::env::temp_dir().join(format!("hale_enum_text_import_{}", std::process::id()));
    let advised_in = |main: &str| -> Vec<String> {
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("lib")).unwrap();
        std::fs::write(d.join("hale.toml"), "[deps]\n").unwrap();
        std::fs::write(d.join("lib/hale.toml"), "[deps]\n").unwrap();
        std::fs::write(
            d.join("lib/main.hl"),
            "type Mode = enum { standard, custom(Int) };\nfn custom(n: Int) -> Mode {\n    if n == 0 { return Mode::standard; }\n    return Mode::custom(n);\n}\n",
        )
        .unwrap();
        std::fs::write(d.join("main.hl"), main).unwrap();
        let snap = Snapshot::load(&d, LoadMode::WholeSeed, &Disk, Config::check(false, false)).ok().expect("it loads");
        let diags = match snap.demand_check() {
            Ok(c) => c.diags.clone(),
            Err(b) => b.because.clone(),
        };
        let _ = std::fs::remove_dir_all(&d);
        diags.iter().map(|x| x.message.clone()).filter(|m| m.contains(ADVICE)).collect()
    };
    let got = advised_in("import \"./lib\" as lib;\nfn main() { println(lib::custom(0)); }\n");
    assert_eq!(got.len(), 1, "an imported fn named like a variant: {got:?}");
    let got = advised_in("import \"./lib\" as lib;\nfn main() { println(lib::Mode::custom(0)); }\n");
    assert!(got.is_empty(), "the payload variant through the import: {got:?}");
}
