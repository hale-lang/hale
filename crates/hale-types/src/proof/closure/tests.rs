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
