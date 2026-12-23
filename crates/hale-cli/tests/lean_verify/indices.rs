use super::{lake, repo, run, scratch};
use hale_model::proof::index::{Binder::*, Expr::*, Proposition::*, Statement};
use hale_types::proof::index::{discover, Error};
use std::{fmt::Write, fs, process::Command};

#[path = "indices/existential.rs"]
mod existential;

#[test]
fn finite_positions_have_dependent_bounds_in_the_prelude_alone() {
    let fixed = |i| Eq(Arg(i), Rev(Arg(i).into()));
    let cases = [
        (
            vec![Nat, Fin(0), Fin(0), Assume(fixed(1)), Assume(fixed(2))],
            Eq(Arg(1), Arg(2)),
        ),
        (vec![Nat, Fin(0), Assume(fixed(1))], Odd(Arg(0))),
        (
            vec![Nat, Assume(Not(Odd(Arg(0)).into())), Fin(0)],
            Not(fixed(1).into()),
        ),
        (
            vec![Nat, Fin(0)],
            Lt(Val(Rev(Arg(1).into()).into()), Arg(0)),
        ),
        (
            vec![Nat, Fin(0)],
            Eq(Rev(Rev(Arg(1).into()).into()), Arg(1)),
        ),
        (
            vec![Nat, Fin(0)],
            Eq(
                Add(
                    Val(Rev(Arg(1).into()).into()).into(),
                    Add(Val(Arg(1).into()).into(), Lit(1).into()).into(),
                ),
                Arg(0),
            ),
        ),
        (
            vec![Nat, Nat, Assume(Le(Arg(0), Arg(1))), Fin(0)],
            Lt(Val(Arg(2).into()), Arg(1)),
        ),
    ];
    let mut source = String::new();
    for (i, (binders, conclusion)) in cases.into_iter().enumerate() {
        let result = discover(&Statement {
            binders,
            conclusion,
        })
        .unwrap();
        if i == 2 {
            assert_eq!(
                result.proposition,
                "∀ x0 : Nat, (¬ (∃ k : Nat, x0 = 2*k+1)) → ∀ x1 : Fin x0, (¬ (x1 = (Fin.rev x1)))"
            );
        }
        writeln!(
            source,
            "theorem checked{i} : {} := {}\n",
            result.proposition, result.proof
        )
        .unwrap();
    }
    let weaker = source.replacen("(x2 = (Fin.rev x2)) → ", "", 1);
    check_replay("position-replay", &source, &[weaker]);
}

fn check_replay(name: &str, source: &str, mutations: &[String]) {
    let Some(lake) = lake() else { return };
    let dir = scratch(name);
    let file = dir.join("Positions.lean");
    let compile = |src: &str| {
        fs::write(&file, src).unwrap();
        Command::new(&lake)
            .current_dir(repo().join("lean/HaleCore"))
            .arg("env")
            .arg("lean")
            .arg(&file)
            .output()
            .unwrap()
    };
    let out = compile(source);
    assert!(
        out.status.success(),
        "{source}\n{} {}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    for changed in mutations {
        assert_ne!(changed, source);
        assert!(
            !compile(changed).status.success(),
            "changed proof still replayed: {changed}"
        );
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn ill_scoped_terms_and_open_branches_do_not_get_evidence() {
    let goal = |binders, conclusion| {
        discover(&Statement {
            binders,
            conclusion,
        })
    };
    assert!(matches!(
        goal(vec![Fin(0)], Eq(Arg(0), Arg(0))),
        Err(Error::Invalid(_))
    ));
    assert!(matches!(
        goal(vec![Nat, Assume(Le(Arg(1), Arg(0))), Nat], Odd(Arg(0))),
        Err(Error::Invalid(_))
    ));
    assert!(matches!(
        goal(vec![Nat, Nat, Fin(0), Fin(1)], Eq(Arg(2), Arg(3))),
        Err(Error::Invalid(_))
    ));
    assert!(matches!(
        goal(vec![Nat], Eq(Arg(0), Rev(Arg(0).into()))),
        Err(Error::Invalid(_))
    ));
    assert_eq!(goal(vec![Nat, Fin(0)], Odd(Arg(0))), Err(Error::Open));
    assert_eq!(
        goal(vec![Nat, Fin(0)], Eq(Arg(1), Rev(Arg(1).into()))),
        Err(Error::Open)
    );
    let huge = Scale(u64::MAX, Scale(u64::MAX, Arg(0).into()).into());
    assert_eq!(goal(vec![Nat], Le(Lit(0), huge)), Err(Error::Coefficient));
    assert!(matches!(
        goal(vec![Nat; 257], Odd(Arg(0))),
        Err(Error::Limit {
            configured: 256,
            consumed: 256
        })
    ));
}

#[test]
fn source_offset_claims_check_every_intermediate() {
    let dir = scratch("checked-byte-position");
    let check = |src: &str, pass| {
        fs::write(dir.join("main.hl"), src).unwrap();
        let mut args = vec!["verify", "main.hl", "--lean", "pkg", "--lean-derive"];
        if pass && lake().is_some() {
            args.extend(["--check-lean", "pkg"]);
        }
        let (code, out, err) = run(&args, &dir);
        assert_eq!(code == 0, pass, "{out} {err}");
        let m: serde_json::Value =
            serde_json::from_slice(&fs::read(dir.join("pkg/MANIFEST.json")).unwrap()).unwrap();
        let proof = fs::read_to_string(dir.join("pkg/Proofs.lean")).unwrap();
        if pass {
            assert_eq!(m["term_proofs"], serde_json::json!([0]));
            assert!(proof.contains("HaleIR.Position.mulRight"));
            assert!(proof.contains("theorem position_0_0 :"));
        } else {
            assert_eq!(m["not_emitted"][0]["ordinal"], 0, "{m}");
            assert!(!proof.contains("theorem c_0 :"));
        }
    };
    let src = fs::read_to_string(repo().join("tests/lean/verification/positions.hl")).unwrap();
    check(&src, true);
    for (from, to) in [
        ("lane < 4", "lane <= 4"),
        ("2305843009213693951", "2305843009213693952"),
        ("field >= 0 && ", ""),
        ("lane + 4 * field", "lane + 5 * field"),
    ] {
        let changed = src.replace(from, to);
        assert_ne!(src, changed);
        check(&changed, false);
    }
    let other =
        fs::read_to_string(repo().join("crates/hale-cli/tests/fixtures/stride/main.hl")).unwrap();
    check(&other, true);
    // Multiplying an overflowing intermediate by zero hides it from
    // the final comparison. The position proof may not omit that node:
    // default checking leaves it uncertified, and `--lean-derive` closes
    // the wrapping `Int` claim via `algebra_0_0` rather than `HaleIR.Position`.
    let hidden = other.replace("5 + j * 3", "5 + j * 3 + (j * 9223372036854775807) * 0");
    assert_ne!(other, hidden);
    fs::write(dir.join("main.hl"), &hidden).unwrap();
    let (code, out, err) = run(&["verify", "main.hl", "--lean", "pkg"], &dir);
    assert_ne!(code, 0, "{out} {err}");
    let m: serde_json::Value =
        serde_json::from_slice(&fs::read(dir.join("pkg/MANIFEST.json")).unwrap()).unwrap();
    let proof = fs::read_to_string(dir.join("pkg/Proofs.lean")).unwrap();
    assert_eq!(m["not_emitted"][0]["ordinal"], 0, "{m}");
    assert!(!proof.contains("theorem c_0 :"));

    let mut args = vec!["verify", "main.hl", "--lean", "pkg", "--lean-derive"];
    if lake().is_some() {
        args.extend(["--check-lean", "pkg"]);
    }
    let (code, out, err) = run(&args, &dir);
    assert_eq!(code, 0, "{out} {err}");
    let m: serde_json::Value =
        serde_json::from_slice(&fs::read(dir.join("pkg/MANIFEST.json")).unwrap()).unwrap();
    let proof = fs::read_to_string(dir.join("pkg/Proofs.lean")).unwrap();
    assert_eq!(m["term_proofs"], serde_json::json!([0]));
    assert!(!proof.contains("HaleIR.Position"));
    assert!(!proof.contains("theorem position_0_0 :"));
    assert!(proof.contains("theorem algebra_0_0 :"));
    fs::remove_dir_all(dir).unwrap();
}
