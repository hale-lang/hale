//! End-to-end algebraic normalization, domain checking, counterexample, and
//! replay tests over checked `ApplicationModel` projections via `Snapshot::from_program`.
use hale_frontend::snapshot::{Config, Snapshot};
use hale_model::{
    proof::{
        algebra::{Derivation, DomainError, InputDomain, Limits, Proof, RingAtom, RingCert},
        meaning::Returned,
        Body, Compare, Condition, Formula, Predicate, Reference, Term, Word,
    },
    ApplicationModel, FunctionId,
};
use hale_types::proof::algebra::{
    emit_lean_statement_and_proof, prove_function_contract, prove_function_equivalence,
    prove_typed, replay, Failure,
};

fn ints(n: usize) -> Vec<InputDomain> {
    vec![InputDomain::int_word(); n]
}
fn add_t(a: Term, b: Term) -> Term {
    Term::Add(a.into(), b.into())
}
fn sub_t(a: Term, b: Term) -> Term {
    Term::Sub(a.into(), b.into())
}
fn mul_t(a: Term, b: Term) -> Term {
    Term::Mul(a.into(), b.into())
}
fn cmp_c(op: Compare, a: Term, b: Term) -> Condition<usize> {
    Condition::Compare(op, a, b)
}
fn imp_c(a: Condition<usize>, b: Condition<usize>) -> Condition<usize> {
    Condition::Implies(a.into(), b.into())
}
fn and_c(a: Condition<usize>, b: Condition<usize>) -> Condition<usize> {
    Condition::And(a.into(), b.into())
}

#[test]
fn checked_hale_programs_preserve_type_semantics_returns_expressions_and_limits() {
    let compile = |src: &str| -> ApplicationModel {
        let program = hale_syntax::parse_source(src).expect("valid Hale syntax");
        let Ok(snap) = Snapshot::from_program(program, vec![], Config::check(true, false)) else {
            panic!("checked snapshot")
        };
        snap.demand_model().expect("valid application model").clone()
    };

    let parse_formula = |expr_src: &str| -> Formula {
        let prog = hale_syntax::parse_source(&format!("fn main() {{ let x = {expr_src}; }}\n"))
            .expect("valid formula wrapper");
        let hale_syntax::ast::TopDecl::Fn(f) = &prog.items[0] else {
            unreachable!()
        };
        let hale_syntax::ast::Stmt::Let { value, .. } = &f.body.stmts[0] else {
            unreachable!()
        };
        match hale_types::proof::formula::lower("ensures", value, None) {
            Predicate::Contract(f) => f,
            Predicate::Ensures(name, k) => Formula {
                binders: vec![],
                body: Condition::Compare(
                    Compare::Eq,
                    Word::Arg(Reference::Result),
                    Word::Mul(
                        Word::Arg(Reference::Current(name)).into(),
                        Word::Lit(k).into(),
                    ),
                ),
            },
            other => panic!("unexpected lowered predicate: {other:?}"),
        }
    };

    // Ordinary quoted string literal (not a raw literal) so `hale_corpus` does not
    // scrape this multi-domain test harness into committed corpus snapshot baselines.
    let src = "
        unit cent;
        unit USD = 100 cent;
        unit token;
        unit kwh;
        unit mK;
        type Money = quantity Int in cent;
        type Dollars = Money in USD;
        type Credits = quantity Int in token;
        type HeadroomEnergy = quantity Int in kwh { range: 0..1000; }
        type DeltaTemp = quantity Int in mK;
        type Kelvin = point DeltaTemp;
        type Celsius = point DeltaTemp { origin: 273_150 mK; }
        type OrderId = distinct Int;
        type Percent = Int { range: 0..101; }

        @export fn escrow_masked(rev: Money, fee: Money, mask: Money) -> Money {
            return ((rev + mask) - fee) - mask;
        }
        @export fn escrow_plain(rev: Money, fee: Money, mask: Money) -> Money {
            return rev - fee;
        }
        @export fn zero_money(rev: Money) -> Money {
            return rev - rev;
        }
        @export fn dollar_plain(rev: Dollars, fee: Dollars, mask: Dollars) -> Dollars {
            return rev - fee;
        }
        @export fn span_plain(rev: Credits, fee: Credits, mask: Credits) -> Credits {
            return rev - fee;
        }
        @export fn headroom_id(x: HeadroomEnergy) -> HeadroomEnergy {
            return x;
        }
        @export fn kelvin_id(t: Kelvin) -> Kelvin { return t; }
        @export fn celsius_id(t: Celsius) -> Celsius { return t; }
        @export fn order_keep(id: OrderId) -> OrderId { return id; }
        @export fn pct_id(x: Percent) -> Percent { return x; }
        @export fn add_percent(a: Percent, b: Percent) -> Int { return a + b; }
        @export fn guarded_add_percent(a: Percent, b: Percent) -> Int {
            return ((a + 7) + b) - 7;
        }
        @export fn wide_add(a: Int, b: Int) -> Int {
            if a < 0 { return 0; }
            return a + b;
        }
        @export fn clamp_percent(x: Int) -> Percent { return Percent(x) or clamp; }
        @export fn settle_usd(x: Money) -> Dollars { return Dollars(x) or half_even; }
        @export fn cancel_i32(x: I32, y: I32) -> I32 { return (x + y) - y; }
        @export fn first_i32(x: I32, y: I32) -> I32 { return x; }
        @export fn nullary_one_i32() -> I32 { return 1; }
        @export fn nullary_overflow_i32() -> I32 { return (1 + 2147483647) - 2147483647; }

        fn clamp_eff(rebate: Int, cap: Int) -> Int {
            if rebate < 0 {
                return 0;
            }
            if rebate > cap {
                return cap;
            }
            return rebate;
        }

        @export fn piecewise_rebate(gross: Int, rebate: Int, cap: Int) -> Int {
            if gross <= 0 {
                return 0;
            }
            let eff = clamp_eff(rebate, cap);
            if eff >= gross {
                return 0;
            }
            return gross - eff;
        }

        @export fn energy_2d(dx: Int, dy: Int) -> Int {
            return (dx * dx) + (dy * dy);
        }
        @export fn energy_2d_factored(dx: Int, dy: Int) -> Int {
            return ((dx + dy) * (dx + dy)) - (2 * dx * dy);
        }

        @export fn stride_accum(base: Int, steps: Int, delta: Int) -> Int {
            let mut acc = base;
            for i in 0..steps {
                acc += delta;
            }
            return acc;
        }

        group g = { energy_2d };
        claims {
            sym: require ensures(all g, result == (dy * dy) + (dx * dx));
        }
        fn main() {}
    ";

    let model = compile(src);
    let facts = &model.analyses.proof_bodies;
    let meanings = &facts.meanings;
    let fn_of = |name: &str| -> (FunctionId, &Body) {
        let (&id, _) = meanings
            .functions
            .iter()
            .find(|(_, s)| s.name == name)
            .unwrap_or_else(|| panic!("missing function `{name}`"));
        (id, &facts.functions[name])
    };

    // 1. Money (`quantity Int in cent`): wrapping mask cancellation + guarded signed bounds + equivalence!
    let (escrow_m_id, escrow_m_b) = fn_of("escrow_masked");
    let (escrow_p_id, escrow_p_b) = fn_of("escrow_plain");
    let money_eq = prove_function_equivalence(
        meanings,
        escrow_m_id,
        escrow_m_b,
        escrow_p_id,
        escrow_p_b,
        Limits::default(),
    )
    .expect("Money masked equivalence");
    assert_eq!(money_eq.domains[0].dimension.as_deref(), Some("cent"));
    assert_eq!(money_eq.domains[0].unit.as_deref(), Some("cent"));

    let money_bounds =
        parse_formula("implies(0 <= fee && fee <= rev, 0 <= result && result <= rev)");
    let record_reply = Formula {
        binders: vec![],
        body: Condition::Compare(
            Compare::Eq, Word::Arg(Reference::Reply("previous".into())), Word::Arg(Reference::Result),
        ),
    };
    assert!(matches!(
        prove_function_contract(meanings, escrow_m_id, escrow_m_b, &record_reply, Limits::default()),
        Err(Failure::InvalidFormula(message)) if message.contains("method projection")
    ));
    let money_proof = prove_function_contract(
        meanings,
        escrow_m_id,
        escrow_m_b,
        &money_bounds,
        Limits::default(),
    )
    .expect("Money masked signed bounds");
    assert!(replay(&money_proof).is_ok());

    // 2. Unit scale, dimension and point-origin mismatches are rejected even on identical 64-bit terms!
    let (dollar_id, dollar_b) = fn_of("dollar_plain");
    assert!(matches!(
        prove_function_equivalence(
            meanings,
            escrow_p_id,
            escrow_p_b,
            dollar_id,
            dollar_b,
            Limits::default()
        ),
        Err(Failure::InvalidDomain(DomainError::IncompatibleScale { .. }))
    ));

    let (span_id, span_b) = fn_of("span_plain");
    assert!(matches!(
        prove_function_equivalence(
            meanings,
            escrow_p_id,
            escrow_p_b,
            span_id,
            span_b,
            Limits::default()
        ),
        Err(Failure::InvalidDomain(
            DomainError::IncompatibleDimension { .. }
        ))
    ));

    let (kelvin_id, kelvin_b) = fn_of("kelvin_id");
    let (celsius_id, celsius_b) = fn_of("celsius_id");
    assert!(matches!(
        prove_function_equivalence(
            meanings,
            kelvin_id,
            kelvin_b,
            celsius_id,
            celsius_b,
            Limits::default()
        ),
        Err(Failure::InvalidDomain(
            DomainError::IncompatibleOrigin { .. }
        ))
    ));

    // 3. Distinct identity (`OrderId`) admits no arithmetic normalization!
    let (order_id, order_b) = fn_of("order_keep");
    assert!(matches!(
        prove_function_contract(
            meanings,
            order_id,
            order_b,
            &parse_formula("result == id"),
            Limits::default()
        ),
        Err(Failure::InvalidDomain(DomainError::DistinctIdentity(_)))
    ));

    // 4. Enforced `Kind::Range` (`Percent = Int { range: 0..101; }`) supplies `[0, 100]` bounds,
    //    whereas descriptive `Kind::Quantity` range (`HeadroomEnergy`) NEVER supplies value bounds!
    let (pct_id, pct_b) = fn_of("add_percent");
    let pct_proof = prove_function_contract(
        meanings,
        pct_id,
        pct_b,
        &parse_formula("0 <= result && result <= 200"),
        Limits::default(),
    )
    .expect("enforced range bounds prove 0 <= a + b <= 200");
    assert!(replay(&pct_proof).is_ok());

    // Function equivalence rejects mismatched enforced parameter ranges in BOTH argument orders
    // (never fabricating out-of-domain counterexamples or ignoring the wider signature), while
    // proving equivalence symmetrically when both functions share `(Percent, Percent) -> Int`!
    let (wide_id, wide_b) = fn_of("wide_add");
    let (gpct_id, gpct_b) = fn_of("guarded_add_percent");
    for ((lid, lb), (rid, rb)) in [
        ((wide_id, wide_b), (pct_id, pct_b)),
        ((pct_id, pct_b), (wide_id, wide_b)),
    ] {
        assert!(matches!(
            prove_function_equivalence(meanings, lid, lb, rid, rb, Limits::default()),
            Err(Failure::InvalidDomain(DomainError::IncompatibleRange { .. }))
        ));
    }
    for ((lid, lb), (rid, rb)) in [
        ((gpct_id, gpct_b), (pct_id, pct_b)),
        ((pct_id, pct_b), (gpct_id, gpct_b)),
    ] {
        let eq_pct = prove_function_equivalence(meanings, lid, lb, rid, rb, Limits::default())
            .expect("symmetric Percent equivalence");
        assert!(replay(&eq_pct).is_ok());
        let (eq_stmt, _) = emit_lean_statement_and_proof(&eq_pct).unwrap();
        assert!(eq_stmt.contains("((0 : Int) ≤ x0.toInt)"));
    }

    let (head_id, head_b) = fn_of("headroom_id");
    assert!(matches!(
        prove_function_contract(
            meanings,
            head_id,
            head_b,
            &parse_formula("0 <= result"),
            Limits::default()
        ),
        Err(Failure::Counterexample(_))
    ));

    // 4b. Universal `forall(k, ...)` binders denote unbounded `Int`, never borrowing `Percent`'s range!
    let (pid_id, pid_b) = fn_of("pct_id");
    match prove_function_contract(
        meanings,
        pid_id,
        pid_b,
        &parse_formula("forall(k, k >= 0)"),
        Limits::default(),
    ) {
        Err(Failure::Counterexample(ce)) => assert!(ce[1] < 0, "expected k < 0, got {ce:?}"),
        other => panic!("expected k < 0 counterexample on forall(k, k >= 0), got {other:?}"),
    }
    let pct_forall_ok = prove_function_contract(
        meanings,
        pid_id,
        pid_b,
        &parse_formula("forall(k, (result + k) - k == x)"),
        Limits::default(),
    )
    .expect("unbounded Int binder k cancels around Percent result");
    assert_eq!(pct_forall_ok.domains[0].range, Some((0, 101)));
    assert_eq!(pct_forall_ok.domains[1].range, None);
    let (forall_stmt, _) = emit_lean_statement_and_proof(&pct_forall_ok).unwrap();
    assert!(forall_stmt.contains("x0.toInt") && !forall_stmt.contains("x1.toInt"));

    // Dimensional & affine-point formula hygiene:
    assert!(matches!(
        prove_function_contract(
            meanings,
            escrow_p_id,
            escrow_p_b,
            &parse_formula("forall(k, result == k)"),
            Limits::default()
        ),
        Err(Failure::InvalidDomain(DomainError::IncompatibleKind { .. }))
    ));
    assert!(matches!(
        prove_function_contract(
            meanings,
            escrow_p_id,
            escrow_p_b,
            &parse_formula("result == rev + 5"),
            Limits::default()
        ),
        Err(Failure::InvalidFormula(_))
    ));
    assert!(matches!(
        prove_function_contract(
            meanings,
            kelvin_id,
            kelvin_b,
            &parse_formula("result >= 0"),
            Limits::default()
        ),
        Err(Failure::InvalidFormula(_))
    ));
    let kelvin_delta_zero = prove_function_contract(
        meanings,
        kelvin_id,
        kelvin_b,
        &parse_formula("result - t == 0"),
        Limits::default(),
    )
    .expect("Point - Point == 0 delta");
    assert!(replay(&kelvin_delta_zero).is_ok());

    // Nullary unit quantity returning `0cent` preserves its `Money` return meaning before substitution:
    let (zm_id, zm_b) = fn_of("zero_money");
    assert!(matches!(
        prove_function_contract(
            meanings,
            zm_id,
            zm_b,
            &parse_formula("result == 5"),
            Limits::default()
        ),
        Err(Failure::InvalidFormula(_))
    ));
    assert!(matches!(
        prove_function_contract(
            meanings,
            zm_id,
            zm_b,
            &parse_formula("forall(k, result == k)"),
            Limits::default()
        ),
        Err(Failure::InvalidDomain(DomainError::IncompatibleKind { .. }))
    ));
    let zm_ok = prove_function_contract(
        meanings,
        zm_id,
        zm_b,
        &parse_formula("result == 0"),
        Limits::default(),
    )
    .expect("zero_money == 0");
    assert!(replay(&zm_ok).is_ok());

    // 5. Narrowing / rounding cast conversions (`Percent(x) or clamp`, `Dollars(x) or half_even`) are rejected!
    for cast_fn in ["clamp_percent", "settle_usd"] {
        let (cid, cb) = fn_of(cast_fn);
        assert!(matches!(
            prove_function_contract(
                meanings,
                cid,
                cb,
                &parse_formula("result == result"),
                Limits::default()
            ),
            Err(Failure::InvalidDomain(
                DomainError::LossyConversion { .. }
                    | DomainError::ReturnMismatch(_)
                    | DomainError::IncompatibleScale { .. }
            ))
        ));
    }

    // 6. Non-wrapping `I32` (`Overflow::Violate`) rejects `(x + y) - y == x` due to intermediate overflow trap,
    //    while proving it under explicit non-overflowing bounds!
    let (ci32_id, ci32_b) = fn_of("cancel_i32");
    let (fi32_id, fi32_b) = fn_of("first_i32");
    assert!(matches!(
        prove_function_equivalence(
            meanings,
            ci32_id,
            ci32_b,
            fi32_id,
            fi32_b,
            Limits::default()
        ),
        Err(Failure::Counterexample(_))
    ));
    let bounded_i32 = prove_function_contract(
        meanings,
        ci32_id,
        ci32_b,
        &parse_formula("implies(-1000 <= x && x <= 1000 && -1000 <= y && y <= 1000, result == x)"),
        Limits::default(),
    )
    .expect("bounded I32 cancellation without trap");
    assert!(replay(&bounded_i32).is_ok());

    // 6b. Nullary checked `I32` functions retain their return carrier across both contract and equivalence,
    //     and ambiguous `[I32, Int]` universal quantification never fabricates a false counterexample!
    let (n1_id, n1_b) = fn_of("nullary_one_i32");
    let (no_id, no_b) = fn_of("nullary_overflow_i32");
    assert_eq!(
        match prove_function_contract(
            meanings,
            n1_id,
            n1_b,
            &parse_formula("((result + 2147483647) - 2147483647) == result"),
            Limits::default(),
        ) {
            Err(Failure::Counterexample(ce)) => ce,
            other => panic!("expected empty counterexample on nullary I32 overflow, got {other:?}"),
        },
        Vec::<i64>::new()
    );
    assert!(matches!(
        prove_function_equivalence(meanings, no_id, no_b, n1_id, n1_b, Limits::default()),
        Err(Failure::Counterexample(ce)) if ce.is_empty()
    ));
    let nullary_i32_ok = prove_function_contract(
        meanings,
        n1_id,
        n1_b,
        &parse_formula("((result + 10) - 10) == result"),
        Limits::default(),
    )
    .expect("non-overflowing nullary I32 equality");
    assert!(nullary_i32_ok.domains.is_empty() && nullary_i32_ok.result_domain.is_some());
    assert!(replay(&nullary_i32_ok).is_ok());
    assert!(emit_lean_statement_and_proof(&nullary_i32_ok).is_err());
    // Cross-carrier `forall(k, ...)` over `I32` functions (including nullary literal/overflowing bodies)
    // is rejected before substitution and at `replay`:
    for (fid, fb, expr) in [
        (no_id, no_b, "forall(k, result + k == 1 + k)"),
        (n1_id, n1_b, "forall(k, result + k == 1 + k)"),
        (no_id, no_b, "forall(k, 1 == 1)"),
        (fi32_id, fi32_b, "forall(k, 1 == 1)"),
    ] {
        assert!(matches!(
            prove_function_contract(meanings, fid, fb, &parse_formula(expr), Limits::default()),
            Err(Failure::InvalidDomain(
                DomainError::IncompatibleCarrier { .. }
            ))
        ));
    }
    // Nullary `I32` body overflow is caught even when `result` is omitted or short-circuited:
    for expr in ["true", "1 == 1", "true || result == 1"] {
        assert!(
            matches!(
                prove_function_contract(
                    meanings,
                    no_id,
                    no_b,
                    &parse_formula(expr),
                    Limits::default()
                ),
                Err(Failure::Counterexample(ref ce)) if ce.is_empty()
            ),
            "expected empty counterexample on `{expr}` for overflowing nullary I32"
        );
    }
    let forged_nullary_ring = Proof {
        domains: vec![],
        result_domain: nullary_i32_ok.result_domain.clone(),
        goal: cmp_c(Compare::Eq, Term::Lit(1), Term::Lit(1)),
        root: Derivation::RingEq(RingCert {
            atoms: vec![],
            factors: vec![],
        }),
    };
    assert!(replay(&forged_nullary_ring).is_err());
    let forged_mixed_result_ring = Proof {
        domains: vec![InputDomain::int_word()],
        result_domain: nullary_i32_ok.result_domain.clone(),
        goal: cmp_c(
            Compare::Eq,
            add_t(
                sub_t(
                    add_t(Term::Lit(1), Term::Lit(i64::from(i32::MAX))),
                    Term::Lit(i64::from(i32::MAX)),
                ),
                Term::Arg(0),
            ),
            add_t(Term::Lit(1), Term::Arg(0)),
        ),
        root: Derivation::RingEq(RingCert {
            atoms: vec![RingAtom::Input(0)],
            factors: vec![],
        }),
    };
    assert!(replay(&forged_mixed_result_ring).is_err());

    // 7. Piecewise guarded rebate (`if` + nested `choose`), 2D energy (`dx^2 + dy^2`), and bounded `for` loop (`repeat_add`)!
    let (reb_id, reb_b) = fn_of("piecewise_rebate");
    let reb_proof = prove_function_contract(
        meanings,
        reb_id,
        reb_b,
        &parse_formula("implies(cap >= 0, 0 <= result && (gross <= 0 || result <= gross))"),
        Limits::default(),
    )
    .expect("piecewise rebate bounds");
    assert!(replay(&reb_proof).is_ok());

    let (e1_id, e1_b) = fn_of("energy_2d");
    let (e2_id, e2_b) = fn_of("energy_2d_factored");
    let e_eq = prove_function_equivalence(meanings, e1_id, e1_b, e2_id, e2_b, Limits::default())
        .expect("2D energy polynomial identity");
    assert!(replay(&e_eq).is_ok());
    let e_pos = prove_function_contract(
        meanings,
        e1_id,
        e1_b,
        &parse_formula("implies(-1000000 <= dx && dx <= 1000000 && -1000000 <= dy && dy <= 1000000, 0 <= result && result <= 2000000000000)"),
        Limits::default(),
    )
    .expect("2D energy nonnegativity and upper bound");
    assert!(replay(&e_pos).is_ok());

    let (st_id, st_b) = fn_of("stride_accum");
    let st_proof = prove_function_contract(
        meanings,
        st_id,
        st_b,
        &parse_formula("implies(0 <= base && base <= 1000 && 0 <= steps && steps <= 100 && 0 <= delta && delta <= 50, base <= result && result <= 6000)"),
        Limits::default(),
    )
    .expect("bounded repeat_add loop monotonicity");
    assert!(replay(&st_proof).is_ok());

    // 8. Tampering with `meanings.returns` or stripping `meanings.expressions` is rejected!
    let mut stale_returns = meanings.clone();
    stale_returns
        .returns
        .insert(e1_id, Returned::Expression(Term::Lit(0)));
    assert!(matches!(
        prove_function_contract(
            &stale_returns,
            e1_id,
            e1_b,
            &parse_formula("result == (dx * dx) + (dy * dy)"),
            Limits::default()
        ),
        Err(Failure::InvalidDomain(DomainError::ReturnMismatch(_)))
    ));

    let mut stripped_exprs = meanings.clone();
    stripped_exprs
        .expressions
        .retain(|&(fid, _, _), _| fid != e1_id);
    assert!(matches!(
        prove_function_contract(
            &stripped_exprs,
            e1_id,
            e1_b,
            &parse_formula("result == (dx * dx) + (dy * dy)"),
            Limits::default()
        ),
        Err(Failure::InvalidDomain(DomainError::MissingExpressions(_)))
    ));

    // 9. Explicit deterministic budget exhaustion diagnostics!
    let (a, b, c, d) = (Term::Arg(0), Term::Arg(1), Term::Arg(2), Term::Arg(3));
    let deg4 = mul_t(
        mul_t(add_t(a.clone(), b.clone()), add_t(b.clone(), c.clone())),
        mul_t(add_t(c.clone(), d.clone()), add_t(d.clone(), a.clone())),
    );
    let guarded_deg4 = imp_c(
        cmp_c(Compare::Eq, mul_t(a.clone(), a.clone()), Term::Lit(2)),
        cmp_c(Compare::Eq, deg4, Term::Lit(0)),
    );
    let check_budget = |cfg: Limits, expected_name: &str| {
        match prove_typed(&ints(4), &guarded_deg4, cfg) {
            Err(Failure::Exhausted { budgets, .. }) => {
                assert!(
                    budgets.iter().any(|x| x.name == expected_name && x.exhausted),
                    "expected exhausted `{expected_name}`, got {budgets:?}"
                );
            }
            other => panic!("expected Exhausted({expected_name}), got {other:?}"),
        }
    };
    check_budget(
        Limits {
            max_steps: 2,
            ..Limits::default()
        },
        "polynomial_steps",
    );
    check_budget(
        Limits {
            max_degree: 2,
            ..Limits::default()
        },
        "polynomial_degree",
    );
    check_budget(
        Limits {
            max_monomials: 2,
            ..Limits::default()
        },
        "monomials",
    );
    check_budget(
        Limits {
            max_depth: 0,
            ..Limits::default()
        },
        "algebra_depth",
    );

    let deep_lin_guard = imp_c(
        and_c(
            cmp_c(Compare::Eq, mul_t(a.clone(), a.clone()), Term::Lit(2)),
            and_c(
                cmp_c(Compare::Le, a.clone(), b.clone()),
                cmp_c(Compare::Le, b, c.clone()),
            ),
        ),
        cmp_c(Compare::Le, a, c),
    );
    match prove_typed(
        &ints(4),
        &deep_lin_guard,
        Limits {
            max_facts: 1,
            ..Limits::default()
        },
    ) {
        Err(Failure::Exhausted { budgets, .. }) => {
            assert!(budgets.iter().any(|x| x.name == "comparison_facts"));
        }
        other => panic!("expected comparison_facts exhaustion, got {other:?}"),
    }
}
