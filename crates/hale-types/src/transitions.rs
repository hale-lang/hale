//! The `transitions` relation's producer (F.69, LN4; F.41's second
//! phase): the transition each step of a program is.
//!
//! A *step* is something the runtime does to one instance as a unit: its
//! params settling (the calls their defaults make), its birth (`birth`),
//! a `run`, a delivery handled to
//! completion, a teardown (`drain`, then `dissolve`), an `accept` or a
//! `release`, a failure handler, a surface row's handler called from
//! outside, `fn main`, or a message arriving from outside on a bound
//! topic. Its transition is what it does that another step can see: the
//! subjects it publishes and how many times (`lo..=hi`), the loci it
//! builds outside the static tower, and the fields of its locus it writes.
//!
//! The rows are read off the model's own relations — the functions a step
//! runs, the call rows the walk follows from them, the publish rows of
//! every function it reaches, the construction rows that build a locus —
//! and two facts of the bodies the model does not hold as rows, which the
//! builder hands in: which sends are *definite* (a send a step makes on
//! every completed run) and which fields each function writes.
//!
//! **How many.** `hi` sums, over the functions a step reaches, each send
//! of the subject (a send in a loop: no bound) times the number of times
//! the call path reaches its function (a call in a loop, or through a
//! recursive function: no bound); the sites one interface call fans out
//! to are alternatives, so a site counts its largest. `lo` counts the
//! definite sends of the step's own functions: a send of a name, a field
//! path or a literal that is a top-level statement of the body with no
//! `or` disposition, after statements that are themselves such sends or
//! `let` bindings of such values — nothing before it can leave the body.
//! A send anywhere else counts toward `hi` only.
//!
//! **Unknown.** A step that reaches a function whose calls or publishes a
//! hole hides (a computed subject, a call through a function value or an
//! untyped receiver, an `on_failure` body, an open interface) is a row
//! whose `unknown` names the first such function and why: it may publish
//! anything. The row is never left out.

use std::collections::{BTreeMap, BTreeSet};

use hale_model::{
    ApplicationModel, BuildKind, BuiltType, EntityRef, FunctionId, FunctionKind, LocusDeclId, ProvenanceId, RelationSet, SubjectId,
    Transition, TransitionOutput, Trigger,
};
use hale_syntax::ast::{Block, Expr, LValueSeg, Stmt};
use hale_syntax::Span;

/// What the builder reads off one body for the transitions: the spans of
/// its definite sends and the fields of `self` it assigns.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct BodyFacts {
    pub definite_sends: Vec<Span>,
    pub writes: BTreeSet<String>,
    /// The struct literals that are a top-level statement's whole value
    /// (`App { };`, `let a = App { };`): each runs at most once a call.
    pub top_literals: Vec<Span>,
}

/// The facts of one body (see the module doc).
pub fn body_facts(body: &Block) -> BodyFacts {
    let mut out = BodyFacts::default();
    let mut clean = true;
    for st in &body.stmts {
        match st {
            Stmt::Send { subject, value, or_disposition: None, span, .. } if clean && simple(subject) && simple(value) => {
                out.definite_sends.push(*span);
            }
            Stmt::Let { value, .. } if simple(value) => {}
            _ => clean = false,
        }
    }
    writes_in_block(body, &mut out.writes);
    for st in &body.stmts {
        match st {
            Stmt::Expr(Expr::Struct { span, .. }) | Stmt::Let { value: Expr::Struct { span, .. }, .. } => out.top_literals.push(*span),
            _ => {}
        }
    }
    out
}

/// A value whose evaluation cannot leave the body: a literal (no
/// interpolation), a name, a path, `self`, or a field of one.
fn simple(e: &Expr) -> bool {
    match e {
        Expr::Literal(..) | Expr::Ident(_) | Expr::Path(_) | Expr::KwSelf(_) => true,
        Expr::Field { receiver, .. } | Expr::Path2 { receiver, .. } => simple(receiver),
        _ => false,
    }
}

fn writes_in_block(b: &Block, out: &mut BTreeSet<String>) {
    for st in &b.stmts {
        writes_in_stmt(st, out);
    }
}

fn writes_in_stmt(st: &Stmt, out: &mut BTreeSet<String>) {
    match st {
        Stmt::Assign { target, .. } => {
            if target.head.name == "self" {
                if let Some(LValueSeg::Field(f)) = target.tail.first() {
                    out.insert(f.name.clone());
                }
            }
        }
        Stmt::If(i) => writes_in_if(i, out),
        Stmt::Match(m) => {
            for arm in &m.arms {
                if let hale_syntax::ast::MatchArmBody::Block(b) = &arm.body {
                    writes_in_block(b, out);
                }
            }
        }
        Stmt::For { body, .. } | Stmt::While { body, .. } | Stmt::ShmWrite { body, .. } => writes_in_block(body, out),
        Stmt::Block(b) => writes_in_block(b, out),
        _ => {}
    }
}

fn writes_in_if(i: &hale_syntax::ast::IfStmt, out: &mut BTreeSet<String>) {
    writes_in_block(&i.then_block, out);
    match i.else_block.as_deref() {
        Some(hale_syntax::ast::ElseBranch::Else(b)) => writes_in_block(b, out),
        Some(hale_syntax::ast::ElseBranch::ElseIf(e)) => writes_in_if(e, out),
        None => {}
    }
}

/// A count with no bound past `None`.
type Count = Option<u64>;

fn add(a: Count, b: Count) -> Count {
    Some(a?.saturating_add(b?))
}

fn mul(a: Count, b: Count) -> Count {
    match (a, b) {
        (Some(0), _) | (_, Some(0)) => Some(0),
        (Some(x), Some(y)) => Some(x.saturating_mul(y)),
        _ => None,
    }
}

fn max(a: Count, b: Count) -> Count {
    Some(a?.max(b?))
}

/// What a function does, through every call it makes.
#[derive(Debug, Clone, Default)]
struct Reach {
    /// Subject → how many sends at most.
    sends: BTreeMap<SubjectId, Count>,
    /// Subject → the first of its send sites reached (by provenance).
    sites: BTreeMap<SubjectId, ProvenanceId>,
    /// The loci built outside the static tower.
    spawns: BTreeSet<LocusDeclId>,
    /// The fields of a locus written, by locus.
    writes: BTreeMap<Option<LocusDeclId>, BTreeSet<String>>,
    /// The first hidden call or publish met, and why.
    unknown: Option<String>,
}

/// The transitions of `m`: one row per step (see the module doc).
/// `definite` is the (function, provenance) of each publish row that is a
/// definite send;
/// `writes` each function's assignments to `self`; `birth_runs` what a
/// locus's params' defaults call, and why one call cannot be followed —
/// its settle row's sends, toward `hi` only and without bound (a literal
/// that supplies a param evaluates no default, and a default may call a
/// helper any number of times, through omitted arguments of its own).
pub fn derive(
    m: &ApplicationModel,
    definite: &BTreeSet<(FunctionId, ProvenanceId)>,
    writes: &BTreeMap<FunctionId, BTreeSet<String>>,
    birth_runs: &BTreeMap<LocusDeclId, (Vec<FunctionId>, Option<String>)>,
    once: &BTreeSet<(FunctionId, ProvenanceId)>,
) -> Vec<Transition> {
    let e = &m.entities;
    let r = &m.relations;
    let nf = e.functions.len();
    let locus_of: BTreeMap<FunctionId, LocusDeclId> = r.member_of.iter().map(|x| (x.function, x.locus)).collect();
    let phase_name = |f: FunctionId| -> Option<&str> {
        r.phase_of.iter().find(|p| p.function == f).map(|p| e.phases[p.phase.index()].name.as_str())
    };
    let locus_by_name: BTreeMap<&str, LocusDeclId> =
        e.loci.iter().enumerate().map(|(i, l)| (l.name.as_str(), LocusDeclId(i as u32))).collect();

    // Each function's own sends, call sites and spawns.
    let mut own_sends: Vec<BTreeMap<SubjectId, Count>> = vec![BTreeMap::new(); nf];
    let mut own_sites: Vec<BTreeMap<SubjectId, ProvenanceId>> = vec![BTreeMap::new(); nf];
    for p in &r.publishes {
        let site = own_sites[p.function.index()].entry(p.subject).or_insert(p.provenance);
        *site = (*site).min(p.provenance);
        let c = if p.in_loop { None } else { Some(1) };
        let slot = own_sends[p.function.index()].entry(p.subject).or_insert(Some(0));
        *slot = add(*slot, c);
    }
    // (caller, site) → [(callee, repeats)]: the alternatives one site
    // fans out to.
    let mut sites: Vec<BTreeMap<u32, Vec<(FunctionId, Count)>>> = vec![BTreeMap::new(); nf];
    for c in &r.calls {
        let rep = if c.in_loop || c.unbounded { None } else { Some(1) };
        sites[c.from.index()].entry(c.site).or_default().push((c.to, rep));
    }
    // A call an evaluated default makes — a callee's omitted argument,
    // evaluated by its caller — is no call row: the construction rows
    // state it, charged to the caller. Each is a site of its own past the
    // call rows' ordinals, any number of times (one row stands for every
    // evaluation at its span); one the rows cannot resolve hides the
    // caller's calls.
    let fn_by_name: BTreeMap<&str, FunctionId> = e.functions.iter().enumerate().map(|(i, f)| (f.name.as_str(), FunctionId(i as u32))).collect();
    let mut hidden_defaults: Vec<Option<String>> = vec![None; nf];
    for (k, b) in r.builds.iter().enumerate() {
        let EntityRef::Function(f) = b.owner else { continue };
        if b.how != BuildKind::Call {
            continue;
        }
        match b.ty.name().and_then(|n| fn_by_name.get(n)) {
            Some(callee) => {
                sites[f.index()].entry(u32::MAX - k as u32).or_default().push((*callee, None));
            }
            None => {
                hidden_defaults[f.index()].get_or_insert_with(|| {
                    format!("`{}`: an evaluated default calls {}", e.functions[f.index()].display, b.ty.display())
                });
            }
        }
    }
    // A literal `fn main` writes for a root of the static tower (an exact
    // instance no other owns) is that instance's birth, not a spawn — as
    // many of them as the tower holds roots of that locus, each a
    // top-level statement's whole value (`once`: it runs once); any other,
    // a further or a repeated construction, is a spawn.
    let children: BTreeSet<hale_model::LocusInstanceId> = r.owns.iter().map(|o| o.child).collect();
    let mut roots: BTreeMap<LocusDeclId, usize> = BTreeMap::new();
    for (i, x) in e.locus_instances.iter().enumerate() {
        if !children.contains(&hale_model::LocusInstanceId(i as u32)) {
            *roots.entry(x.decl).or_insert(0) += 1;
        }
    }
    let mut own_spawns: Vec<BTreeSet<LocusDeclId>> = vec![BTreeSet::new(); nf];
    let mut births_left = roots.clone();
    for b in &r.builds {
        let EntityRef::Function(f) = b.owner else { continue };
        if b.how != BuildKind::Literal {
            continue;
        }
        let in_main = e.functions[f.index()].kind == FunctionKind::Free && e.functions[f.index()].name == "main";
        if let BuiltType::Known { name, .. } = &b.ty {
            if let Some(l) = locus_by_name.get(name.as_str()) {
                if in_main && once.contains(&(f, b.provenance)) {
                    if let Some(left) = births_left.get_mut(l).filter(|n| **n > 0) {
                        *left -= 1;
                        continue;
                    }
                }
                own_spawns[f.index()].insert(*l);
            }
        }
    }
    let settle_spawns = settle_spawns(m, &locus_by_name, own_spawns.iter().flatten().copied().collect());
    let mut hidden: Vec<Option<String>> = hidden_defaults;
    for h in &m.holes {
        let EntityRef::Function(f) = h.at else { continue };
        if !h.hides.intersects(RelationSet::CALLS.union(RelationSet::PUBLISHES)) {
            continue;
        }
        if hidden[f.index()].is_none() {
            hidden[f.index()] = Some(format!("`{}`: {}", e.functions[f.index()].display, h.reason));
        }
    }

    // Each function's reach, a strongly connected component at a time,
    // callees first: the members of a component reach one another, so
    // they share one reach, and a component with a cycle repeats what it
    // sends without bound.
    let comps = components(&sites);
    let mut comp_of = vec![0usize; nf];
    for (ci, c) in comps.iter().enumerate() {
        for &f in &c.members {
            comp_of[f] = ci;
        }
    }
    let mut reach: Vec<Reach> = vec![Reach::default(); comps.len()];
    for (ci, c) in comps.iter().enumerate() {
        let mut out = Reach::default();
        for &f in &c.members {
            for (s, p) in &own_sites[f] {
                let site = out.sites.entry(*s).or_insert(*p);
                *site = (*site).min(*p);
            }
            for (s, n) in &own_sends[f] {
                let n = if c.cyclic { None } else { *n };
                let slot = out.sends.entry(*s).or_insert(Some(0));
                *slot = add(*slot, n);
            }
            out.spawns.extend(own_spawns[f].iter().copied());
            if let Some(w) = writes.get(&FunctionId(f as u32)) {
                out.writes.entry(locus_of.get(&FunctionId(f as u32)).copied()).or_default().extend(w.iter().cloned());
            }
            if out.unknown.is_none() {
                out.unknown = hidden[f].clone();
            }
            for alts in sites[f].values() {
                let mut site_sends: BTreeMap<SubjectId, Count> = BTreeMap::new();
                for (callee, rep) in alts {
                    let cc = comp_of[callee.index()];
                    if cc == ci {
                        // Inside the component: its sends are the
                        // component's own, already counted.
                        continue;
                    }
                    let sub = &reach[cc];
                    for (s, p) in &sub.sites {
                        let site = out.sites.entry(*s).or_insert(*p);
                        *site = (*site).min(*p);
                    }
                    for (s, n) in &sub.sends {
                        let n = mul(*n, if c.cyclic { None } else { *rep });
                        let slot = site_sends.entry(*s).or_insert(Some(0));
                        *slot = max(*slot, n);
                    }
                    out.spawns.extend(sub.spawns.iter().copied());
                    for (l, w) in &sub.writes {
                        out.writes.entry(*l).or_default().extend(w.iter().cloned());
                    }
                    if out.unknown.is_none() {
                        out.unknown = sub.unknown.clone();
                    }
                }
                for (s, n) in site_sends {
                    let slot = out.sends.entry(s).or_insert(Some(0));
                    *slot = add(*slot, n);
                }
            }
        }
        reach[ci] = out;
    }

    // The definite sends of a function's own body, by subject.
    let mut definite_by_fn: BTreeMap<FunctionId, BTreeMap<SubjectId, u32>> = BTreeMap::new();
    for p in &r.publishes {
        if definite.contains(&(p.function, p.provenance)) && !p.in_loop {
            *definite_by_fn.entry(p.function).or_default().entry(p.subject).or_insert(0) += 1;
        }
    }

    let row = |locus: Option<LocusDeclId>, trigger: Trigger, functions: Vec<FunctionId>, may: &[FunctionId], provenance: ProvenanceId| -> Transition {
        let mut sends: BTreeMap<SubjectId, Count> = BTreeMap::new();
        let mut sites: BTreeMap<SubjectId, ProvenanceId> = BTreeMap::new();
        let mut spawns: BTreeSet<LocusDeclId> = BTreeSet::new();
        let mut written: BTreeSet<String> = BTreeSet::new();
        let mut unknown: Option<String> = None;
        let mut lo: BTreeMap<SubjectId, u32> = BTreeMap::new();
        for f in &functions {
            let x = reach[comp_of[f.index()]].clone();
            for (s, p) in &x.sites {
                let site = sites.entry(*s).or_insert(*p);
                *site = (*site).min(*p);
            }
            for (s, c) in x.sends {
                let slot = sends.entry(s).or_insert(Some(0));
                *slot = add(*slot, c);
            }
            spawns.extend(x.spawns);
            if let Some(w) = x.writes.get(&locus) {
                written.extend(w.iter().cloned());
            }
            if unknown.is_none() {
                unknown = x.unknown;
            }
            for (s, n) in definite_by_fn.get(f).into_iter().flatten() {
                *lo.entry(*s).or_insert(0) += n;
            }
        }
        // What may run (a default's call): toward `hi` only, any number
        // of times.
        for f in may {
            let x = reach[comp_of[f.index()]].clone();
            for (s, p) in &x.sites {
                let site = sites.entry(*s).or_insert(*p);
                *site = (*site).min(*p);
            }
            for (s, c) in x.sends {
                let slot = sends.entry(s).or_insert(Some(0));
                *slot = add(*slot, if c == Some(0) { c } else { None });
            }
            spawns.extend(x.spawns);
            if let Some(w) = x.writes.get(&locus) {
                written.extend(w.iter().cloned());
            }
            if unknown.is_none() {
                unknown = x.unknown;
            }
        }
        let mut functions = functions;
        for f in may {
            if !functions.contains(f) {
                functions.push(*f);
            }
        }
        let outputs = sends
            .into_iter()
            .map(|(subject, hi)| {
                // A count past the field's range is no bound the row can
                // state: unbounded, never rounded down.
                let hi = hi.and_then(|h| u32::try_from(h).ok());
                let lo = lo.get(&subject).copied().unwrap_or(0).min(hi.unwrap_or(u32::MAX));
                TransitionOutput { subject, lo, hi, site: sites.get(&subject).copied().unwrap_or(provenance) }
            })
            .filter(|o| o.hi != Some(0))
            .collect();
        Transition {
            locus,
            trigger,
            functions,
            outputs,
            spawns: spawns.into_iter().collect(),
            writes: written.into_iter().collect(),
            unknown,
            provenance,
        }
    };

    let mut out: Vec<Transition> = Vec::new();
    // `fn main`.
    for (i, f) in e.functions.iter().enumerate() {
        if f.kind == FunctionKind::Free && f.name == "main" {
            let fid = FunctionId(i as u32);
            let p = fn_prov(m, fid);
            out.push(row(None, Trigger::Main, vec![fid], &[], p));
        }
    }
    // Ingress: a bound topic's subject may arrive from outside.
    let mut ingress: BTreeMap<SubjectId, ProvenanceId> = BTreeMap::new();
    for b in &r.binds {
        let t = &e.topics[b.topic.index()];
        ingress.entry(t.subject).or_insert(b.provenance);
    }
    for (s, p) in ingress {
        out.push(Transition {
            locus: None,
            trigger: Trigger::Ingress { subject: s },
            functions: Vec::new(),
            outputs: vec![TransitionOutput { subject: s, lo: 1, hi: Some(1), site: p }],
            spawns: Vec::new(),
            writes: Vec::new(),
            unknown: None,
            provenance: p,
        });
    }
    // Per locus: its lifecycle, its deliveries, its failure handlers and
    // its served rows.
    for (li, l) in e.loci.iter().enumerate() {
        let lid = LocusDeclId(li as u32);
        let members: Vec<FunctionId> = r.member_of.iter().filter(|x| x.locus == lid).map(|x| x.function).collect();
        let hook = |name: &str| members.iter().copied().find(|f| e.functions[f.index()].kind == FunctionKind::Hook && phase_name(*f) == Some(name));
        // The defaults' calls run while the params settle, before a later
        // field exists; the `birth` hook runs once they are all built.
        let built = settle_spawns.get(&lid);
        if birth_runs.contains_key(&lid) || built.is_some() {
            let (defaults, why) = birth_runs.get(&lid).cloned().unwrap_or_default();
            let mut settle = row(Some(lid), Trigger::Settle, Vec::new(), &defaults, l.provenance);
            if settle.unknown.is_none() {
                settle.unknown = why;
            }
            if let Some(b) = built {
                settle.spawns.extend(b.iter().copied());
                settle.spawns.sort();
                settle.spawns.dedup();
            }
            out.push(settle);
        }
        let birth: Vec<FunctionId> = hook("birth").into_iter().collect();
        out.push(row(Some(lid), Trigger::Birth, birth, &[], l.provenance));
        if let Some(f) = hook("run") {
            out.push(row(Some(lid), Trigger::Run, vec![f], &[], fn_prov(m, f)));
        }
        let teardown: Vec<FunctionId> = ["drain", "dissolve"].iter().filter_map(|n| hook(n)).collect();
        if !teardown.is_empty() {
            let p = fn_prov(m, teardown[0]);
            out.push(row(Some(lid), Trigger::Teardown, teardown, &[], p));
        }
        for name in ["accept", "release"] {
            if let Some(f) = hook(name) {
                out.push(row(Some(lid), Trigger::Hook { phase: name.to_string() }, vec![f], &[], fn_prov(m, f)));
            }
        }
        for s in r.subscribes.iter().filter(|s| locus_of.get(&s.handler) == Some(&lid)) {
            out.push(row(
                Some(lid),
                Trigger::Deliver { subject: s.subject, handler: s.handler, site: s.site },
                vec![s.handler],
                &[],
                s.provenance,
            ));
        }
        for f in members.iter().copied().filter(|f| e.functions[f.index()].kind == FunctionKind::FailureHandler) {
            out.push(row(Some(lid), Trigger::Failure { handler: f }, vec![f], &[], fn_prov(m, f)));
        }
        let mut served: BTreeSet<FunctionId> = BTreeSet::new();
        for sr in &e.surface_rows {
            if let Some(h) = sr.handler {
                if locus_of.get(&h) == Some(&lid) && served.insert(h) {
                    out.push(row(Some(lid), Trigger::Serve { handler: h }, vec![h], &[], fn_prov(m, h)));
                }
            }
        }
    }
    out.sort_by(|a, b| (a.locus, &a.trigger).cmp(&(b.locus, &b.trigger)));
    out.dedup_by(|a, b| a.locus == b.locus && a.trigger == b.trigger);
    out
}

/// A function's declaration provenance: its `declared_in` row's (the
/// declaration in its seed's file), else its locus's declaration.
fn fn_prov(m: &ApplicationModel, f: FunctionId) -> ProvenanceId {
    let r = &m.relations;
    r.declared_in
        .iter()
        .find(|d| d.entity == EntityRef::Function(f))
        .map(|d| d.provenance)
        .or_else(|| {
            let l = r.member_of.iter().find(|x| x.function == f)?.locus;
            Some(m.entities.loci[l.index()].provenance)
        })
        .unwrap_or(ProvenanceId(0))
}

/// A strongly connected component of the call graph: its members, and
/// whether it holds a cycle (more than one function, or one calling
/// itself).
struct Component {
    members: Vec<usize>,
    cyclic: bool,
}

/// The call graph's components, callees before callers (Tarjan's order).
fn components(sites: &[BTreeMap<u32, Vec<(FunctionId, Count)>>]) -> Vec<Component> {
    let succ: Vec<Vec<usize>> = sites
        .iter()
        .map(|m| {
            let mut v: Vec<usize> = m.values().flatten().map(|(f, _)| f.index()).collect();
            v.sort_unstable();
            v.dedup();
            v
        })
        .collect();
    strongly_connected_components(&succ)
        .into_iter()
        .map(|mut members| {
            members.sort_unstable();
            Component {
                cyclic: members.len() > 1 || succ[members[0]].contains(&members[0]),
                members,
            }
        })
        .collect()
}

/// Iterative Tarjan traversal over a dense adjacency list. Each component
/// follows its dependencies. Successors must be valid indices into `succ`.
pub fn strongly_connected_components(succ: &[Vec<usize>]) -> Vec<Vec<usize>> {
    let n = succ.len();
    let mut index = vec![usize::MAX; n];
    let mut low = vec![0usize; n];
    let mut on_stack = vec![false; n];
    let mut stack: Vec<usize> = Vec::new();
    let mut out = Vec::new();
    let mut next = 0usize;
    for root in 0..n {
        if index[root] != usize::MAX {
            continue;
        }
        let mut work: Vec<(usize, usize)> = vec![(root, 0)];
        index[root] = next;
        low[root] = next;
        next += 1;
        stack.push(root);
        on_stack[root] = true;
        while let Some(top) = work.last_mut() {
            let (v, i) = (top.0, top.1);
            if i < succ[v].len() {
                top.1 += 1;
                let w = succ[v][i];
                if index[w] == usize::MAX {
                    index[w] = next;
                    low[w] = next;
                    next += 1;
                    stack.push(w);
                    on_stack[w] = true;
                    work.push((w, 0));
                } else if on_stack[w] {
                    low[v] = low[v].min(index[w]);
                }
            } else {
                work.pop();
                if let Some(&(p, _)) = work.last() {
                    low[p] = low[p].min(low[v]);
                }
                if low[v] == index[v] {
                    let mut members = Vec::new();
                    loop {
                        let w = stack.pop().expect("tarjan stack");
                        on_stack[w] = false;
                        members.push(w);
                        if w == v {
                            break;
                        }
                    }
                    out.push(members);
                }
            }
        }
    }
    out
}

/// The loci a locus's params' defaults build that the static tower does
/// not hold (F.69, LN4): a locus literal in a default — one an omitted
/// argument evaluates, one passed to a helper — is a spawn of the locus's
/// settle row, unless the tower holds an instance for it. Per (locus,
/// param, built locus), the literals the locus's code holds are counted
/// against the tower's instances of that locus at the param's slot and
/// below it through the fields those literals set (`Reader { inner:
/// Pinger { } }` is `App.reader.inner`), the fewest over the locus's
/// instances. A locus something builds outside the tower (`built`: a
/// function's literal, or another settle's spawn) holds no slot — an
/// instance built so has no tower children, whatever instances the tower
/// holds — and neither does a locus the tower holds no instance of, so
/// every literal of its defaults is a spawn. To a fixpoint: a spawn's own
/// defaults are built outside the tower too.
fn settle_spawns(
    m: &ApplicationModel,
    locus_by_name: &BTreeMap<&str, LocusDeclId>,
    mut built: BTreeSet<LocusDeclId>,
) -> BTreeMap<LocusDeclId, BTreeSet<LocusDeclId>> {
    let e = &m.entities;
    let r = &m.relations;
    // (locus, param) -> literals of each locus, and the fields they set.
    let mut lits: BTreeMap<(LocusDeclId, Option<&str>), (BTreeMap<LocusDeclId, usize>, BTreeSet<&str>)> = BTreeMap::new();
    for b in &r.builds {
        let EntityRef::LocusDecl(l) = b.owner else { continue };
        if b.how != BuildKind::Literal {
            continue;
        }
        let BuiltType::Known { name, .. } = &b.ty else { continue };
        let Some(t) = locus_by_name.get(name.as_str()) else { continue };
        let slot = lits.entry((l, b.default_of.as_deref())).or_default();
        *slot.0.entry(*t).or_insert(0) += 1;
        slot.1.extend(b.fields.iter().map(String::as_str));
    }
    let segment = |s: &str| -> String { s.split('[').next().unwrap_or(s).to_string() };
    let mut out: BTreeMap<LocusDeclId, BTreeSet<LocusDeclId>> = BTreeMap::new();
    loop {
    let before = built.len();
    for ((l, param), (counts, fields)) in &lits {
        let insts: Vec<&str> = e.locus_instances.iter().filter(|i| i.decl == *l).map(|i| i.path.as_str()).collect();
        for (t, n) in counts {
            let held = match param {
                _ if built.contains(l) => 0,
                None => 0,
                Some(p) => insts
                    .iter()
                    .map(|base| {
                        e.locus_instances
                            .iter()
                            .filter(|j| j.decl == *t)
                            .filter(|j| {
                                let Some(rest) = j.path.strip_prefix(base).and_then(|x| x.strip_prefix('.')) else { return false };
                                let mut segs = rest.split('.');
                                segs.next().map(segment).as_deref() == Some(*p) && segs.all(|s| fields.contains(segment(s).as_str()))
                            })
                            .count()
                    })
                    .min()
                    .unwrap_or(0),
            };
            if *n > held {
                out.entry(*l).or_default().insert(*t);
                built.insert(*t);
            }
        }
    }
    if built.len() == before {
        break;
    }
    }
    out
}
