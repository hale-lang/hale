//! Emit ordinary method calls for the two edge relations. A parameter
//! carries a receiver across an ownership boundary, never a proof value.
use super::{tower::Tower, EFFECTS};
use std::{collections::BTreeSet, fmt::Write};

#[derive(Default)]
pub(super) struct Node {
    pub tags: BTreeSet<&'static str>,
    pub edges: [BTreeSet<usize>; 2],
}

fn declaration(src: &mut String, id: usize, node: &Node, tower: &Tower) {
    if !node.tags.is_empty() {
        let effects = node
            .tags
            .iter()
            .map(|tag| format!("lean_{tag}"))
            .collect::<Vec<_>>()
            .join(", ");
        writeln!(src, "@effects(is: {{ {effects} }})").unwrap();
    }
    writeln!(src, "@bounded_by(depth)\nfn decl_{id}(depth: Int) {{").unwrap();
    if node.edges.iter().all(BTreeSet::is_empty) {
        src.push_str("let _ = depth;\n");
    }
    let relations = ["statement", "proof"].into_iter().zip(&node.edges);
    for (label, edges) in relations.clone() {
        if !edges.is_empty() {
            writeln!(src, "self.{label}_{id}(depth);").unwrap();
        }
    }
    src.push_str("}\n");
    for (label, edges) in relations {
        if edges.is_empty() {
            continue;
        }
        writeln!(
            src,
            "@bounded_by(depth)\nfn {label}_{id}(depth: Int) {{\nif depth <= 0 {{ return; }}"
        )
        .unwrap();
        for &target in edges {
            src.push_str("self.");
            let to = tower.owners[target];
            if to != tower.owners[id] {
                write!(src, "{}.", tower.loci[to].param_symbol).unwrap();
            }
            writeln!(src, "decl_{target}(depth - 1);").unwrap();
        }
        src.push_str("}\n");
    }
}

pub(super) fn emit(nodes: &[Node], roots: &[usize], tower: &Tower) -> Result<String, String> {
    let mut result = String::new();
    stream(
        roots,
        tower,
        |src, i| declaration(src, i, &nodes[i], tower),
        |chunk| {
            result.push_str(chunk);
            Ok(())
        },
    )?;
    Ok(result)
}

pub(super) fn emit_into(
    nodes: &[super::frontend::Node],
    roots: &[usize],
    tower: &Tower,
    emit: impl FnMut(&str) -> Result<(), String>,
) -> Result<(), String> {
    stream(
        roots,
        tower,
        |src, i| {
            let n = &nodes[i];
            let node = Node {
                tags: EFFECTS
                    .into_iter()
                    .enumerate()
                    .filter_map(|(i, t)| ((n.flags & (1 << i)) != 0).then_some(t))
                    .collect(),
                edges: std::array::from_fn(|j| n.out[j].iter().map(|&id| id as usize).collect()),
            };
            declaration(src, i, &node, tower)
        },
        emit,
    )
}

fn stream(
    roots: &[usize],
    tower: &Tower,
    mut method: impl FnMut(&mut String, usize),
    mut emit: impl FnMut(&str) -> Result<(), String>,
) -> Result<(), String> {
    let format = |s: &str| {
        hale_syntax::fmt::format_source(s)
            .map_err(|e| format!("cannot format generated proof architecture: {e:?}"))
    };
    let mut out = String::from(
        "// Generated proof dependency graph. Names and edge kinds are in coverage.json.\n",
    );
    for tag in EFFECTS {
        writeln!(out, "effect lean_{tag};").unwrap();
    }
    emit(&out)?;
    // Keep the formatter's token buffers local to each ownership boundary.
    let mut src = String::new();
    for (i, l) in tower.loci.iter().enumerate() {
        writeln!(src, "@sealed\nlocus {} {{", l.symbol).unwrap();
        tower.params(i, &mut src);
        for &id in &l.members {
            method(&mut src, id);
        }
        src.push_str("}\n");
        emit(&format(&src)?)?;
        src.clear();
    }
    let mut entry = BTreeSet::new();
    src.push_str("@bounded_by(depth)\nfn headline_entry(tower: ProofArchitecture, depth: Int) {\n");
    for &id in roots {
        let owner = tower.owners[id];
        entry.insert(owner);
        writeln!(src, "tower.root_theory_{owner}.decl_{id}(depth);").unwrap();
    }
    src.push_str("}\ngroup headline = { headline_entry };\n");
    tower.law(&mut src, true);
    src.push_str("main locus ProofArchitecture {\nclaims {\nadopt ProofLaw;\n");
    for tag in EFFECTS {
        writeln!(
            src,
            "no_{tag}: forbid reaches(headline, effects(lean_{tag}));"
        )
        .unwrap();
    }
    src.push_str("}\nparams {\n");
    for &i in &entry {
        let name = &tower.loci[i].symbol;
        writeln!(src, "root_theory_{i}: {name} = {name} {{ }};").unwrap();
    }
    src.push_str("}\n}\nfn main() {\n");
    tower.assemble(&mut src, "ProofArchitecture", &entry);
    src.push_str("headline_entry(tower, 1);\n}\n");
    emit(&format(&src)?)?;
    Ok(())
}
