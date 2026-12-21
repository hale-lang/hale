//! GH #734: a locus member may not be spelled like a member the
//! compiler injects.
//!
//! `children` (the accept'd-child collection), `k_max` (F.16
//! budget quotient) and `draining` (F.27 drain flag) are
//! resolved ahead of anything a locus declares, in both the
//! checker's `field_ty` and codegen's field lowering. A locus that
//! declared one of those names therefore had a member it could
//! never read back, and the failure landed somewhere else:
//!
//! - `params { children: Int = 3; }` + `return self.children`
//!   reported `return: expected Int, got [?]` at the RETURN — the
//!   synthetic collection's type, with nothing pointing at the
//!   declaration (the reproducer in the issue, from a downstream
//!   handoff building recursive ownership);
//! - `params { k_max: Float = 7.5; }` typechecked clean, because
//!   the synthetic `k_max` is a Float too, and failed only at
//!   codegen with `k_max requires param B on locus Holder` — a
//!   message about params the program never wrote.
//!
//! The names are now reserved at the declaration, so the error sits
//! on the line that has to change and a collision never reaches
//! codegen. Loci that legitimately accept children are untouched:
//! the synthetic members keep their meaning, they just cannot be
//! shadowed.

#[path = "support/entries.rs"]
mod entries;
use hale_syntax::parse_source;
use entries::check_program;

/// The GH #734 reserved-member diagnostics raised for `src`.
fn reserved_diags(src: &str) -> Vec<(String, String)> {
    let prog = parse_source(src).expect("parse failed");
    check_program(&prog)
        .into_iter()
        .filter(|d| d.message.contains("is a reserved locus member"))
        .map(|d| (d.message.clone(), d.span.slice(src).to_string()))
        .collect()
}

const ISSUE_REPRODUCER: &str = r#"
locus Holder {
    params { children: Int = 3; }
    fn read() -> Int { return self.children; }
}
fn main() { let h = Holder { }; println(h.read()); }
"#;

#[test]
fn a_params_field_named_children_is_rejected_at_its_declaration() {
    let hits = reserved_diags(ISSUE_REPRODUCER);
    assert_eq!(
        hits.len(),
        1,
        "exactly one reserved-member diagnostic: {hits:?}"
    );
    let (msg, at) = &hits[0];
    // Located AT the declaration — the span covers the declared
    // name, not the `return self.children` that used to be the only
    // thing reported.
    assert_eq!(at, "children", "span points at the declared name: {msg}");
    assert!(
        msg.starts_with("params field `children`:"),
        "names what was declared: {msg}"
    );
    assert!(
        msg.contains("accept'd-child collection"),
        "identifies the synthetic member it collides with: {msg}"
    );
    assert!(
        msg.contains("Rename it (`own_children`, say)"),
        "offers a usable workaround: {msg}"
    );
}

#[test]
fn every_synthetic_member_name_is_reserved_for_params_fields() {
    for (name, phrase) in [
        ("children", "accept'd-child collection"),
        ("k_max", "F.16 budget quotient"),
        ("draining", "F.27 drain flag"),
    ] {
        let src = format!(
            "locus Holder {{ params {{ {name}: Int = 3; }} run() {{ }} }}\n\
             fn main() {{ Holder {{ }}; }}\n"
        );
        let hits = reserved_diags(&src);
        assert_eq!(hits.len(), 1, "`{name}` is reserved: {hits:?}");
        assert!(
            hits[0].0.starts_with(&format!("params field `{name}`:"))
                && hits[0].0.contains(phrase),
            "`{name}` diagnostic explains the collision: {}",
            hits[0].0
        );
    }
}

#[test]
fn methods_and_capacity_slots_are_reserved_too() {
    // A method is reachable as `self.<name>()` today, but the read
    // spelling `self.<name>` is the synthetic member's, so the two
    // cannot share a name either.
    for name in ["children", "k_max", "draining"] {
        let src = format!(
            "locus Holder {{\n\
             \x20   params {{ n: Int = 3; }}\n\
             \x20   fn {name}() -> Int {{ return self.n; }}\n\
             }}\n\
             fn main() {{ Holder {{ }}; }}\n"
        );
        let hits = reserved_diags(&src);
        assert_eq!(hits.len(), 1, "method `{name}` is reserved: {hits:?}");
        assert!(
            hits[0].0.starts_with(&format!("method `{name}`:")),
            "names the member kind: {}",
            hits[0].0
        );
        assert_eq!(hits[0].1, name, "span points at the method name");
    }

    // F.22 capacity slots are read as `self.<slot>` as well.
    let src = r#"
@form(vec)
locus Bag {
    params { n: Int = 0; }
    capacity { heap children of Int; }
}
fn main() { Bag { }; }
"#;
    let hits = reserved_diags(src);
    assert_eq!(hits.len(), 1, "capacity slot is reserved: {hits:?}");
    assert!(
        hits[0].0.starts_with("capacity slot `children`:"),
        "names the member kind: {}",
        hits[0].0
    );
}

/// The synthetic members themselves keep working: a locus that
/// `accept`s a child type still iterates and counts `self.children`
/// with no diagnostic at all.
#[test]
fn an_accepting_parent_still_reads_self_children() {
    let src = r#"
locus Child {
    params { id: Int = 0; }
    fn id_of() -> Int { return self.id; }
}

locus Parent {
    params { made: Int = 0; }
    accept(c: Child) { }
    fn spawn(n: Int) {
        Child { id: n };
        self.made = self.made + 1;
    }
    fn total() -> Int {
        let mut sum = 0;
        for c in self.children {
            sum = sum + c.id_of();
        }
        return sum;
    }
    fn how_many() -> Int { return self.children.count; }
}

fn main() {
    let p = Parent { };
    p.spawn(4);
    p.spawn(5);
    println(p.total());
    println(p.how_many());
}
"#;
    let prog = parse_source(src).expect("parse failed");
    let diags = check_program(&prog);
    assert!(
        diags.is_empty(),
        "an accepting parent checks clean: {:?}",
        diags.iter().map(|d| &d.message).collect::<Vec<_>>()
    );
}

/// A `type` is not a locus: it carries no synthetic members, so a
/// struct field named `children` stays legal (the rule is about the
/// locus namespace, not the spelling).
#[test]
fn a_struct_field_named_children_is_untouched() {
    let src = r#"
type Node { children: Int; }
fn main() {
    let n = Node { children: 2 };
    println(n.children);
}
"#;
    assert!(
        reserved_diags(src).is_empty(),
        "type fields are not locus members"
    );
}

/// k_max is one synthetic field, but evaluating it reads four real params.
/// Missing and incompatible inputs fail at the read, on either receiver.
#[test]
fn budget_reads_need_the_parameters_they_load() {
    let good = r#"
type Weight = Float;
locus Room {
    params { B: Int = 100; c: Float = 10.0; sigma: Int = 1; phi: Weight = 0.5; }
    fn read() -> Float { return self.k_max; }
}
fn main() { let r = Room { }; println(r.k_max, r.read()); }
"#;
    let check = |src: &str| check_program(&parse_source(src).unwrap());
    assert!(check(good).is_empty(), "{:?}", check(good));
    for (from, to, required) in [
        ("B: Int = 100;", "", "B"),
        ("c: Float = 10.0;", "c: Bool = true;", "c"),
        ("sigma: Int = 1;", "sigma: String = \"s\";", "sigma"),
        ("phi: Weight = 0.5;", "phi: Int = 1;", "phi"),
    ] {
        let src = good.replace(from, to);
        let ds = check(&src);
        assert_eq!(ds.len(), 2, "{required}: {ds:?}");
        for d in &ds {
            assert!(d.message.contains(&format!("`k_max` requires param `{required}`")), "{d:?}");
            assert_eq!(d.span.slice(&src), "k_max");
        }
    }
}

#[test]
fn budget_reads_in_defaults_need_all_inputs_initialized() {
    let early = r#"
locus Meter {
    params {
        B: Float = 7.0;
        c: Int = 2;
        sigma: Int = 1;
        limit: Float = self.k_max;
        phi: Float = 0.5;
    }
}
fn main() { Meter { }; }
"#;
    let ds = check_program(&parse_source(early).unwrap());
    assert_eq!(ds.len(), 1, "{ds:?}");
    assert!(ds[0].message.contains("reads `phi` before it is initialized"), "{ds:?}");
    let split = early.replace("phi: Float", "} params { phi: Float");
    let ds = check_program(&parse_source(&split).unwrap());
    assert_eq!(ds.len(), 1, "{ds:?}");
    assert!(ds[0].message.contains("reads `phi` before it is initialized"), "{ds:?}");
    let ready = early.replace("limit: Float = self.k_max;", "")
        .replace("phi: Float = 0.5;", "phi: Float = 0.5; limit: Float = self.k_max;");
    let ds = check_program(&parse_source(&ready).unwrap());
    assert!(ds.is_empty(), "{ds:?}");
}

#[test]
fn budget_inputs_are_needed_only_for_a_locus_budget_read() {
    let src = r#"
type Quote { k_max: String; }
locus Box { params { phi: Bool = true; } }
fn main() { Box { }; let q = Quote { k_max: "ok" }; println(q.k_max); }
"#;
    let ds = check_program(&parse_source(src).unwrap());
    assert!(ds.is_empty(), "{ds:?}");
}

#[test]
fn budget_reads_use_the_concrete_locus_parameter_types() {
    let src = r#"
locus Pool<T> {
    params { B: Int = 7; c: T; sigma: Int = 1; phi: Float = 0.25; }
    fn limit() -> Float { return self.k_max; }
}
fn main() {
    let p: Pool<Int> = Pool { c: 2 };
    println(p.k_max, p.limit());
}
"#;
    let ds = check_program(&parse_source(src).unwrap());
    assert!(ds.is_empty(), "{ds:?}");
    let inferred = src.replace("B: Int = 7;", "B = true;");
    let ds = check_program(&parse_source(&inferred).unwrap());
    assert_eq!(ds.len(), 2, "{ds:?}");
    assert!(ds.iter().all(|d| d.message.contains("param `B`") && d.message.contains("Bool")), "{ds:?}");
    let bad = src.replace("Pool<Int>", "Pool<Bool>").replace("c: 2", "c: true");
    let ds = check_program(&parse_source(&bad).unwrap());
    assert_eq!(ds.len(), 2, "{ds:?}");
    assert!(ds.iter().all(|d| d.message.contains("param `c`") && d.message.contains("Bool")), "{ds:?}");
}

#[test]
fn a_budget_read_obeys_the_parameter_access_rules() {
    let src = r#"
@sealed locus Meter {
    params { B: Int = 50; c: Int = 5; sigma: Int = 10; phi: Float = 0.75; }
    fn limit() -> Float { return self.k_max; }
}
fn main() { let m = Meter { }; println(m.k_max); }
"#;
    let ds = check_program(&parse_source(src).unwrap());
    assert_eq!(ds.len(), 4, "{ds:?}");
    for field in ["B", "c", "sigma", "phi"] {
        assert!(ds.iter().any(|d| d.message.contains(&format!("Meter.{field}")) && d.span.slice(src) == "m.k_max"));
    }
    let via_method = src.replace("m.k_max", "m.limit()");
    let ds = check_program(&parse_source(&via_method).unwrap());
    assert!(ds.is_empty(), "{ds:?}");
}

#[test]
fn a_locus_budget_is_computed_on_read_and_has_no_storage() {
    let src = r#"
locus Sink {
    params { B: Int = 100; c: Int = 10; sigma: Int = 4; phi: Float = 0.0; }
    fn reset() { self.k_max = 1.0; }
}
fn main() { Sink { }; }
"#;
    let ds = check_program(&parse_source(src).unwrap());
    assert_eq!(ds.len(), 1, "{ds:?}");
    assert!(ds[0].message.contains("`k_max` is computed"), "{ds:?}");
}
