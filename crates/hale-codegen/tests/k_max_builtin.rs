//! 3b — F.16 built-in `self.k_max` synthesis in codegen.
//!
//! Formula: `k_max = B / [(1-phi)c + phi*sigma]`.
//! Pre-fix `hale build` errored with
//! `no field 'k_max' on locus 'X'` because the interpreter
//! computed k_max in read_field but codegen treated it as a
//! plain struct field lookup. m... — wired the synthesis to
//! match the interpreter behavior.

use std::process::Command;

#[path = "support/harness.rs"]
mod harness;
#[path = "support/build.rs"]
mod build_opts;

fn build(name: &str, source: &str) -> std::path::PathBuf {
    let bin = harness::unique_bin(&format!("hale_test_k_max_{}", name));
    build_opts::build_source(source, &bin, &build_opts::options()).expect("build");
    bin
}

#[test]
fn k_max_matches_formula_for_canonical_params() {
    // B=100, c=10, sigma=1, phi=0.5 →
    //   denom = (1-0.5)*10 + 0.5*1 = 5.0 + 0.5 = 5.5
    //   k_max = 100 / 5.5 ≈ 18.1818...
    let src = r#"
        locus CapL {
            params {
                B: Int = 100;
                c: Int = 10;
                sigma: Int = 1;
                phi: Float = 0.5;
            }
            fn report() {
                println("k_max=", self.k_max);
            }
        }

        fn main() {
            let l = CapL { B: 100, c: 10, sigma: 1, phi: 0.5 };
            l.report();
        }
    "#;
    let bin = build("canonical", src);
    let out = Command::new(&bin).output().expect("run");
    let _ = std::fs::remove_file(&bin);
    assert!(out.status.success(), "non-zero: {:?}", out.status);
    let stdout = String::from_utf8_lossy(&out.stdout);
    // float printing is `18.181818...` — match the integer
    // part + first decimal so display-precision drift
    // doesn't break the test.
    assert!(
        stdout.contains("k_max=18.18"),
        "got: {:?}",
        stdout
    );
}

#[test]
fn k_max_floats_with_mutated_params() {
    // Bump phi from 0.5 → 0.9 between reads; denom changes,
    // so k_max should change too — confirming the formula
    // is recomputed on each read, not cached at instantiation.
    let src = r#"
        locus CapL {
            params {
                B: Int = 100;
                c: Int = 10;
                sigma: Int = 1;
                phi: Float = 0.5;
            }
            fn before() { println("before=", self.k_max); }
            fn after() {
                self.phi = 0.9;
                println("after=", self.k_max);
            }
        }

        fn main() {
            let l = CapL { B: 100, c: 10, sigma: 1, phi: 0.5 };
            l.before();
            l.after();
        }
    "#;
    let bin = build("mutable", src);
    let out = Command::new(&bin).output().expect("run");
    let _ = std::fs::remove_file(&bin);
    assert!(out.status.success(), "non-zero: {:?}", out.status);
    let stdout = String::from_utf8_lossy(&out.stdout);
    // before: 100 / 5.5 ≈ 18.18
    // after: 100 / ((0.1*10) + (0.9*1)) = 100 / 1.9 ≈ 52.63
    assert!(stdout.contains("before=18.18"), "got: {:?}", stdout);
    assert!(stdout.contains("after=52.63"), "got: {:?}", stdout);
}

/// A read of `k_max` is five rounded operations, and its whole part is
/// not the accounting limit. With a budget of 1 and a charge of the
/// `Float` nearest one tenth, which is a little above one tenth, nine
/// children fit and ten cost more than the budget. The read gives 10.
/// `HaleCore.Budget.rounds_to_ten` computes the same ten from the five
/// operations rounded to binary64, beside `limit? edge = some 9`.
#[test]
fn k_max_at_a_boundary_is_one_more_than_the_accounting_limit() {
    let src = r#"
        locus CapL {
            params {
                B: Int = 1;
                c: Int = 0;
                sigma: Int = 1;
                phi: Float = 0.1;
            }
            fn report() {
                println("k_max=", self.k_max, ";");
            }
        }

        fn main() {
            let l = CapL { B: 1, c: 0, sigma: 1, phi: 0.1 };
            l.report();
        }
    "#;
    let bin = build("boundary", src);
    let out = Command::new(&bin).output().expect("run");
    let _ = std::fs::remove_file(&bin);
    assert!(out.status.success(), "non-zero: {:?}", out.status);
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("k_max=10;"), "got: {:?}", stdout);
}

/// Nothing guards the inputs of the read. A zero charge gives an
/// infinity or a NaN, a weight outside [0, 1] can give a negative
/// quotient, and an `Int` above 2^53 loses its low bit on the way to a
/// `Float`. `HaleCore.Budget.limit?` has no bound for the first three.
#[test]
fn k_max_takes_any_inputs_without_a_guard() {
    let src = r#"
        locus CapL {
            params {
                B: Int = 1;
                c: Int = 0;
                sigma: Int = 0;
                phi: Float = 0.5;
            }
            fn report() {
                println("k_max=", self.k_max, ";");
            }
        }

        fn main() {
            let zero_charge = CapL { B: 1, c: 0, sigma: 0, phi: 0.5 };
            zero_charge.report();
            let nothing = CapL { B: 0, c: 0, sigma: 0, phi: 0.5 };
            nothing.report();
            let outside = CapL { B: 1, c: 3, sigma: 1, phi: 2.0 };
            outside.report();
            let wide = CapL { B: 9007199254740993, c: 1, sigma: 1, phi: 0.0 };
            wide.report();
        }
    "#;
    let bin = build("unguarded", src);
    let out = Command::new(&bin).output().expect("run");
    let _ = std::fs::remove_file(&bin);
    assert!(out.status.success(), "non-zero: {:?}", out.status);
    let stdout = String::from_utf8_lossy(&out.stdout);
    let lines = stdout.lines().collect::<Vec<_>>();
    assert_eq!(
        lines,
        [
            "k_max=inf;",
            "k_max=nan;",
            "k_max=-1;",
            "k_max=9007199254740992;"
        ],
        "got: {:?}",
        stdout
    );
}

/// `n <= self.k_max` converts an `Int` count to a `Float` before it
/// compares. Above 2^53 the conversion rounds, so a count can be
/// admitted that is larger than the read. Here the read is
/// 18014398945689600 and the count two more: the conversion rounds it
/// down onto the read and the comparison holds, and the next
/// representable count is refused. `HaleCore.Budget.wide` is these
/// parameters, and `admitted_widened` is the bound that covers the
/// comparison as Hale makes it.
#[test]
fn k_max_admits_a_count_its_conversion_rounds_down() {
    let src = r#"
        locus CapL {
            params {
                B: Int = 1;
                c: Float = 1.0;
                sigma: Float = 1.0;
                phi: Float = 0.5;
            }
            fn admit(n: Int) {
                if n <= self.k_max {
                    println("admitted;");
                } else {
                    println("refused;");
                }
                println("k_max=", self.k_max, ";");
            }
        }

        fn main() {
            let l = CapL {
                B: 18014399348342788,
                c: 2.0000000149011607,
                sigma: 0.0000000000000002220446049250313,
                phi: 0.49999999254941935
            };
            l.admit(18014398945689602);
            l.admit(18014398945689604);
        }
    "#;
    let bin = build("widened", src);
    let out = Command::new(&bin).output().expect("run");
    let _ = std::fs::remove_file(&bin);
    assert!(out.status.success(), "non-zero: {:?}", out.status);
    let stdout = String::from_utf8_lossy(&out.stdout);
    let lines = stdout.lines().collect::<Vec<_>>();
    assert_eq!(
        lines,
        [
            "admitted;",
            "k_max=18014398945689600;",
            "refused;",
            "k_max=18014398945689600;"
        ],
        "got: {:?}",
        stdout
    );
}
