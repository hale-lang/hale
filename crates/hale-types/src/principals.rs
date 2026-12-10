//! The principal rows and the `runs_under` relation's rules (F.69, LN4;
//! F.41's second phase): on whose authority a locus runs.
//!
//! A program declares its principals (`principal reviewer;`, `principal
//! operator holds reviewer;`) and a locus names the one it runs under
//! (`@runs_under(reviewer) locus Review { … }`). A locus that names none
//! runs under its owner's; the owner of a root (the main locus, a locus
//! `fn main` or a free function builds) is the program, whose implicit
//! principal [`PROGRAM`] holds every declared one. `holds` is grant-only
//! and union-only, as a role's `includes` is: a principal holds itself and
//! every principal it names, transitively.
//!
//! The rules, one walk: a principal is declared once; a `holds` and a
//! `@runs_under` name a declared principal; `holds` is acyclic; and a
//! locus runs under a principal its owner holds — an owner being a locus
//! whose body or params build it (the ownership graph's resolved owner,
//! or the enclosing locus where the graph resolves none), or the program.
//! The model's `runs_under` rows (one per statically exact instance, down
//! the `owns` tree) are the per-instance form of the same inheritance
//! (`model_builder`).

use std::collections::{BTreeMap, BTreeSet};

use hale_syntax::ast::{Ident, Program, TopDecl};
use hale_syntax::{Diag, Span};

use crate::law::{RuleId, Violation};

/// The implicit principal of the program: the owner of every root, holding
/// every declared principal. A declaration may not take its name.
pub const PROGRAM: &str = "program";

/// A principal is declared once.
const DECLARED_ONCE: RuleId = RuleId::registered("verification/structural", "principal-declared-once");
/// Every principal a `holds` or a `@runs_under` names is declared.
const DECLARED: RuleId = RuleId::registered("verification/structural", "principal-declared");
/// `holds` is acyclic.
const ACYCLIC: RuleId = RuleId::registered("verification/structural", "principal-holds-acyclic");
/// A locus runs under a principal its owner holds.
const HELD: RuleId = RuleId::registered("verification/structural", "runs-under-held");

/// One `principal` declaration, as written.
#[derive(Debug, Clone, PartialEq)]
pub struct PrincipalDeclRow {
    pub name: Ident,
    /// The principals it `holds`, each with its span, in the order written.
    pub holds: Vec<Ident>,
    pub span: Span,
}

/// The principal rows of a program set: every declaration, and every
/// locus's `@runs_under`, by the locus's post-merge name.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct PrincipalRows {
    pub principals: Vec<PrincipalDeclRow>,
    /// Locus (post-merge name) → the principal it names, with the span.
    pub runs_under: BTreeMap<String, Ident>,
}

impl PrincipalRows {
    /// Each declared principal once, by name, with the `holds` of its
    /// first declaration, sorted.
    pub fn vocabulary(&self) -> BTreeMap<String, Vec<String>> {
        let mut out: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for p in &self.principals {
            out.entry(p.name.name.clone()).or_insert_with(|| {
                let mut h: Vec<String> = p.holds.iter().map(|i| i.name.clone()).collect();
                h.sort();
                h.dedup();
                h
            });
        }
        out
    }

    /// What each principal holds, transitively, itself included; the
    /// program's implicit principal holds every declared one.
    pub fn held(&self) -> BTreeMap<String, BTreeSet<String>> {
        let vocab = self.vocabulary();
        let mut out: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        for name in vocab.keys() {
            let mut seen: BTreeSet<String> = BTreeSet::new();
            let mut stack = vec![name.clone()];
            while let Some(cur) = stack.pop() {
                if !seen.insert(cur.clone()) {
                    continue;
                }
                if let Some(more) = vocab.get(&cur) {
                    stack.extend(more.iter().cloned());
                }
            }
            out.insert(name.clone(), seen);
        }
        let mut all: BTreeSet<String> = vocab.keys().cloned().collect();
        all.insert(PROGRAM.to_string());
        out.insert(PROGRAM.to_string(), all);
        out
    }

    /// Whether `owner` holds `p`.
    pub fn holds(held: &BTreeMap<String, BTreeSet<String>>, owner: &str, p: &str) -> bool {
        held.get(owner).is_some_and(|s| s.contains(p))
    }
}

/// The rows' producer: one walk over the programs' declarations.
pub fn principal_rows(programs: &[&Program]) -> PrincipalRows {
    let mut rows = PrincipalRows::default();
    for p in programs {
        for item in &p.items {
            match item {
                TopDecl::Principal(d) => rows.principals.push(PrincipalDeclRow {
                    name: d.name.clone(),
                    holds: d.holds.clone(),
                    span: d.span,
                }),
                TopDecl::Locus(l) => {
                    if let Some(r) = &l.runs_under {
                        rows.runs_under.insert(l.name.name.clone(), r.clone());
                    }
                }
                _ => {}
            }
        }
    }
    rows
}

/// Who owns each locus that some locus builds: child (post-merge name) →
/// its owners, each a locus name or [`PROGRAM`] (a free function's
/// build). A locus with no row (the main locus, one only `fn main` builds)
/// is a root, which the program owns.
pub fn owners(ownership: &crate::ownership_graph::OwnershipGraph) -> BTreeMap<String, BTreeSet<String>> {
    let mut out: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for site in &ownership.sites {
        let owner = site.resolution.owner().unwrap_or(site.enclosing_locus.as_str()).to_string();
        out.entry(site.child_ty.clone()).or_default().insert(owner);
    }
    for site in &ownership.free_fn_sites {
        out.entry(site.child_ty.clone()).or_default().insert(PROGRAM.to_string());
    }
    out
}

/// The principals each locus runs under, by declaration: its own, or
/// every principal one of its owners runs under (a locus several loci
/// build inherits from each), [`PROGRAM`]'s for a root. A fixpoint over
/// the owner graph, which a recursive build makes cyclic.
pub fn effective(rows: &PrincipalRows, owners: &BTreeMap<String, BTreeSet<String>>, loci: &[String]) -> BTreeMap<String, BTreeSet<String>> {
    let mut eff: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for l in loci {
        let mut s = BTreeSet::new();
        if let Some(p) = rows.runs_under.get(l) {
            s.insert(p.name.clone());
        } else if owners.get(l).is_none_or(|o| o.contains(PROGRAM)) {
            s.insert(PROGRAM.to_string());
        }
        eff.insert(l.clone(), s);
    }
    loop {
        let mut changed = false;
        for l in loci {
            if rows.runs_under.contains_key(l) {
                continue;
            }
            let mut add: BTreeSet<String> = BTreeSet::new();
            for o in owners.get(l).into_iter().flatten() {
                if let Some(s) = eff.get(o) {
                    add.extend(s.iter().cloned());
                }
            }
            let cur = eff.entry(l.clone()).or_default();
            let before = cur.len();
            cur.extend(add);
            changed |= cur.len() != before;
        }
        if !changed {
            break;
        }
    }
    eff
}

/// F.69 (LN4): the principal rules, a law over the principal rows and the
/// ownership graph.
pub fn principal_laws(programs: &[&Program], ownership: &crate::ownership_graph::OwnershipGraph) -> Vec<Diag> {
    let rows = principal_rows(programs);
    if rows.principals.is_empty() && rows.runs_under.is_empty() {
        return Vec::new();
    }
    let mut found = Vec::new();
    let mut decls: BTreeMap<&str, &PrincipalDeclRow> = BTreeMap::new();
    for p in &rows.principals {
        if p.name.name == PROGRAM {
            found.push(Violation::error(
                DECLARED,
                p.name.span,
                format!(
                    "`{PROGRAM}` is the program's own principal, the owner of every root, \
                     holding every declared one; name the principal something else"
                ),
            ));
            continue;
        }
        match decls.get(p.name.name.as_str()) {
            Some(first) => found.push(
                Violation::error(
                    DECLARED_ONCE,
                    p.name.span,
                    format!(
                        "principal `{}` is declared twice; declare it once and name it \
                         in a wider principal's `holds`",
                        p.name.name
                    ),
                )
                .step(first.name.span, "the first declaration"),
            ),
            None => {
                decls.insert(&p.name.name, p);
            }
        }
    }
    for (name, p) in &decls {
        for h in &p.holds {
            if !decls.contains_key(h.name.as_str()) {
                found.push(undeclared(h, &format!("`principal {name} holds …`")));
            }
        }
    }
    let held = rows.held();
    for (name, p) in &decls {
        let reach: BTreeSet<String> = p
            .holds
            .iter()
            .flat_map(|h| held.get(&h.name).cloned().unwrap_or_default())
            .collect();
        if reach.contains(*name) {
            found.push(Violation::error(
                ACYCLIC,
                p.name.span,
                format!(
                    "principal `{name}` holds itself through its `holds` chain; \
                     holding is grant-only, so a cycle says nothing"
                ),
            ));
        }
    }
    let mut undeclared_locus = BTreeSet::new();
    for (locus, p) in &rows.runs_under {
        if !decls.contains_key(p.name.as_str()) && p.name != PROGRAM {
            found.push(undeclared(p, &format!("`@runs_under` on `{}`", display(locus))));
            undeclared_locus.insert(locus.clone());
        }
    }
    let owners = owners(ownership);
    let loci: Vec<String> = programs
        .iter()
        .flat_map(|p| p.items.iter())
        .filter_map(|i| match i {
            TopDecl::Locus(l) => Some(l.name.name.clone()),
            _ => None,
        })
        .collect();
    let eff = effective(&rows, &owners, &loci);
    for (locus, p) in &rows.runs_under {
        if undeclared_locus.contains(locus) {
            continue;
        }
        for o in owners.get(locus).into_iter().flatten() {
            let under: BTreeSet<String> = if o == PROGRAM {
                [PROGRAM.to_string()].into()
            } else {
                eff.get(o).cloned().unwrap_or_default()
            };
            for q in under {
                if !PrincipalRows::holds(&held, &q, &p.name) {
                    found.push(Violation::error(
                        HELD,
                        p.span,
                        format!(
                            "`{}` runs under `{}`, but its owner `{}` runs under `{}`, which does \
                             not hold it: a locus cannot run under a principal its owner does not \
                             hold (`principal {} holds {};` grants it)",
                            display(locus),
                            p.name,
                            display(o),
                            q,
                            q,
                            p.name
                        ),
                    ));
                }
            }
        }
    }
    crate::law::diags(found)
}

/// A locus's name in a message: the post-merge name, which the check's
/// diagnostics demangle to the author's spelling on the way out.
fn display(name: &str) -> String {
    name.to_string()
}

fn undeclared(n: &Ident, at: &str) -> Violation {
    Violation::error(
        DECLARED,
        n.span,
        format!(
            "{at} names principal `{}`, which nothing declares — principals are declared \
             vocabulary: `principal {};` at top level",
            n.name, n.name
        ),
    )
}
