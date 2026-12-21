//! Reachability across absorbed calls, builds and deliveries. Use the
//! same vertices and outgoing edges as the typed walk, including every
//! edge crossing into an avoided group. Keep the ordinary HaleCore
//! statement and checker. The contracted execution model is separate.
use super::*;
use hale_types::judgment::ExpandedReach;

pub(super) const RULE: &str = "complete outgoing edges from visited functions, library calls and constructions, including the avoided boundary";

pub(super) fn lower(
    p: &Projection,
    law: &ClaimIr,
    graph: ExpandedReach,
) -> Result<Lowered, String> {
    let ClaimIr::ForbidReaches {
        src: SetIr::Group(src),
        dst,
        via_calls,
        via_bus,
        during,
        avoiding,
    } = law
    else {
        return Err("expected a reachability law".into());
    };
    let id = |g: &hale_model::GroupRef| g.group.map(|g| g.index()).ok_or("unresolved group");
    let s = id(src)?;
    let via = (*via_calls, *via_bus);
    let during = during
        .as_ref()
        .map(|ph| ph.phase.map(|i| i.index()).ok_or("unresolved phase"))
        .transpose()?;
    if p.std_groups.contains(&s) || p.roots(s, during) != graph.roots {
        return Err("inconsistent reachability roots".into());
    }
    let avoiding = avoiding.as_ref().map(id).transpose()?;
    let members = |g: usize| -> Result<Vec<usize>, String> {
        if p.std_groups.contains(&g) {
            graph
                .groups
                .get(&g)
                .cloned()
                .ok_or_else(|| format!("no expansion for group {}", p.group_display[g]))
        } else {
            Ok(p.group_fns(g).to_vec())
        }
    };
    let avoid = avoiding.map(members).transpose()?.unwrap_or_default();
    let blocked = avoid.iter().copied().collect::<BTreeSet<_>>();
    // Do not let a missing outgoing row turn a vertex into a leaf.
    let targets = graph
        .calls
        .iter()
        .chain(&graph.deliveries)
        .map(|edge| edge.1)
        .filter(|v| !blocked.contains(v))
        .collect::<BTreeSet<_>>();
    let roots = graph.roots.iter().copied().filter(|v| !blocked.contains(v));
    if roots
        .chain(targets.iter().copied())
        .collect::<BTreeSet<_>>()
        != graph.visited
    {
        return Err("incomplete reachability slice".into());
    }
    let closure = targets.into_iter().collect();
    match dst {
        SetIr::Group(g) => {
            let d = id(g)?;
            if members(d)?.iter().any(|v| graph.visited.contains(v)) {
                return Err("expanded slice enters the destination".into());
            }
            Ok(Lowered::ForbidReaches {
                s,
                d,
                via,
                avoid,
                avoiding,
                during,
                closure,
                slice: Slice::Expanded(Box::new(graph)),
            })
        }
        SetIr::EffectCarriers(c) => {
            let atoms = p
                .class_atoms
                .get(&c.name)
                .cloned()
                .ok_or("missing effect class")?;
            Ok(Lowered::ForbidReachesEffects {
                s,
                class: c.name.clone(),
                atoms,
                via,
                avoid,
                avoiding,
                during,
                closure,
                slice: Slice::Expanded(Box::new(graph)),
            })
        }
    }
}

type Chunk = fn(&mut String, &str, &str, &[String]) -> String;

pub(super) fn emit(out: &mut String, n: u32, p: &Projection, graph: &ExpandedReach, chunk: Chunk) {
    let mut edges = Vec::new();
    for (kind, relation) in [("calls", &graph.calls), ("bus", &graph.deliveries)] {
        for (a, b) in relation {
            edges.push(format!(
                "⟨.{kind}, {a}, {b}, none⟩, -- {} → {}",
                p.vertex_display[*a], p.vertex_display[*b]
            ));
        }
    }
    let mut groups = Vec::new();
    for (g, held) in &graph.groups {
        let row = chunk(
            out,
            &format!("members_{n}_{g}"),
            "Fn",
            &held
                .iter()
                .map(|v| format!("{v}, -- {}", p.vertex_display[*v]))
                .collect::<Vec<_>>(),
        );
        groups.push(format!(
            "⟨{g},{row},{}⟩, -- {}",
            lean_list(p.group_loci(*g)),
            p.group_display[*g]
        ));
    }
    // The package atom vocabulary contains all atoms in the selected
    // class, including atoms performed only at interior vertices.
    let mut effects = Vec::new();
    for (f, labels) in &graph.effects {
        let atoms = labels
            .iter()
            .filter_map(|l| p.atoms.binary_search(l).ok())
            .collect::<Vec<_>>();
        if !atoms.is_empty() {
            effects.push(format!(
                "⟨{f},{}⟩, -- {}",
                lean_list(&atoms),
                p.vertex_display[*f]
            ));
        }
    }
    let edges = chunk(out, &format!("expanded_{n}"), "Edge", &edges);
    let replaced = lean_list(&graph.groups.keys().copied().collect::<Vec<_>>());
    let groups = chunk(out, &format!("expanded_groups_{n}"), "GroupRow", &groups);
    let effects = chunk(out, &format!("expanded_effects_{n}"), "LabelRow", &effects);
    out.push_str(&format!(
        "def model_{n} : Model := {{ model with\n  edges := {edges}\n  groups := {groups} ++ model.groups.filter (fun g => !({replaced} : List Nat).contains g.group)\n  directEffects := {effects} ++ model.directEffects }}\n\n"
    ));
}
