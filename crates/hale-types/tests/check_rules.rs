//! The checker's rules over one program: the binding entries' `where`
//! matrix, the typing and form rules, and the unowned-subscriber rule.
//! These were `hale-types`' unit tests, checking a bare bundle through
//! the crate's own entries; a unit test cannot reach the frontend, so
//! they check through the snapshot from here (`support/entries.rs`,
//! F.40 phase 4, T3), each module and test under its old name.

use std::collections::BTreeMap;

use hale_syntax::ast::Program;
use hale_syntax::Diag;
use hale_types::Bundle;

#[path = "support/entries.rs"]
mod entries;
use entries::{check_bundle, check_bundle_opts, check_program};

mod binding_constraint_tests {
    //! Form K4a (2026-05-20): typecheck-time validity matrix
    //! for the `where ...` clause on binding entries.

    use super::*;
    use hale_syntax::parse_source;

    fn check(src: &str) -> Vec<Diag> {
        let p = parse_source(src).expect("parses");
        check_program(&p)
    }

    #[test]
    fn unix_with_intra_machine_is_clean() {
        let src = r#"
            type Ping { n: Int; }
            topic Evt { payload: Ping; }
            locus Pub { bus { publish Evt; } }
            main locus App {
                accept(p: Pub) { }
                bindings {
                    Evt: unix("/tmp/evt.sock") where intra_machine;
                }
            }
        "#;
        let diags = check(src);
        assert!(
            !diags.iter().any(|d| d.message.contains("`where`")
                || d.message.contains("intra_machine")
                || d.message.contains("zero_copy")),
            "unix + intra_machine should be clean, got: {:?}",
            diags
        );
    }

    #[test]
    fn unix_with_zero_copy_rejected() {
        let src = r#"
            type Ping { n: Int; }
            topic Evt { payload: Ping; }
            locus Pub { bus { publish Evt; } }
            main locus App {
                accept(p: Pub) { }
                bindings {
                    Evt: unix("/tmp/evt.sock") where zero_copy;
                }
            }
        "#;
        let diags = check(src);
        assert!(
            diags.iter().any(|d| d.message.contains("`unix` transport memcpys")
                && d.message.contains("zero_copy")),
            "expected unix + zero_copy rejection, got: {:?}",
            diags
        );
    }

    #[test]
    fn unix_with_cross_machine_rejected() {
        let src = r#"
            type Ping { n: Int; }
            topic Evt { payload: Ping; }
            locus Pub { bus { publish Evt; } }
            main locus App {
                accept(p: Pub) { }
                bindings {
                    Evt: unix("/tmp/evt.sock") where cross_machine;
                }
            }
        "#;
        let diags = check(src);
        assert!(
            diags.iter().any(|d| d.message.contains("host-local")
                && d.message.contains("cross_machine")),
            "expected unix + cross_machine rejection, got: {:?}",
            diags
        );
    }

    #[test]
    fn unix_with_intra_process_rejected() {
        let src = r#"
            type Ping { n: Int; }
            topic Evt { payload: Ping; }
            locus Pub { bus { publish Evt; } }
            main locus App {
                accept(p: Pub) { }
                bindings {
                    Evt: unix("/tmp/evt.sock") where intra_process;
                }
            }
        "#;
        let diags = check(src);
        assert!(
            diags.iter().any(|d| d.message.contains("crosses OS process")
                && d.message.contains("intra_process")),
            "expected unix + intra_process rejection, got: {:?}",
            diags
        );
    }

    #[test]
    fn zero_copy_plus_cross_machine_rejected() {
        // Internal contradiction, fires before transport-
        // specific checks.
        let src = r#"
            type Ping { n: Int; }
            topic Evt { payload: Ping; }
            locus Pub { bus { publish Evt; } }
            main locus App {
                accept(p: Pub) { }
                bindings {
                    Evt: unix("/tmp/evt.sock") where zero_copy, cross_machine;
                }
            }
        "#;
        let diags = check(src);
        assert!(
            diags.iter().any(|d| d.message.contains("contradict")
                && d.message.contains("zero_copy")
                && d.message.contains("cross_machine")),
            "expected zero_copy + cross_machine contradiction diag, got: {:?}",
            diags
        );
    }

    #[test]
    fn multiple_scope_constraints_rejected() {
        let src = r#"
            type Ping { n: Int; }
            topic Evt { payload: Ping; }
            locus Pub { bus { publish Evt; } }
            main locus App {
                accept(p: Pub) { }
                bindings {
                    Evt: unix("/tmp/evt.sock") where intra_machine, intra_process;
                }
            }
        "#;
        let diags = check(src);
        assert!(
            diags.iter().any(|d| d.message.contains("multiple scope constraints")),
            "expected multiple-scope diag, got: {:?}",
            diags
        );
    }

    #[test]
    fn zero_copy_with_non_flat_payload_rejected() {
        // Payload contains a String field — variadic, not flat.
        // Even without considering the transport, the constraint
        // is unsatisfiable.
        let src = r#"
            type Note { code: Int; text: String; }
            topic Evt { payload: Note; }
            locus Pub { bus { publish Evt; } }
            main locus App {
                accept(p: Pub) { }
                bindings {
                    Evt: unix("/tmp/evt.sock") where zero_copy;
                }
            }
        "#;
        let diags = check(src);
        assert!(
            diags.iter().any(|d| d.message.contains("not flat-shapeable")
                && d.message.contains("Note")),
            "expected non-flat-payload diag, got: {:?}",
            diags
        );
    }

    #[test]
    fn adapter_with_zero_copy_rejected() {
        let src = r#"
            type Ping { n: Int; }
            topic Evt { payload: Ping; }
            locus Pub { bus { publish Evt; } }
            locus MyAdapter {
                params { }
                fn send(subject: String, bytes: Bytes) { }
            }
            main locus App {
                accept(p: Pub) { }
                bindings {
                    Evt: MyAdapter { } where zero_copy;
                }
            }
        "#;
        let diags = check(src);
        assert!(
            diags.iter().any(|d| d.message.contains("Adapter")
                && d.message.contains("zero_copy")
                && d.message.contains("serialization")),
            "expected adapter + zero_copy rejection, got: {:?}",
            diags
        );
    }

    #[test]
    fn adapter_with_scope_constraint_is_trusted() {
        // Adapter's actual scope can't be known from the type
        // alone; trust the user's assertion.
        let src = r#"
            type Ping { n: Int; }
            topic Evt { payload: Ping; }
            locus Pub { bus { publish Evt; } }
            locus MyAdapter {
                params { }
                fn send(subject: String, bytes: Bytes) { }
            }
            main locus App {
                accept(p: Pub) { }
                bindings {
                    Evt: MyAdapter { } where cross_machine;
                }
            }
        "#;
        let diags = check(src);
        assert!(
            !diags.iter().any(|d| d.message.contains("cross_machine")),
            "adapter + cross_machine should be trusted, got: {:?}",
            diags
        );
    }

    #[test]
    fn shm_ring_with_zero_copy_is_clean() {
        // Form K4b: shm_ring is the substrate that satisfies
        // zero_copy on a flat payload — should typecheck clean.
        let src = r#"
            type Ping { n: Int; v: Int; }
            topic Evt { payload: Ping; }
            locus Pub { bus { publish Evt; } }
            main locus App {
                accept(p: Pub) { }
                bindings {
                    Evt: shm_ring("/hale_evt", on_overflow: drop) where zero_copy, intra_machine;
                }
            }
        "#;
        let diags = check(src);
        assert!(
            !diags.iter().any(|d| d.message.contains("`shm_ring`")
                || d.message.contains("zero_copy")
                || d.message.contains("intra_machine")),
            "shm_ring + zero_copy + intra_machine should be clean, got: {:?}",
            diags
        );
    }

    #[test]
    fn shm_ring_with_cross_machine_rejected() {
        let src = r#"
            type Ping { n: Int; v: Int; }
            topic Evt { payload: Ping; }
            locus Pub { bus { publish Evt; } }
            main locus App {
                accept(p: Pub) { }
                bindings {
                    Evt: shm_ring("/hale_evt", on_overflow: drop) where cross_machine;
                }
            }
        "#;
        let diags = check(src);
        assert!(
            diags.iter().any(|d| d.message.contains("host-local")
                && d.message.contains("cross_machine")),
            "expected shm_ring + cross_machine rejection, got: {:?}",
            diags
        );
    }

    #[test]
    fn shm_ring_with_intra_process_rejected() {
        let src = r#"
            type Ping { n: Int; v: Int; }
            topic Evt { payload: Ping; }
            locus Pub { bus { publish Evt; } }
            main locus App {
                accept(p: Pub) { }
                bindings {
                    Evt: shm_ring("/hale_evt", on_overflow: drop) where intra_process;
                }
            }
        "#;
        let diags = check(src);
        assert!(
            diags.iter().any(|d| d.message.contains("cross-process")
                && d.message.contains("intra_process")),
            "expected shm_ring + intra_process rejection, got: {:?}",
            diags
        );
    }

    #[test]
    fn shm_ring_with_non_flat_payload_rejected() {
        // Even with the right transport, a non-flat payload
        // can't ride zero_copy.
        let src = r#"
            type Note { code: Int; text: String; }
            topic Evt { payload: Note; }
            locus Pub { bus { publish Evt; } }
            main locus App {
                accept(p: Pub) { }
                bindings {
                    Evt: shm_ring("/hale_evt", on_overflow: drop) where zero_copy;
                }
            }
        "#;
        let diags = check(src);
        assert!(
            diags.iter().any(|d| d.message.contains("not flat-shapeable")),
            "expected non-flat-payload diag on shm_ring binding, got: {:?}",
            diags
        );
    }

    #[test]
    fn shm_ring_with_hale_subscriber_is_clean_post_k6b() {
        // Form K6b: same-bundle Hale subscribers on
        // shm_ring-bound topics are typecheck-clean. The
        // codegen wires a reader thread that dispatches to
        // the handler.
        let src = r#"
            type TickPayload { px: Int; sz: Int; }
            topic Tick { payload: TickPayload; }
            locus Pub { bus { publish Tick; } }
            locus Sub {
                bus { subscribe Tick as on_tick of type TickPayload; }
                fn on_tick(t: TickPayload) { }
            }
            main locus App {
                bindings {
                    Tick: shm_ring("/x", on_overflow: drop) where zero_copy;
                }
            }
        "#;
        let diags = check(src);
        assert!(
            !diags.iter().any(|d| d.message.contains("shm_ring")
                && d.message.contains("Hale-side subscribers")),
            "K6a rejection should be gone after K6b, got: {:?}",
            diags
        );
    }

    #[test]
    fn shm_ring_publish_only_is_clean() {
        // Publish-only on a shm_ring binding (no subscriber
        // declared in the bundle) is the supported v1 shape.
        let src = r#"
            type TickPayload { px: Int; sz: Int; }
            topic Tick { payload: TickPayload; }
            locus Pub { bus { publish Tick; } }
            main locus App {
                bindings {
                    Tick: shm_ring("/x", on_overflow: drop) where zero_copy;
                }
            }
        "#;
        let diags = check(src);
        assert!(
            !diags.iter().any(|d| d.message.contains("shm_ring")),
            "publish-only shm_ring should be clean, got: {:?}",
            diags
        );
    }

    #[test]
    fn binding_without_where_clause_unaffected() {
        // Regression guard: bindings without a `where` clause
        // continue to typecheck cleanly.
        let src = r#"
            type Ping { n: Int; }
            topic Evt { payload: Ping; }
            locus Pub { bus { publish Evt; } }
            main locus App {
                accept(p: Pub) { }
                bindings {
                    Evt: unix("/tmp/evt.sock");
                }
            }
        "#;
        let diags = check(src);
        assert!(
            !diags.iter().any(|d| d.message.contains("where")
                || d.message.contains("constraint")),
            "no-constraint binding should be unaffected, got: {:?}",
            diags
        );
    }
}

mod tests {
    use super::*;
    use hale_syntax::parse_source;

    fn check(src: &str) -> Vec<Diag> {
        let p = parse_source(src).expect("parses");
        check_program(&p)
    }

    /// The single-FILE check: what `hale check <file>` runs on one
    /// file of a multi-file seed. Since GH #911 B1 `check_program` is
    /// the whole-program (strict) entry, so a test whose program
    /// leans on a declaration another seed would supply — an import
    /// alias it never declares — belongs here.
    fn check_single_file(src: &str) -> Vec<Diag> {
        let p = parse_source(src).expect("parses");
        let mut programs: BTreeMap<String, &Program> = BTreeMap::new();
        programs.insert(String::new(), &p);
        check_bundle(&Bundle::new(programs))
    }

    #[test]
    fn ok_simple_locus() {
        let src = r#"
            locus L {
                params { x: Int = 5; }
            }
            fn main() { L { }; }
        "#;
        let diags = check(src);
        assert!(diags.is_empty(), "expected no diags, got: {:?}", diags);
    }

    #[test]
    fn err_struct_field_type_mismatch() {
        let src = r#"
            type Point { x: Int; y: Int; }
            fn main() {
                let p = Point { x: "hi", y: 2 };
            }
        "#;
        let diags = check(src);
        assert!(
            diags.iter().any(|d| d.message.contains("field `x`")),
            "expected field-type error, got: {:?}",
            diags
        );
    }

    #[test]
    fn err_send_subject_not_declared() {
        let src = r#"
            type Msg { text: String; }
            locus L {
                bus { publish "ok" of type Msg; }
                run() { "wrong" <- Msg { text: "x" }; }
            }
            fn main() { L { }; }
        "#;
        let diags = check(src);
        assert!(
            diags
                .iter()
                .any(|d| d.message.contains("not declared in locus")),
            "expected undeclared-subject error, got: {:?}",
            diags
        );
    }

    #[test]
    fn err_send_payload_type_mismatch() {
        let src = r#"
            type Msg { text: String; }
            type Other { v: Int; }
            locus L {
                bus { publish "s" of type Msg; }
                run() { "s" <- Other { v: 1 }; }
            }
            fn main() { L { }; }
        "#;
        let diags = check(src);
        assert!(
            diags.iter().any(|d| d.message.contains("not assignable")),
            "expected payload-type error, got: {:?}",
            diags
        );
    }

    #[test]
    fn err_contract_consume_missing_on_child() {
        let src = r#"
            locus ChildL {
                params { v: Int = 0; }
                contract { expose v: Int; }
            }
            locus ParentL {
                contract { consume value: Int; }
                accept(c: ChildL) { }
            }
            fn main() { ParentL { }; }
        "#;
        let diags = check(src);
        assert!(
            diags
                .iter()
                .any(|d| d.message.contains("does not expose")),
            "expected contract-missing error; got: {:?}",
            diags
        );
    }

    #[test]
    fn err_contract_type_mismatch() {
        let src = r#"
            locus ChildL {
                params { value: String = "hi"; }
                contract { expose value: String; }
            }
            locus ParentL {
                contract { consume value: Int; }
                accept(c: ChildL) { }
            }
            fn main() { ParentL { }; }
        "#;
        let diags = check(src);
        assert!(
            diags.iter().any(|d| d.message.contains("exposes it as")),
            "expected type-mismatch error; got: {:?}",
            diags
        );
    }

    #[test]
    fn err_consume_without_accept() {
        let src = r#"
            locus ParentL {
                contract { consume thing: Int; }
            }
            fn main() { ParentL { }; }
        "#;
        let diags = check(src);
        assert!(
            diags
                .iter()
                .any(|d| d.message.contains("declares no `accept")),
            "expected accept-missing error; got: {:?}",
            diags
        );
    }

    #[test]
    fn err_typo_in_self_field() {
        let src = r#"
            locus L {
                params { x: Int = 5; }
                closure typo_check {
                    self.greting ~~ self.x within 0;
                }
            }
            fn main() { L { }; }
        "#;
        let diags = check(src);
        assert!(
            diags
                .iter()
                .any(|d| d.message.contains("no field `greting`")),
            "expected typo detection; got: {:?}",
            diags
        );
    }

    #[test]
    fn err_closure_pure_literal_assertion() {
        let src = r#"
            locus L {
                params { x: Int = 5; }
                closure dud {
                    5 ~~ 5 within 0;
                }
            }
            fn main() { L { }; }
        "#;
        let diags = check(src);
        assert!(
            diags
                .iter()
                .any(|d| d.message.contains("pure literals")),
            "expected pure-literal closure error; got: {:?}",
            diags
        );
    }

    #[test]
    fn ok_closure_one_side_literal() {
        // One literal side is fine — `self.x ~~ 0 within 5`
        // is a meaningful "x stays near zero" invariant.
        let src = r#"
            locus L {
                params { count: Int = 0; }
                closure stays_low {
                    self.count ~~ 0 within 100;
                }
            }
            fn main() { L { }; }
        "#;
        let diags = check(src);
        assert!(diags.is_empty(), "expected no diags; got: {:?}", diags);
    }

    #[test]
    fn ok_approx_within_as_idents_outside_closure() {
        // F.10-style contextual narrowing (2026-05-11): `approx`
        // and `within` are not reserved at the lexer level, so
        // they can appear as free-fn / let-binding identifiers
        // outside closure bodies. Resolves
        // notes/hale-friction.md 2026-05-10
        // closure-keyword-shadows-helper-ident.
        let src = r#"
            fn approx(actual: Float, expected: Float, eps: Float) -> Bool {
                let diff = actual - expected;
                let within = -eps;
                return diff > within;
            }
            fn main() {
                let ok = approx(3.14, 3.14159, 0.01);
                println("ok=", ok);
            }
        "#;
        let diags = check(src);
        assert!(
            diags.is_empty(),
            "expected `approx` / `within` to parse as idents; got: {:?}",
            diags
        );
    }

    #[test]
    fn ok_approx_keyword_inside_closure_still_works() {
        // The contextual narrowing must still admit the
        // long-form `approx` spelling inside closure assertions
        // (alongside the `~~` operator). `approx` is the infix
        // operator-keyword: `LEFT approx RIGHT within TOL`.
        let src = r#"
            locus L {
                params { x: Int = 0; }
                closure stays_low {
                    self.x approx 0 within 100;
                }
            }
            fn main() { L { }; }
        "#;
        let diags = check(src);
        assert!(
            diags.is_empty(),
            "expected long-form `approx` inside closure to parse; got: {:?}",
            diags
        );
    }

    #[test]
    fn err_match_not_exhaustive() {
        let src = r#"
            fn main() {
                let x = 7;
                match x {
                    1 -> println("one"),
                    2 -> println("two"),
                }
            }
        "#;
        let diags = check(src);
        assert!(
            diags
                .iter()
                .any(|d| d.message.contains("not exhaustive")),
            "expected exhaustiveness error; got: {:?}",
            diags
        );
    }

    #[test]
    fn err_match_expr_arm_type_mismatch() {
        // Gap C (2026-07-17): in EXPRESSION position the match's
        // type is the join of its arm-body types — a value arm
        // disagreeing with the others diags here with the match's
        // span (previously the expression typed as Unit and the
        // mismatch only surfaced as a codegen error).
        let src = r#"
            fn main() {
                let x = match 1 {
                    0 -> 10,
                    _ -> "oops",
                };
                println(x);
            }
        "#;
        let diags = check(src);
        assert!(
            diags
                .iter()
                .any(|d| d.message.contains("mismatched types")),
            "expected arm-type mismatch error; got: {:?}",
            diags
        );
    }

    #[test]
    fn ok_match_expr_statement_position_arms_stay_heterogeneous() {
        // Statement-position arms discard their values, so
        // heterogeneous arm types stay legal — the Gap C join
        // must not fire there.
        let src = r#"
            fn main() {
                match 1 {
                    0 -> 10,
                    _ -> "fine",
                }
            }
        "#;
        let diags = check(src);
        assert!(diags.is_empty(), "expected no diags; got: {:?}", diags);
    }

    #[test]
    fn ok_generic_enum_match_with_monomorph_arms_no_wildcard() {
        // m68: matching a generic-enum-typed scrutinee with
        // arms that use the synthesized monomorph name
        // (Result_Int_String::Ok / ::Err) should be exhaustive
        // without a wildcard. The typechecker only sees the
        // template `Result` (with variants Ok, Err); the user's
        // arms use the mangled names codegen recognizes. The
        // exhaustiveness check accepts the mangle prefix as
        // covering the template's variants.
        let src = r#"
            type Result<T, E> = enum {
                Ok(T),
                Err(E),
            };

            fn main() {
                let r: Result<Int, String> = Result_Int_String::Ok(7);
                match r {
                    Result_Int_String::Ok(n)  -> println("ok: ", n),
                    Result_Int_String::Err(s) -> println("err: ", s),
                }
            }
        "#;
        let diags = check(src);
        assert!(
            diags.is_empty(),
            "expected no diags; got: {:?}",
            diags
        );
    }

    #[test]
    fn ok_match_with_wildcard() {
        let src = r#"
            fn main() {
                let x = 7;
                match x {
                    1 -> println("one"),
                    _ -> println("other"),
                }
            }
        "#;
        let diags = check(src);
        assert!(diags.is_empty(), "expected no diags; got: {:?}", diags);
    }

    #[test]
    fn ok_bool_match_covers_both_cases() {
        let src = r#"
            fn main() {
                let x = true;
                match x {
                    true -> println("yes"),
                    false -> println("no"),
                }
            }
        "#;
        let diags = check(src);
        assert!(diags.is_empty(), "expected no diags; got: {:?}", diags);
    }

    #[test]
    fn err_bool_match_only_true() {
        let src = r#"
            fn main() {
                let x = true;
                match x {
                    true -> println("yes"),
                }
            }
        "#;
        let diags = check(src);
        assert!(
            diags
                .iter()
                .any(|d| d.message.contains("not exhaustive")),
            "expected exhaustiveness error; got: {:?}",
            diags
        );
    }

    #[test]
    fn err_typo_on_struct_value() {
        let src = r#"
            type Point { x: Int; y: Int; }
            fn main() {
                let p = Point { x: 1, y: 2 };
                let _q = p.zee;
            }
        "#;
        let diags = check(src);
        assert!(
            diags.iter().any(|d| d.message.contains("no field `zee`")),
            "expected typo detection; got: {:?}",
            diags
        );
    }

    #[test]
    fn ok_contract_compatible() {
        let src = r#"
            locus ChildL {
                params { value: Int = 0; }
                contract { expose value: Int; }
            }
            locus ParentL {
                contract { consume value: Int; }
                accept(c: ChildL) { }
            }
            fn main() { ParentL { }; }
        "#;
        let diags = check(src);
        assert!(diags.is_empty(), "expected clean check; got: {:?}", diags);
    }

    #[test]
    fn err_let_type_mismatch() {
        let src = r#"
            fn main() {
                let x: Int = "hello";
            }
        "#;
        let diags = check(src);
        assert!(
            diags.iter().any(|d| d.message.contains("let `x`")),
            "expected let-type error, got: {:?}",
            diags
        );
    }

    // m50: immutable-binding enforcement.
    #[test]
    fn err_assign_to_immutable_let() {
        let src = r#"
            fn main() {
                let x: Int = 0;
                x = 1;
            }
        "#;
        let diags = check(src);
        assert!(
            diags.iter().any(|d| {
                d.message.contains("cannot assign to `x`")
                    && d.message.contains("immutable")
            }),
            "expected immutable-binding error on `x = 1;`, got: {:?}",
            diags
        );
    }

    #[test]
    fn ok_assign_to_let_mut() {
        let src = r#"
            fn main() {
                let mut n: Int = 0;
                n = 1;
                n = n + 2;
            }
        "#;
        let diags = check(src);
        assert!(
            diags.is_empty(),
            "expected clean check on let mut + reassignment; got: {:?}",
            diags
        );
    }

    #[test]
    fn err_assign_to_fn_param() {
        let src = r#"
            fn bump(n: Int) {
                n = n + 1;
            }
            fn main() { bump(0); }
        "#;
        let diags = check(src);
        assert!(
            diags.iter().any(|d| {
                d.message.contains("cannot assign to `n`")
                    && d.message.contains("immutable")
            }),
            "expected immutable-binding error on fn-param reassignment, \
             got: {:?}",
            diags
        );
    }

    #[test]
    fn err_assign_to_for_loop_var() {
        let src = r#"
            fn main() {
                for i in 0..3 {
                    i = 99;
                }
            }
        "#;
        let diags = check(src);
        assert!(
            diags.iter().any(|d| {
                d.message.contains("cannot assign to `i`")
                    && d.message.contains("immutable")
            }),
            "expected immutable-binding error on for-loop-var \
             reassignment, got: {:?}",
            diags
        );
    }

    // Field/index reassignment THROUGH an immutable head still
    // allowed — `x.field = ...` mutates state, doesn't rebind x.
    #[test]
    fn ok_field_assign_through_immutable_self() {
        let src = r#"
            locus L {
                params { count: Int = 0; }
                run() {
                    self.count = 7;
                }
            }
            fn main() { L { }; }
        "#;
        let diags = check(src);
        assert!(
            diags.is_empty(),
            "expected clean check on `self.field = ...` in lifecycle; \
             got: {:?}",
            diags
        );
    }

    // F.20 structural interfaces — typechecker recognizes the
    // declaration and enforces the structural-impl rule at every
    // call site where a fn declares an interface-typed param.

    #[test]
    fn ok_locus_satisfies_interface() {
        let src = r#"
            interface Sink {
                fn write(s: String);
                fn line(s: String);
            }
            locus StdoutSinkL {
                params { }
                fn write(s: String) { print(s); }
                fn line(s: String) { println(s); }
            }
            fn render(sink: Sink) { }
            fn main() {
                let s = StdoutSinkL { };
                render(s);
            }
        "#;
        let diags = check(src);
        assert!(
            diags.is_empty(),
            "expected clean check on satisfying locus; got: {:?}",
            diags
        );
    }

    #[test]
    fn err_locus_missing_interface_method() {
        let src = r#"
            interface Sink {
                fn write(s: String);
                fn line(s: String);
            }
            locus BrokenL {
                params { }
                fn write(s: String) { print(s); }
            }
            fn render(sink: Sink) { }
            fn main() {
                let s = BrokenL { };
                render(s);
            }
        "#;
        let diags = check(src);
        assert!(
            diags.iter().any(|d| {
                d.message.contains("does not satisfy interface")
                    && d.message.contains("missing method `line`")
            }),
            "expected missing-method diagnostic, got: {:?}",
            diags
        );
    }

    #[test]
    fn ok_string_plus_int_auto_coerces() {
        let src = r#"
            fn main() {
                let port = 8080;
                let msg = "port=" + port;
                println(msg);
            }
        "#;
        let diags = check(src);
        assert!(
            diags.is_empty(),
            "expected clean check on String + Int auto-coerce; got: {:?}",
            diags
        );
    }

    #[test]
    fn ok_int_plus_string_auto_coerces() {
        let src = r#"
            fn main() {
                let n = 42;
                let msg = n + " items";
                println(msg);
            }
        "#;
        let diags = check(src);
        assert!(
            diags.is_empty(),
            "expected clean check on Int + String (symmetric); got: {:?}",
            diags
        );
    }

    #[test]
    fn err_locus_interface_arity_mismatch() {
        let src = r#"
            interface Greet {
                fn hello(name: String);
            }
            locus BadArityL {
                params { }
                fn hello(name: String, extra: Int) { }
            }
            fn welcome(g: Greet) { }
            fn main() {
                let g = BadArityL { };
                welcome(g);
            }
        "#;
        let diags = check(src);
        assert!(
            diags.iter().any(|d| {
                d.message.contains("arity does not match interface")
            }),
            "expected arity-mismatch diagnostic, got: {:?}",
            diags
        );
    }

    // === v1.x-FORM-1 PR2 fallible typecheck =============

    #[test]
    fn err_fallible_call_not_addressed_in_let() {
        let src = r#"
            type E { msg: String; }
            fn parse(s: String) -> Int fallible(E) { return 0; }
            fn main() {
                let v = parse("42");
            }
        "#;
        let diags = check(src);
        assert!(
            diags.iter().any(|d| d.message.contains("`parse` can fail (E) and this call says nothing about it")),
            "expected the bare-fallible diag, got: {:?}",
            diags
        );
    }

    #[test]
    fn err_fallible_call_not_addressed_in_expr_stmt() {
        let src = r#"
            type E { }
            fn doit() -> Int fallible(E) { return 0; }
            fn main() {
                doit();
            }
        "#;
        let diags = check(src);
        assert!(
            diags.iter().any(|d| d.message.contains("`doit` can fail (E) and this call says nothing about it")),
            "expected the bare-fallible diag, got: {:?}",
            diags
        );
    }

    #[test]
    fn ok_fallible_addressed_via_or_raise() {
        let src = r#"
            type E { }
            fn parse(s: String) -> Int fallible(E) { return 0; }
            fn main() {
                let v = parse("42") or raise;
            }
        "#;
        let diags = check(src);
        assert!(
            diags.is_empty(),
            "expected clean check on `or raise`, got: {:?}",
            diags
        );
    }

    #[test]
    fn ok_fallible_addressed_via_or_substitute() {
        let src = r#"
            type E { }
            fn parse(s: String) -> Int fallible(E) { return 0; }
            fn main() {
                let v = parse("42") or 99;
            }
        "#;
        let diags = check(src);
        assert!(
            diags.is_empty(),
            "expected clean check on `or 99`, got: {:?}",
            diags
        );
    }

    #[test]
    fn err_fallible_substitute_type_mismatch() {
        let src = r#"
            type E { }
            fn parse(s: String) -> Int fallible(E) { return 0; }
            fn main() {
                let v = parse("42") or "not an int";
            }
        "#;
        let diags = check(src);
        assert!(
            diags
                .iter()
                .any(|d| d.message.contains("does not match success type")),
            "expected substitute-type-mismatch diag, got: {:?}",
            diags
        );
    }

    #[test]
    fn ok_or_substitute_coerces_locus_to_interface() {
        // 2026-05-18 — substitute RHS may be a concrete locus
        // when the fallible's success type is an interface the
        // locus structurally satisfies. Mirrors the same
        // coercion the call-site and struct-literal init use.
        let src = r#"
            interface Greeter { fn greet() -> String; }
            locus Hello {
                fn greet() -> String { return "hi"; }
            }
            fn maybe_greeter() -> Greeter fallible(Int) { fail 1; }
            fn main() {
                let fallback = Hello { };
                let g = maybe_greeter() or fallback;
            }
        "#;
        let diags = check(src);
        assert!(
            diags.is_empty(),
            "expected clean check on locus→interface `or <substitute>`, got: {:?}",
            diags
        );
    }

    #[test]
    fn err_or_substitute_locus_missing_interface_method() {
        // Negative case: substitute locus that doesn't
        // structurally satisfy the interface still reports the
        // missing-method diagnostic.
        let src = r#"
            interface Greeter {
                fn greet() -> String;
                fn shout() -> String;
            }
            locus PartialHello {
                fn greet() -> String { return "hi"; }
            }
            fn maybe_greeter() -> Greeter fallible(Int) { fail 1; }
            fn main() {
                let fallback = PartialHello { };
                let g = maybe_greeter() or fallback;
            }
        "#;
        let diags = check(src);
        assert!(
            diags.iter().any(|d| {
                d.message.contains("does not satisfy interface")
                    && d.message.contains("missing method `shout`")
            }),
            "expected missing-method diag on substitute locus, got: {:?}",
            diags
        );
    }

    #[test]
    fn ok_err_binding_in_or_substitute_rhs() {
        let src = r#"
            type E { code: Int; }
            fn parse(s: String) -> Int fallible(E) { return 0; }
            fn handle(e: E) -> Int { return e.code; }
            fn main() {
                let v = parse("42") or handle(err);
            }
        "#;
        let diags = check(src);
        assert!(
            diags.is_empty(),
            "expected clean check on `or handle(err)`, got: {:?}",
            diags
        );
    }

    #[test]
    fn err_or_on_non_fallible_expression() {
        let src = r#"
            fn main() {
                let v = 1 + 1 or raise;
            }
        "#;
        let diags = check(src);
        assert!(
            diags
                .iter()
                .any(|d| d.message.contains("expects a fallible-typed")),
            "expected non-fallible-or diag, got: {:?}",
            diags
        );
    }

    #[test]
    fn ok_fail_with_matching_payload_type() {
        let src = r#"
            type E { code: Int; }
            fn parse(s: String) -> Int fallible(E) {
                fail E { code: 1 };
            }
        "#;
        let diags = check(src);
        assert!(
            diags.is_empty(),
            "expected clean check on matching-payload fail, got: {:?}",
            diags
        );
    }

    #[test]
    fn err_fail_payload_type_mismatch() {
        let src = r#"
            type E { code: Int; }
            type Other { msg: String; }
            fn parse(s: String) -> Int fallible(E) {
                fail Other { msg: "wrong type" };
            }
        "#;
        let diags = check(src);
        assert!(
            diags
                .iter()
                .any(|d| d.message.contains("fail: expected payload")),
            "expected fail-payload-type-mismatch diag, got: {:?}",
            diags
        );
    }

    #[test]
    fn ok_right_associative_chain_typechecks() {
        let src = r#"
            type E { }
            fn a() -> Int fallible(E) { return 0; }
            fn b() -> Int fallible(E) { return 0; }
            fn main() {
                let v = a() or b() or raise;
            }
        "#;
        let diags = check(src);
        assert!(
            diags.is_empty(),
            "expected clean check on chain, got: {:?}",
            diags
        );
    }

    // === v1.x-FORM-1 PR3 form-shape verification ========

    #[test]
    fn ok_form_vec_with_correct_shape() {
        let src = r#"
            @form(vec)
            locus ItemListL {
                capacity { heap items of Int; }
            }
            fn main() { ItemListL { }; }
        "#;
        let diags = check(src);
        assert!(
            diags.is_empty(),
            "expected clean check on @form(vec) with heap slot, got: {:?}",
            diags
        );
    }

    #[test]
    fn err_form_vec_with_pool_slot() {
        let src = r#"
            @form(vec)
            locus ItemListL {
                capacity { pool items of Int; }
            }
            fn main() { ItemListL { }; }
        "#;
        let diags = check(src);
        assert!(
            diags
                .iter()
                .any(|d| d.message.contains("@form(vec) requires a `heap` slot")),
            "expected pool-rejected diag, got: {:?}",
            diags
        );
    }

    #[test]
    fn err_form_vec_with_no_capacity() {
        let src = r#"
            @form(vec)
            locus ItemListL {
                params { x: Int = 0; }
            }
            fn main() { ItemListL { }; }
        "#;
        let diags = check(src);
        assert!(
            diags
                .iter()
                .any(|d| d.message.contains("found no `capacity")),
            "expected missing-capacity diag, got: {:?}",
            diags
        );
    }

    #[test]
    fn err_form_vec_with_multiple_slots() {
        let src = r#"
            @form(vec)
            locus L {
                capacity {
                    heap a of Int;
                    heap b of Int;
                }
            }
            fn main() { L { }; }
        "#;
        let diags = check(src);
        assert!(
            diags
                .iter()
                .any(|d| d.message.contains("exactly one `heap`")),
            "expected multiple-slots diag, got: {:?}",
            diags
        );
    }

    #[test]
    fn err_form_vec_with_args() {
        let src = r#"
            @form(vec, cap = 64)
            locus L {
                capacity { heap items of Int; }
            }
            fn main() { L { }; }
        "#;
        let diags = check(src);
        assert!(
            diags
                .iter()
                .any(|d| d.message.contains("@form(vec) takes no arguments")),
            "expected vec-no-args diag, got: {:?}",
            diags
        );
    }

    // === v1.x-FORM-4 PR2 tests ===========================
    //
    // @form(hashmap) shape contract: exactly one `pool` slot
    // with `indexed_by <fieldname>` on a struct cell type whose
    // field exists.

    #[test]
    fn ok_form_hashmap_with_correct_shape() {
        let src = r#"
            type Entry { name: String; v: Int; }
            @form(hashmap)
            locus Registry {
                capacity { pool entries of Entry indexed_by name; }
            }
            fn main() { Registry { }; }
        "#;
        let diags = check(src);
        assert!(
            diags.is_empty(),
            "expected clean check on @form(hashmap) with pool + indexed_by, \
             got: {:?}",
            diags
        );
    }

    #[test]
    fn err_form_hashmap_with_heap_slot() {
        let src = r#"
            type Entry { name: String; v: Int; }
            @form(hashmap)
            locus Registry {
                capacity { heap entries of Entry indexed_by name; }
            }
            fn main() { Registry { }; }
        "#;
        let diags = check(src);
        assert!(
            diags
                .iter()
                .any(|d| d.message.contains("@form(hashmap) requires a `pool` slot")),
            "expected heap-rejected diag, got: {:?}",
            diags
        );
    }

    #[test]
    fn err_form_hashmap_missing_indexed_by() {
        let src = r#"
            type Entry { name: String; v: Int; }
            @form(hashmap)
            locus Registry {
                capacity { pool entries of Entry; }
            }
            fn main() { Registry { }; }
        "#;
        let diags = check(src);
        assert!(
            diags
                .iter()
                .any(|d| d.message.contains("must declare `indexed_by")),
            "expected missing-indexed_by diag, got: {:?}",
            diags
        );
    }

    #[test]
    fn err_form_hashmap_field_does_not_exist() {
        let src = r#"
            type Entry { name: String; v: Int; }
            @form(hashmap)
            locus Registry {
                capacity { pool entries of Entry indexed_by nope; }
            }
            fn main() { Registry { }; }
        "#;
        let diags = check(src);
        assert!(
            diags
                .iter()
                .any(|d| d.message.contains("has no field `nope`")),
            "expected field-not-found diag, got: {:?}",
            diags
        );
    }

    #[test]
    fn err_form_hashmap_cell_is_primitive() {
        let src = r#"
            @form(hashmap)
            locus Registry {
                capacity { pool entries of Int indexed_by name; }
            }
            fn main() { Registry { }; }
        "#;
        let diags = check(src);
        assert!(
            diags
                .iter()
                .any(|d| d.message.contains("must be a user-declared struct")),
            "expected primitive-cell-rejected diag, got: {:?}",
            diags
        );
    }

    #[test]
    fn err_form_hashmap_with_multiple_slots() {
        let src = r#"
            type Entry { name: String; v: Int; }
            @form(hashmap)
            locus L {
                capacity {
                    pool entries of Entry indexed_by name;
                    heap log of Int;
                }
            }
            fn main() { L { }; }
        "#;
        let diags = check(src);
        assert!(
            diags
                .iter()
                .any(|d| d.message.contains("exactly one capacity slot")),
            "expected multiple-slots diag, got: {:?}",
            diags
        );
    }

    #[test]
    fn err_form_hashmap_with_unknown_arg() {
        // F.32-1α (2026-05-24): @form(hashmap) accepts `sync = X`
        // (X ∈ {serialized, striped, lockfree}) and γ-v1 added
        // `cap = N` (valid with sync = lockfree). Other kwargs
        // remain rejected with a "unknown arg" diagnostic naming
        // the valid surface.
        let src = r#"
            type Entry { name: String; v: Int; }
            @form(hashmap, bogus = 64)
            locus L {
                capacity { pool entries of Entry indexed_by name; }
            }
            fn main() { L { }; }
        "#;
        let diags = check(src);
        assert!(
            diags
                .iter()
                .any(|d| d.message.contains("unknown arg `bogus`")
                      && d.message.contains("sync = X")),
            "expected hashmap unknown-arg diag naming sync = X, got: {:?}",
            diags
        );
    }

    #[test]
    fn ok_form_hashmap_with_sync_serialized() {
        // F.32-1α (2026-05-24): the canonical opt-in path for
        // cross-pool @form(hashmap). Standalone test that the
        // typecheck accepts the kwarg.
        let src = r#"
            type Entry { name: String; v: Int; }
            @form(hashmap, sync = serialized)
            locus L {
                capacity { pool entries of Entry indexed_by name; }
            }
            fn main() { L { }; }
        "#;
        let diags = check(src);
        assert!(
            diags.is_empty(),
            "expected clean typecheck on sync = serialized; got: {:?}",
            diags
        );
    }

    #[test]
    fn ok_form_hashmap_with_sync_striped() {
        // F.32-1β2 (2026-05-25): striped accepted — cell-level
        // CAS + rwlock-on-grow + cache-padded cells. Was
        // rejected as "not yet shipped" pre-β2.
        let src = r#"
            type Entry { name: String; v: Int; }
            @form(hashmap, sync = striped)
            locus L {
                capacity { pool entries of Entry indexed_by name; }
            }
            fn main() { L { }; }
        "#;
        let diags = check(src);
        assert!(
            diags.is_empty(),
            "expected clean typecheck on sync = striped; got: {:?}",
            diags
        );
    }

    #[test]
    fn ok_form_hashmap_with_sync_lockfree_and_cap() {
        // F.32-1γ-v1: lockfree requires cap = N.
        let src = r#"
            type Entry { name: String; v: Int; }
            @form(hashmap, sync = lockfree, cap = 1024)
            locus L {
                capacity { pool entries of Entry indexed_by name; }
            }
            fn main() { L { }; }
        "#;
        let diags = check(src);
        assert!(
            diags.is_empty(),
            "expected clean typecheck on sync = lockfree with cap; got: {:?}",
            diags
        );
    }

    #[test]
    fn ok_form_hashmap_lockfree_without_cap() {
        // F.32-1γ-v2 (2026-05-26): lockfree no longer requires
        // `cap = N`. Once grow shipped, cap became an
        // initial-size hint; omitting it starts at
        // LOTUS_HASHMAP_INITIAL_CAP and grows on demand.
        let src = r#"
            type Entry { name: String; v: Int; }
            @form(hashmap, sync = lockfree)
            locus L {
                capacity { pool entries of Entry indexed_by name; }
            }
            fn main() { L { }; }
        "#;
        let diags = check(src);
        let lockfree_diags: Vec<&_> = diags
            .iter()
            .filter(|d| d.message.contains("lockfree"))
            .collect();
        assert!(
            lockfree_diags.is_empty(),
            "expected clean typecheck on cap-less lockfree; got: {:?}",
            lockfree_diags
        );
    }

    #[test]
    fn err_form_hashmap_cap_without_lockfree() {
        // cap = N is only valid with sync = lockfree (other
        // sync modes grow dynamically).
        let src = r#"
            type Entry { name: String; v: Int; }
            @form(hashmap, sync = serialized, cap = 1024)
            locus L {
                capacity { pool entries of Entry indexed_by name; }
            }
            fn main() { L { }; }
        "#;
        let diags = check(src);
        assert!(
            diags
                .iter()
                .any(|d| d.message.contains("`cap = N` is only valid with")
                      && d.message.contains("sync = lockfree")),
            "expected cap-only-with-lockfree diag, got: {:?}",
            diags
        );
    }

    #[test]
    fn err_form_hashmap_with_unknown_sync_value() {
        let src = r#"
            type Entry { name: String; v: Int; }
            @form(hashmap, sync = potato)
            locus L {
                capacity { pool entries of Entry indexed_by name; }
            }
            fn main() { L { }; }
        "#;
        let diags = check(src);
        assert!(
            diags
                .iter()
                .any(|d| d.message.contains("unknown sync discipline")),
            "expected unknown-sync-value diag, got: {:?}",
            diags
        );
    }

    #[test]
    fn err_form_ring_buffer_missing_cap() {
        // v1.x-FORM-5: ring_buffer shipped but requires `cap = N`.
        // Bare `@form(ring_buffer)` without the cap arg is a hard
        // error — the backing buffer is fixed-capacity and the
        // substrate needs the size at locus-birth time.
        let src = r#"
            @form(ring_buffer)
            locus L {
                capacity { pool history of Int; }
            }
            fn main() { L { }; }
        "#;
        let diags = check(src);
        assert!(
            diags
                .iter()
                .any(|d| d.message.contains("ring_buffer") && d.message.contains("cap")),
            "expected ring_buffer-needs-cap diag, got: {:?}",
            diags
        );
    }

    #[test]
    fn ok_form_ring_buffer_with_cap() {
        // v1.x-FORM-5: ring_buffer with `cap = N` and one pool
        // slot is the canonical shape — no diags expected.
        let src = r#"
            @form(ring_buffer, cap = 8)
            locus L {
                capacity { pool history of Int; }
            }
            fn main() { L { }; }
        "#;
        let diags = check(src);
        assert!(diags.is_empty(), "expected no diags, got: {:?}", diags);
    }

    #[test]
    fn err_form_ring_buffer_heap_slot() {
        // ring_buffer recycles fixed-capacity cells (pool); a heap
        // slot belongs to @form(vec) instead.
        let src = r#"
            @form(ring_buffer, cap = 4)
            locus L {
                capacity { heap history of Int; }
            }
            fn main() { L { }; }
        "#;
        let diags = check(src);
        assert!(
            diags
                .iter()
                .any(|d| d.message.contains("requires a `pool`")),
            "expected pool-required diag, got: {:?}",
            diags
        );
    }

    // === v1.x-FORM-4 PR3 tests: method synthesis ============

    #[test]
    fn ok_form_hashmap_set_and_has_resolve() {
        // `set(value: S) -> ()` and `has(key: K) -> Bool` are
        // synthesized and resolve at call sites. K is String
        // (Entry.name's type); S is Entry.
        let src = r#"
            type Entry { name: String; v: Int; }
            @form(hashmap)
            locus Registry {
                capacity { pool entries of Entry indexed_by name; }
            }
            fn main() {
                let r = Registry { };
                r.set(Entry { name: "k", v: 1 });
                let h = r.has("k");
            }
        "#;
        let diags = check(src);
        assert!(
            diags.is_empty(),
            "expected clean check on set + has, got: {:?}",
            diags
        );
    }

    #[test]
    fn ok_form_hashmap_get_fallible_addressed() {
        let src = r#"
            type Entry { name: String; v: Int; }
            @form(hashmap)
            locus Registry {
                capacity { pool entries of Entry indexed_by name; }
            }
            fn main() {
                let r = Registry { };
                let v = r.get("missing") or raise;
            }
        "#;
        let diags = check(src);
        assert!(
            diags.is_empty(),
            "expected clean check on get + or raise, got: {:?}",
            diags
        );
    }

    #[test]
    fn err_form_hashmap_get_not_addressed() {
        // `get` returns `S fallible(KeyError)`; calling it as
        // an expression statement without addressing the
        // error channel must error.
        let src = r#"
            type Entry { name: String; v: Int; }
            @form(hashmap)
            locus Registry {
                capacity { pool entries of Entry indexed_by name; }
            }
            fn main() {
                let r = Registry { };
                let v = r.get("missing");
            }
        "#;
        let diags = check(src);
        assert!(
            diags.iter().any(|d| d.message.contains("`r.get` can fail (KeyError) and this call says nothing about it")),
            "expected the bare-fallible diag, got: {:?}",
            diags
        );
    }

    #[test]
    fn ok_form_hashmap_remove_substitute_with_err_binding() {
        // `remove` is fallible(KeyError) with Unit success; the
        // substitute RHS (`or <expr>`) sees `err: KeyError` in
        // scope. No explicit `substitute` keyword — `or <expr>`
        // IS the substitute form; `or raise` is the diverge form.
        let src = r#"
            type Entry { name: String; v: Int; }
            @form(hashmap)
            locus Registry {
                capacity { pool entries of Entry indexed_by name; }
            }
            fn report_err(kind: String) { }
            fn main() {
                let r = Registry { };
                r.remove("k") or report_err(err.kind);
            }
        "#;
        let diags = check(src);
        assert!(
            diags.is_empty(),
            "expected clean check on remove + or <fallback>, got: {:?}",
            diags
        );
    }

    #[test]
    fn ok_form_hashmap_len_and_is_empty_synthesized() {
        let src = r#"
            type Entry { name: String; v: Int; }
            @form(hashmap)
            locus Registry {
                capacity { pool entries of Entry indexed_by name; }
            }
            fn main() {
                let r = Registry { };
                let n: Int = r.len();
                let e: Bool = r.is_empty();
            }
        "#;
        let diags = check(src);
        assert!(
            diags.is_empty(),
            "expected clean check on len + is_empty, got: {:?}",
            diags
        );
    }

    #[test]
    fn ok_form_hashmap_key_error_in_scope() {
        // `KeyError` is injected into the bundle scope whenever
        // any form-locus exists; it's usable as a type in user
        // code (e.g., to declare a fallible-handler param).
        let src = r#"
            type Entry { name: String; v: Int; }
            @form(hashmap)
            locus Registry {
                capacity { pool entries of Entry indexed_by name; }
            }
            fn describe(e: KeyError) -> String { return e.kind; }
            fn main() { Registry { }; }
        "#;
        let diags = check(src);
        assert!(
            diags.is_empty(),
            "expected clean check using KeyError, got: {:?}",
            diags
        );
    }

    #[test]
    fn ok_form_hashmap_int_key() {
        // K = Int when the indexed-by field's type is Int.
        let src = r#"
            type Entry { id: Int; payload: String; }
            @form(hashmap)
            locus ById {
                capacity { pool entries of Entry indexed_by id; }
            }
            fn main() {
                let r = ById { };
                r.set(Entry { id: 7, payload: "p" });
                let v = r.get(7) or raise;
                let h = r.has(42);
            }
        "#;
        let diags = check(src);
        assert!(
            diags.is_empty(),
            "expected clean check on Int-keyed hashmap, got: {:?}",
            diags
        );
    }

    #[test]
    fn err_form_unknown_name() {
        let src = r#"
            @form(banana)
            locus L { }
            fn main() { L { }; }
        "#;
        let diags = check(src);
        assert!(
            diags.iter().any(|d| d.message.contains("unknown form")),
            "expected unknown-form diag, got: {:?}",
            diags
        );
    }

    #[test]
    fn ok_locus_without_form_unaffected() {
        // Regression guard: locus declarations without @form
        // are completely unaffected by the form-shape checks.
        let src = r#"
            locus L {
                capacity { pool entries of Int; }
            }
            fn main() { L { }; }
        "#;
        let diags = check(src);
        assert!(
            diags.is_empty(),
            "non-form locus regressed, got: {:?}",
            diags
        );
    }

    // === v1.x-FORM-1 PR3b form-method-synthesis ===========

    #[test]
    fn ok_form_vec_push_resolves() {
        let src = r#"
            @form(vec)
            locus ItemListL {
                capacity { heap items of Int; }
            }
            fn main() {
                let l = ItemListL { };
                l.push(42);
            }
        "#;
        let diags = check(src);
        assert!(
            diags.is_empty(),
            "synthesized push should resolve, got: {:?}",
            diags
        );
    }

    #[test]
    fn ok_form_vec_get_fallible_addressed() {
        let src = r#"
            @form(vec)
            locus ItemListL {
                capacity { heap items of Int; }
            }
            fn main() {
                let l = ItemListL { };
                let v = l.get(0) or raise;
            }
        "#;
        let diags = check(src);
        assert!(
            diags.is_empty(),
            "get + or raise should typecheck, got: {:?}",
            diags
        );
    }

    #[test]
    fn err_form_vec_get_not_addressed() {
        let src = r#"
            @form(vec)
            locus ItemListL {
                capacity { heap items of Int; }
            }
            fn main() {
                let l = ItemListL { };
                let v = l.get(0);
            }
        "#;
        let diags = check(src);
        assert!(
            diags
                .iter()
                .any(|d| d.message.contains("`l.get` can fail (IndexError) and this call says nothing about it")),
            "expected the bare-fallible diag on bare get(), got: {:?}",
            diags
        );
    }

    #[test]
    fn ok_form_vec_pop_substitute_with_typed_err_handler() {
        let src = r#"
            @form(vec)
            locus ItemListL {
                capacity { heap items of Int; }
            }
            fn fallback(e: IndexError) -> Int { return -1; }
            fn main() {
                let l = ItemListL { };
                let v = l.pop() or fallback(err);
            }
        "#;
        let diags = check(src);
        assert!(
            diags.is_empty(),
            "pop + or handler(err) should typecheck (err typed as IndexError), \
             got: {:?}",
            diags
        );
    }

    #[test]
    fn ok_form_vec_len_and_is_empty_synthesized() {
        let src = r#"
            @form(vec)
            locus ItemListL {
                capacity { heap items of Int; }
            }
            fn main() {
                let l = ItemListL { };
                let n = l.len();
                let e = l.is_empty();
            }
        "#;
        let diags = check(src);
        assert!(
            diags.is_empty(),
            "synthesized len/is_empty should resolve, got: {:?}",
            diags
        );
    }

    #[test]
    fn ok_form_vec_with_struct_cell_type() {
        // Cell type can be a user-defined struct; synthesized
        // methods carry that T through.
        let src = r#"
            type Pair { x: Int; y: Int; }
            @form(vec)
            locus PairsL {
                capacity { heap items of Pair; }
            }
            fn main() {
                let l = PairsL { };
                l.push(Pair { x: 1, y: 2 });
                let p = l.get(0) or raise;
            }
        "#;
        let diags = check(src);
        assert!(
            diags.is_empty(),
            "@form(vec) over a struct cell should typecheck, got: {:?}",
            diags
        );
    }

    #[test]
    fn ok_index_error_type_in_scope_when_form_used() {
        // The synthesized IndexError type is callable as an
        // ordinary type in user code when any form is used.
        let src = r#"
            @form(vec)
            locus L {
                capacity { heap items of Int; }
            }
            fn inspect(e: IndexError) -> Int { return e.index; }
            fn main() { L { }; }
        "#;
        let diags = check(src);
        assert!(
            diags.is_empty(),
            "IndexError should be in scope when form is used, got: {:?}",
            diags
        );
    }

    // === Open-question #24 (2026-05-25) =================
    // The blanket "no fallible on locus methods" rule is
    // narrowed: user-declared `fn` members may carry
    // `fallible(E)`. Substrate-facing surfaces still can't —
    // lifecycle methods (physically by AST shape), mode
    // methods (same), and bus-subscribed handlers (by an
    // explicit rejection at the subscribe site).
    // Spec narrowing: open-questions.md #24.

    #[test]
    fn ok_locus_method_declared_fallible_post_24() {
        let src = r#"
            type E { code: Int; }
            locus L {
                fn check() -> Int fallible(E) {
                    return 1;
                }
            }
            fn main() { L { }; }
        "#;
        let diags = check(src);
        assert!(
            diags.is_empty(),
            "expected clean check on user-declared fallible locus method \
             post-#24; got: {:?}",
            diags
        );
    }

    #[test]
    fn err_bus_subscribed_handler_cant_be_fallible() {
        // Bus dispatch has no caller frame to address a value
        // error; subscribing a fallible fn is the kind of
        // construct #24 explicitly preserves a rejection for.
        let src = r#"
            type Tick { n: Int; }
            type E { code: Int; }
            locus L {
                bus { subscribe "tick" as on_tick of type Tick; }
                fn on_tick(t: Tick) -> Int fallible(E) {
                    return 1;
                }
            }
            fn main() { L { }; }
        "#;
        let diags = check(src);
        assert!(
            diags.iter().any(|d| {
                d.message.contains("bus-subscribed")
                    && d.message.contains("can't be fallible")
            }),
            "expected bus-subscribed-fallible rejection, got: {:?}",
            diags
        );
    }

    #[test]
    fn ok_locus_method_calls_fallible_free_fn() {
        // The escape hatch: a locus method can call a fallible
        // free fn and address the error at the call site.
        let src = r#"
            type E { msg: String; }
            fn parse_int(s: String) -> Int fallible(E) { return 0; }
            locus L {
                fn handle() -> Int {
                    let v = parse_int("42") or 0;
                    return v;
                }
            }
            fn main() { L { }; }
        "#;
        let diags = check(src);
        assert!(
            diags.is_empty(),
            "locus method calling fallible free fn with `or` should typecheck, got: {:?}",
            diags
        );
    }

    #[test]
    fn ok_form_vec_method_fallible_unaffected() {
        // Stdlib-synthesized `@form(vec)` methods (get / pop)
        // are application-layer storage substrate, not locus-
        // structural surface. They remain fallible.
        let src = r#"
            @form(vec)
            locus L { capacity { heap items of Int; } }
            fn main() {
                let l = L { };
                l.push(1);
                let v = l.get(0) or -1;
                let _ = v;
            }
        "#;
        let diags = check(src);
        assert!(
            diags.is_empty(),
            "@form(vec) synthesized get should still be fallible, got: {:?}",
            diags
        );
    }

    #[test]
    fn ok_send_via_cross_seed_qualified_topic() {
        // Bug 1 regression. The parser admits `alias::Topic` as a
        // bus subject in `subscribe`, `publish`, and `<-` positions.
        // The codegen-side pre-pass resolves the qualified path
        // through the import path-rename table. The typechecker
        // doesn't see the merged + mangled program, so it must
        // accept `Expr::Path(alias::Topic) <- payload;` directly
        // using the leaf segment as the subject — mirroring how
        // resolve_bus_subject treats QualifiedTopic in subscribe /
        // publish declarations (leaf name + Ty::Unknown payload).
        //
        // Before the fix, the send-statement LHS fell through to
        // "computed subject" and errored with "wildcard publish
        // required".
        let src = r#"
            locus Pub {
                bus { publish src::Heartbeat; }
                run() {
                    src::Heartbeat <- src::Beat { n: 42 };
                }
            }
            fn main() { Pub { }; }
        "#;
        // `src::` is declared by no seed in this one-file program, so
        // the whole-program rule (GH #911 B2) refuses it there — as it
        // should. The send-LHS resolution this test pins is a
        // single-file question.
        let diags = check_single_file(src);
        assert!(
            diags.is_empty(),
            "expected cross-seed send to typecheck cleanly; got: {:?}",
            diags
        );
    }

    // === FUv0.8.2 #1 stdlib error-type collision tests ====

    #[test]
    fn err_user_parse_error_shadows_stdlib_with_wrong_shape() {
        // User declares `type ParseError` with fields the
        // stdlib's parse_int / parse_float don't expect. The
        // collision check fires at the user's decl span — we
        // need to USE a stdlib parse_* fn so `bundle_uses_form_machinery`
        // routes through inject_builtin_types.
        let src = r#"
            type ParseError { code: Int; }
            fn main() {
                let v = std::str::parse_int("42") or raise;
            }
        "#;
        let diags = check(src);
        assert!(
            diags.iter().any(|d| {
                d.message.contains("shadows the stdlib's `ParseError`")
                    && d.message.contains("kind: String")
                    && d.message.contains("std::str::ParseError")
            }),
            "expected ParseError-shadow diagnostic, got: {:?}",
            diags
        );
    }

    /// Which builtin error a stdlib call fails with is its row's error
    /// column: `std::time::parse_iso8601` is `! "ParseError"`. The
    /// resolver's hand list knew only `std::str::parse_*`, so this
    /// program checked clean and lowering refused it.
    #[test]
    fn err_user_parse_error_shadows_stdlib_for_time_parse() {
        let src = r#"
            type ParseError { code: Int; }
            fn main() {
                let t = std::time::parse_iso8601("2026-10-06T00:00:00Z") or raise;
            }
        "#;
        let diags = check(src);
        let shadow: Vec<(&str, &str)> = diags
            .iter()
            .filter(|d| d.message.contains("shadows"))
            .map(|d| (d.message.as_str(), &src[d.span.start.0 as usize..d.span.end.0 as usize]))
            .collect();
        assert_eq!(
            shadow,
            vec![(
                "user-declared `type ParseError` shadows the stdlib's \
                 `ParseError` but is missing the expected `kind: String` \
                 field (the stdlib's own code, merged into every program, \
                 and lowering build `ParseError` under that name on \
                 failure). Either match the stdlib shape, rename your \
                 type (e.g. `MyParseError`), or use `std::str::ParseError` \
                 qualified where you need the stdlib's shape.",
                "type ParseError { code: Int; }",
            )],
            "all diagnostics: {:?}",
            diags
        );
    }

    #[test]
    fn ok_user_parse_error_matches_stdlib_shape() {
        // User declares a type with the same name but the right
        // shape; the collision check is silent (typecheck clean
        // on shape grounds; codegen uses the user's matching
        // version).
        let src = r#"
            type ParseError { kind: String; input: String; }
            fn main() {
                let v = std::str::parse_int("42") or raise;
            }
        "#;
        let diags = check(src);
        assert!(
            !diags.iter().any(|d| d.message.contains("shadows")),
            "expected no shadow diag when shape matches; got: {:?}",
            diags
        );
    }

    #[test]
    fn err_user_io_error_shadows_stdlib_with_wrong_shape() {
        // Same pattern for IoError, which the stdlib uses for
        // std::io::fs::* path-calls.
        let src = r#"
            type IoError { reason: String; }
            fn main() {
                let s = std::io::fs::read_file("/tmp/x") or raise;
            }
        "#;
        let diags = check(src);
        assert!(
            diags.iter().any(|d| {
                d.message.contains("shadows the stdlib's `IoError`")
                    && d.message.contains("std::io::IoError")
            }),
            "expected IoError-shadow diagnostic, got: {:?}",
            diags
        );
    }

    #[test]
    fn err_user_crypto_error_shadows_stdlib_with_wrong_shape() {
        // CryptoError is reached via `std::crypto::ecdsa_p256_sign`
        // in `or` context (fallible form). A user type of the same
        // name with the wrong shape must surface the shadow diag.
        let src = r#"
            type CryptoError { code: Int; }
            fn main() {
                let k = std::bytes::from_string("k");
                let m = std::bytes::from_string("m");
                let sig = std::crypto::ecdsa_p256_sign(k, m) or raise;
            }
        "#;
        let diags = check(src);
        assert!(
            diags.iter().any(|d| {
                d.message.contains("shadows the stdlib's `CryptoError`")
                    && d.message.contains("std::crypto::CryptoError")
            }),
            "expected CryptoError-shadow diagnostic, got: {:?}",
            diags
        );
    }

    #[test]
    fn err_user_parse_error_in_a_program_that_calls_no_parser() {
        // The stdlib's own bodies are merged into every program and
        // call `std::str::parse_int` (`std::cli`, `std::http`), so a
        // program's `ParseError` stands in for the stdlib's whether or
        // not the program calls a parser: the build refused this one
        // after the check accepted it (the check/build agreement
        // ratchet). The check refuses it at the declaration now.
        let src = r#"
            type ParseError { code: Int; }
            fn main() {
                let _ = ParseError { code: 1 };
            }
        "#;
        let diags = check(src);
        assert!(
            diags.iter().any(|d| d.message.contains("shadows the stdlib's `ParseError`")),
            "expected the ParseError-shadow diagnostic; got: {:?}",
            diags
        );
    }

    // === Phase 3 routing-key static checks ===============

    #[test]
    fn keyed_by_field_must_exist_on_payload() {
        let src = r#"
            type T { n: Int; }
            topic K { payload: T; subject: "k"; keyed_by missing; }
        "#;
        let diags = check(src);
        assert!(
            diags.iter().any(|d| {
                d.message.contains("`keyed_by`")
                    && d.message.contains("missing")
                    && d.message.contains("does not exist")
            }),
            "expected missing-field diag, got: {:?}",
            diags
        );
    }

    #[test]
    fn keyed_by_field_must_be_key_eligible() {
        // Gap B (2026-07-17): String became key-eligible, so the
        // rejected exemplar is Bytes (hash+compare over binary
        // blobs is NOT supported — no NUL-terminated compare).
        let src = r#"
            type T { blob: Bytes; }
            topic K { payload: T; subject: "k"; keyed_by blob; }
        "#;
        let diags = check(src);
        assert!(
            diags.iter().any(|d| {
                d.message.contains("routing-key fields")
            }),
            "expected key-eligibility diag, got: {:?}",
            diags
        );
    }

    #[test]
    fn keyed_by_accepts_int_decimal_time_duration_bool() {
        let src = r#"
            type T {
                a: Int;
                b: Decimal;
                c: Time;
                d: Duration;
                e: Bool;
                f: String;
            }
            topic A { payload: T; subject: "a"; keyed_by a; }
            topic B { payload: T; subject: "b"; keyed_by b; }
            topic C { payload: T; subject: "c"; keyed_by c; }
            topic D { payload: T; subject: "d"; keyed_by d; }
            topic E { payload: T; subject: "e"; keyed_by e; }
            topic F { payload: T; subject: "f"; keyed_by f; }
        "#;
        let diags = check(src);
        assert!(
            !diags.iter().any(|d| {
                d.message.contains("routing-key fields")
                    || d.message.contains("does not exist")
            }),
            "expected no key-eligibility diag for valid types; got: {:?}",
            diags
        );
    }

    // (`on_unmatched_fail_pending_impl_diag` and
    // `on_unmatched_fallback_pending_impl_diag` were authored in
    // typecheck slice 2 when both policies still emitted "v0.1
    // ships swallow first" diags. fail + fallback shipped in
    // later slices; the diags are gone. Positive coverage for
    // both policies now lives in
    // crates/hale-codegen/tests/bus_routing_keys.rs end-to-end.)

    #[test]
    fn on_unmatched_without_keyed_by_rejected() {
        let src = r#"
            type T { n: Int; }
            topic K {
                payload: T; subject: "k";
                on_unmatched: swallow;
            }
        "#;
        let diags = check(src);
        assert!(
            diags.iter().any(|d| {
                d.message.contains("on_unmatched")
                    && d.message.contains("no `keyed_by`")
            }),
            "expected on_unmatched-without-keyed_by diag, got: {:?}",
            diags
        );
    }

    #[test]
    fn keyed_by_with_swallow_is_clean() {
        let src = r#"
            type T { id: Int; }
            topic K {
                payload: T; subject: "k"; keyed_by id;
                on_unmatched: swallow;
            }
        "#;
        let diags = check(src);
        assert!(
            !diags.iter().any(|d| {
                d.message.contains("not yet implemented")
                    || d.message.contains("does not exist")
                    || d.message.contains("routing-key fields")
                    || d.message.contains("no `keyed_by`")
            }),
            "expected no Phase-3 diags for valid swallow topic; got: {:?}",
            diags
        );
    }
}

mod unowned_subscriber_tests {
    //! 2026-05-29: a `bus subscribe`-declaring locus instantiated
    //! unowned inside a bus HANDLER body dissolves at handler
    //! return, so its subscription can never fire — hard error,
    //! softenable via `--allow-unowned-subscriber`
    //! (`check_bundle_opts(_, true)`). Owned (accept'd) and
    //! `run()`-spawned subscribers are NOT flagged.

    use super::*;
    use hale_syntax::parse_source;
    use std::collections::BTreeMap;

    fn flagged(src: &str, allow: bool) -> bool {
        let p = parse_source(src).expect("parses");
        let mut programs: BTreeMap<String, &Program> = BTreeMap::new();
        programs.insert(String::new(), &p);
        let diags = check_bundle_opts(&Bundle::new(programs), allow);
        diags.iter().any(|d| d.message.contains("instantiated unowned"))
    }

    const UNOWNED_IN_HANDLER: &str = r#"
        type Trigger { n: Int; }
        type Data { v: Int; }
        locus Child {
            params { id: Int = 0; }
            bus { subscribe "data" as on_data of type Data; }
            fn on_data(d: Data) { println("got"); }
        }
        locus Disp {
            bus { subscribe "trig" as on_trig of type Trigger; }
            fn on_trig(t: Trigger) { let c = Child { id: 1 }; }
        }
        fn main() { Disp { }; }
    "#;

    #[test]
    fn unowned_subscriber_in_handler_rejected() {
        assert!(flagged(UNOWNED_IN_HANDLER, false));
    }

    #[test]
    fn allow_flag_silences_it() {
        assert!(!flagged(UNOWNED_IN_HANDLER, true));
    }

    #[test]
    fn accepted_subscriber_in_handler_clean() {
        // Disp accepts Child -> owned -> not flagged.
        let src = r#"
            type Trigger { n: Int; }
            type Data { v: Int; }
            locus Child {
                params { id: Int = 0; }
                bus { subscribe "data" as on_data of type Data; }
                fn on_data(d: Data) { println("got"); }
            }
            locus Disp {
                accept(c: Child) { }
                bus { subscribe "trig" as on_trig of type Trigger; }
                fn on_trig(t: Trigger) { Child { id: 1 }; }
            }
            fn main() { Disp { }; }
        "#;
        assert!(!flagged(src, false));
    }

    #[test]
    fn subscriber_spawned_in_run_clean() {
        // Spawned in run() (not a handler) -> lives for run()'s
        // scope, receives messages published during it -> fine.
        let src = r#"
            type Data { v: Int; }
            locus Watcher {
                params { id: Int = 0; }
                bus { subscribe "data" as on_data of type Data; }
                fn on_data(d: Data) { println("got"); }
            }
            locus Producer {
                bus { publish "data" of type Data; }
                run() {
                    Watcher { id: 1 };
                    "data" <- Data { v: 10 };
                }
            }
            fn main() { Producer { }; }
        "#;
        assert!(!flagged(src, false));
    }

    #[test]
    fn non_subscriber_in_handler_clean() {
        // Child has no bus subscribe -> not flagged even unowned.
        let src = r#"
            type Trigger { n: Int; }
            locus Child {
                params { id: Int = 0; }
                fn read() -> Int { return self.id; }
            }
            locus Disp {
                bus { subscribe "trig" as on_trig of type Trigger; }
                fn on_trig(t: Trigger) { let c = Child { id: 1 }; }
            }
            fn main() { Disp { }; }
        "#;
        assert!(!flagged(src, false));
    }
}

mod set_type_tests {
    //! GH #1530 step 1: a set type, `type S = A | B;`. Its members are
    //! distinct structs or enums, none a set; a member's value flows into
    //! its set; a pattern names a member by its type alone, exhaustively.

    use super::*;
    use hale_syntax::parse_source;

    fn errors(src: &str) -> Vec<String> {
        let p = parse_source(src).unwrap_or_else(|d| panic!("parse: {:?}", d[0].message));
        check_program(&p).into_iter().filter(|d| d.is_error()).map(|d| d.message).collect()
    }

    const MEMBERS: &str = "type Book { id: Int; }\ntype Trade { qty: Int; }\ntype Side = enum { Buy, Sell };\n";

    #[test]
    fn members_flow_into_their_set_and_match_by_type() {
        let src = format!(
            "{MEMBERS}type In = Book | Trade | Side;\n\
             fn make(n: Int) -> In {{ if n == 0 {{ return Book {{ id: 1 }}; }} return Side::Buy; }}\n\
             fn name(m: In) -> String {{ return match m {{ Book(b) -> \"book\", Trade(_) -> \"trade\", Side(_) -> \"side\" }}; }}\n\
             fn main() {{ let t: In = Trade {{ qty: 2 }}; println(name(t)); println(name(make(0))); }}\n"
        );
        assert_eq!(errors(&src), Vec::<String>::new());
    }

    #[test]
    fn a_member_is_a_declared_struct_or_enum_and_named_once() {
        assert_eq!(
            errors(&format!("{MEMBERS}type Count = Int;\ntype In = Book | Count;\nfn main() {{ }}\n")),
            vec!["set `In`: its member `Count` is not a struct or an enum the program declares; a member is its own \
                  discriminant, so it is a type of its own: declare a struct that holds the value"]
        );
        assert_eq!(
            errors(&format!("{MEMBERS}type In = Book | Trade | Book;\nfn main() {{ }}\n")),
            vec!["set `In`: `Book` is its member twice; a member is named once"]
        );
        // a generic record's alias is a record (`type P = Box<Int>;`)
        let generic = format!("{MEMBERS}type Box<T> {{ value: T; }}\ntype P = Box<Int>;\ntype In = P | Book;\nfn main() {{ }}\n");
        assert_eq!(errors(&generic), Vec::<String>::new());
        assert_eq!(
            errors(&format!("{MEMBERS}type In = Book | Trade;\ntype Out = In | Side;\nfn main() {{ }}\n")),
            vec!["set `Out`: its member `In` is a set itself; a set's members are the types it holds, so name `In`'s \
                  members in `Out` instead"]
        );
    }

    #[test]
    fn a_set_member_is_a_named_type() {
        for member in ["[Int; 2]", "Int", "(Int, Int)"] {
            let e = parse_source(&format!("type Book {{ id: Int; }}\ntype In = Book | {member};\n")).err().expect("refused");
            assert!(e[0].message.starts_with("a set's member is a named type the program declares"), "{member}: {}", e[0].message);
        }
    }

    #[test]
    fn a_match_names_members_of_its_set_and_covers_them() {
        let set = format!("{MEMBERS}type In = Book | Trade;\n");
        assert_eq!(
            errors(&format!("{set}fn f(m: In) -> Int {{ return match m {{ Book(_) -> 1, Side(_) -> 2, _ -> 3 }}; }}\nfn main() {{ }}\n")),
            vec!["`Side` is not a member of the set `In`, whose members are Book, Trade"]
        );
        assert_eq!(
            errors(&format!("{set}fn f(m: In) -> Int {{ return match m {{ Book(_) -> 1 }}; }}\nfn main() {{ }}\n")),
            vec!["match is not exhaustive; add a `_` arm or cover all cases of `In`"]
        );
        // a value of no member's type is no set's
        assert_eq!(
            errors(&format!("{set}fn f(m: In) {{ }}\nfn main() {{ f(Side::Buy); }}\n")),
            vec!["argument 0 type mismatch: expected `In`, got `Side`"]
        );
    }
}

mod seam_tests {
    //! GH #1530 step 2: a seam's refusals. Coverage both ways (every member
    //! has one eater; every member a hop meets is in its parameter's set),
    //! every failure placed, one tower, and the closed flow is the locus's
    //! `run`.

    use super::*;
    use hale_syntax::parse_source;

    fn errors(src: &str) -> Vec<String> {
        let p = parse_source(src).unwrap_or_else(|d| panic!("parse: {:?}", d[0].message));
        check_program(&p).into_iter().filter(|d| d.is_error()).map(|d| d.message).collect()
    }

    const PARTS: &str = "\
type A { n: Int; }
type B { n: Int; }
type C { n: Int; }
type In = A | B;
type Out = A | B;
type Oops { why: String; }
locus Dec {
    fn decode(s: String) -> In { return A { n: len(s) }; }
    fn risky(s: String) -> In fallible(Oops) { return A { n: len(s) }; }
}
locus Enc { fn encode(o: Out) -> String { return \"x\"; } }
locus Sink { fn put(s: String) { } }
interface Handler { fn a(x: A) -> String; }
";

    fn seam(handler: &str, chain: &str) -> Vec<String> {
        errors(&format!(
            "{PARTS}{handler}\nlocus G {{\n    params {{ dec: Dec = Dec {{ }}; h: H = H {{ }}; enc: Enc = Enc {{ }}; sink: Sink = Sink {{ }}; }}\n    {chain}\n}}\nfn main() {{ }}\n"
        ))
    }

    const H: &str = "locus H { fn a(x: A) -> String { return \"a\"; } fn b(x: B) -> String { return \"b\"; } }";

    #[test]
    fn a_covered_seam_checks() {
        assert_eq!(seam(H, "seam f(s: String) { s -> self.dec.decode -> self.h; }"), Vec::<String>::new());
    }

    /// A refused seam is the one error: its method is still declared from
    /// what the seam spells, so its callers check (the refusal used to
    /// cascade as "no field `f` on `G`" at every call).
    #[test]
    fn a_refused_seam_is_its_callers_one_error() {
        let refusal = "`self.h` has no method taking `B`, which reaches it from `self.dec.decode`: every member has one eater";
        let h = "locus H { fn a(x: A) -> String { return \"a\"; } }";
        // a declared result: its callers use it as one
        assert_eq!(
            seam(h, "seam f(s: String) -> String { s -> self.dec.decode -> self.h; }\n    fn use_it() -> Int { return len(self.f(\"x\")); }"),
            vec![refusal]
        );
        // no result written: unknown, which any use accepts
        assert_eq!(
            seam(h, "seam f(s: String) { s -> self.dec.decode -> self.h; }\n    fn use_it() { let r = self.f(\"x\"); println(r); }"),
            vec![refusal]
        );
        // `or end;` passes a failure on: its callers address it
        assert_eq!(
            seam(h, "seam f(s: String) -> String { s -> self.dec.risky -> self.h; or end; }\n    fn use_it() -> String { return self.f(\"x\") or \"none\"; }"),
            vec![refusal.replace("decode", "risky")]
        );
    }

    /// A closed seam's `or violate NAME;` checks: its frame is a turn that
    /// returns a value, so the violation is `run`'s, where a value-returning
    /// method's would be refused (F.42). Both the locus's own hops and a
    /// chain through child loci.
    #[test]
    fn a_closed_seams_or_violate_checks() {
        let own = "type Bad { why: String; }\n\
            locus G {\n\
                params { k: Int = 0; }\n\
                closure fuse { captures: k; epoch inline; }\n\
                fn next() -> Int { return 1; }\n\
                fn decode(x: Int) -> String fallible(Bad) { fail Bad { why: \"bad\" }; }\n\
                fn put(s: String) { println(s); }\n\
                seam { self.next() -> self.decode -> self.put; or violate fuse; }\n\
            }\n\
            fn main() { G {}; }\n";
        assert_eq!(errors(own), Vec::<String>::new());
        let children = "type Bad { why: String; }\n\
            locus Src { fn next() -> Int { return 1; } }\n\
            locus Dec { fn decode(x: Int) -> String fallible(Bad) { fail Bad { why: \"bad\" }; } }\n\
            locus Sink { fn put(s: String) { println(s); } }\n\
            locus G {\n\
                params { k: Int = 0; src: Src = Src { }; dec: Dec = Dec { }; sink: Sink = Sink { }; }\n\
                closure fuse { captures: k; epoch inline; }\n\
                seam { self.src.next() -> self.dec.decode -> self.sink.put; or violate fuse; }\n\
            }\n\
            fn main() { G {}; }\n";
        assert_eq!(errors(children), Vec::<String>::new());
    }

    #[test]
    fn every_member_has_one_eater() {
        assert_eq!(
            seam("locus H { fn a(x: A) -> String { return \"a\"; } }", "seam f(s: String) { s -> self.dec.decode -> self.h; }"),
            vec!["`self.h` has no method taking `B`, which reaches it from `self.dec.decode`: every member has one eater"]
        );
        assert_eq!(
            seam(
                "locus H { fn a(x: A) -> String { return \"a\"; } fn b(x: B) -> String { return \"b\"; } fn any(x: In) -> String { return \"i\"; } }",
                "seam f(s: String) { s -> self.dec.decode -> self.h; }"
            ),
            vec![
                "`self.h.a` and `self.h.any` both take `A`: a member has one eater",
                "`self.h.b` and `self.h.any` both take `B`: a member has one eater"
            ]
        );
    }

    #[test]
    fn every_member_a_method_hop_meets_is_its_parameters() {
        assert_eq!(
            seam("locus H { fn a(x: A) -> C { return C { n: 1 }; } fn b(x: B) -> A { return A { n: 2 }; } }", "seam f(s: String) { s -> self.dec.decode -> self.h -> self.enc.encode; }"),
            vec!["`self.enc.encode` takes `Out`, and `C` reaching it from `self.h.a` is not one of its members"]
        );
    }

    #[test]
    fn every_failure_is_placed() {
        assert_eq!(
            seam(H, "seam f(s: String) { s -> self.dec.risky -> self.h; }"),
            vec!["`self.dec.risky` fails with `Oops`, and no later hop takes it: add `Oops` to a later hop's set, or route it with `or end;` or `or violate <closure>;`"]
        );
        assert_eq!(seam(H, "seam f(s: String) { s -> self.dec.risky -> self.h; or end; }"), Vec::<String>::new());
        assert_eq!(
            seam(H, "seam f(s: String) { s -> self.dec.risky -> self.h; or violate broken; }"),
            vec!["a callable seam's uncovered failure fails the call: write `or end;` (a closure is violated by the flow `run` is, the closed seam)"]
        );
    }

    #[test]
    fn a_seam_is_one_tower_with_a_static_chain() {
        assert_eq!(
            errors(&format!(
                "{PARTS}{H}\nlocus G {{ params {{ h: Handler; }} seam f(x: A) {{ x -> self.h; }} }}\nfn main() {{ }}\n"
            )),
            vec!["`self.h` is the interface `Handler`, so the method a hop on it calls is not known here: a seam's chain is static"]
        );
        assert_eq!(
            errors(&format!(
                "{PARTS}{H}\nmain locus G {{\n    params {{ dec: Dec = Dec {{ }}; h: H = H {{ }}; }}\n    placement {{ h: cooperative(pool = work); }}\n    seam f(s: String) {{ s -> self.dec.decode -> self.h; }}\n}}\nfn main() {{ G {{ }}; }}\n"
            )),
            vec!["`self.h` runs on pool `work`, another tower than the seam's: a seam is one tower; across pools, use the bus"]
        );
        assert_eq!(
            seam(H, "seam f(s: String) { s -> self.nope; }"),
            vec!["`self.nope` is neither a method of `G` nor a child locus of it"]
        );
    }

    #[test]
    fn a_closed_seam_is_the_run_and_ends_at_a_sink() {
        let feed = "locus Feed { fn next() -> String fallible(Oops) { return \"x\"; } }";
        let g = |chain: &str, extra: &str| {
            errors(&format!(
                "{PARTS}{H}\n{feed}\nlocus G {{\n    params {{ feed: Feed = Feed {{ }}; dec: Dec = Dec {{ }}; enc: Enc = Enc {{ }}; sink: Sink = Sink {{ }}; }}\n    {extra}\n    {chain}\n}}\nfn main() {{ }}\n"
            ))
        };
        assert_eq!(g("seam { self.feed.next() -> self.dec.decode -> self.enc.encode -> self.sink.put; }", ""), Vec::<String>::new());
        assert_eq!(
            g("seam { self.feed.next() -> self.dec.decode -> self.enc.encode; }", ""),
            vec!["the seam's last hop ends with `String` from `self.enc.encode`; a closed flow ends at a sink, a method that takes the value and returns nothing"]
        );
        assert_eq!(
            g("seam { self.feed.next() -> self.dec.decode -> self.enc.encode -> self.sink.put; }", "run() { }"),
            vec!["`G` has its own `run`: a closed seam is the locus's `run`, so the locus has one or the other"]
        );
    }

    #[test]
    fn a_callable_seam_begins_at_its_parameter() {
        assert_eq!(
            seam(H, "fn side(s: String) -> String { return s; }\n    seam f(s: String) { self.side(s) -> self.dec.decode -> self.h; }"),
            vec!["a callable seam's chain begins at its parameter (`s -> …`); a call there is a source, which only the closed seam (`seam { … }`) has"]
        );
        assert_eq!(
            seam(H, "seam f(s: String) { missing -> self.dec.decode -> self.h; }"),
            vec!["a callable seam's chain begins at its parameter (`s -> …`); a call there is a source, which only the closed seam (`seam { … }`) has"]
        );
    }

    #[test]
    fn a_sink_spelled_unit_returns_nothing() {
        let feed = "locus Feed { fn next() -> String fallible(Oops) { return \"x\"; } }\nlocus Unit { fn put(s: String) -> () { } }";
        assert_eq!(
            errors(&format!(
                "{PARTS}{H}\n{feed}\nlocus G {{\n    params {{ feed: Feed = Feed {{ }}; dec: Dec = Dec {{ }}; enc: Enc = Enc {{ }}; u: Unit = Unit {{ }}; }}\n    seam {{ self.feed.next() -> self.dec.decode -> self.enc.encode -> self.u.put; }}\n}}\nfn main() {{ }}\n"
            )),
            Vec::<String>::new()
        );
    }

    #[test]
    fn a_callable_seam_returns_one_type_and_fails_with_one() {
        assert_eq!(
            seam(
                "locus H { fn a(x: A) -> String { return \"a\"; } fn b(x: B) -> Int { return 1; } }",
                "seam f(s: String) { s -> self.dec.decode -> self.h; }"
            ),
            vec!["the seam's paths end in `Int`, `String`; declare what it returns (`seam f(…) -> R`), a set holding them all"]
        );
        assert_eq!(
            seam(
                "type E2 { why: String; }\nlocus H { fn a(x: A) -> String fallible(E2) { return \"a\"; } fn b(x: B) -> String { return \"b\"; } }",
                "seam f(s: String) { s -> self.dec.risky -> self.h; or end; }"
            ),
            vec!["the seam fails with `E2`, `Oops`, and a callable seam fails with one type: route the others to a later hop"]
        );
    }
}

mod default_literal_tests {
    //! A record literal in a default is held to the rule every record
    //! literal is: a field with no default of its own is written. A default
    //! is typed where it is evaluated, and that walk's errors are not the
    //! caller's, so a literal default that left one out passed the check and
    //! failed the build ("literal missing field").

    use super::*;
    use hale_syntax::parse_source;

    fn errors(src: &str) -> Vec<String> {
        let p = parse_source(src).unwrap_or_else(|d| panic!("parse: {:?}", d[0].message));
        check_program(&p).into_iter().filter(|d| d.is_error()).map(|d| d.message).collect()
    }

    const BUDGET: &str = "type BudgetSet { cap: Int; spent: Int = 0; slots: bounded[Int; 4]; }\n";

    #[test]
    fn a_literal_default_missing_a_field_is_refused_at_the_literal() {
        let missing = vec!["type `BudgetSet`: missing field `cap`".to_string()];
        // a record type's field default
        assert_eq!(errors(&format!("{BUDGET}type Cfg {{ budget: BudgetSet = BudgetSet {{ }}; }}\nfn main() {{ }}\n")), missing);
        // a fn's parameter default
        assert_eq!(errors(&format!("{BUDGET}fn f(b: BudgetSet = BudgetSet {{ }}) -> Int {{ return b.cap; }}\nfn main() {{ }}\n")), missing);
        // a method's
        assert_eq!(
            errors(&format!("{BUDGET}locus L {{ fn f(b: BudgetSet = BudgetSet {{ spent: 1 }}) -> Int {{ return b.cap; }} }}\nfn main() {{ }}\n")),
            missing
        );
        // nested inside another literal
        assert_eq!(
            errors(&format!("{BUDGET}type Inner {{ b: BudgetSet; }}\ntype Cfg {{ inner: Inner = Inner {{ b: BudgetSet {{ }} }}; }}\nfn main() {{ }}\n")),
            missing
        );
        // a locus's `params` default reports it once, where it is typed
        assert_eq!(errors(&format!("{BUDGET}locus L {{ params {{ budget: BudgetSet = BudgetSet {{ }}; }} }}\nfn main() {{ }}\n")), missing);
    }

    /// B7 / G19 (spec/types.md § Locus params): a locus param of a record
    /// whose every field has a default may be left out, as `T { }`; one
    /// field without a default keeps it required.
    #[test]
    fn an_all_defaulted_record_param_may_be_left_out() {
        let src = "type Cfg { host: String = \"h\"; port: Int = 8080; }\n\
                   locus Server { params { cfg: Cfg; } fn port() -> Int { return self.cfg.port; } }\n\
                   fn main() { let s = Server { }; println(s.port()); }\n";
        assert_eq!(errors(src), Vec::<String>::new());
        let src = "type Cfg { host: String; port: Int = 8080; }\n\
                   locus Server { params { cfg: Cfg; } }\n\
                   fn main() { let s = Server { }; }\n";
        assert_eq!(errors(src), vec!["locus `Server`: missing field `cfg`".to_string()]);
    }

    #[test]
    fn a_complete_literal_default_checks() {
        // every field without a default written; a defaulted and a bounded
        // field left out
        assert_eq!(
            errors(&format!(
                "{BUDGET}type Cfg {{ budget: BudgetSet = BudgetSet {{ cap: 3 }}; }}\nfn f(b: BudgetSet = BudgetSet {{ cap: 1 }}) -> Int {{ return b.cap; }}\nfn main() {{ }}\n"
            )),
            Vec::<String>::new()
        );
    }
}

mod default_scope_tests {
    //! A default reads only its own fields and constants (spec/types.md §
    //! Locus params): it is evaluated where the literal or call that leaves
    //! it is written, and nothing of that scope is the declaration's to
    //! read. A name it reads must be a module-level item, a builtin, or one
    //! it binds itself; `self` is its own only in a locus's `params`. A
    //! caller binding that would shadow a name the default reads is refused
    //! where the default is left out.

    use super::*;
    use hale_syntax::parse_source;

    fn errors(src: &str) -> Vec<String> {
        let p = parse_source(src).unwrap_or_else(|d| panic!("parse: {:?}", d[0].message));
        check_program(&p).into_iter().filter(|d| d.is_error()).map(|d| d.message).collect()
    }

    fn caller(name: &str) -> String {
        format!("a default reads only its own fields and constants; `{name}` is in the caller's scope")
    }

    const SELF: &str = "a default reads only its own fields and constants; `self` here is the caller's";

    #[test]
    fn a_default_naming_the_callers_scope_is_refused_where_it_is_written() {
        // a record type's field default: a caller local, a fn value bound there
        assert_eq!(errors("type R { b: Int = a + 1; }\nfn main() { let a = 2; let r = R { }; }\n"), vec![caller("a")]);
        assert_eq!(
            errors("fn value() -> Int { return 3; }\ntype R { b: Int = compute(); }\nfn main() { let compute = value; let r = R { }; }\n"),
            vec![caller("compute")]
        );
        // a fn's, a method's and a hook's parameter default
        assert_eq!(errors("fn f(n: Int = a) -> Int { return n; }\nfn main() { let a = 1; f(); }\n"), vec![caller("a")]);
        assert_eq!(errors("locus L { fn m(n: Int = a) -> Int { return n; } }\nfn main() { }\n"), vec![caller("a")]);
        // an earlier parameter is no name of the default's either
        assert_eq!(errors("fn f(a: Int, b: Int = a * 2) -> Int { return b; }\nfn main() { }\n"), vec![caller("a")]);
        // a locus's `params` default is typed where it is written, so a
        // name of no scope there is already unknown
        assert_eq!(
            errors("locus L { params { n: Int = a; } }\nfn main() { }\n"),
            vec!["param `n`: unknown identifier `a` in its default".to_string()]
        );
        // `self` in a fn's or method's default is the caller's
        assert_eq!(
            errors("locus L { params { k: Int = 1; } fn m(n: Int = self.k) -> Int { return n; } }\nfn main() { }\n"),
            vec![SELF.to_string()]
        );
        assert_eq!(errors("type R { b: Int = self.a; a: Int = 1; }\nfn main() { }\n"), vec![SELF.to_string()]);
    }

    #[test]
    fn a_default_of_module_items_checks() {
        let src = "const K: Int = 4;\n\
                   fn value(n: Int = K) -> Int { return n; }\n\
                   type OrderId = distinct Int;\n\
                   type Color = enum { red, blue };\n\
                   type Hue = Color;\n\
                   type Inner { c: Int = 3; }\n\
                   type R {\n\
                       k: Int = K + 1;\n\
                       f: Int = value();\n\
                       v: fn() -> Int = value;\n\
                       b: Int = len(\"abc\") + abs(-1);\n\
                       id: OrderId = OrderId(3);\n\
                       at: Time = Time(3ns);\n\
                       hue: Color = Hue::blue;\n\
                       inner: Inner = Inner { };\n\
                       q: Int = std::math::abs_int(-2);\n\
                       own: Int = { let x = 2; x * K };\n\
                       m: Int = match Color::red { Color::red -> 1, Color::blue -> 2, };\n\
                   }\n\
                   locus L { params { a: Int = K; b: Int = self.a + 1; } }\n\
                   fn main() { let r = R { }; }\n";
        assert_eq!(errors(src), Vec::<String>::new());
    }

    /// A name a default binds itself is its own only where it is in scope,
    /// as the checker scopes it: after its `let`, within its block, a match
    /// arm's binding within its arm, an `or` handler's `err` within the
    /// handler. A read before or outside that is the caller's.
    #[test]
    fn a_defaults_own_names_are_its_own_only_in_their_scope() {
        // read in its own initializer: the caller's `a`
        assert_eq!(errors("type R { b: Int = { let a = a + 1; a }; }\nfn main() { let a = 1; let r = R { }; }\n"), vec![caller("a")]);
        // bound in an inner block, read after it
        assert_eq!(
            errors("type R { b: Int = { let ignored = { let a = 99; a }; a + 1 }; }\nfn main() { let a = 1; let r = R { }; }\n"),
            vec![caller("a")]
        );
        // a constant read before a `let` of its name: still the constant,
        // which the caller's binding would shadow where the literal leaves it
        let k = "const K: Int = 4;\ntype R { b: Int = { let first = K; let K = 8; first }; }\n";
        assert_eq!(
            errors(&format!("{k}fn main() {{ let K = 2; let r = R {{ }}; }}\n")),
            vec!["a default reads only its own fields and constants; `K` here is the caller's binding, which a default \
                  left out here would read in place of the module's `K`: rename the binding or pass the value"
                .to_string()]
        );
        assert_eq!(errors(&format!("{k}fn main() {{ let r = R {{ }}; }}\n")), Vec::<String>::new());
        // a match arm's binding: its own within the arm, not after the match
        assert_eq!(errors("type R { b: Int = match 2 { n -> n + 1, }; }\nfn main() { }\n"), Vec::<String>::new());
        assert_eq!(
            errors("type R { b: Int = { let m = match 2 { n -> n, }; m + n }; }\nfn main() { let n = 1; let r = R { }; }\n"),
            vec![caller("n")]
        );
        // an `or` handler's `err`: its own within the handler only
        let fallible = "type Oops { kind: String; }\nfn pick() -> Int fallible(Oops) { return 1; }\n";
        assert_eq!(errors(&format!("{fallible}type R {{ b: Int = pick() or len(err.kind); }}\nfn main() {{ }}\n")), Vec::<String>::new());
        assert_eq!(
            errors(&format!("{fallible}type R {{ b: Int = (pick() or len(err.kind)) + len(err.kind); }}\nfn main() {{ }}\n")),
            vec![caller("err")]
        );
    }

    /// A word after `or` is a narrowing's policy only where the checker
    /// reads the `or` as a narrowing; after any other fallible it is a
    /// value, read like any name: the caller's if no module item, and
    /// refused where a caller's binding shadows the module's.
    #[test]
    fn a_policy_word_is_a_name_unless_the_or_narrows() {
        let parse = "type R { b: Int = std::str::parse_int(\"bad\") or clamp; }\n";
        assert_eq!(errors(&format!("{parse}fn main() {{ let clamp = 7; let r = R {{ }}; }}\n")), vec![caller("clamp")]);
        let shadowed = format!("const clamp: Int = 3;\n{parse}fn main() {{ let clamp = 7; let r = R {{ }}; }}\n");
        assert_eq!(
            errors(&shadowed),
            vec!["a default reads only its own fields and constants; `clamp` here is the caller's binding, which a \
                  default left out here would read in place of the module's `clamp`: rename the binding or pass the value"
                .to_string()]
        );
        // a narrowing's policy word names nothing, whatever the caller binds
        let narrowing = "type Session = Int { range: 0..64; }\ntype R { s: Session = Session(70) or clamp; }\n";
        assert_eq!(errors(&format!("{narrowing}fn main() {{ let clamp = 7; let r = R {{ }}; }}\n")), Vec::<String>::new());
    }

    /// An assignment's target is a name the default resolves too: one of
    /// the caller's is refused, written with `=` or `+=`; a local the
    /// default declares and assigns is its own.
    #[test]
    fn an_assignment_in_a_default_resolves_its_target_as_a_read_does() {
        assert_eq!(errors("type R { b: Int = { a = 3; 0 }; }\nfn main() { let mut a = 1; let r = R { }; }\n"), vec![caller("a")]);
        assert_eq!(errors("type R { b: Int = { a += 3; 0 }; }\nfn main() { let mut a = 1; let r = R { }; }\n"), vec![caller("a")]);
        assert_eq!(
            errors("type R { b: Int = { let mut x = 1; x += 2; x = x * 2; x }; }\nfn main() { let r = R { }; }\n"),
            Vec::<String>::new()
        );
    }

    /// `self` assigned in a record's or a method's default is the caller's
    /// as a `self` read is, with `=` or `+=`; a locus's params default
    /// reads its own earlier param through `self.<param>`.
    #[test]
    fn a_self_assigned_in_a_default_is_the_callers() {
        let self_ = vec![SELF.to_string()];
        let app = "main locus App { params { a: Int = 1; } fn make() -> Int { let r = R { }; return r.b; } }\nfn main() { App { }; }\n";
        assert_eq!(errors(&format!("type R {{ b: Int = {{ self.a += 3; 0 }}; }}\n{app}")), self_);
        assert_eq!(errors(&format!("type R {{ b: Int = {{ self.a = 3; 0 }}; }}\n{app}")), self_);
        assert_eq!(
            errors("locus L { params { k: Int = 1; } fn m(n: Int = { self.k = 2; 0 }) -> Int { return n; } }\nfn main() { }\n"),
            self_
        );
        assert_eq!(errors("locus L { params { a: Int = 1; b: Int = self.a + 1; } }\nfn main() { let l = L { }; }\n"), Vec::<String>::new());
    }

    #[test]
    fn a_caller_binding_that_shadows_a_defaults_name_is_refused_at_the_use() {
        let shadow = |name: &str| {
            format!(
                "a default reads only its own fields and constants; `{name}` here is the caller's binding, which a default \
                 left out here would read in place of the module's `{name}`: rename the binding or pass the value"
            )
        };
        let decls = "const K: Int = 4;\ntype R { b: Int = K + 1; }\nfn f(n: Int = K) -> Int { return n; }\n";
        assert_eq!(errors(&format!("{decls}fn main() {{ let K = 0; let r = R {{ }}; }}\n")), vec![shadow("K")]);
        assert_eq!(errors(&format!("{decls}fn main() {{ let K = 0; f(); }}\n")), vec![shadow("K")]);
        // a locus's params default, where the locus is built
        assert_eq!(
            errors("const K: Int = 4;\nlocus L { params { n: Int = K + 1; } }\nfn main() { let K = 0; let l = L { }; }\n"),
            vec![shadow("K")]
        );
        // the value passed, or no binding of the name: nothing to refuse
        assert_eq!(errors(&format!("{decls}fn main() {{ let K = 0; let r = R {{ b: K }}; f(K); }}\n")), Vec::<String>::new());
        assert_eq!(errors(&format!("{decls}fn main() {{ let r = R {{ }}; f(); }}\n")), Vec::<String>::new());
    }
}

mod unstarted_main_locus_tests {
    //! GH #2108: a seed's own `main locus` is started by its `fn main`. A
    //! seed with the locus and no `fn main` checked clean and failed `hale
    //! build`; `hale check` refuses it now, at the locus's name, in the
    //! build's words (`spec/semantics.md` § "The entry locus"). It is a
    //! build rule (`hale_types::build_rule_diags`), which `hale check`, the
    //! editor and every build path run beside the check, so the seed's
    //! model stands and its laws are still judged.

    use super::*;
    use hale_frontend::snapshot::Config;
    use hale_syntax::parse_source;

    const STARTS: &str = "a `main locus` is started by `fn main`, and this seed has none: add `fn main() { App { }; }`";

    const APP: &str = "main locus App {\n    run() {\n        println(\"hi\");\n    }\n}\n";

    fn refusals(diags: &[Diag]) -> Vec<&Diag> {
        diags.iter().filter(|d| d.message.contains("is started by `fn main`")).collect()
    }

    /// The check and the build rules, as `hale check` reports them.
    fn check(src: &str) -> Vec<Diag> {
        let program = parse_source(src).expect("parses");
        let programs: BTreeMap<String, &Program> = std::iter::once(("main.hl".to_string(), &program)).collect();
        entries::check_bundle_for_build(&Bundle::new(programs), false)
    }

    /// A seed of files, loaded as the editor loads it: the check with the
    /// build rules.
    fn check_seed(files: &[(&str, &str)]) -> Vec<Diag> {
        entries::checked(&entries::load_files(files, Config::editor()))
    }

    #[test]
    fn a_main_locus_with_no_fn_main_is_refused_at_its_name() {
        let diags = check(APP);
        let found = refusals(&diags);
        assert_eq!(found.len(), 1, "{diags:?}");
        assert!(found[0].is_error(), "{:?}", found[0]);
        assert_eq!(found[0].message, STARTS);
        // the name, `App`: line 1, column 12, as the build places it
        let at = APP.find("App").expect("the name");
        assert_eq!((found[0].span.start.as_usize(), found[0].span.end.as_usize()), (at, at + 3));
    }

    #[test]
    fn the_message_names_the_locus_the_seed_declares() {
        let diags = check("main locus Svc {\n    params { }\n}\n");
        let found = refusals(&diags);
        assert_eq!(found.len(), 1, "{diags:?}");
        assert!(found[0].message.ends_with("add `fn main() { Svc { }; }`"), "{}", found[0].message);
    }

    #[test]
    fn a_fn_main_starts_it_or_declares_it_unstarted_and_both_check() {
        // the line the message names
        assert!(refusals(&check(&format!("{APP}\nfn main() {{ App {{ }}; }}\n"))).is_empty());
        // a `fn main` that never builds the locus: it builds, so it checks
        assert!(refusals(&check(&format!("{APP}\nfn main() {{ println(\"no app\"); }}\n"))).is_empty());
        // a `fn main` that starts it through a helper
        assert!(refusals(&check(&format!("{APP}\nfn start() {{ App {{ }}; }}\nfn main() {{ start(); }}\n"))).is_empty());
    }

    #[test]
    fn a_fn_main_in_another_file_of_the_seed_starts_it() {
        let started = check_seed(&[("app.hl", APP), ("main.hl", "fn main() {\n    App { };\n}\n")]);
        assert!(refusals(&started).is_empty(), "{started:?}");
        let unstarted = check_seed(&[("app.hl", APP), ("util.hl", "fn helper() -> Int {\n    return 1;\n}\n")]);
        assert_eq!(refusals(&unstarted).len(), 1, "{unstarted:?}");
    }

    #[test]
    fn a_library_seed_with_no_main_locus_is_not_refused() {
        assert!(refusals(&check("locus Worker {\n    run() { }\n}\nfn helper() -> Int {\n    return 1;\n}\n")).is_empty());
    }

    #[test]
    fn a_test_file_is_held_to_it_and_a_bench_file_is_not() {
        // `hale test` builds a test file as it stands
        let test = check_seed(&[("app_test.hl", APP)]);
        assert_eq!(refusals(&test).len(), 1, "{test:?}");
        // `hale bench` appends the driver's `fn main` to a bench file,
        // which declares none of its own
        let bench = check_seed(&[("app_bench.hl", &format!("{APP}\nfn bench_one() {{ let x = 1 + 1; }}\n"))]);
        assert!(refusals(&bench).is_empty(), "{bench:?}");
    }

    #[test]
    fn an_imported_main_locus_is_its_importers_to_start() {
        let lib = parse_source(APP).expect("parses");
        let mut lib = lib;
        for item in lib.items.iter_mut() {
            if let hale_syntax::ast::TopDecl::Locus(l) = item {
                l.imported = true;
            }
        }
        let app = parse_source("fn helper() -> Int {\n    return 1;\n}\n").expect("parses");
        let programs: BTreeMap<String, &Program> =
            [("lib.hl".to_string(), &lib), ("main.hl".to_string(), &app)].into_iter().collect();
        let diags = entries::check_bundle_for_build(&Bundle::new(programs), false);
        assert!(refusals(&diags).is_empty(), "{diags:?}");
    }

    #[test]
    fn the_refusal_leaves_the_seeds_laws_judged() {
        // A law the seed breaks is still reported beside the refusal:
        // the refusal is a build rule, not an error that takes the model.
        let src = format!(
            "fn report() {{\n    println(\"x\");\n}}\n\nmain locus App {{\n    claims {{\n        quiet: forbid reaches(program, effects(stdio));\n    }}\n    run() {{\n        report();\n    }}\n}}\n"
        );
        let diags = check(&src);
        assert_eq!(refusals(&diags).len(), 1, "{diags:?}");
        assert!(diags.iter().any(|d| d.message.contains("claim `quiet` violated")), "{diags:?}");
        // and the check proper, without the build rules, does not report it
        assert!(refusals(&check_program(&parse_source(&src).expect("parses"))).is_empty());
    }

    #[test]
    fn an_export_module_needs_no_fn_main() {
        let src = format!("{APP}\n@export\nfn add(a: Int, b: Int) -> Int {{\n    return a + b;\n}}\n");
        assert!(refusals(&check(&src)).is_empty());
    }
}

mod range_loop_tests {
    use super::*;
    use hale_syntax::parse_source;

    fn messages(src: &str) -> Vec<String> {
        let p = parse_source(src).expect("parses");
        check_program(&p).into_iter().map(|d| d.message).collect()
    }

    /// GH #2111: a range loop's variable is the `Int` lowering binds it as.
    /// It was bound `Unknown`, so the check held it to nothing: `let s:
    /// String = j` built and held the count in a `String` local.
    #[test]
    fn a_range_loop_s_variable_is_an_int() {
        let m = messages("fn main() {\n    for j in 0..2 { let s: String = j; println(s); }\n}\n");
        assert_eq!(m, vec!["let `s`: expected `String`, got `Int`".to_string()]);
        let clean = messages("fn main() {\n    let mut acc = 1;\n    for i in 1..=3 { acc = acc * i; }\n    println(acc);\n}\n");
        assert!(clean.is_empty(), "{clean:?}");
    }

    /// And its bounds are `Int`s, as the build has them ("for-range bounds
    /// must be Int"), which refused what the check passed.
    #[test]
    fn a_range_loop_s_bounds_are_ints() {
        let m = messages("fn main() {\n    for k in 0.5..2.0 { println(k); }\n}\n");
        assert_eq!(m, vec!["a range loop's bounds are `Int`s; this one is `Float`".to_string()]);
    }
}

mod callee_row_tests {
    use super::*;
    use hale_syntax::parse_source;

    fn messages(src: &str) -> Vec<String> {
        let p = parse_source(src).expect("parses");
        check_program(&p).into_iter().map(|d| d.message).collect()
    }

    /// GH #2111: a call names the method, beside a param of the same name
    /// (`params { hits: Int }` and `fn hits()`), as lowering calls it. The
    /// check took the callee as the param, an `Int` and no fn, and typed
    /// the call `Unknown`, so it held the call's value to nothing.
    #[test]
    fn a_call_names_the_method_beside_a_param_of_its_name() {
        let src = "locus Sub {\n    params { hits: Int = 0; }\n    fn hits() -> Int { return self.hits; }\n}\n\
                   locus Pub {\n    params { sub: Sub = Sub { }; }\n    fn hits() -> Int { let s: String = self.sub.hits(); return 0; }\n}\n\
                   fn main() { let p = Pub { }; println(p.hits()); }\n";
        assert_eq!(messages(src), vec!["let `s`: expected `String`, got `Int`".to_string()]);
    }

    /// A capacity slot's cell is no generic argument: a specialization is
    /// declared under a name its type arguments spell, and no type spells a
    /// cell (F.22), so the build refused `id(self.entries.acquire())` ("a
    /// generic fn specialized at … : a generic argument is a primitive or a
    /// declared type") after the check, which typed the cell (GH #2111),
    /// accepted it. Refused at the call.
    #[test]
    fn a_cell_is_no_generic_argument() {
        let src = "type Entry { key: Int = 0; }\n\
                   fn id<T>(x: T) -> T { return x; }\n\
                   locus L {\n    capacity { pool entries of Entry; }\n    \
                   run() { let c = id(self.entries.acquire()); self.entries.release(c); }\n}\n\
                   fn main() { L { }; }\n";
        let msgs = messages(src);
        assert_eq!(msgs.len(), 1, "{msgs:?}");
        assert!(
            msgs[0].starts_with("generic fn `id`: this call makes `T` `a cell of `entries` (Entry)`, a capacity slot's cell")
                && msgs[0].ends_with("Pass the cell's fields, or write the fn over the element type `Entry`"),
            "{}",
            msgs[0]
        );
    }

    /// A `.Variant` pattern's binder against a generic enum's monomorph is
    /// the monomorph's value (`.Some(x)` against a `Value<Int>` binds an
    /// `Int`), directly and through an alias. The check found a variant's values only in a declared enum,
    /// bound the binder `Unknown` and held it to nothing; the build refused
    /// the program at the match ("match expression arms have mismatched
    /// types: Int vs String").
    #[test]
    fn a_variant_binder_of_a_monomorph_is_its_value() {
        let src = "type Value<T> = enum { Some(T), None };\n\
                   type IntValue = Value<Int>;\n\
                   fn f(v: Value<Int>) -> String {\n    return match v { .Some(x) -> { let s: String = x; s }, .None -> \"n\" };\n}\n\
                   fn g(v: IntValue) -> String {\n    if let .Some(y) = v { let t: String = y; t } else { \"n\" }\n}\n\
                   fn main() { println(f(Value_Int::Some(1))); println(g(Value_Int::None)); }\n";
        assert_eq!(
            messages(src),
            vec!["let `s`: expected `String`, got `Int`".to_string(), "let `t`: expected `String`, got `Int`".to_string()]
        );
    }

    /// A generic enum's monomorph spelled by its mangled name carries its
    /// template's values with the parameters bound: `Value_Int::Some(..)`
    /// is a `Value_Int`, and its value an `Int`, as the build has it
    /// ("Value_Int::Some arg 0: expected type Int, got String"). The check
    /// typed the call `Unknown` and passed the value unchecked.
    #[test]
    fn a_monomorph_s_variant_carries_its_bound_values() {
        let src = "type Value<T> = enum { Some(T), None };\n\
                   fn main() {\n    let a: Value<Int> = Value_Int::Some(1);\n    let b: String = Value_Int::Some(2);\n    \
                   let c = Value_Int::Some(\"x\");\n    println(a == c);\n}\n";
        assert_eq!(
            messages(src),
            vec![
                "let `b`: expected `String`, got `Value_Int`".to_string(),
                "`Value_Int::Some` value 0: expected `Int`, got `String`".to_string(),
            ]
        );
    }

    /// A closure's accumulators are the values lowering reads them as:
    /// `count()` an `Int`, `mean(x)` a `Float`. The check typed both
    /// `Unknown`, so `count() ~~ 2.0` passed it and the build refused it
    /// ("left/right types differ (Int vs Float)", at the locus).
    #[test]
    fn a_closure_s_accumulators_are_typed() {
        let src = "locus T {\n    params { n: Int = 0; f: Float = 0.0; }\n    \
                   closure b { count() ~~ 2.0 within 0.5; }\n    closure c { mean(self.f) ~~ 0.5 within 0.1; }\n    \
                   closure d { count() ~~ 2 within 0; }\n    fn tick() { self.n = self.n + 1; }\n}\n\
                   fn main() { let t = T { }; t.tick(); }\n";
        assert_eq!(
            messages(src),
            vec![
                "closure `b`: the band is a `Float` (the other side is one), and its left side is an `Int`; a \
                 closure compares in one type, so write it as a `Float` (`1.0`, or `Float(x)`)"
                    .to_string()
            ]
        );
    }
}

mod seam_outcome_tests {
    //! GH #2534: a seam routes a call's outcome. A client's method is a hop,
    //! and what the call ends in is a set: the answer, the handler's error,
    //! `std::api::Refusal`, `std::api::ServerError` and `std::api::Lost`.

    use super::*;
    use hale_syntax::parse_source;

    fn errors(src: &str) -> Vec<String> {
        let p = parse_source(src).unwrap_or_else(|d| panic!("parse: {:?}", d[0].message));
        check_program(&p).into_iter().filter(|d| d.is_error()).map(|d| d.message).collect()
    }

    fn program(error: &str, reply: &str) -> String {
        format!(
            "type Work {{ key: Int; }}
type Answer {{ value: Int; }}
type Nope {{ why: String; }}
locus Store {{ fn run_one(w: Work) -> Answer fallible({error}) {{ return Answer {{ value: 1 }}; }} }}
api Stored {{ rpc Store::run_one; }}
locus Server {{ params {{ store: Store = Store {{ }}; api: api::Exposure = api::serve(Stored, intra_process::Rpc {{ }}, as: \"stored\", bound: 8, on_full: wait); }} }}
locus Reply {{ {reply} }}
locus Front {{
    params {{
        db: api::Client = api::client(Stored, intra_process::Client {{ exposure: \"stored\" }});
        reply: Reply = Reply {{ }};
    }}
    seam ask(w: Work) -> Int {{ w -> self.db.store_run_one -> self.reply; }}
}}
main locus App {{ params {{ server: Server = Server {{ }}; front: Front = Front {{ }}; }} }}
fn main() {{ App {{ }}; }}
"
        )
    }

    const EVERY: &str = "fn answer(a: Answer) -> Int { return a.value; }
    fn nope(n: Nope) -> Int { return -1; }
    fn refused(r: std::api::Refusal) -> Int { return -2; }
    fn server_error(e: std::api::ServerError) -> Int { return -3; }
    fn lost(l: std::api::Lost) -> Int { return -4; }";

    #[test]
    fn a_seam_routes_every_way_a_call_ends() {
        assert_eq!(errors(&program("Nope", EVERY)), Vec::<String>::new());
    }

    #[test]
    fn every_way_a_call_ends_has_an_eater() {
        let reply = EVERY.replace("fn lost(l: std::api::Lost) -> Int { return -4; }", "");
        let es = errors(&program("Nope", &reply));
        assert!(
            es.iter().any(|m| m.contains("`self.reply` has no method taking `std::api::Lost`, which reaches it from `self.db.store_run_one`")),
            "{es:?}"
        );
    }

    /// A method that takes the outcome whole gets it whole, at a locus hop
    /// as at a method hop (#2579 review: the locus hop split it, and passed
    /// each payload to a parameter of the enum).
    #[test]
    fn a_method_taking_the_whole_outcome_gets_it_whole() {
        let whole = "fn handle(o: StoredStoreRunOneOutcome) -> Int { return 1; }";
        assert_eq!(errors(&program("Nope", whole)), Vec::<String>::new(), "a locus hop");
        let method = program("Nope", whole).replace("-> self.reply; }", "-> self.reply.handle; }");
        assert_eq!(errors(&method), Vec::<String>::new(), "a method hop");
    }

    /// (#2579 review) A payload is no value of the outcome: a parameter of
    /// the outcome takes the outcome alone, at a sink too; and two methods
    /// that take it whole are two eaters of it.
    #[test]
    fn an_outcome_parameter_takes_the_outcome_alone() {
        let es = errors(&program("Nope", "fn handle(o: StoredStoreRunOneOutcome) -> Int { return 1; }").replace(
            "seam ask(w: Work) -> Int { w -> self.db.store_run_one -> self.reply; }",
            "fn next_answer() -> Answer { return Answer { value: 1 }; } seam ask(a: Answer) -> Int { a -> self.reply.handle; }",
        ));
        assert!(es.iter().any(|m| m.contains("`self.reply.handle` takes `StoredStoreRunOneOutcome`, and `Answer`")), "{es:?}");
        let es = errors(&program(
            "Nope",
            "fn first(o: StoredStoreRunOneOutcome) -> Int { return 1; } fn second(o: StoredStoreRunOneOutcome) -> Int { return 2; }",
        ));
        assert!(es.iter().any(|m| m.contains("both take `StoredStoreRunOneOutcome`: a member has one eater")), "{es:?}");
        // (#2579 review) a failure of a payload's type passes an outcome's
        // whole-eater by, to the next hop that takes it
        let routed = program("Nope", "fn handle(o: StoredStoreRunOneOutcome) -> Answer { return Answer { value: 1 }; }").replace(
            "seam ask(w: Work) -> Int { w -> self.db.store_run_one -> self.reply; }",
            "fn prepare(w: Work) -> Work fallible(Answer) { return w; } fn finish(a: Answer) -> Int { return a.value; } \
             seam ask(w: Work) -> Int { w -> self.prepare -> self.db.store_run_one -> self.reply -> self.finish; }",
        );
        assert_eq!(errors(&routed), Vec::<String>::new(), "a failure of `Answer` goes to `finish`");
        // (#2579 review) a failure that is the whole outcome goes to the
        // method that takes the outcome whole
        let whole = routed.replace("fallible(Answer) { return w; }", "fallible(StoredStoreRunOneOutcome) { return w; }");
        assert_eq!(errors(&whole), Vec::<String>::new(), "a failure of the outcome goes to `handle`");
    }

    #[test]
    fn an_answer_and_an_error_of_one_type_are_refused() {
        let reply = EVERY.replace("fn nope(n: Nope) -> Int { return -1; }", "");
        let es = errors(&program("Answer", &reply));
        assert!(
            es.iter().any(|m| m.contains("`self.db.store_run_one` ends in `Answer` two ways (its answer and its handler error)")),
            "{es:?}"
        );
    }
}
