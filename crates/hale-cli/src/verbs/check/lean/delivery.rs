//! Derive loss permissions from the source sites. An accounting result
//! requires a runtime witness for removal reports.
use super::Projection;

pub(super) enum Route {
    Topic(usize),
    Group(usize),
}

impl Route {
    pub(super) fn emit(
        &self,
        out: &mut String,
        p: &Projection,
        n: u32,
        budget: usize,
        loaded: &mut bool,
    ) -> Result<(), String> {
        let topics = p.lower.topics.len();
        // Compare topic ids pairwise and check the route table against
        // all relevant site rows. A group can cover all topics.
        let rows = p
            .lower
            .sends
            .len()
            .saturating_add(p.lower.subs.len())
            .saturating_add(p.routes.len())
            .saturating_add(topics);
        let cost = topics.saturating_mul(rows);
        if cost > budget {
            return Err(format!(
                "over budget: {topics} topics against {rows} rows, the budget is {budget}"
            ));
        }
        if !*loaded {
            out.push_str(
                include_str!("../../../../../../lean/HaleCore/Language/Delivery.lean")
                    .strip_prefix("import HaleCore.Semantics\n")
                    .unwrap(),
            );
            *loaded = true;
        }
        let target = match self {
            Self::Topic(t) => format!("topic_accounting (t := {t})"),
            Self::Group(g) => format!("group_accounting (g := {g})"),
        };
        out.push_str(&format!(
            "
theorem c_{n}_full : claim_{n}.holds full :=
  check_sound claim_{n} full .none (by decide +kernel)

theorem c_{n}_runs : Execution.Delivery prog full claim_{n} :=
  Execution.{target} (P := prog) (m := full)
    derivation_checked (by decide +kernel) c_{n}_full
"
        ));
        Ok(())
    }
}

// The reverse closure is independent of the static upstream slice.
// Seeing an actual subject requires covering every caller on a path,
// including helpers without an owning locus.
pub(super) struct Incoming {
    pub locus: usize,
    pub declared: Vec<usize>,
}

impl Incoming {
    pub(super) fn emit(
        &self,
        out: &mut String,
        p: &Projection,
        n: u32,
        budget: usize,
        observations: &mut bool,
        loaded: &mut bool,
    ) -> Result<(), String> {
        use std::collections::{BTreeMap, BTreeSet};
        let mut incoming = BTreeMap::<usize, Vec<usize>>::new();
        for (_, src, dst, _) in &p.edges {
            incoming.entry(*dst).or_default().push(*src);
        }
        let l = &p.lower;
        let mut todo: Vec<_> = l
            .member_of
            .iter()
            .filter(|(_, x)| *x == self.locus)
            .map(|(f, _)| *f)
            .collect();
        let mut set = BTreeSet::new();
        while let Some(f) = todo.pop() {
            if set.insert(f) {
                todo.extend(incoming.remove(&f).unwrap_or_default());
            }
        }
        let rows = l.member_of.len() + p.edges.len() + l.subs.len() + l.bindings.len();
        let width = set.len().saturating_add(self.declared.len()).max(1);
        let cost = rows.saturating_mul(width).saturating_add(
            l.bindings
                .len()
                .saturating_mul(self.declared.len())
                .saturating_mul(l.subjects.len()),
        );
        if cost > budget {
            return Err(format!(
                "over budget: {cost} incoming comparisons, the budget is {budget}"
            ));
        }
        for (f, s, _, _) in &l.subs {
            if set.contains(f) && !self.declared.contains(s) {
                return Err(format!(
                    "execution may enter function {f} on undeclared subject {s}"
                ));
            }
        }
        for (wire, _, send) in &l.bindings {
            if set.contains(send)
                && !wire.2
                && !self
                    .declared
                    .iter()
                    .any(|s| l.subjects.get(*s).is_some_and(|p| !p.1 && p.0 == wire.0))
            {
                return Err(format!(
                    "execution needs a declared binding subject for function {send}"
                ));
            }
        }
        if !*loaded {
            super::expanded::observations(out, observations);
            out.push_str(
                include_str!("../../../../../../lean/HaleCore/Language/Ingress.lean")
                    .strip_prefix("import Language.Observation\n")
                    .unwrap(),
            );
            *loaded = true;
        }
        let fns = super::lean_list(&set.into_iter().collect::<Vec<_>>());
        let declared = super::lean_list(&self.declared);
        let locus = self.locus;
        out.push_str(&format!(
            "
theorem c_{n}_runs : Execution.Ingress prog claim_{n} :=
  Execution.depends_semantics (P := prog) (m := full) (l := {locus})
    (declared := {declared}) {fns} derivation_checked (by decide +kernel)
"
        ));
        Ok(())
    }
}
