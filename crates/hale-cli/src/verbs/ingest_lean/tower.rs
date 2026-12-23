//! The ownership graph is a quotient of the dependency graph. It must never
//! be substituted for the method calls that carry trust evidence.
use hale_types::transitions::strongly_connected_components;
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, BTreeSet},
    fmt::Write,
};

#[derive(Default)]
pub(super) struct Vertex {
    pub edges: BTreeSet<usize>,
    pub modules: BTreeSet<String>,
    pub folded: bool,
    pub horizon: bool,
    domain: String,
    theorem: bool,
    root: bool,
}

impl Vertex {
    pub fn new(module: &str, name: &str, theorem: bool, root: bool, horizon: bool) -> Self {
        let domain = if module.is_empty() { name } else { module };
        Self {
            modules: (!module.is_empty())
                .then(|| module.to_owned())
                .into_iter()
                .collect(),
            domain: domain.to_owned(),
            theorem,
            root,
            horizon,
            ..Self::default()
        }
    }
}

#[derive(Default)]
pub(super) struct Locus {
    pub symbol: String,
    pub param_symbol: String,
    pub layer: usize,
    pub members: Vec<usize>,
    pub callees: BTreeSet<usize>,
    horizon: bool,
    domains: BTreeSet<String>,
    modules: BTreeSet<String>,
}

pub(super) struct Tower {
    pub owners: Vec<usize>,
    pub loci: Vec<Locus>,
}

fn clusters(vertices: &[Vertex]) -> (Vec<usize>, Vec<(bool, String)>) {
    let local = || vertices.iter().filter(|v| !v.horizon && !v.folded);
    let single = local().map(|v| &v.domain).collect::<BTreeSet<_>>().len() == 1;
    let stratify = single && local().any(|v| !v.root);
    // A supplied dump may mention arbitrarily many unknown namespaces.
    // Bound their *ownership groups*, never the holes or the edges to them.
    let mut prefixes = BTreeSet::new();
    let mut keys = BTreeMap::new();
    let mut labels = Vec::new();
    let mut ids = Vec::new();
    for v in vertices {
        let domain = if v.folded {
            // A folded bucket can include a hole in a different submodule
            // from its lexicographically first member.
            v.domain.split('.').next().unwrap().to_owned()
        } else if v.horizon {
            let count = if v.domain.starts_with("Mathlib.") {
                2
            } else {
                1
            };
            let prefix = v
                .domain
                .split('.')
                .take(count)
                .collect::<Vec<_>>()
                .join(".");
            if prefixes.len() < 64 || prefixes.contains(&prefix) {
                prefixes.insert(prefix.clone());
                prefix
            } else {
                "Other".to_owned()
            }
        } else if stratify {
            let role = if v.root {
                "Headline"
            } else if v.theorem {
                "Lemmas"
            } else {
                "Definitions"
            };
            format!("{}.{role}", v.domain)
        } else {
            v.domain.clone()
        };
        let key = (v.horizon, domain);
        let id = keys.entry((v.folded, key.clone())).or_insert_with(|| {
            labels.push(key);
            labels.len() - 1
        });
        ids.push(*id);
    }
    (ids, labels)
}

impl Tower {
    pub fn new(vertices: &[Vertex]) -> Self {
        let (clusters, labels) = clusters(vertices);
        let mut edges = vec![Vec::new(); labels.len()];
        for (i, vertex) in vertices.iter().enumerate() {
            edges[clusters[i]].extend(vertex.edges.iter().map(|&to| clusters[to]));
        }
        let mut component = vec![usize::MAX; labels.len()];
        let mut loci: Vec<Locus> = Vec::new();
        // Tarjan visits callees first, so one pass also gives the longest
        // downward path and the exact distinct set of direct children.
        for group in strongly_connected_components(&edges) {
            let id = loci.len();
            for &c in &group {
                component[c] = id;
            }
            let mut locus = Locus::default();
            for c in group {
                locus.horizon |= labels[c].0;
                locus.domains.insert(labels[c].1.clone());
                for &target in &edges[c] {
                    let child = component[target];
                    if child != id {
                        locus.callees.insert(child);
                        locus.layer = locus.layer.max(loci[child].layer + 1);
                    }
                }
            }
            loci.push(locus);
        }
        let mut ordered: Vec<_> = loci.into_iter().enumerate().collect();
        ordered.sort_by(|(_, a), (_, b)| {
            (a.layer, !a.horizon, &a.domains).cmp(&(b.layer, !b.horizon, &b.domains))
        });
        let mut rank = vec![0; ordered.len()];
        let mut counts = [0, 0];
        let mut loci = Vec::new();
        for (i, mut locus) in ordered {
            rank[i] = loci.len();
            let k = &mut counts[locus.horizon as usize];
            let kind = if locus.horizon { "Horizon" } else { "Theory" };
            locus.symbol = format!("{kind}_{k}");
            locus.param_symbol = format!("dep_{}_{k}", kind.to_lowercase());
            *k += 1;
            locus.callees = locus.callees.iter().map(|&id| rank[id]).collect();
            loci.push(locus);
        }
        let mut owners = Vec::with_capacity(vertices.len());
        for (i, &c) in clusters.iter().enumerate() {
            let owner = rank[component[c]];
            owners.push(owner);
            loci[owner].members.push(i);
            loci[owner]
                .modules
                .extend(vertices[i].modules.iter().cloned());
        }
        Self { owners, loci }
    }

    pub fn coverage(&self, symbols: &[String]) -> Value {
        Value::Array(self.loci.iter().map(|l| json!({
            "symbol": l.symbol, "param_symbol": l.param_symbol,
            "kind": if l.horizon { "horizon" } else { "theory" },
            "layer": l.layer, "domain": l.domains.iter().cloned().collect::<Vec<_>>().join(" + "),
            "domains": l.domains, "modules": l.modules,
            "declarations": l.members.iter().map(|&i| &symbols[i]).collect::<Vec<_>>(),
            "callees": l.callees.iter().map(|&i| &self.loci[i].symbol).collect::<Vec<_>>()
        })).collect())
    }

    pub fn params(&self, locus: usize, src: &mut String) {
        src.push_str("params {\n");
        for &i in &self.loci[locus].callees {
            let child = &self.loci[i];
            writeln!(
                src,
                "{}: {} = {} {{ }};",
                child.param_symbol, child.symbol, child.symbol
            )
            .unwrap();
        }
        src.push_str("}\n");
    }

    // Bind every dependency once in bottom-up order. Defaults express
    // local ownership, but using them recursively would expand a diamond
    // into a tree and instantiate shared leaves more than once.
    pub fn assemble(&self, src: &mut String, main: &str, roots: &BTreeSet<usize>) {
        for l in &self.loci {
            let fields = l
                .callees
                .iter()
                .map(|&i| {
                    let p = &self.loci[i].param_symbol;
                    format!("{p}: {p}")
                })
                .collect::<Vec<_>>()
                .join(", ");
            writeln!(src, "let {} = {} {{ {fields} }};", l.param_symbol, l.symbol).unwrap();
        }
        let fields = roots
            .iter()
            .map(|&i| format!("root_theory_{i}: {}", self.loci[i].param_symbol))
            .collect::<Vec<_>>()
            .join(", ");
        writeln!(src, "let tower = {main} {{ {fields} }};").unwrap();
    }

    pub fn law(&self, src: &mut String, audit: bool) {
        let members = |loci: &[Locus]| {
            loci.iter()
                .map(|l| l.symbol.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        };
        if audit {
            writeln!(
                src,
                "group horizon_loci = {{ {} }} may_be_empty;",
                self.loci
                    .iter()
                    .filter(|l| l.horizon)
                    .map(|l| l.symbol.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            )
            .unwrap();
        }
        writeln!(src, "group theory_loci = {{ {} }};", members(&self.loci)).unwrap();
        let max = self.loci.last().map_or(0, |l| l.layer);
        let mut start = 0;
        for k in 0..max {
            let end = self.loci.partition_point(|l| l.layer <= k);
            writeln!(
                src,
                "group layer_{k}_loci = {{ {} }};",
                members(&self.loci[start..end])
            )
            .unwrap();
            writeln!(
                src,
                "group upper_from_{}_loci = {{ {} }};",
                k + 1,
                members(&self.loci[end..])
            )
            .unwrap();
            start = end;
        }
        src.push_str(
            "constitution ProofLaw {\ntheories_are_sealed: require sealed(all theory_loci);\n",
        );
        if audit {
            src.push_str("horizon_is_quarantined: forbid reaches(headline, effects(lean_hole)) avoiding horizon_loci;\n");
        }
        for k in 0..max {
            writeln!(
                src,
                "layer_{k}_no_upward: forbid reaches(layer_{k}_loci, upper_from_{}_loci);",
                k + 1
            )
            .unwrap();
        }
        src.push_str("}\n");
    }
}
