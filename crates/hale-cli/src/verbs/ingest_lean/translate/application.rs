//! A source dependency owns a downward parameter, even when the value
//! projection inlines it. Only an actual call in Hale is a call edge.
use super::{symbol, Items, Result, Rows};
use crate::verbs::ingest_lean::{
    lower::Translation,
    tower::{Tower, Vertex},
};
use hale_model::proof::{Condition, Formula, Reference, Term, Word};
use std::{
    collections::{BTreeMap, BTreeSet},
    fmt::Write,
};

pub(in crate::verbs::ingest_lean) struct Application {
    pub tower: Tower,
    pub symbols: Vec<String>,
    pub bindings: BTreeMap<String, Binding>,
    pub roots: BTreeSet<usize>,
}

pub(in crate::verbs::ingest_lean) struct Binding {
    pub owner: usize,
    pub method: String,
    pub params: Vec<String>,
    pub body: Body,
}

pub(in crate::verbs::ingest_lean) enum Body {
    Function(Term),
    Claim(Formula),
}

pub(in crate::verbs::ingest_lean) fn constitution(i: usize) -> String {
    format!("TheoryLaw_{i}")
}

// The executable Bool fragment has ! and ||. The contract retains
// implication, including proof premises and nested implications.
fn pointwise(p: &Condition<Reference>) -> String {
    use Condition::*;
    match p {
        Implies(a, b) => format!("(!{} || {})", pointwise(a), pointwise(b)),
        And(a, b) => format!("({} && {})", pointwise(a), pointwise(b)),
        Or(a, b) => format!("({} || {})", pointwise(a), pointwise(b)),
        Not(a) => format!("(!{})", pointwise(a)),
        Bool(_) | Compare(..) => p.to_string(),
    }
}

fn parameter(params: &[String], i: &usize) -> Result<Word<Reference>> {
    params
        .get(*i)
        .cloned()
        .map(|s| Word::Arg(Reference::Current(s)))
        .ok_or_else(|| "invalid parameter index".into())
}

impl Application {
    pub(super) fn new(rows: &Rows, items: &Items) -> Result<Self> {
        let index: BTreeMap<_, _> = items
            .keys()
            .enumerate()
            .map(|(i, n)| (n.as_str(), i))
            .collect();
        let mut vertices = Vec::new();
        for name in items.keys() {
            let d = &rows[name];
            let mut v = Vertex::new(&d.module, name, d.kind == "theorem", d.root, false);
            v.edges
                .extend(d.uses().filter_map(|n| index.get(n).copied()));
            vertices.push(v);
        }
        let tower = Tower::new(&vertices);
        let mut symbols = Vec::new();
        let mut bindings = BTreeMap::new();
        for (i, (name, item)) in items.iter().enumerate() {
            let id = symbol(name);
            let params = (0..item.parameters.len())
                .map(|i| format!("p{i}"))
                .collect::<Vec<_>>();
            let body = match &item.translation {
                Translation::Function(_, term) => Body::Function(term.clone()),
                Translation::Claim(p) => Body::Claim(Formula {
                    body: p.bind(&mut |i| parameter(&params, i))?,
                    binders: params.clone(),
                }),
            };
            let method = id.replacen("lean_d_", "eval_", 1);
            symbols.push(id.clone());
            bindings.insert(
                id,
                Binding {
                    owner: tower.owners[i],
                    method,
                    params,
                    body,
                },
            );
        }
        let children = tower
            .loci
            .iter()
            .flat_map(|l| l.callees.iter().copied())
            .collect::<BTreeSet<_>>();
        // A certified helper can survive an unsupported parent. Keep it
        // accessible even if no translated root references its stratum.
        let roots = items
            .keys()
            .enumerate()
            .filter_map(|(i, n)| {
                let owner = tower.owners[i];
                (rows[n].root || !children.contains(&owner)).then_some(owner)
            })
            .collect();
        Ok(Self {
            tower,
            symbols,
            bindings,
            roots,
        })
    }

    pub(in crate::verbs::ingest_lean) fn source(&self) -> Result<String> {
        let mut src = String::from(
            "// Generated from compiled Lean. See coverage.json for source identities.\n",
        );
        let mut laws = BTreeSet::new();
        for (i, locus) in self.tower.loci.iter().enumerate() {
            let mut methods = String::new();
            let mut claims = String::new();
            for &m in &locus.members {
                let id = &self.symbols[m];
                let b = &self.bindings[id];
                let signature = b
                    .params
                    .iter()
                    .map(|p| format!("{p}: Int"))
                    .collect::<Vec<_>>()
                    .join(", ");
                let method = &b.method;
                match &b.body {
                    Body::Function(term) => {
                        // Only the free export is a projected Lane A word
                        // body. Its owner forwards the same positional inputs.
                        let expression = term.bind(&mut |i| parameter(&b.params, i))?;
                        writeln!(
                            src,
                            "@export\nfn {id}({signature}) -> Int {{ return {expression}; }}"
                        )
                        .unwrap();
                        writeln!(
                            methods,
                            "fn {method}({signature}) -> Int {{ return {id}({}); }}",
                            b.params.join(", ")
                        )
                        .unwrap();
                    }
                    Body::Claim(formula) => {
                        writeln!(
                            methods,
                            "fn {method}({signature}) -> Bool {{ return {}; }}",
                            pointwise(&formula.body)
                        )
                        .unwrap();
                        writeln!(claims, "{id}: require ensures(all lean_domain, {formula});")
                            .unwrap();
                    }
                }
            }
            writeln!(src, "@sealed locus {} {{", locus.symbol).unwrap();
            self.tower.params(i, &mut src);
            writeln!(src, "{methods}}}").unwrap();
            if !claims.is_empty() {
                laws.insert(i);
                writeln!(src, "constitution {} {{\n{claims}}}", constitution(i)).unwrap();
            }
        }
        if !laws.is_empty() {
            src.push_str(
                "fn lean_anchor() -> Int { return 0; }\ngroup lean_domain = { lean_anchor };\n",
            );
        }
        if !self.tower.loci.is_empty() {
            self.tower.law(&mut src, false);
        }
        src.push_str("main locus LeanTranslation {\n");
        if !self.tower.loci.is_empty() {
            src.push_str("params {\n");
            for &i in &self.roots {
                let name = &self.tower.loci[i].symbol;
                writeln!(src, "root_theory_{i}: {name} = {name} {{ }};").unwrap();
            }
            src.push_str("}\nclaims {\nadopt ProofLaw;\n");
            for i in laws {
                writeln!(src, "adopt {};", constitution(i)).unwrap();
            }
            src.push_str("}\n");
        }
        src.push_str("}\nfn main() {\n");
        if self.tower.loci.is_empty() {
            src.push_str("LeanTranslation { };\n");
        } else {
            self.tower
                .assemble(&mut src, "LeanTranslation", &self.roots);
            src.push_str("let _ = tower;\n");
        }
        src.push_str("}\n");
        hale_syntax::fmt::format_source(&src)
            .map_err(|e| format!("cannot format translated Hale: {e:?}"))
    }
}
