//! GH #382 follow-up review: the topology artifact must record the
//! untyped-receiver unknown class — it changes claim evaluation
//! (the fail-closed backstop), so leaving it out of the hashed
//! model half reopened the model/hash mismatch: introducing
//! `Bridge { }.hop(n)` could flip a claim while `shape_hash`
//! stayed identical.

use std::process::Command;

fn dump(src: &str, tag: &str) -> String {
    let path = std::env::temp_dir().join(format!(
        "hale_artifact_unknowns_{}_{}.hl",
        std::process::id(),
        tag
    ));
    std::fs::write(&path, src).expect("write program");
    let out = Command::new(env!("CARGO_BIN_EXE_hale"))
        .arg("check")
        .arg(&path)
        .arg("--dump-topology")
        .output()
        .expect("run hale check");
    let _ = std::fs::remove_file(&path);
    String::from_utf8_lossy(&out.stdout).to_string()
}

const TYPED: &str = r#"
locus B { fn work(n: Int) -> Int { return n * 2; } }
locus Bridge {
    params { b: B = B { }; }
    fn hop(n: Int) -> Int { return self.b.work(n); }
}
locus A {
    params { br: Bridge = Bridge { }; }
    fn go(n: Int) -> Int { return self.br.hop(n); }
}
group a_side = { A };
group b_side = { B };
main locus App {
    params { a: A = A { }; }
    claims { iso: forbid reaches(a_side, b_side); }
}
fn main() { App { }; }
"#;

fn untyped() -> String {
    // Same program, but A reaches a generic Bridge through an element of
    // an array of its instances: a receiver neither the walk nor the
    // check's rows type (literals, chained fields, call results, branch
    // values and, since GH #2228, an element of an array of plain loci
    // all resolve).
    TYPED
        .replace("locus Bridge {", "locus Bridge<T> {")
        .replace("    params { b: B = B { }; }\n    fn hop", "    params { v: T; b: B = B { }; }\n    fn hop")
        .replace(
            "params { br: Bridge = Bridge { }; }\n    fn go(n: Int) -> Int { return self.br.hop(n); }",
            "fn go(n: Int) -> Int { let br: Bridge<Int> = Bridge { v: 1 }; let xs = [br]; return xs[0].hop(n); }",
        )
}

fn shape_hash(artifact: &str) -> String {
    artifact
        .lines()
        .find(|l| l.contains("\"shape_hash\""))
        .expect("shape_hash line")
        .to_string()
}

/// The untyped-receiver edge appears in `unknowns` with the callee
/// name, so an outside evaluator can apply the same fail-closed
/// rule.
#[test]
fn the_artifact_records_the_untyped_receiver_unknown() {
    let art = dump(&untyped(), "untyped");
    assert!(
        art.contains("untyped_receiver_call:hop")
            && art.contains("\"A::go\""),
        "the unknown must be recorded with its callee:\n{}",
        art
    );
    let art = dump(TYPED, "typed");
    assert!(
        !art.contains("untyped_receiver_call"),
        "a fully-typed program records no such unknown:\n{}",
        art
    );
}

/// Introducing the untyped edge changes `shape_hash` — the unknown
/// lives inside the hashed model half. What it leaves out keeps it: the
/// text around the model (a comment that moves every span), the file's
/// path (each dump writes its own) and a law row (a claim renamed).
#[test]
fn an_untyped_receiver_edge_changes_shape_hash() {
    let typed = dump(TYPED, "hash_typed");
    let untyped = dump(&untyped(), "hash_untyped");
    assert_ne!(
        shape_hash(&typed),
        shape_hash(&untyped),
        "the unknown class must be part of the shape identity"
    );
    let rewritten = format!("// a comment that moves every span\n{}", TYPED.replace("iso:", "apart:"));
    assert_eq!(
        shape_hash(&typed),
        shape_hash(&dump(&rewritten, "hash_rewritten")),
        "a comment, another path and a renamed claim are no part of the shape identity"
    );
}

// ---- #392: interface dispatch in the artifact ----------------------

const DISPATCHED: &str = r#"
interface Notifier { fn notify(n: Int) -> Int; }
locus Email { fn notify(n: Int) -> Int { return n; } }
type Route { handler: Notifier; }
locus A {
    fn go(n: Int) -> Int {
        let r = Route { handler: Email { } };
        return r.handler.notify(n);
    }
}
group a_side = { A };
group sinks = { Email };
main locus App {
    params { a: A = A { }; }
    claims { iso: forbid reaches(a_side, sinks); }
}
fn main() { App { }; }
"#;

/// A dispatch WITH conformers is fanned out to ordinary resolved
/// call edges — the artifact's call relation carries them, and no
/// unknown row appears.
#[test]
fn a_conforming_dispatch_appears_as_call_edges_not_unknowns() {
    let art = dump(DISPATCHED, "dispatched");
    assert!(
        art.contains(
            r#"{"from": "A::go", "to": "Email::notify", "via_interface": "Notifier"}"#
        ),
        "the fanned-out edge must land in the call relation, tagged \
         with its interface:\n{}",
        art
    );
    assert!(
        !art.contains("uninhabited_interface_call")
            && !art.contains("untyped_receiver_call"),
        "a resolved dispatch is not an unknown:\n{}",
        art
    );
}

/// An interface nothing conforms to records its own unknown class —
/// with the interface AND callee named, so an outside evaluator can
/// apply the same fail-closed rule — and it changes `shape_hash`.
#[test]
fn an_uninhabited_interface_call_is_an_unknown_and_changes_the_hash()
{
    // The interface must be uninhabited in a program that still
    // TYPECHECKS. The obvious construction — take `DISPATCHED` and
    // rename `Email::notify` — does not: `Route { handler: Email { } }`
    // then stores a non-conformer in a `Notifier` field, which is a
    // type error ("locus `Email` does not satisfy interface
    // `Notifier`"). An artifact is only emitted for a program whose
    // model is sound, so that construction produced no artifact at
    // all and this test was asserting against an empty string.
    //
    // Take the interface as a PARAMETER instead. The body is
    // checkable, nothing conforms, and the call site is dead in this
    // build — which is exactly the case the unknown class exists to
    // record. The method is not called `send`: conformance here is
    // name + arity over every locus, and the stdlib's
    // `std::io::tcp::Stream::send` would count as a conformer.
    const UNINHABITED: &str = r#"
interface Notifier { fn notify(n: Int) -> Int; }
locus Email { fn deliver(n: Int) -> Int { return n; } }
locus A {
    fn go(x: Notifier, n: Int) -> Int {
        return x.notify(n);
    }
}
group a_side = { A };
group sinks = { Email };
main locus App {
    params { a: A = A { }; }
    claims { iso: forbid reaches(a_side, sinks); }
}
fn main() { App { }; }
"#;
    let art = dump(UNINHABITED, "uninhabited");
    assert!(
        art.contains("uninhabited_interface_call:Notifier.notify")
            && art.contains("\"A::go\""),
        "the unknown must name the interface and callee:\n{}",
        art
    );
    assert_ne!(
        shape_hash(&dump(DISPATCHED, "hash_inhabited")),
        shape_hash(&art),
        "losing the last conformer must change the shape identity"
    );
}
