//! A selected call chain need not have a repository marker. Discover
//! the repetition law on its terminal operation, then try the very same
//! composition rules. Keep inferred results separate from annotations.
use hale_model::{
    proof::{Adapter, Facts, Method, MethodSource},
    FunctionId,
};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Default)]
pub(in crate::verbs::check::lean) struct Discovery {
    pub leaves: BTreeMap<FunctionId, Result<Method, &'static str>>,
    pub calls: Vec<(FunctionId, Result<Adapter, &'static str>)>,
    pub ids: BTreeSet<usize>,
}

impl Discovery {
    pub fn collect(facts: &Facts) -> Self {
        let mut out = Self::default();
        let mut ordered = BTreeMap::new();
        let marked: BTreeSet<_> = facts
            .methods
            .keys()
            .copied()
            .chain(facts.adapters.iter().map(|(f, _)| *f))
            .collect();
        for &root in facts.subjects.keys() {
            let mut id = root;
            let mut chain = Vec::new();
            while let Some(Ok(m)) = facts.subjects.get(&id) {
                if marked.contains(&id) || chain.len() > facts.subjects.len() {
                    break;
                }
                match &m.program {
                    MethodSource::Call(a) => {
                        chain.push((id, a));
                        id = a.target;
                    }
                    MethodSource::Frame(_) => {
                        if !chain.is_empty() {
                            out.leaves.entry(id).or_insert_with(|| Ok(m.clone()));
                            out.ids.insert(id.index());
                            for (depth, (caller, a)) in chain.into_iter().rev().enumerate() {
                                ordered.entry((depth, caller)).or_insert(a);
                                out.ids.insert(caller.index());
                            }
                        }
                        break;
                    }
                }
            }
        }
        out.calls = ordered
            .into_iter()
            .map(|((_, id), a)| (id, Ok(a.clone())))
            .collect();
        out
    }
}
