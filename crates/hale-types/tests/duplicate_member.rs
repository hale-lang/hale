//! GH #1141: a struct, an enum, a locus's `params`,
//! a `contract` and an `interface` declare each name once (GH #2452: a
//! locus's methods too). A second
//! declaration used to pass `hale check` silently — one of the two
//! won the slot and the source could not say which — while the json
//! codecs and the api description assumed one slot per name. It is a
//! type error at the second declaration, naming the first.

#[path = "support/entries.rs"]
mod entries;
use hale_syntax::parse_source;
use entries::check_program;

fn diag_naming(src: &str, needle: &str) -> hale_syntax::error::Diag {
    let prog = parse_source(src).expect("parse");
    let diags = check_program(&prog);
    let hit = diags
        .iter()
        .find(|d| d.message.contains(needle))
        .unwrap_or_else(|| {
            panic!(
                "expected a diagnostic containing {needle:?}, got: {:?}",
                diags.iter().map(|d| &d.message).collect::<Vec<_>>()
            )
        })
        .clone();
    assert!(
        hit.related.iter().any(|r| r.label.contains("the first declaration")),
        "carries the first declaration as related: {:?}",
        hit.related
    );
    hit
}

#[test]
fn a_struct_field_declared_twice_is_an_error_at_the_second() {
    let src = "type T {\n    a: Int = 1;\n    b: String = \"\";\n    a: Int = 2;\n}\nfn main() { println(T { }.a); }\n";
    let hit = diag_naming(src, "field `a` is already declared in type `T`");
    // at the second declaration (line 4), naming the first (line 2)
    assert_eq!(hit.span.line_col(src).0, 4, "{:?}", hit.span);
    assert_eq!(hit.related[0].span.line_col(src).0, 2, "{:?}", hit.related);
}

#[test]
fn an_enum_variant_declared_twice_is_an_error() {
    let src = "type Shape = enum {\n    Circle(Int),\n    Square(Int),\n    Circle(String),\n};\nfn main() { }\n";
    let hit = diag_naming(src, "variant `Circle` is already declared in type `Shape`");
    // at the second declaration (line 4), naming the first (line 2)
    assert_eq!(hit.span.line_col(src).0, 4, "{:?}", hit.span);
    assert_eq!(hit.related[0].span.line_col(src).0, 2, "{:?}", hit.related);
}

#[test]
fn a_locus_param_declared_twice_is_an_error() {
    diag_naming(
        "main locus App {\n    params { n: Int = 0; m: Int = 1; n: Int = 2; }\n    run() { }\n}\nfn main() { App { }; }\n",
        "param `n` is already declared in locus `App`",
    );
}

#[test]
fn a_contract_member_declared_twice_is_an_error() {
    diag_naming(
        "main locus App {\n    contract { expose count: Int; expose count: Int; }\n    params { count: Int = 0; }\n    run() { }\n}\nfn main() { App { }; }\n",
        "contract member `count` is already declared in locus `App`",
    );
}

#[test]
fn an_interface_method_declared_twice_is_an_error() {
    diag_naming(
        "interface Shape {\n    fn area() -> Int;\n    fn area() -> Int;\n}\nfn main() { }\n",
        "method `area` is already declared in interface `Shape`",
    );
}

#[test]
fn distinct_names_raise_nothing() {
    let prog = parse_source(
        "type T { a: Int = 1; b: Int = 2; }\ntype Shape = enum { Circle(Int), Square(Int) };\nmain locus App {\n    contract { expose count: Int; }\n    params { count: Int = 0; total: Int = 0; }\n    run() { }\n}\nfn main() { println(T { }.a); App { }; }\n",
    )
    .expect("parse");
    let diags = check_program(&prog);
    assert!(
        !diags.iter().any(|d| d.message.contains("already declared")),
        "{:?}",
        diags.iter().map(|d| &d.message).collect::<Vec<_>>()
    );
}

/// GH #2452: a locus's `fn` members declare each name once; the second
/// `label` is the error, naming the first.
#[test]
fn a_locus_method_declared_twice_is_an_error() {
    let src = r#"
        locus Counter {
            params { n: Int = 0; }
            fn label() -> String { return "first"; }
            fn label() -> String { return "second"; }
        }
        fn main() { let c = Counter { }; println(c.label()); }
    "#;
    let hit = diag_naming(src, "method `label` is already declared in locus `Counter`");
    let second = src.rfind("fn label()").expect("the second declaration");
    assert_eq!(hit.span.start.0 as usize, second + "fn ".len(), "at the second declaration");
}

/// Downstream handoff: a match arm every pattern of which an
/// earlier unguarded arm already matches never runs, and was silent: two
/// `"attach"` arms in a forty-arm command dispatch, the second dead since
/// it was written. It is an error at the dead arm, naming the one that
/// matches first.
fn dead_arm(src: &str) -> hale_syntax::error::Diag {
    let prog = parse_source(src).expect("parse");
    let diags = check_program(&prog);
    let hit = diags
        .iter()
        .find(|d| d.message.contains("this arm never runs"))
        .unwrap_or_else(|| panic!("expected a dead-arm error, got: {:?}", diags.iter().map(|d| &d.message).collect::<Vec<_>>()))
        .clone();
    assert!(hit.related.iter().any(|r| r.label.contains("the arm that matches first")), "{:?}", hit.related);
    hit
}

fn no_dead_arm(src: &str) {
    let prog = parse_source(src).expect("parse");
    let diags = check_program(&prog);
    assert!(
        !diags.iter().any(|d| d.message.contains("this arm never runs")),
        "{:?}",
        diags.iter().map(|d| &d.message).collect::<Vec<_>>()
    );
}

#[test]
fn a_string_arm_repeated_is_an_error_at_the_second() {
    let src = "fn run(verb: String) -> String {\n    return match verb {\n        \"attach\" -> \"follow\",\n        \"auto\" | \"approve\" -> \"approve\",\n        \"attach\" -> \"session\",\n        _ -> \"unknown\",\n    };\n}\nfn main() { println(run(\"attach\")); }\n";
    let hit = dead_arm(src);
    assert_eq!(hit.span.line_col(src).0, 5, "at the dead arm: {:?}", hit.span);
    assert_eq!(hit.related[0].span.line_col(src).0, 3, "naming the first: {:?}", hit.related);
    assert!(hit.message.contains("`\"attach\"`"), "{}", hit.message);
}

#[test]
fn a_variant_arm_repeated_is_an_error_in_either_spelling() {
    let src = "type Kind = enum { A, B };\nfn label(k: Kind) -> String {\n    return match k {\n        .A -> \"first\",\n        .B -> \"b\",\n        .A -> \"second\",\n    };\n}\nfn main() { println(label(Kind::A)); }\n";
    let hit = dead_arm(src);
    assert_eq!(hit.span.line_col(src).0, 6, "{:?}", hit.span);
    let src = "type Kind = enum { A, B };\nfn label(k: Kind) -> String {\n    return match k {\n        Kind::A -> \"first\",\n        Kind::B -> \"b\",\n        Kind::A -> \"second\",\n    };\n}\nfn main() { println(label(Kind::A)); }\n";
    dead_arm(src);
}

#[test]
fn an_arm_after_a_catch_all_and_an_or_arm_all_of_whose_alternatives_are_taken_are_dead() {
    let src = "fn f(n: Int) -> Int {\n    return match n {\n        1 -> 10,\n        2 -> 20,\n        2 | 1 -> 30,\n        _ -> 0,\n    };\n}\nfn main() { println(f(1)); }\n";
    let hit = dead_arm(src);
    assert_eq!(hit.span.line_col(src).0, 5, "{:?}", hit.span);
    let src = "fn f(n: Int) -> Int {\n    return match n {\n        _ -> 0,\n        3 -> 30,\n    };\n}\nfn main() { println(f(1)); }\n";
    dead_arm(src);
}

#[test]
fn a_guarded_earlier_arm_and_a_partly_new_or_arm_leave_an_arm_live() {
    // a guard can fail, so the same pattern again is reachable
    no_dead_arm("fn f(n: Int, b: Bool) -> Int {\n    return match n {\n        1 if b -> 10,\n        1 -> 11,\n        _ -> 0,\n    };\n}\nfn main() { println(f(1, false)); }\n");
    // `2` is new, so the arm runs for it (the `1` alternative is the warning's)
    no_dead_arm("fn f(n: Int) -> Int {\n    return match n {\n        1 -> 10,\n        1 | 2 -> 20,\n        _ -> 0,\n    };\n}\nfn main() { println(f(2)); }\n");
}

#[test]
fn an_if_let_without_else_is_not_a_dead_arm() {
    // the parser adds a `_` arm for the missing `else`; it is no arm of the source
    no_dead_arm("fn main() {\n    let n = 3;\n    if let value = n { println(to_string(value)); }\n}\n");
    no_dead_arm("type K = enum { A, B };\nfn main() {\n    let k = K::A;\n    if let K::A = k { println(\"a\"); } else { println(\"b\"); }\n}\n");
}

#[test]
fn a_catch_all_after_arms_covering_the_type_is_warned() {
    let src = "fn f(b: Bool) -> Int {\n    return match b {\n        true | false -> 1,\n        _ -> 2,\n    };\n}\nfn main() { println(f(true)); }\n";
    let prog = parse_source(src).expect("parse");
    let diags = check_program(&prog);
    assert!(
        diags.iter().any(|d| d.message.contains("the `_` arm never runs") && d.message.contains("`Bool`")),
        "{:?}",
        diags.iter().map(|d| &d.message).collect::<Vec<_>>()
    );
    no_dead_arm(src);
}

#[test]
fn a_fallback_after_a_variant_with_a_literal_inside_stays_live() {
    let live = "type Code = enum { Num(Int), Missing };\nfn f(c: Code) -> Int {\n    return match c {\n        Code::Num(0) -> 10,\n        Code::Missing -> 20,\n        _ -> 30,\n    };\n}\nfn main() { println(f(Code::Num(1))); }\n";
    let prog = parse_source(live).expect("parse");
    let diags = check_program(&prog);
    assert!(!diags.iter().any(|d| d.message.contains("arm never runs")), "{:?}", diags.iter().map(|d| &d.message).collect::<Vec<_>>());
    let dead = "type Code = enum { Num(Int), Missing };\nfn f(c: Code) -> Int {\n    return match c {\n        Code::Num(_) -> 10,\n        Code::Missing -> 20,\n        _ -> 30,\n    };\n}\nfn main() { println(f(Code::Num(1))); }\n";
    let prog = parse_source(dead).expect("parse");
    let diags = check_program(&prog);
    assert!(diags.iter().any(|d| d.message.contains("the `_` arm never runs")), "{:?}", diags.iter().map(|d| &d.message).collect::<Vec<_>>());
}

#[test]
fn a_fallback_in_a_generic_fn_stays_live() {
    let src = "fn choose<T>(c: T) -> Int {\n    return match c { 0 -> 10, _ -> 30 };\n}\nfn main() { println(choose(1)); }\n";
    let prog = parse_source(src).expect("parse");
    let diags = check_program(&prog);
    assert!(!diags.iter().any(|d| d.message.contains("arm never runs")), "{:?}", diags.iter().map(|d| &d.message).collect::<Vec<_>>());
}

#[test]
fn a_fallback_over_a_generic_enums_instance_stays_live() {
    let src = "type Value<T> = enum { Some(T), None };\nfn choose(v: Value<Int>) -> Int {\n    return match v { .Some(x) -> x, _ -> 30 };\n}\nfn main() { println(choose(Value_Int::None)); }\n";
    let prog = parse_source(src).expect("parse");
    let diags = check_program(&prog);
    assert!(!diags.iter().any(|d| d.message.contains("arm never runs")), "{:?}", diags.iter().map(|d| &d.message).collect::<Vec<_>>());
}
