use super::*;
use Term::Var;

fn app(sort: &str, f: &str, args: Vec<Term>) -> Term {
    Term::App {
        sort: sort.into(),
        symbol: f.into(),
        args,
    }
}
fn call(f: &str, t: Term) -> Term {
    app("Packet", f, vec![t])
}
fn row(n: usize, assumptions: Vec<Term>, conclusion: Term) -> Statement {
    Statement {
        binders: vec!["Packet".into(); n],
        assumptions,
        conclusion,
    }
}
fn equations() -> Table {
    let e = |a, b| row(1, vec![], Term::eq(call(a, Var(0)), call(b, Var(0))));
    let join = |i, name| app("Packet", "join", vec![Var(i), call(name, Var(1))]);
    Table::from([
        (
            "outer".into(),
            row(2, vec![], Term::eq(join(0, "p"), join(0, "r"))),
        ),
        (
            "changed".into(),
            row(2, vec![], Term::eq(join(0, "p"), join(1, "r"))),
        ),
        ("middle".into(), e("p", "r")),
        ("left".into(), e("p", "q")),
        ("right".into(), e("r", "q")),
    ])
}
fn check(id: &str, rule: Option<&Rule>) -> bool {
    rule.is_some() || matches!(id, "left" | "right")
}

#[test]
fn transitivity_then_congruence_preserves_the_independent_argument() {
    let t = equations();
    let out = saturate(&t, Limits::default(), check).unwrap();
    assert_eq!(out.facts.len(), 4);
    assert!(!out.exhausted && !out.facts.contains_key("changed"));
    assert_eq!(out.facts["middle"].round, 1);
    assert!(
        matches!(&out.facts["middle"].rule,Some(Rule::Equality{path,argument:None}) if path.len()==2 && path[1].reverse)
    );
    assert_eq!(out.facts["outer"].round, 2);
    assert!(
        matches!(&out.facts["outer"].rule,Some(Rule::Equality{path,argument:Some(1)}) if path.len()==1 && matches!(&path[0].source,Source::Fact{id,arguments,..} if id=="middle" && arguments==&[Var(1)]))
    );
    replay(&t, &out.facts, check).unwrap();
    let mut permuted = Table::new();
    for (k, v) in t.iter().rev() {
        permuted.insert(k.clone(), v.clone());
    }
    assert_eq!(out, saturate(&permuted, Limits::default(), check).unwrap());
    // Exercise the other evaluation order, even under canonical sorting.
    permuted.insert("a_outer".into(), permuted["outer"].clone());
    permuted.remove("outer");
    assert_eq!(
        saturate(&permuted, Limits::default(), check).unwrap().facts["a_outer"],
        out.facts["outer"]
    );
    permuted.remove("right");
    assert_eq!(
        saturate(&permuted, Limits::default(), check)
            .unwrap()
            .facts
            .len(),
        1
    );
    assert!(replay(&permuted, &out.facts, check).is_err());
}

#[test]
fn a_refused_candidate_or_seed_cannot_establish_a_dependent() {
    let t = equations();
    let out = saturate(&t, Limits::default(), |id, r| {
        check(id, r) && id != "middle"
    })
    .unwrap();
    assert!(!out.facts.contains_key("outer"));
    let mut facts = saturate(&t, Limits::default(), check).unwrap().facts;
    assert!(replay(&t, &facts, |id, r| check(id, r) && id != "left").is_err());
    facts.get_mut("middle").unwrap().round = 2;
    assert!(replay(&t, &facts, check).is_err());
}

#[test]
fn conditional_instantiation_discharge_and_cycles() {
    let p = |s, x| app("Prop", s, vec![x]);
    let x = || call("joinOne", Var(0));
    let mut t = Table::from([
        ("seed".into(), row(1, vec![], p("P", x()))),
        ("pq".into(), row(1, vec![p("P", Var(0))], p("Q", Var(0)))),
        ("qr".into(), row(1, vec![p("Q", Var(0))], p("R", Var(0)))),
        ("cycle".into(), row(1, vec![p("R", Var(0))], p("Q", Var(0)))),
        ("q".into(), row(1, vec![], p("Q", x()))),
        ("r".into(), row(1, vec![], p("R", x()))),
    ]);
    let checked =
        |id: &str, r: Option<&Rule>| r.is_some() || matches!(id, "seed" | "pq" | "qr" | "cycle");
    let out = saturate(&t, Limits::default(), checked).unwrap();
    assert_eq!(out.facts["q"].round, 1);
    assert_eq!(out.facts["r"].round, 2);
    replay(&t, &out.facts, checked).unwrap();
    t.remove("seed");
    let open = saturate(&t, Limits::default(), checked).unwrap();
    assert_eq!(open.facts.len(), 3);
    assert!(!open.exhausted);
    t.get_mut("q").unwrap().assumptions.push(p("P", x()));
    let scoped = saturate(&t, Limits::default(), checked).unwrap();
    assert!(scoped.facts.contains_key("q") && !scoped.facts.contains_key("r"));
}

#[test]
fn no_partial_round_or_budget_exhaustion_promotes_a_goal() {
    let t = equations();
    let out = saturate(
        &t,
        Limits {
            work: 10000,
            rounds: 1,
        },
        check,
    )
    .unwrap();
    assert!(out.exhausted && out.facts.contains_key("middle") && !out.facts.contains_key("outer"));
    let out = saturate(
        &t,
        Limits {
            work: 2,
            rounds: 10,
        },
        check,
    )
    .unwrap();
    assert!(out.exhausted && out.work == 2);
    assert!(out.facts.values().all(|f| f.round == 0));
}

#[test]
fn implicit_arguments_need_a_matching_telescope_and_all_assumptions() {
    let p = app("Prop", "P", vec![Var(0)]);
    let eq = Term::eq(call("f", Var(1)), call("g", Var(1)));
    let donor = row(2, vec![p.clone()], eq.clone());
    let target = row(2, vec![p.clone()], eq.clone());
    let mut different = target.clone();
    different.binders[0] = "Other".into();
    different.assumptions.clear();
    let table = Table::from([
        ("donor".into(), donor),
        ("weaken".into(), target),
        ("missing".into(), row(2, vec![], eq)),
        ("different".into(), different),
    ]);
    let check = |id: &str, r: Option<&Rule>| id == "donor" || r.is_some();
    let out = saturate(&table, Limits::default(), check).unwrap();
    assert_eq!(out.facts.len(), 2);
    assert_eq!(out.facts["weaken"].round, 1);
    replay(&table, &out.facts, check).unwrap();
}

fn search_check(id: &str, _stmt: &Statement, _lemmas: &Table, rule: Option<&Rule>) -> bool {
    rule.is_some() || matches!(id, "left" | "right")
}

#[test]
fn synthesizes_absent_intermediate_equality_for_congruence() {
    let mut t = equations();
    t.remove("middle");
    // Forward saturation alone cannot prove `outer` when `middle` is absent.
    let fwd = saturate(&t, Limits::default(), check).unwrap();
    assert_eq!(fwd.facts.len(), 2);
    assert!(!fwd.facts.contains_key("outer"));

    let mut seed_calls = BTreeSet::new();
    let out = search(&t, SearchLimits::default(), |id, stmt, lemmas, rule| {
        if rule.is_none() {
            assert!(t.contains_key(id), "synthesized lemma checked as seed");
            assert!(lemmas.is_empty());
            seed_calls.insert(id.to_string());
        } else {
            assert!(!lemmas.contains_key(id), "same-round lemma visibility");
        }
        search_check(id, stmt, lemmas, rule)
    })
    .unwrap();
    assert!(!out.exhausted);
    assert!(out.facts.contains_key("outer"));
    assert!(!out.facts.contains_key("changed"));
    assert_eq!(out.lemmas.len(), 1);
    let (lemma_id, lemma_stmt) = out.lemmas.iter().next().unwrap();
    assert!(!t.contains_key(lemma_id));
    assert!(!seed_calls.contains(lemma_id));
    assert_eq!(
        lemma_stmt,
        &row(1, vec![], Term::eq(call("p", Var(0)), call("r", Var(0))))
    );
    assert_eq!(out.facts[lemma_id].round, 1);
    assert_eq!(out.facts["outer"].round, 2);
    replay_search(&t, &out.lemmas, &out.facts, search_check).unwrap();

    // Order independence and renamed goal invariance.
    let mut renamed = Table::new();
    for (k, v) in t.iter().rev() {
        let key = if k == "outer" { "a_outer" } else { k.as_str() };
        renamed.insert(key.into(), v.clone());
    }
    let out2 = search(&renamed, SearchLimits::default(), search_check).unwrap();
    assert_eq!(out2.lemmas, out.lemmas);
    assert_eq!(out2.facts["a_outer"], out.facts["outer"]);
    replay_search(&renamed, &out2.lemmas, &out2.facts, search_check).unwrap();

    // Missing seed keeps `outer` open and breaks replay of the old evidence.
    renamed.remove("right");
    let broken = search(&renamed, SearchLimits::default(), search_check).unwrap();
    assert_eq!(broken.facts.len(), 1);
    assert!(broken.lemmas.is_empty());
    assert!(!broken.exhausted);
    assert!(replay_search(&renamed, &out2.lemmas, &out2.facts, search_check).is_err());
}

#[test]
fn nested_and_multi_argument_congruence_share_canonical_lemma() {
    let e = |a, b| row(1, vec![], Term::eq(call(a, Var(0)), call(b, Var(0))));
    let join = |a, b| app("Packet", "join", vec![a, b]);
    let mut t = Table::from([
        ("left".into(), e("p", "q")),
        ("right".into(), e("r", "q")),
        (
            "nested".into(),
            row(
                1,
                vec![],
                Term::eq(
                    call("f", call("g", call("p", Var(0)))),
                    call("f", call("g", call("r", Var(0)))),
                ),
            ),
        ),
        (
            "multi".into(),
            row(
                2,
                vec![],
                Term::eq(
                    join(call("p", Var(0)), call("p", Var(1))),
                    join(call("r", Var(0)), call("r", Var(1))),
                ),
            ),
        ),
    ]);
    let out = search(&t, SearchLimits::default(), search_check).unwrap();
    assert!(!out.exhausted);
    assert!(out.facts.contains_key("nested"));
    assert!(out.facts.contains_key("multi"));
    // Both `nested` and both arguments of `multi` share one canonical `p(v0) = r(v0)` lemma.
    let pr = row(1, vec![], Term::eq(call("p", Var(0)), call("r", Var(0))));
    assert_eq!(out.lemmas.values().filter(|s| *s == &pr).count(), 1);
    assert_eq!(out.facts["nested"].round, 3);
    assert_eq!(out.facts["multi"].round, 3);
    replay_search(&t, &out.lemmas, &out.facts, search_check).unwrap();

    // Adding an unprovable swapped goal leaves it open and prunes its dead-end subgoals.
    t.insert(
        "swapped".into(),
        row(
            2,
            vec![],
            Term::eq(
                join(call("p", Var(0)), call("p", Var(1))),
                join(call("r", Var(1)), call("r", Var(0))),
            ),
        ),
    );
    let with_swapped = search(&t, SearchLimits::default(), search_check).unwrap();
    assert!(with_swapped.facts.contains_key("nested"));
    assert!(with_swapped.facts.contains_key("multi"));
    assert!(!with_swapped.facts.contains_key("swapped"));
    assert_eq!(with_swapped.lemmas.len(), out.lemmas.len());
    replay_search(&t, &with_swapped.lemmas, &with_swapped.facts, search_check).unwrap();
}

#[test]
fn bidirectional_equality_peeling_proves_multi_hop_and_mixed_chains() {
    let e = |a, b| row(1, vec![], Term::eq(call(a, Var(0)), call(b, Var(0))));
    let mut t = Table::from([
        ("ab".into(), e("a", "b")),
        ("bc".into(), e("b", "c")),
        ("cd".into(), e("c", "d")),
        ("de".into(), e("d", "e")),
        ("chain".into(), e("a", "e")),
        (
            "wrap_d".into(),
            row(
                1,
                vec![],
                Term::eq(call("wrap", call("d", Var(0))), call("out", Var(0))),
            ),
        ),
        (
            "mixed".into(),
            row(
                1,
                vec![],
                Term::eq(call("wrap", call("b", Var(0))), call("out", Var(0))),
            ),
        ),
    ]);
    let ok = |id: &str, _: &Statement, _: &Table, r: Option<&Rule>| {
        r.is_some() || matches!(id, "ab" | "bc" | "cd" | "de" | "wrap_d")
    };
    let out = search(&t, SearchLimits::default(), ok).unwrap();
    assert!(!out.exhausted);
    assert!(out.facts.contains_key("chain"));
    assert!(out.facts.contains_key("mixed"));
    assert!(!out.lemmas.is_empty());
    replay_search(&t, &out.lemmas, &out.facts, ok).unwrap();

    // Breaking the chain leaves `chain` and `mixed` open without looping on symmetric edges.
    t.remove("cd");
    let broken = search(&t, SearchLimits::default(), ok).unwrap();
    assert!(!broken.facts.contains_key("chain"));
    assert!(!broken.facts.contains_key("mixed"));
    assert!(broken.lemmas.is_empty());
    assert!(!broken.exhausted);
}

#[test]
fn backward_chaining_premise_discharge_and_transitive_relation() {
    let p = |s, x| app("Prop", s, vec![x]);
    let reach = |a, b| app("Prop", "Reach", vec![a, b]);
    let c = |name| app("Node", name, vec![]);
    let t = Table::from([
        ("seed_p".into(), row(1, vec![], p("P", call("f", Var(0))))),
        ("pq".into(), row(1, vec![p("P", Var(0))], p("Q", Var(0)))),
        ("qr".into(), row(1, vec![p("Q", Var(0))], p("R", Var(0)))),
        ("rs".into(), row(1, vec![p("R", Var(0))], p("S", Var(0)))),
        ("goal_s".into(), row(1, vec![], p("S", call("f", Var(0))))),
        (
            "trans".into(),
            Statement {
                binders: vec!["Node".into(); 3],
                assumptions: vec![reach(Var(0), Var(1)), reach(Var(1), Var(2))],
                conclusion: reach(Var(0), Var(2)),
            },
        ),
        (
            "r_ab1".into(),
            Statement {
                binders: vec![],
                assumptions: vec![],
                conclusion: reach(c("a"), c("b1")),
            },
        ),
        (
            "r_ab2".into(),
            Statement {
                binders: vec![],
                assumptions: vec![],
                conclusion: reach(c("a"), c("b2")),
            },
        ),
        (
            "r_b2c".into(),
            Statement {
                binders: vec![],
                assumptions: vec![],
                conclusion: reach(c("b2"), c("c")),
            },
        ),
        (
            "r_cd".into(),
            Statement {
                binders: vec![],
                assumptions: vec![],
                conclusion: reach(c("c"), c("d")),
            },
        ),
        (
            "goal_reach".into(),
            Statement {
                binders: vec![],
                assumptions: vec![],
                conclusion: reach(c("a"), c("d")),
            },
        ),
        // Conditional reversed equality combined with congruence.
        (
            "cond_eq".into(),
            row(
                1,
                vec![p("R", Var(0))],
                Term::eq(call("g", Var(0)), call("h", Var(0))),
            ),
        ),
        (
            "goal_cond_congr".into(),
            row(
                1,
                vec![],
                Term::eq(
                    call("wrap", call("h", call("f", Var(0)))),
                    call("wrap", call("g", call("f", Var(0)))),
                ),
            ),
        ),
    ]);
    let ok = |id: &str, _: &Statement, _: &Table, r: Option<&Rule>| {
        r.is_some()
            || matches!(
                id,
                "seed_p" | "pq" | "qr" | "rs" | "trans" | "r_ab1" | "r_ab2" | "r_b2c" | "r_cd" | "cond_eq"
            )
    };
    let out = search(&t, SearchLimits::default(), ok).unwrap();
    assert!(!out.exhausted);
    assert!(out.facts.contains_key("goal_s"));
    assert!(out.facts.contains_key("goal_reach"));
    assert!(out.facts.contains_key("goal_cond_congr"));
    // Dead-end Reach(b1, d) must be pruned from retained lemmas.
    assert!(out
        .lemmas
        .values()
        .all(|s| s.conclusion != reach(c("b1"), c("d"))));
    replay_search(&t, &out.lemmas, &out.facts, ok).unwrap();
}

#[test]
fn scoped_assumptions_sorts_and_cycles_stay_sound_under_backward_search() {
    let p = |s, x| app("Prop", s, vec![x]);
    // Pure cycle with no base seed terminates cleanly without proving anything.
    let cyclic = Table::from([
        ("pq".into(), row(1, vec![p("P", Var(0))], p("Q", Var(0)))),
        ("qp".into(), row(1, vec![p("Q", Var(0))], p("P", Var(0)))),
        ("goal".into(), row(1, vec![], p("Q", call("f", Var(0))))),
    ]);
    let ok_cycle = |id: &str, _: &Statement, _: &Table, r: Option<&Rule>| {
        r.is_some() || matches!(id, "pq" | "qp")
    };
    let out = search(&cyclic, SearchLimits::default(), ok_cycle).unwrap();
    assert!(!out.exhausted);
    assert!(!out.facts.contains_key("goal"));
    assert!(out.lemmas.is_empty());

    // Scoped assumptions cannot leak to an unguarded goal, and distinct sorts cannot mix.
    let scoped = Table::from([
        ("ap".into(), row(1, vec![p("A", Var(0))], p("P", Var(0)))),
        ("pq".into(), row(1, vec![p("P", Var(0))], p("Q", Var(0)))),
        ("qr".into(), row(1, vec![p("Q", Var(0))], p("R", Var(0)))),
        (
            "guarded".into(),
            row(1, vec![p("A", Var(0))], p("R", Var(0))),
        ),
        ("unguarded".into(), row(1, vec![], p("R", Var(0)))),
        (
            "wrong_sort".into(),
            Statement {
                binders: vec!["Other".into()],
                assumptions: vec![app("Prop", "A", vec![app("Packet", "k", vec![])])],
                conclusion: app("Prop", "R_other", vec![Var(0)]),
            },
        ),
    ]);
    let ok_scoped = |id: &str, _: &Statement, _: &Table, r: Option<&Rule>| {
        r.is_some() || matches!(id, "ap" | "pq" | "qr")
    };
    let out = search(&scoped, SearchLimits::default(), ok_scoped).unwrap();
    assert!(!out.exhausted);
    assert!(out.facts.contains_key("guarded"));
    assert!(!out.facts.contains_key("unguarded"));
    assert!(!out.facts.contains_key("wrong_sort"));
    replay_search(&scoped, &out.lemmas, &out.facts, ok_scoped).unwrap();
}

#[test]
fn refused_synthesized_lemmas_and_tampered_replay_are_rejected() {
    let mut t = equations();
    t.remove("middle");
    // Refusing synthesized lemmas prevents `outer` from being established.
    let refused = search(&t, SearchLimits::default(), |id, stmt, lemmas, rule| {
        if rule.is_some() && !t.contains_key(id) {
            return false;
        }
        search_check(id, stmt, lemmas, rule)
    })
    .unwrap();
    assert!(!refused.facts.contains_key("outer"));
    assert!(refused.lemmas.is_empty());

    let good = search(&t, SearchLimits::default(), search_check).unwrap();
    let lemma_id = good.lemmas.keys().next().unwrap().clone();

    // 1. Disguising a synthesized lemma as a round-0 seed is rejected.
    let mut as_seed = good.facts.clone();
    as_seed.insert(
        lemma_id.clone(),
        Fact {
            round: 0,
            rule: None,
        },
    );
    assert!(replay_search(&t, &good.lemmas, &as_seed, search_check).is_err());

    // 2. Same-round support between lemma and consumer is rejected.
    let mut same_round = good.facts.clone();
    same_round.get_mut("outer").unwrap().round = 1;
    assert!(replay_search(&t, &good.lemmas, &same_round, search_check).is_err());

    // 3. Lemma ID colliding with source table is rejected.
    let mut colliding = good.lemmas.clone();
    colliding.insert("left".into(), t["left"].clone());
    assert!(replay_search(&t, &colliding, &good.facts, search_check).is_err());

    // 4. Orphan unproved lemma in lemmas table is rejected.
    let mut orphan = good.lemmas.clone();
    orphan.insert("lemma:99".into(), good.lemmas[&lemma_id].clone());
    assert!(replay_search(&t, &orphan, &good.facts, search_check).is_err());

    // 5. Lemma introducing an unknown symbol is rejected.
    let mut invented_sym = good.lemmas.clone();
    invented_sym.get_mut(&lemma_id).unwrap().conclusion =
        Term::eq(call("invented", Var(0)), call("r", Var(0)));
    assert!(replay_search(&t, &invented_sym, &good.facts, search_check).is_err());

    // 6. Lemma introducing an unknown binder sort is rejected.
    let mut invented_sort = good.lemmas.clone();
    invented_sort.get_mut(&lemma_id).unwrap().binders = vec!["Ghost".into()];
    assert!(replay_search(&t, &invented_sort, &good.facts, search_check).is_err());

    // 7. Checker rejecting the synthesized lemma during replay fails replay.
    assert!(replay_search(&t, &good.lemmas, &good.facts, |id, s, l, r| {
        id != lemma_id && search_check(id, s, l, r)
    })
    .is_err());
}

#[test]
fn deterministic_limits_bound_depth_subgoals_rounds_work_and_divergence() {
    let e = |a, b| row(1, vec![], Term::eq(call(a, Var(0)), call(b, Var(0))));
    let nested = Table::from([
        ("left".into(), e("p", "q")),
        ("right".into(), e("r", "q")),
        // Include keys that collide with default synthetic prefixes and probe names.
        (
            "lemma:0".into(),
            row(
                1,
                vec![],
                Term::eq(
                    call("f", call("g", call("p", Var(0)))),
                    call("f", call("g", call("r", Var(0)))),
                ),
            ),
        ),
        (
            "probe".into(),
            row(
                1,
                vec![],
                Term::eq(call("g", call("p", Var(0))), call("g", call("r", Var(0)))),
            ),
        ),
    ]);

    // Depth 1 is insufficient for f(g(p)) = f(g(r)) when `probe` is removed.
    let mut deep_only = nested.clone();
    deep_only.remove("probe");
    let shallow = search(
        &deep_only,
        SearchLimits {
            depth: 1,
            ..SearchLimits::default()
        },
        search_check,
    )
    .unwrap();
    assert!(shallow.exhausted && !shallow.facts.contains_key("lemma:0"));

    // Depth 2 succeeds and skips the occupied `"lemma:0"` source key cleanly.
    let ok = search(
        &deep_only,
        SearchLimits {
            depth: 2,
            ..SearchLimits::default()
        },
        search_check,
    )
    .unwrap();
    assert!(!ok.exhausted && ok.facts.contains_key("lemma:0"));
    assert!(!ok.lemmas.contains_key("lemma:0"));
    replay_search(&deep_only, &ok.lemmas, &ok.facts, search_check).unwrap();

    // Subgoal cap 1 cannot retain both intermediate lemmas needed for depth 2.
    let capped_subgoals = search(
        &deep_only,
        SearchLimits {
            subgoals: 1,
            ..SearchLimits::default()
        },
        search_check,
    )
    .unwrap();
    assert!(capped_subgoals.exhausted && !capped_subgoals.facts.contains_key("lemma:0"));

    // Round cap 1 stops before dependent consumers can promote.
    let capped_rounds = search(
        &deep_only,
        SearchLimits {
            rounds: 1,
            ..SearchLimits::default()
        },
        search_check,
    )
    .unwrap();
    assert!(capped_rounds.exhausted && !capped_rounds.facts.contains_key("lemma:0"));

    // Tiny work budget stops deterministically with exact accounting.
    let capped_work = search(
        &deep_only,
        SearchLimits {
            work: 3,
            ..SearchLimits::default()
        },
        search_check,
    )
    .unwrap();
    assert!(capped_work.exhausted && capped_work.work == 3);
    assert!(capped_work.facts.values().all(|f| f.round == 0));

    // Diverging rewrite `x = step(x)` terminates cleanly at the resource limit.
    let diverging = Table::from([
        (
            "grow".into(),
            row(1, vec![], Term::eq(Var(0), call("step", Var(0)))),
        ),
        (
            "goal".into(),
            row(
                0,
                vec![],
                Term::eq(app("Packet", "a", vec![]), app("Packet", "b", vec![])),
            ),
        ),
    ]);
    let div = search(
        &diverging,
        SearchLimits {
            rounds: 8,
            work: 50_000,
            depth: 3,
            subgoals: 16,
        },
        |id, _, _, r| r.is_some() || id == "grow",
    )
    .unwrap();
    assert!(div.exhausted && !div.facts.contains_key("goal") && div.lemmas.is_empty());
}

#[test]
fn legacy_saturate_skips_unbound_rule_and_complete_args_avoids_factorial_blowup() {
    let pred = |name: String, arg: Term| app("Prop", &name, vec![arg]);
    let atom = |name: &str| app("Prop", name, vec![]);
    let c = |name: String| app("Node", &name, vec![]);
    let mut t = Table::new();
    let mut assumptions = Vec::new();
    for i in 0..10 {
        let p = format!("P{i}");
        assumptions.push(pred(p.clone(), Var(i)));
        t.insert(
            format!("seed_{i}"),
            Statement {
                binders: vec![],
                assumptions: vec![],
                conclusion: pred(p, c(format!("c{i}"))),
            },
        );
    }
    // Include an unbound 11th premise so `complete_args` actually runs over all 10 bound slots.
    assumptions.push(pred("Missing".into(), Var(10)));
    t.insert(
        "big_rule".into(),
        Statement {
            binders: vec!["Node".into(); 11],
            assumptions,
            conclusion: atom("G"),
        },
    );
    t.insert(
        "a_goal".into(),
        Statement {
            binders: vec![],
            assumptions: vec![],
            conclusion: atom("G"),
        },
    );
    t.insert(
        "seed_ok".into(),
        Statement {
            binders: vec![],
            assumptions: vec![],
            conclusion: atom("SeedOK"),
        },
    );
    t.insert(
        "ok_rule".into(),
        Statement {
            binders: vec![],
            assumptions: vec![atom("SeedOK")],
            conclusion: atom("OK"),
        },
    );
    t.insert(
        "z_ok".into(),
        Statement {
            binders: vec![],
            assumptions: vec![],
            conclusion: atom("OK"),
        },
    );
    let is_seed = |id: &str| {
        id.starts_with("seed_") || matches!(id, "big_rule" | "ok_rule")
    };
    let fwd = saturate(&t, Limits::default(), |id, r| r.is_some() || is_seed(id)).unwrap();
    assert!(!fwd.exhausted);
    assert!(fwd.facts.contains_key("z_ok"));
    assert!(!fwd.facts.contains_key("a_goal"));
    assert!(fwd.work < 1_000, "unexpected legacy work: {}", fwd.work);

    let opt = search(&t, SearchLimits::default(), |id, _, _, r| {
        r.is_some() || is_seed(id)
    })
    .unwrap();
    assert!(!opt.exhausted);
    assert!(opt.facts.contains_key("z_ok"));
    assert!(!opt.facts.contains_key("a_goal"));
    assert!(opt.work < 5_000, "unexpected search work: {}", opt.work);
    replay_search(&t, &opt.lemmas, &opt.facts, |id, _, _, r| {
        r.is_some() || is_seed(id)
    })
    .unwrap();
}

#[test]
fn subgoal_cap_bounds_peak_pending_during_expansion() {
    let c = |name: String| app("Node", &name, vec![]);
    let a = || c("a".into());
    let mut t = Table::new();
    for i in 0..32 {
        t.insert(
            format!("seed_{i:02}"),
            Statement {
                binders: vec![],
                assumptions: vec![],
                conclusion: Term::eq(a(), c(format!("b_{i:02}"))),
            },
        );
        t.insert(
            format!("goal_{i:02}"),
            Statement {
                binders: vec![],
                assumptions: vec![],
                conclusion: Term::eq(a(), c(format!("z_{i:02}"))),
            },
        );
    }
    let ok = |id: &str, _: &Statement, _: &Table, r: Option<&Rule>| {
        r.is_some() || id.starts_with("seed_")
    };

    let mut peak_zero = 0;
    let out_zero = search_observed(
        &t,
        SearchLimits {
            subgoals: 0,
            ..SearchLimits::default()
        },
        &mut peak_zero,
        ok,
    )
    .unwrap();
    assert_eq!(peak_zero, 0);
    assert!(out_zero.exhausted);
    assert!(out_zero.lemmas.is_empty());

    let mut peak_five = 0;
    let out_five = search_observed(
        &t,
        SearchLimits {
            subgoals: 5,
            ..SearchLimits::default()
        },
        &mut peak_five,
        ok,
    )
    .unwrap();
    assert!(peak_five <= 5, "peak pending exceeded cap: {peak_five}");
    assert!(out_five.exhausted);
    assert!(out_five.lemmas.is_empty());

    let mut peak_five_again = 0;
    let out_five_again = search_observed(
        &t,
        SearchLimits {
            subgoals: 5,
            ..SearchLimits::default()
        },
        &mut peak_five_again,
        ok,
    )
    .unwrap();
    assert_eq!(peak_five, peak_five_again);
    assert_eq!(out_five, out_five_again);
}

#[test]
fn legacy_saturate_does_not_double_charge_premises() {
    let atom = |name: String| app("Prop", &name, vec![]);
    let hyps: Vec<Term> = (0..1024).map(|i| atom(format!("H{i}"))).collect();
    let mut goal_hyps = hyps.clone();
    goal_hyps.push(atom("Extra".into()));
    let t = Table::from([
        (
            "rule".into(),
            Statement {
                binders: vec![],
                assumptions: hyps,
                conclusion: atom("G".into()),
            },
        ),
        (
            "goal".into(),
            Statement {
                binders: vec![],
                assumptions: goal_hyps,
                conclusion: atom("G".into()),
            },
        ),
    ]);
    let ok = |id: &str, r: Option<&Rule>| r.is_some() || id == "rule";
    let out = saturate(&t, Limits::default(), ok).unwrap();
    assert!(!out.exhausted);
    assert!(out.facts.contains_key("goal"));
    assert_eq!(out.work, 525_829);
    replay(&t, &out.facts, ok).unwrap();
}

#[test]
fn unrelated_ground_seed_does_not_hide_delayed_universal_match() {
    let c = |name: &str| app("Node", name, vec![]);
    let f = |x| app("Node", "f", vec![x]);
    let r = |x, y| app("Prop", "R", vec![x, y]);
    let p = |x| app("Prop", "P", vec![x]);
    let g = app("Prop", "G", vec![]);
    let base = Table::from([
        (
            "rule".into(),
            Statement {
                binders: vec!["Node".into(), "Node".into()],
                assumptions: vec![r(Var(0), Var(1)), p(Var(1))],
                conclusion: g.clone(),
            },
        ),
        (
            "univ".into(),
            Statement {
                binders: vec!["Node".into()],
                assumptions: vec![],
                conclusion: r(f(Var(0)), Var(0)),
            },
        ),
        (
            "pa".into(),
            Statement {
                binders: vec![],
                assumptions: vec![],
                conclusion: p(c("a")),
            },
        ),
        (
            "goal".into(),
            Statement {
                binders: vec![],
                assumptions: vec![],
                conclusion: g,
            },
        ),
    ]);
    let mut with_distractor = base.clone();
    with_distractor.insert(
        "rbc".into(),
        Statement {
            binders: vec![],
            assumptions: vec![],
            conclusion: r(c("b"), c("c")),
        },
    );
    let ok = |id: &str, _: &Statement, _: &Table, rule: Option<&Rule>| {
        rule.is_some() || matches!(id, "rule" | "univ" | "pa" | "rbc")
    };
    for table in [&base, &with_distractor] {
        let out = search(table, SearchLimits::default(), ok).unwrap();
        assert!(!out.exhausted);
        assert!(out.facts.contains_key("goal"));
        replay_search(table, &out.lemmas, &out.facts, ok).unwrap();
    }

    // Also verify backward expansion when P(a) must be synthesized via A(a) -> P(a)
    // alongside the distractor R(b, c).
    let mut backward = with_distractor.clone();
    backward.remove("pa");
    backward.insert(
        "aa".into(),
        Statement {
            binders: vec![],
            assumptions: vec![],
            conclusion: app("Prop", "A", vec![c("a")]),
        },
    );
    backward.insert(
        "ap".into(),
        Statement {
            binders: vec!["Node".into()],
            assumptions: vec![app("Prop", "A", vec![Var(0)])],
            conclusion: p(Var(0)),
        },
    );
    backward.insert(
        "r_fa".into(),
        Statement {
            binders: vec![],
            assumptions: vec![],
            conclusion: r(f(c("a")), c("a")),
        },
    );
    let ok_bw = |id: &str, _: &Statement, _: &Table, rule: Option<&Rule>| {
        rule.is_some() || matches!(id, "rule" | "univ" | "rbc" | "aa" | "ap" | "r_fa")
    };
    let out_bw = search(&backward, SearchLimits::default(), ok_bw).unwrap();
    assert!(!out_bw.exhausted);
    assert!(out_bw.facts.contains_key("goal"));
    assert_eq!(out_bw.lemmas.len(), 1);
    replay_search(&backward, &out_bw.lemmas, &out_bw.facts, ok_bw).unwrap();
}

#[test]
fn universal_first_premise_does_not_block_later_ground_binding() {
    let c = |name: &str| app("Node", name, vec![]);
    let p = |x| app("Prop", "P", vec![x]);
    let q = |x| app("Prop", "Q", vec![x]);
    let g = app("Prop", "G", vec![]);
    let ok = |id: &str, _: &Statement, _: &Table, r: Option<&Rule>| {
        r.is_some() || matches!(id, "rule" | "all_p" | "pb" | "qa")
    };
    for assumptions in [vec![p(Var(0)), q(Var(0))], vec![q(Var(0)), p(Var(0))]] {
        let mut t = Table::from([
            (
                "rule".into(),
                Statement {
                    binders: vec!["Node".into()],
                    assumptions,
                    conclusion: g.clone(),
                },
            ),
            (
                "all_p".into(),
                Statement {
                    binders: vec!["Node".into()],
                    assumptions: vec![],
                    conclusion: p(Var(0)),
                },
            ),
            (
                "qa".into(),
                Statement {
                    binders: vec![],
                    assumptions: vec![],
                    conclusion: q(c("a")),
                },
            ),
            (
                "goal".into(),
                Statement {
                    binders: vec![],
                    assumptions: vec![],
                    conclusion: g.clone(),
                },
            ),
        ]);
        let out = search(&t, SearchLimits::default(), ok).unwrap();
        assert!(!out.exhausted);
        assert!(out.facts.contains_key("goal"));
        assert_eq!(out.facts["goal"].round, 1);
        replay_search(&t, &out.lemmas, &out.facts, ok).unwrap();

        // Also include an unrelated ground seed `P(b)` alongside `∀t. P(t)`.
        t.insert(
            "pb".into(),
            Statement {
                binders: vec![],
                assumptions: vec![],
                conclusion: p(c("b")),
            },
        );
        let out_with_pb = search(&t, SearchLimits::default(), ok).unwrap();
        assert!(!out_with_pb.exhausted);
        assert!(out_with_pb.facts.contains_key("goal"));
        assert_eq!(out_with_pb.facts["goal"].round, 1);
        replay_search(&t, &out_with_pb.lemmas, &out_with_pb.facts, ok).unwrap();
    }
}

#[test]
fn search_with_reason_distinguishes_rounds_subgoals_depth_and_work_after_pruning() {
    let c = |name: &str| app("Node", name, vec![]);
    let f = |x| app("Node", "f", vec![x]);
    let g = |x| app("Node", "g", vec![x]);

    // `g(f(a)) = g(f(b))` expands to `f(a) = f(b)`, which proves at round 1
    // from seed `a = b`, and then stops at `rounds: 1` before proving `goal`
    // at round 2. Pruning removes `f(a) = f(b)`, leaving only round-0 seeds,
    // while `search_with_reason` still reports `Rounds`.
    let nested = Table::from([
        (
            "ab".into(),
            Statement {
                binders: vec![],
                assumptions: vec![],
                conclusion: Term::eq(c("a"), c("b")),
            },
        ),
        (
            "goal".into(),
            Statement {
                binders: vec![],
                assumptions: vec![],
                conclusion: Term::eq(g(f(c("a"))), g(f(c("b")))),
            },
        ),
    ]);
    let (out_rounds, reason_rounds) = search_with_reason(
        &nested,
        SearchLimits {
            rounds: 1,
            ..SearchLimits::default()
        },
        |id, _, _, r| r.is_some() || id == "ab",
    )
    .unwrap();
    assert!(out_rounds.exhausted && out_rounds.lemmas.is_empty());
    assert_eq!(reason_rounds, Some(SearchExhaustion::Rounds));

    let t = Table::from([
        (
            "grow".into(),
            Statement {
                binders: vec!["Node".into()],
                assumptions: vec![],
                conclusion: Term::eq(Var(0), f(Var(0))),
            },
        ),
        (
            "goal".into(),
            Statement {
                binders: vec![],
                assumptions: vec![],
                conclusion: Term::eq(f(f(f(c("a")))), c("z")),
            },
        ),
    ]);
    let ok = |id: &str, _: &Statement, _: &Table, r: Option<&Rule>| r.is_some() || id == "grow";

    let (out_subgoals, reason_subgoals) = search_with_reason(
        &t,
        SearchLimits {
            subgoals: 1,
            ..SearchLimits::default()
        },
        ok,
    )
    .unwrap();
    assert!(out_subgoals.exhausted && out_subgoals.lemmas.is_empty());
    assert_eq!(reason_subgoals, Some(SearchExhaustion::Subgoals));

    let (out_depth, reason_depth) = search_with_reason(
        &t,
        SearchLimits {
            depth: 1,
            ..SearchLimits::default()
        },
        ok,
    )
    .unwrap();
    assert!(out_depth.exhausted && out_depth.lemmas.is_empty());
    assert_eq!(reason_depth, Some(SearchExhaustion::Depth));

    let (out_work, reason_work) = search_with_reason(
        &t,
        SearchLimits {
            work: 1,
            ..SearchLimits::default()
        },
        ok,
    )
    .unwrap();
    assert!(out_work.exhausted);
    assert_eq!(reason_work, Some(SearchExhaustion::Work));
}
