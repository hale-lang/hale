//! GH #2228: the claim walk types a method call's receiver from the
//! check's answer where the allocation summary cannot type it from the
//! syntax: a call's result, an `or`-unwrapped call, an `if` whose
//! branches are interface-typed, an element of an array of loci. Each
//! failed closed ("cannot be certified … on a receiver the compiler cannot
//! type"), though the checker had typed it. Now each resolves to what the
//! call reaches: a claim holds where nothing reaches the class, and is
//! violated, with a witness through the call, where something does. A
//! receiver the check gave no type is still opaque (the control).

#[path = "support/entries.rs"]
mod entries;
use hale_syntax::parse_source;

fn diags(src: &str) -> Vec<String> {
    let program = parse_source(src).expect("parse");
    entries::check_program(&program).into_iter().map(|d| d.message).collect()
}

/// The issue's program: four receivers whose type the checker knows.
const FOUR: &str = r#"
effect touching;
@effects(is: { touching })
fn touch() -> Int { return 1; }

interface Offer { fn take() -> Int; }
locus Small { params { n: Int = 1; } fn take() -> Int { return self.n; } }
locus Large { params { n: Int = 2; } fn take() -> Int { return LARGE; } }

locus Puller { params { n: Int = 0; } fn close() -> Int { return PULLER; } }

locus Pool {
    params { ps: [Puller; 2] = [Puller { }; 2]; }
    fn close_one(i: Int) -> Int { return self.ps[i].close(); }
}

fn record(reg: std::metrics::Registry) {
    std::metrics::gauge(reg, "depth", std::metrics::Labels { }).set(1.0);
}

fn first_line(path: String) -> String {
    let f = std::io::file::open(path, "r") or { return ""; };
    return f.read_line();
}

fn large() -> Offer { return Large { }; }
fn small() -> Offer { return Small { }; }
fn pick(big: Bool) -> Int {
    let o = if big { large() } else { small() };
    return o.take();
}

group a = { record };
group b = { first_line };
group c = { pick };
group d = { Pool };

main locus App {
    params { pool: Pool = Pool { }; }
    claims {
        a_holds_no_secret: forbid reaches(a, effects(secret_use));
        b_holds_no_secret: forbid reaches(b, effects(secret_use));
        c_holds_no_secret: forbid reaches(c, effects(secret_use));
        d_holds_no_secret: forbid reaches(d, effects(secret_use));
        CLAIM
    }
}

fn main() { App { }; }
"#;

fn four(large: &str, puller: &str, claim: &str) -> String {
    FOUR.replace("LARGE", large).replace("PULLER", puller).replace("CLAIM", claim)
}

#[test]
fn the_four_receivers_are_typed_and_the_claims_hold() {
    let ds = diags(&four("self.n", "self.n", ""));
    assert!(!ds.iter().any(|m| m.contains("cannot be certified") || m.contains("violated")), "{ds:#?}");
}

/// (a) a stdlib call's result and (b) an `or`-unwrapped stdlib call reach
/// the stdlib methods they call: `read_line` reads the file, so a claim
/// forbidding `syscall` from `b` is violated through it, not uncertified.
#[test]
fn a_stdlib_result_and_an_unwrapped_call_reach_what_they_call() {
    let ds = diags(&four("self.n", "self.n", "b_no_syscall: forbid reaches(b, effects(syscall));"));
    let hit = ds.iter().find(|m| m.contains("claim `b_no_syscall`")).unwrap_or_else(|| panic!("{ds:#?}"));
    assert!(hit.contains("violated") && hit.contains("first_line"), "{hit}");
    assert!(!ds.iter().any(|m| m.contains("cannot be certified")), "{ds:#?}");
}

/// (c) an interface-typed branch value dispatches to the conformers, as a
/// typed interface value does: `Large::take` touches, so `c` reaches it.
#[test]
fn an_interface_typed_branch_dispatches_to_its_conformers() {
    let ds = diags(&four("touch()", "self.n", "c_quiet: forbid reaches(c, effects(touching));"));
    let hit = ds.iter().find(|m| m.contains("claim `c_quiet`")).unwrap_or_else(|| panic!("{ds:#?}"));
    assert!(hit.contains("violated") && hit.contains("`pick`") && hit.contains("Large::take"), "{hit}");
}

/// (d) an element of an array of loci is the element type's method:
/// `Puller::close` touches, so `d` reaches it.
#[test]
fn an_array_element_is_its_element_types_method() {
    let ds = diags(&four("self.n", "touch()", "d_quiet: forbid reaches(d, effects(touching));"));
    let hit = ds.iter().find(|m| m.contains("claim `d_quiet`")).unwrap_or_else(|| panic!("{ds:#?}"));
    assert!(hit.contains("violated") && hit.contains("Pool::close_one") && hit.contains("Puller::close"), "{hit}");
}

/// The control: the type comes from the check. The same program summarized
/// with no check beside it leaves the four calls' receivers untyped, and
/// such a call is the backstop's unknown, so whatever reaches it still
/// fails closed.
#[test]
fn a_receiver_the_check_did_not_type_stays_opaque() {
    let program = parse_source(&four("self.n", "self.n", "")).expect("parse");
    let mut programs = std::collections::BTreeMap::new();
    programs.insert("app.hl".to_string(), &program);
    let bundle = hale_types::symbol::Bundle::new(programs);
    let alone = hale_types::alloc_summary::summarize_identified(&[(&program, &bundle.snapshot)], &[]);
    let opaque: std::collections::BTreeSet<String> = alone
        .fns
        .iter()
        .flat_map(|(k, f)| {
            f.calls.iter().filter(|c| c.opaque_method_call()).map(move |c| {
                let name = match &c.callee {
                    hale_types::alloc_summary::Callee::Resolved(to) => to.fn_name.clone(),
                    hale_types::alloc_summary::Callee::Unresolved(n) => n.clone(),
                };
                format!("{}:{}", k.display(), name)
            })
        })
        .collect();
    for want in ["record:set", "first_line:read_line", "pick:take", "Pool::close_one:close"] {
        assert!(opaque.contains(want), "{want} is opaque without the check's answer: {opaque:?}");
    }
}

/// GH #2361: a quantity's dialect conversion, `x.split(u)`, is no call
/// the walk could follow (the checker types it, lowering emits it
/// inline), so a fn that uses one is no untyped-receiver hole: a claim
/// over it certifies, and the program has no diagnostic at all. Before,
/// "calls `split` on a receiver the compiler cannot type" refused the
/// claim, and the remedy it named (bind the receiver to a typed local)
/// was already the program's shape. An unrelated locus declaring its own
/// `split` changes nothing: the rule reads the receiver, not the
/// program's method names (review), and that locus's own `split` on a
/// receiver typed as it stays a real edge.
#[test]
fn a_quantity_conversion_method_is_no_untyped_receiver() {
    let body = r#"
fn minutes_of(d: Duration) -> Int {
    let (mins, rest) = d.split(1min);
    return mins;
}

group e = { minutes_of };

main locus App {
    claims {
        e_holds_no_secret: forbid reaches(e, effects(secret_use));
    }
}

fn main() { App { }; }
"#;
    let ds = diags(body);
    assert!(ds.is_empty(), "a quantity's split must not hole the walk, and the fixture must check: {ds:?}");

    let with_other = format!("locus Other {{ fn split(x: Int) -> Int {{ return x; }} }}\n{body}");
    let ds = diags(&with_other);
    assert!(ds.is_empty(), "an unrelated locus's `split` must not change the answer: {ds:?}");
}

/// Review of GH #2361: a locus's own `split`, called on a receiver the
/// summary cannot type from the syntax (an array's element), is still the
/// method it is: with the check's receiver type the claim reports the
/// violation through it, and without any receiver type it stays an
/// unknown call, never a conversion. Only a `split` the check resolved as
/// a quantity's is cleared.
#[test]
fn a_locus_split_on_an_untyped_receiver_is_still_its_method() {
    let src = r#"
effect touching;
@effects(is: { touching })
fn touch() -> Int { return 1; }

locus Puller { params { n: Int = 0; } fn split(x: Int) -> Int { return touch() + x; } }

locus Pool {
    params { ps: [Puller; 2] = [Puller { }; 2]; }
    fn split_one(i: Int) -> Int { return self.ps[i].split(i); }
}

group d = { Pool };

main locus App {
    params { pool: Pool = Pool { }; }
    claims {
        d_touches_nothing: forbid reaches(d, effects(touching));
    }
}

fn main() { App { }; }
"#;
    let ds = diags(src);
    assert!(
        ds.iter().any(|d| d.contains("d_touches_nothing") && d.contains("Puller::split")),
        "the claim must be violated through Puller::split: {ds:?}"
    );
}
