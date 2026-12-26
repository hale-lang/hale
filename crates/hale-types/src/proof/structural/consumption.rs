//! Bound the number of output cells from an initialized reader by
//! the number of input cells, even if the stream stops with an error.
use super::{
    spine::{self, Step},
    ByteOutput, Capacity, Program, Sort, Value,
};
use std::collections::VecDeque;

#[derive(Debug)]
pub struct Consumption {
    pub member: usize,
    pub machine: spine::Machine,
    pub output: usize,
    pub cell: ByteOutput,
    pub stride: usize,
    pub credits: Vec<usize>,
}

// One input cell is consumed on each recursive edge. The phase's
// credit is the shortest distance from entry or the most recent
// emission. This is a lower bound on input already consumed towards
// the next output. All paths count, including the first and a restart.
fn distances(edges: &[Vec<(usize, bool)>]) -> Option<(usize, Vec<usize>)> {
    let mut credit = vec![usize::MAX; edges.len()];
    *credit.first_mut()? = 0;
    for &(to, emits) in edges.iter().flatten() {
        if emits {
            credit[to] = 0;
        }
    }
    let mut pending: VecDeque<_> = (0..edges.len()).filter(|&i| credit[i] == 0).collect();
    while let Some(i) = pending.pop_front() {
        for &(to, _) in &edges[i] {
            if credit[to] == usize::MAX {
                credit[to] = credit[i] + 1;
                pending.push_back(to);
            }
        }
    }
    if credit.contains(&usize::MAX) {
        return None;
    }
    let stride = edges
        .iter()
        .enumerate()
        .filter_map(|(i, row)| row.iter().any(|&(_, emits)| emits).then_some(credit[i] + 1))
        .min()?;
    (stride > 1).then_some((stride, credit))
}

impl Consumption {
    pub(super) fn discover(p: &Program, member: usize) -> Option<Self> {
        let machine = spine::machine(p, member)?;
        let Sort::Data(output) = p.functions[member].result else {
            return None;
        };
        let cell = Capacity::cell(p, output, &Capacity::tails(p, output)?)?;
        if machine.forwarded != 0 || !machine.choices.is_empty() || cell.tail != 1 {
            return None;
        }
        let mut edges = Vec::new();
        for (_, arms) in &machine.phases {
            let mut row = Vec::new();
            let mut pending = arms.iter().collect::<Vec<_>>();
            while let Some(step) = pending.pop() {
                match step {
                    Step::Test(_, _, yes, no) => pending.extend([yes.as_ref(), no.as_ref()]),
                    Step::Return {
                        call: Some(args),
                        output,
                    } => {
                        let Value::Lit(phase) = args.first()? else {
                            return None;
                        };
                        let to = machine.phases.iter().position(|(n, _)| n == phase)?;
                        row.push((to, output.is_some()));
                    }
                    Step::Return { call: None, .. } => (),
                }
            }
            edges.push(row);
        }
        let (stride, credits) = distances(&edges)?;
        Some(Self {
            member,
            machine,
            output,
            cell,
            stride,
            credits,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::distances;

    #[test]
    fn both_start_and_restart_constrain_the_distance() {
        let mut graph = [
            vec![(1, false)],
            vec![(2, false)],
            vec![(3, false)],
            vec![(0, true)],
        ];
        assert_eq!(distances(&graph), Some((4, vec![0, 1, 2, 3])));
        graph[3] = vec![(1, true)];
        assert_eq!(distances(&graph), Some((3, vec![0, 0, 1, 2])));
        graph[0].push((3, false));
        assert_eq!(distances(&graph), Some((2, vec![0, 0, 1, 1])));
        graph[3].push((3, true));
        assert!(distances(&graph).is_none());
        assert!(distances(&[vec![(0, false)]]).is_none());
    }
}
