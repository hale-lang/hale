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
        Err(Refusal::Missing(message)) => Err(message),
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
    assert_eq!(tree(128), Ok(128));
    assert_eq!(
        tree(129),
        Err("structural dependency count exceeds 128".into())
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
