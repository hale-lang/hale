//! Public names for authored claims. Only existing proof roots can request
//! a declaration. Main imports the evidence, never the other way around.
use super::{BTreeMap, Snapshot};
use hale_syntax::{
    ast::{LocusMember, TopDecl},
    Span,
};
use std::fmt::Write;

mod readable;

struct Claim<'a> {
    path: String,
    source: &'a str,
    statement: Option<String>,
}

pub(super) struct Names<'a> {
    claims: BTreeMap<u32, Claim<'a>>,
    definitions: BTreeMap<String, String>,
}

fn spelling(snap: &Snapshot, span: Span) -> Option<&str> {
    let (base, path, _) = snap
        .file_bases()
        .iter()
        .find(|(base, _, len)| hale_syntax::file_owns_offset(*base, *len, span.start.0))?;
    snap.sources()
        .get(path)?
        .get((span.start.0 - base) as usize..(span.end.0 - base) as usize)
}

// Qualified Hale identifiers are Lean name components, including words
// like "theorem". Never interpolate arbitrary source bytes as Lean tokens.
fn component(name: &str) -> Option<&str> {
    let first = name.as_bytes().first()?;
    if !first.is_ascii_alphabetic() && *first != b'_' {
        return None;
    }
    name.bytes()
        .all(|b| b.is_ascii_alphanumeric() || b == b'_')
        .then_some(if name == "_" { "«_»" } else { name })
}

impl<'a> Names<'a> {
    pub(super) fn new(
        snap: &'a Snapshot,
        bundle: &hale_types::Bundle<'_>,
        laws: &hale_types::claims::LawSelection,
        table: &hale_model::ClaimIrTable,
    ) -> Self {
        // Selection qualifies imported laws. Recover the enclosing main
        // locus by the declaration site, never by a matching bare name.
        let mut scopes = BTreeMap::new();
        for item in bundle.programs.values().flat_map(|p| &p.items) {
            if let TopDecl::Locus(locus) = item {
                let scope = locus.display.as_deref().unwrap_or(&locus.name.name);
                for member in &locus.members {
                    if let LocusMember::Claims(block) = member {
                        for c in &block.entries {
                            scopes.insert(c.name.span.start, scope);
                        }
                    }
                }
            }
        }
        let mut names = BTreeMap::new();
        let mut counts = BTreeMap::new();
        // The selected clauses precede annotation and fleet rows. Reserve
        // even open names, so a sibling can never inherit one.
        for (row, c) in table.rows.iter().zip(&laws.claims) {
            if row.name != c.name.name {
                continue;
            }
            let Some(source) = spelling(snap, c.span) else {
                continue;
            };
            let (alias, name) = row.name.rsplit_once("::").unwrap_or(("", &row.name));
            let scope = match &row.origin {
                hale_model::ClaimOrigin::Constitution { name } => name.as_str(),
                _ => scopes.get(&c.name.span.start).copied().unwrap_or(""),
            };
            let prefix = if scope.contains("::") { "" } else { alias };
            let Some(path) = [prefix, scope, name]
                .into_iter()
                .flat_map(|s| s.split("::"))
                .filter(|s| !s.is_empty())
                .map(component)
                .collect::<Option<Vec<_>>>()
            else {
                continue;
            };
            let path = path.join(".");
            *counts.entry(path.clone()).or_insert(0) += 1;
            names.insert(
                row.ordinal,
                Claim {
                    path,
                    source,
                    statement: None,
                },
            );
        }
        for (n, c) in &mut names {
            if counts[&c.path] > 1 {
                write!(c.path, ".«law {n}»").unwrap();
            }
        }
        Self {
            claims: names,
            definitions: BTreeMap::new(),
        }
    }

    fn declare(
        &self,
        out: &mut String,
        n: u32,
        namespace: &str,
        kind: &str,
        root: &str,
        suffix: &str,
    ) {
        let Some(c) = self.claims.get(&n) else { return };
        // Even a Hale line comment can open or close a Lean block comment.
        let source = c.source.replace("/-", "/ -").replace("-/", "- /");
        // Keep implicit binders, the actual slice and all hypotheses of the
        // original root, including any conditions on linked observations.
        // A claim or linked name can end in the very same identifier.
        // Lean resolves a bare reference there as a recursive call.
        let fallback = format!("type_of% @_root_.{root}");
        let statement = if namespace == "HaleClaims" {
            c.statement.as_deref().unwrap_or(&fallback)
        } else {
            &fallback
        };
        writeln!(out, "\n/-- {kind} (`{root}`).\n```hale\n{source}\n```\n-/\ntheorem {namespace}.{}{suffix} : {statement} := @_root_.{root}", c.path).unwrap();
    }

    pub(super) fn model(&self, out: &mut String, n: u32) {
        self.declare(
            out,
            n,
            "HaleClaims",
            "Hale model claim",
            &format!("c_{n}"),
            "",
        );
    }

    pub(super) fn counterexample(&self, out: &mut String, n: u32) {
        self.declare(
            out,
            n,
            "HaleCounterexamples",
            "Counterexample to this Hale claim",
            &format!("counterexample_{n}"),
            "",
        );
    }

    pub(super) fn linked(&self, out: &mut String, bindings: &serde_json::Value) {
        for row in bindings.as_array().into_iter().flatten() {
            let (Some(n), Some(root)) = (row["ordinal"].as_u64(), row["theorem"].as_str()) else {
                continue;
            };
            // A single claim may have several distinct linked bindings.
            if let (Ok(n), Some(root)) = (u32::try_from(n), component(root)) {
                self.declare(
                    out,
                    n,
                    "HaleLinked",
                    "Linked evidence for this Hale claim",
                    root,
                    &format!(".{root}"),
                );
            }
        }
    }
}
