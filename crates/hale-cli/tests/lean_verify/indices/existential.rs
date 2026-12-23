//! Check discovery and the independently elaborated dependent proposition.
use super::*;

fn pick(
    binders: Vec<hale_model::proof::index::Binder>,
    body: hale_model::proof::index::Proposition,
) -> Result<hale_types::proof::index::Candidate, Error> {
    discover(&Statement {
        binders,
        conclusion: ExistsNat(body.into()),
    })
}

fn affine(k: u64, i: usize, offset: u64) -> hale_model::proof::index::Expr {
    Add(Scale(k, Arg(i).into()).into(), Lit(offset).into())
}

#[test]
fn natural_witnesses_replay_in_the_original_telescope() {
    let cases = [
        pick(
            vec![Nat, Fin(0), Assume(Eq(Arg(1), Rev(Arg(1).into())))],
            Eq(Arg(0), affine(2, 2, 1)),
        ),
        // This needs a sum that does not occur in the statement.
        pick(vec![Nat], Lt(Arg(0), Arg(1))),
        // The hypothesis gets an auxiliary parity variable but no data slot.
        pick(
            vec![Nat, Assume(Odd(Arg(0))), Fin(0)],
            Odd(Add(Arg(0).into(), Arg(2).into())),
        ),
        pick(vec![], Eq(Arg(0), Lit(82))),
        pick(
            vec![],
            ExistsNat(
                Eq(
                    Add(
                        Scale(2, Arg(0).into()).into(),
                        Scale(3, Arg(1).into()).into(),
                    ),
                    Lit(5),
                )
                .into(),
            ),
        ),
        pick(
            vec![Nat, Nat, Fin(1)],
            Eq(
                Arg(3),
                Add(Arg(0).into(), Val(Rev(Arg(2).into()).into()).into()),
            ),
        ),
    ];
    let mut source = String::new();
    for (i, result) in cases.into_iter().enumerate() {
        let result = result.unwrap();
        if i == 0 {
            assert_eq!(result.proposition,
                "∀ x0 : Nat, ∀ x1 : Fin x0, (x1 = (Fin.rev x1)) → (∃ x2 : Nat, (x0 = ((2 * x2) + (1 : Nat))))");
        }
        writeln!(
            source,
            "theorem found{i} : {} := {}\n",
            result.proposition, result.proof
        )
        .unwrap();
    }
    check_replay(
        "natural-witness",
        &source,
        &[
            source.replacen("⟨(Fin.val x1), ?_⟩", "⟨x0, ?_⟩", 1),
            source.replacen("⟨((1 : Nat) + x0), ?_⟩", "⟨x0, ?_⟩", 1),
        ],
    );
}

#[test]
fn malformed_assumptions_and_unsupported_polarities_are_rejected() {
    let good = Eq(Arg(0), Lit(0));
    let nested = ExistsNat(good.clone().into());
    for p in [
        nested.clone(),
        Not(nested.clone().into()),
        Eq(Arg(0), Arg(0)),
    ] {
        // Even a provable goal must not hide an unsupported premise.
        assert!(matches!(
            pick(vec![Assume(p)], good.clone()),
            Err(Error::Invalid(_))
        ));
    }
    for body in [
        Not(nested.into()),
        Eq(Arg(1), Arg(1)),
        Eq(Val(Arg(0).into()), Lit(0)),
        Le(Rev(Arg(0).into()), Arg(0)),
    ] {
        assert!(matches!(pick(vec![], body), Err(Error::Invalid(_))));
    }
    assert!(matches!(
        pick(vec![Nat, Fin(0)], Eq(Arg(1), Arg(2))),
        Err(Error::Invalid(_))
    ));
    let huge = Scale(u64::MAX, Scale(u64::MAX, Arg(0).into()).into());
    assert_eq!(
        pick(vec![], Eq(huge.clone(), Lit(0))),
        Err(Error::Coefficient)
    );
    assert_eq!(
        pick(vec![Nat, Assume(Le(Lit(0), huge))], Eq(Arg(1), Lit(0))),
        Err(Error::Coefficient)
    );
}

#[test]
fn search_keeps_negated_goals_and_exhaustion_distinct() {
    assert_eq!(
        pick(vec![Nat, Fin(0)], Eq(Arg(0), affine(2, 2, 1))),
        Err(Error::Open)
    );
    assert_eq!(
        pick(
            vec![Nat, Assume(Odd(Arg(0)))],
            Eq(Arg(0), Scale(2, Arg(1).into()))
        ),
        Err(Error::Open)
    );
    assert_eq!(
        pick(vec![Nat], Not(Le(Arg(1), Arg(1)).into())),
        Err(Error::Open)
    );
    assert!(matches!(
        pick(vec![Nat; 200], Eq(Arg(200), affine(1, 200, 1))),
        Err(Error::Limit {
            configured: 4096,
            consumed: 4096
        })
    ));
    assert!(matches!(
        pick(vec![Nat; 253], Eq(Arg(253), Lit(0))),
        Err(Error::Limit {
            configured: 256,
            consumed: 256
        })
    ));
}
