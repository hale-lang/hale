use super::*;
use hale_model::proof::structural::Function;

fn graph(count: usize, edges: impl Fn(usize) -> Vec<usize>) -> Result<usize, String> {
    let mut ir = Program::default();
    for id in 0..count {
        let body = edges(id).into_iter().fold(Value::Slot(0), |sum, child| {
            let call = Value::Apply(child, vec![Value::Slot(0)]);
            Value::Binary(Op::Add, sum.into(), call.into())
        });
        ir.functions.push(Function {
            name: format!("node{id}"),
            inputs: vec![Sort::Word],
            result: Sort::Word,
            equations: Ok(Equations::Return(body)),
        });
    }
    let mut order = Vec::new();
    match visit(&ir, 0, &mut order, &mut BTreeSet::new()) {
        Ok(()) => Ok(order.len()),
        Err(Refusal::Open(report)) => {
            match report.kind {
                "exhausted" => {
                    let [budget] = &report.budgets[..] else {
                        panic!("missing limit")
                    };
                    assert_eq!(budget.consumed, budget.configured);
                    assert_eq!(budget.requested, Some(budget.configured + 1));
                    assert!(report.unsupported.is_empty());
                }
                "unsupported" => {
                    assert_eq!(report.unsupported, ["cyclic structural dependency graph"]);
                    assert!(report.budgets.is_empty());
                }
                _ => panic!("{report:?}"),
            }
            Err(report.detail.split_once(": ").unwrap().1.to_owned())
        }
        _ => panic!("unexpected classification"),
    }
}

#[test]
fn distinct_dependencies_include_active_ancestors_and_count_shared_callees_once() {
    let tree = |n| {
        graph(n, |i| {
            [2 * i + 1, 2 * i + 2, n - 1]
                .into_iter()
                .filter(|j| *j < n && i != *j)
                .collect()
        })
    };
    assert_eq!(tree(192), Ok(192));
    assert_eq!(
        tree(193),
        Err("structural dependency count exceeds 192".into())
    );
}

#[test]
fn an_active_chain_still_has_the_same_depth_limit() {
    let chain = |n| graph(n, |i| (i + 1..(i + 2).min(n)).collect());
    assert_eq!(chain(64), Ok(64));
    assert_eq!(
        chain(65),
        Err("structural dependency depth exceeds 64".into())
    );
    assert_eq!(
        graph(2, |i| vec![1 - i]),
        Err("cyclic structural dependency graph".into())
    );
}

#[test]
fn projection_depth_is_distinct_from_unsupported_equations() {
    use hale_model::proof::ProjectionIssue::{Limit, Unsupported};
    for issue in [
        Limit("structural_term_depth", 96, 96, 97),
        Unsupported("needs explicit arguments"),
    ] {
        let mut ir = Program::default();
        ir.functions.push(Function {
            name: "pending".into(),
            inputs: vec![Sort::Word],
            result: Sort::Word,
            equations: Err(issue.clone()),
        });
        let Err(Refusal::Open(p)) = visit(&ir, 0, &mut vec![], &mut BTreeSet::new()) else {
            panic!()
        };
        assert_eq!(p.obligation, "project pending");
        match issue {
            Limit(name, n, consumed, requested) => {
                assert_eq!(p.kind, "exhausted");
                assert!(p.unsupported.is_empty());
                let [b] = &p.budgets[..] else { panic!() };
                assert_eq!(
                    (b.name, b.configured, b.consumed, b.requested),
                    (name, n, consumed, Some(requested))
                );
            }
            Unsupported(op) => {
                assert_eq!(p.kind, "unsupported");
                assert!(p.budgets.is_empty());
                assert_eq!(p.unsupported, [op]);
            }
        }
    }
}
