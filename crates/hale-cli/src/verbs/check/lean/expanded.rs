//! Reachability across absorbed calls, builds and deliveries. Use the
//! same vertices and outgoing edges as the typed walk, including every
//! edge crossing into an avoided group. Keep the ordinary HaleCore
//! statement. An execution reading needs a second check including every
//! contracted edge.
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

pub(super) fn emit(out: &mut String, n: u32, p: &Projection, graph: &ExpandedReach) {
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
        let row = chunked(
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
            group_members(
                out,
                &format!("expandedLoci_{n}_{g}"),
                "Locus",
                p.group_loci(*g)
            ),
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
    let edges = chunked(out, &format!("expanded_{n}"), "Edge", &edges);
    let replaced = lean_list(&graph.groups.keys().copied().collect::<Vec<_>>());
    let groups = chunked(out, &format!("expanded_groups_{n}"), "GroupRow", &groups);
    let effects = chunked(out, &format!("expanded_effects_{n}"), "LabelRow", &effects);
    out.push_str(&format!(
        "def model_{n} : Model := {{ model with\n  edges := {edges}\n  groups := {groups} ++ model.groups.filter (fun g => !({replaced} : List Nat).contains g.group)\n  directEffects := {effects} ++ model.directEffects }}\n\n"
    ));
}

/// Do not reinterpret an expanded exclusion as a fact about the contracted
/// edges. Recheck a stronger graph containing both sets. A hidden gate may
/// make the original claim hold even when a shortcut violates this one.
fn combined_closure(
    p: &Projection,
    graph: &ExpandedReach,
    r: &RunsOperands,
    budget: usize,
) -> Result<Vec<usize>, String> {
    let edges = p.edges.len() + graph.calls.len() + graph.deliveries.len();
    let roots = p
        .roots(r.s, r.during)
        .into_iter()
        .filter(|v| !r.avoid.contains(v))
        .collect::<Vec<_>>();
    let charge = |n: usize| {
        if edges.saturating_mul((roots.len() + n).max(1)) > budget {
            Err(format!("over budget: {edges} combined edges against {} roots and {n} closure members, the budget is {budget}", roots.len()))
        } else {
            Ok(())
        }
    };
    charge(0)?;
    let mut next = BTreeMap::<usize, Vec<usize>>::new();
    let mut add = |(a, b): (usize, usize)| {
        if !r.avoid.contains(&b) {
            next.entry(a).or_default().push(b);
        }
    };
    for &(kind, a, b, _) in &p.edges {
        if match kind {
            EdgeKind::Calls => r.via.0,
            EdgeKind::Bus => r.via.1,
        } {
            add((a, b));
        }
    }
    if r.via.0 {
        graph.calls.iter().copied().for_each(&mut add);
    }
    if r.via.1 {
        graph.deliveries.iter().copied().for_each(add);
    }
    let closure = Projection::closure_over(&roots, &|a| next.get(&a).cloned().unwrap_or_default());
    charge(closure.len())?;
    let forbidden = |v: usize| match &r.d {
        Destination::Group(g) => graph.groups.get(g).map_or_else(
            || p.group_fns(*g).contains(&v),
            |members| members.contains(&v),
        ),
        Destination::Effects { atoms, .. } => {
            p.carries_any(v, atoms)
                || graph.effects.iter().any(|(f, labels)| {
                    *f == v
                        && labels
                            .iter()
                            .any(|l| p.atoms.binary_search(l).is_ok_and(|i| atoms.contains(&i)))
                })
        }
    };
    if roots.iter().chain(&closure).copied().any(forbidden) {
        return Err("the combined graph reaches the destination through a contracted edge".into());
    }
    Ok(closure)
}

// A contracted exclusion describes a property of one frame only.
// Keep the original running-frame theorem as the public root. Its
// checked dependency also covers a sender retained in the queue.
pub(super) fn contracted(out: &mut String, n: u32, property: &str, proof: &str) {
    out.push_str(&format!(
        "
theorem c_{n}_visible : ∀ c, Exec prog c → ∀ fr, Execution.Visible c fr →
    {property} :=
  Execution.visible_of_running (P := prog) (Q := fun fr => {property})
    (fun _ he => {proof} he)

theorem c_{n}_runs : ∀ c, Exec prog c → ∀ fr ∈ c.running,
    {property} :=
  fun c he fr active => c_{n}_visible c he fr (.inl active)
"
    ));
}

pub(super) fn execution(
    out: &mut String,
    p: &Projection,
    graph: &ExpandedReach,
    r: &RunsOperands,
    n: u32,
    budget: usize,
    loaded: &mut bool,
) -> Result<(), String> {
    let closure = combined_closure(p, graph, r, budget)?;
    observations(out, loaded);
    let roots = r.s;
    let during = opt(r.during);
    let via = format!("⟨{}, {}⟩", r.via.0, r.via.1);
    let avoid = lean_list(&r.avoid);
    let (rule, argument, conclusion) = match &r.d {
        Destination::Group(g) => (
            "group_runs",
            format!("dest := {g}"),
            format!("b ∉ model_{n}.groupFns {g}"),
        ),
        Destination::Effects { atoms, .. } => {
            let list = lean_list(atoms);
            (
                "effects_runs",
                format!("atoms := {list}"),
                format!("model_{n}.carriesAny b {list} = false"),
            )
        }
    };
    let closure = lean_list(&closure);
    out.push_str(&format!(
        "
theorem c_{n}_combined : claim_{n}.holds (Execution.combined full model_{n}) :=
  check_sound claim_{n} _ (.closure {closure}) (by decide +kernel)

theorem c_{n}_runs : ∀ c, Exec prog c → ∀ fr, Execution.Visible c fr →
    ∀ a ∈ full.roots {roots} {during}, InScope {via} {avoid} a fr →
    ∀ b, Reach model_{n} {via} {avoid} fr.fn b → {conclusion} :=
  Execution.{rule} (P := prog) (base := full) (detail := model_{n})
    (s := {roots}) ({argument}) (d := {during}) (v := {via}) (av := {avoid})
    derivation_checked (by decide +kernel) c_{n}_combined
"
    ));
    Ok(())
}

/// These observations concern actual call or delivery histories. Always
/// check the complete edge table. A model-only effects slice can omit a
/// possible delivery, and a grant must cover every possible topic label.
pub(super) enum History {
    Boundary,
    Causes { root: usize, allowed: Vec<usize> },
}

impl History {
    pub(super) fn emit(
        &self,
        out: &mut String,
        p: &Projection,
        n: u32,
        budget: usize,
        loaded: &mut bool,
    ) -> Result<(), String> {
        let charge = |roots: usize| {
            if p.edges.len().saturating_mul(roots) > budget {
                Err(format!(
                    "over budget: {} edges against {roots} sources, the budget is {budget}",
                    p.edges.len()
                ))
            } else {
                Ok(())
            }
        };
        charge(1)?;
        let (cert, proof) = match self {
            Self::Boundary => (".none".to_owned(), "onlyEdges_semantics"),
            Self::Causes { root, allowed } => {
                let closure = p.closure(true, true, &[], &[*root]);
                charge(1 + closure.len())?;
                for (kind, from, to, _) in &p.edges {
                    if *kind == EdgeKind::Bus
                        && (from == root || closure.contains(from))
                        && p.effects
                            .iter()
                            .any(|(f, atoms)| f == to && atoms.iter().any(|a| !allowed.contains(a)))
                    {
                        return Err(
                            "a possible delivery carries an effect outside the declared set".into(),
                        );
                    }
                }
                (
                    format!("(.closure {})", lean_list(&closure)),
                    "causes_semantics",
                )
            }
        };
        observations(out, loaded);
        out.push_str(&format!(
            "
theorem c_{n}_full : claim_{n}.holds full :=
  check_sound claim_{n} full {cert} (by decide +kernel)

theorem c_{n}_runs : Execution.Observes prog full claim_{n} :=
  fun run seen => Execution.{proof} (P := prog) (m := full) derivation_checked c_{n}_full run seen
"
        ));
        Ok(())
    }
}

pub(super) fn observations(out: &mut String, loaded: &mut bool) {
    if !*loaded {
        out.push_str(
            include_str!("../../../../../../lean/HaleCore/Language/Observation.lean")
                .strip_prefix("import HaleCore.Semantics\n")
                .unwrap(),
        );
        *loaded = true;
    }
}
