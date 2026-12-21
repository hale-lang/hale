//! The projection for reachability claims which cross a library call or
//! construction. Record outgoing edges before the search masks destinations.
//! A partial visit or any other non-holds verdict discards the whole slice.
use super::*;

#[derive(Default)]
pub struct ExpandedReach {
    /// Same indices as the bound walk. Interior occurrences in two
    /// different calls to one declaration have distinct indices.
    pub roots: Vec<usize>,
    pub calls: BTreeSet<(usize, usize)>,
    pub deliveries: BTreeSet<(usize, usize)>,
    /// Keep all occurrences of the destination, even when unreachable.
    /// A mask needs the reached boundary, including its incoming edges.
    pub groups: BTreeMap<usize, Vec<usize>>,
    pub effects: Vec<(usize, Vec<String>)>,
    /// Vertices with completely enumerated outgoing calls and deliveries.
    pub visited: BTreeSet<usize>,
}

#[derive(Default)]
pub(super) struct Trace {
    rows: BTreeMap<V, Vec<(V, bool)>>,
}

impl Trace {
    pub(super) fn record(&mut self, v: V, edges: &[(V, StepIr)]) {
        self.rows.insert(
            v,
            edges
                .iter()
                .map(|(t, step)| (*t, matches!(step, StepIr::Bus { .. })))
                .collect(),
        );
    }

    pub(super) fn finish(
        self,
        model: &ApplicationModel,
        law: &ClaimIr,
        roots: &BTreeSet<FunctionId>,
        absorption: &[hale_model::StdlibAbsorption],
        group_fns: &BTreeMap<GroupId, BTreeSet<FunctionId>>,
        group_std: &BTreeMap<GroupId, BTreeSet<&str>>,
    ) -> ExpandedReach {
        let mut next = model.entities.functions.len();
        let offsets = absorption
            .iter()
            .map(|a| {
                let n = next;
                next += a.nodes.len();
                n
            })
            .collect::<Vec<_>>();
        let id = |v: V| match v {
            V::User(f) => f.index(),
            V::Interior(a, n) => offsets[a as usize] + n as usize,
        };
        let mut graph = ExpandedReach {
            roots: roots.iter().map(|f| f.index()).collect(),
            ..ExpandedReach::default()
        };
        let mut vertices = BTreeSet::new();
        for (v, edges) in self.rows {
            vertices.insert(v);
            graph.visited.insert(id(v));
            for (dst, bus) in edges {
                vertices.insert(dst);
                let relation = if bus {
                    &mut graph.deliveries
                } else {
                    &mut graph.calls
                };
                relation.insert((id(v), id(dst)));
            }
        }
        let ClaimIr::ForbidReaches { dst, avoiding, .. } = law else {
            unreachable!()
        };
        let destination = match dst {
            SetIr::Group(d) => d.group,
            SetIr::EffectCarriers(_) => None,
        };
        for g in [destination, avoiding.as_ref().and_then(|a| a.group)]
            .into_iter()
            .flatten()
        {
            let Some(decls) = group_std.get(&g) else {
                continue;
            };
            let mut members: Vec<_> = group_fns[&g].iter().map(|f| f.index()).collect();
            for (a, body) in absorption.iter().enumerate() {
                for (n, node) in body.nodes.iter().enumerate() {
                    let v = V::Interior(a as u32, n as u32);
                    if (Some(g) == destination || vertices.contains(&v))
                        && crate::stdlib_modules::holds(decls, &node.decl)
                    {
                        members.push(id(v));
                    }
                }
            }
            graph.groups.insert(g.index(), members);
        }
        for v in vertices {
            if let V::Interior(a, n) = v {
                let node = &absorption[a as usize].nodes[n as usize];
                if !node.direct_effects.is_empty() {
                    graph.effects.push((id(v), node.direct_effects.clone()));
                }
            }
        }
        graph
    }
}

/// Reconstruct the exact complete slices for Lean. Authorization to
/// emit a theorem still comes from the original topology verdict.
pub fn expanded_reaches(
    table: &ClaimIrTable,
    model: &ApplicationModel,
) -> BTreeMap<u32, ExpandedReach> {
    let mut result = BTreeMap::new();
    // Diagnostic spans do not enter the graph.
    walk_reaches(table, model, &[], Some(&mut result));
    result
}
