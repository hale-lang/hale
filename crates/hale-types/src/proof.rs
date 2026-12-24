//! Proof obligations over the checked application. The source producer
//! projects bodies once. Selection and proof consumers use model rows only.
pub mod algebra;
pub mod bits;
pub mod bounds;
pub mod closure;
mod command;
mod decide;
pub mod deduction;
pub mod diagnostic;
mod execute;
pub mod formula;
pub mod index;
pub mod proposition;
mod history;
pub mod interval;
pub(crate) mod lifecycle;
pub(crate) mod meaning;
pub mod method;
mod progress;
mod quantity;
pub(crate) mod subject;
mod saturate;
mod state;
pub mod projection;
pub mod structural;
mod sweep;
mod text;
use crate::{
    judgment::{domain_is_judgable, span_of, Judged},
    verdict::Verdict,
};
use hale_model::{
    proof::{Affine, Body, Compare, Condition, Facts, Goal, Predicate, Term},
    ApplicationModel, ClaimIr, ClaimIrTable, EntityRef, FunctionKind, GroupId,
};
use hale_syntax::{
    ast::{
        ClaimDecl, ClaimForm, ClaimSet, Expr, FnDecl, LocusDecl, LocusMember, PrimType, Program,
        Stmt,
        TopDecl, TypeExpr,
    },
    Diag,
};

pub(crate) fn derive(
    programs: &[&Program],
    renames: &[(Vec<String>, String)],
    publication_spans: &[(hale_model::ProvenanceId, hale_syntax::Span)],
    typed: &crate::typed_bodies::TypedBodies,
    publishes: &[hale_model::Publish],
    function: impl Fn(hale_syntax::ast::NodeId) -> Option<hale_model::FunctionId>,
    project_meanings: impl FnOnce() -> hale_model::proof::meaning::Meanings,
) -> Facts {
    // Keep the projection lazy for programs with no term or entry claims.
    // A syscall exclusion can be the only law attached to an entry.
    let mut terms = false;
    let mut routing = false;
    let mut select = |rows: &[ClaimDecl]| {
        for c in rows {
            match &c.form {
                ClaimForm::RequireNoSilentLossTopic { .. }
                | ClaimForm::RequireNoSilentLossGroup { .. } => routing = true,
                ClaimForm::Proof { proposition: None, .. } => terms = true,
                ClaimForm::ForbidReaches {
                    dst: ClaimSet::Effects { name, .. },
                    ..
                } if name == "syscall" => terms = true,
                _ => {}
            }
        }
    };
    for item in programs.iter().flat_map(|p| &p.items) {
        match item {
            TopDecl::Constitution(c) => select(&c.entries),
            TopDecl::Claims(c) => select(&c.entries),
            TopDecl::Locus(l) => {
                for member in &l.members {
                    if let LocusMember::Claims(c) = member {
                        select(&c.entries);
                    }
                }
            }
            _ => {}
        }
    }
    let senders = !publishes.is_empty() && (terms || routing);
    let mut facts = Facts::default();
    if terms || senders || programs.iter().flat_map(|p| &p.items).any(|d| {
        matches!(d, TopDecl::Fn(f) if f.export)
            || matches!(d, TopDecl::Type(t) if matches!(t.body, hale_syntax::ast::TypeDeclBody::Scalar(_)))
    }) {
        facts.meanings = project_meanings();
    }
    for item in programs.iter().flat_map(|p| &p.items) {
        if let TopDecl::Fn(f) = item {
            if let Some(chain) = text::project(f) {
                facts.text.insert(f.name.name.clone(), chain);
            }
        }
    }
    let mut evaluator = execute::Evaluator::new(
        programs
            .iter()
            .flat_map(|p| &p.items)
            .filter_map(|i| match i {
                TopDecl::Fn(f) if terms || !facts.text.is_empty() => {
                    Some((f.name.name.as_str(), f))
                }
                _ => None,
            })
            .collect(),
    ).with_imports(renames, typed);
    // A routing-only claim needs payload sources without enabling any
    // structural, arithmetic or state proof search.
    let sites = if terms || senders {
        state::Sites::collect(programs, renames)
    } else {
        state::Sites::default()
    };
    if terms {
        facts.structural = structural::project(programs, &sites, typed);
        for (id, span) in publication_spans {
            if let Some(fields) = sites.sent_fields(*span) {
                facts.published.insert(*id, fields);
            }
        }
    }
    for item in programs.iter().flat_map(|p| &p.items) {
        match item {
            TopDecl::Fn(f) if terms || f.export => {
                if terms {
                    if let Ok(condition) = evaluator.predicate(f) {
                        facts
                            .predicates
                            .insert(f.name.name.clone(), (f.params.len(), condition));
                    }
                }
                let mut buffer_issue = None;
                if terms && f.params.iter().any(|p| matches!(p.ty, TypeExpr::Array { .. })) {
                    evaluator.issue = None;
                    if let Some(device) = evaluator.device(f, typed) {
                        facts.devices.insert(f.name.name.clone(), device);
                    }
                    facts.buffers.insert(f.name.name.clone(), evaluator.buffer(f, typed));
                    buffer_issue = evaluator.issue.take();
                    if facts.buffers[&f.name.name].is_err() {
                        if let Some(steps) = evaluator.array_steps(f, typed) {
                            facts.sequences.insert(f.name.name.clone(), steps);
                        }
                    }
                }
                let inputs: Vec<_> = f.params.iter().map(|p| p.name.name.clone()).collect();
                let term = evaluator.function(f);
                let projection_issue = buffer_issue.or_else(|| evaluator.issue.take());
                let straight_line = term.is_ok() && straight_line(f);
                let scratch = evaluator.scratch;
                if terms && term.is_ok() && !scratch {
                    if let Some(code) = evaluator.routine(f, typed) {
                        facts.routines.insert(f.name.name.clone(), code);
                    }
                }
                let ranked_value = if terms && term.is_err() && !scratch {
                    evaluator.ranked_value(f)
                } else {
                    None
                };
                facts.functions.insert(
                    f.name.name.clone(),
                    Body {
                        projection_issue,
                        ranking: if terms && term.is_err() {
                            progress::ranking(f)
                        } else {
                            None
                        },
                        dependencies: if terms {
                            progress::dependencies(f, typed, &evaluator.functions)
                        } else {
                            None
                        },
                        inputs,
                        export: f.export,
                        straight_line,
                        scratch,
                        ranked_value,
                        term,
                    },
                );
            }
            TopDecl::Locus(l) if terms || senders => {
                if l.generics.is_empty() && senders {
                    for member in &l.members {
                        if let LocusMember::Fn(f) = member {
                            if let Some(id) = function(f.id) {
                                history::keyed::send::project(f, id, &mut facts, &sites, publishes, publication_spans);
                            }
                        }
                    }
                }
                if !terms { continue; }
                if let Some((name, rule)) = history::keyed::project(l, &sites, typed, publication_spans, &facts.meanings) {
                    facts.keyed_ledgers.insert(name, rule);
                }
                if let Some((name, rule)) = history::ledger(l, &sites) {
                    facts.ledgers.insert(name, rule);
                }
                facts
                    .states
                    .insert(l.name.name.clone(), sites.project(l, &mut evaluator, Some(typed)));
                for member in &l.members {
                    let LocusMember::Params(block) = member else {
                        continue;
                    };
                    for p in &block.params {
                        let Some(TypeExpr::Primitive(ty, _)) = &p.ty else {
                            continue;
                        };
                        let width = match ty {
                            PrimType::U8 => 8,
                            PrimType::U16 => 16,
                            PrimType::U32 => 32,
                            PrimType::U64 => 64,
                            _ => continue,
                        };
                        facts
                            .unsigned
                            .insert((l.name.name.clone(), p.name.name.clone()), width);
                    }
                }
                facts.layouts.insert(l.name.name.clone(), layout(l));
            }
            _ => {}
        }
    }
    if terms {
        for item in programs.iter().flat_map(|p| &p.items) {
            let TopDecl::Fn(f) = item else {
                continue;
            };
            if f.params.iter().any(|p| matches!(p.ty, TypeExpr::Array { .. })) {
                if let Some(pipe) = evaluator.pipeline(f, &facts.devices, &facts.buffers, typed) {
                    facts.pipelines.insert(f.name.name.clone(), pipe);
                }
            }
        }
    }
    if terms && !facts.meanings.scalars.is_empty() {
        quantity::project(&mut facts, &mut evaluator);
    }
    if terms || !facts.text.is_empty() {
        facts.command = command::project(programs, &facts, &mut evaluator);
        facts.sampled_output = sweep::project(programs, &mut evaluator, typed);
    }
    facts
}

/// A locus's params in physical order, each with its size in bytes
/// where it is a scalar.
pub(crate) fn layout(l: &LocusDecl) -> Vec<(String, Option<u32>)> {
    let mut layout = vec![];
    for member in &l.members {
        let LocusMember::Params(block) = member else {
            continue;
        };
        for p in &block.params {
            let size = match &p.ty {
                Some(TypeExpr::Primitive(PrimType::Bool, _)) => Some(1),
                Some(TypeExpr::Primitive(PrimType::Float, _)) => Some(8),
                Some(TypeExpr::Primitive(t, _)) => t.machine_int().map(|(n, _)| n / 8),
                _ => None,
            };
            layout.push((p.name.name.clone(), size));
        }
    }
    let names = layout.iter().map(|(n, _)| n.clone()).collect::<Vec<_>>();
    let order = crate::locus_layout::physical_order(l, &names);
    order.into_iter().map(|i| layout[i].clone()).collect()
}

/// Match the private source load to the linked field operation even
/// when the declaration is the only mention of the field.
pub fn read_symbol(locus: &str, field: &str) -> String {
    format!("__hale_read_{}_{}_{}", locus.len(), locus, field)
}

/// Preserve only private definitions that a linked proof can select.
/// Use canonical resolved symbols, including imported definitions.
pub fn entry_roots(model: &ApplicationModel, table: &ClaimIrTable) -> Vec<String> {
    use hale_model::SetIr;
    let mut groups = std::collections::BTreeSet::new();
    let mut readers = std::collections::BTreeSet::new();
    let mut text_groups = std::collections::BTreeSet::new();
    for row in &table.rows {
        if let ClaimIr::ForbidReaches {
            src: SetIr::Group(g),
            via_calls: true,
            via_bus: true,
            during: None,
            avoiding: None,
            ..
        } = &row.law
        {
            text_groups.extend(g.group);
        }
        if let ClaimIr::Proof(q) = &row.law {
            if let Predicate::Invariant(field, _) = &q.predicate {
                for g in &q.groups {
                    if let Some(id) = g.group {
                        readers.insert((id, field));
                    }
                }
            }
        }
        match &row.law {
            ClaimIr::Proof(q) => groups.extend(q.groups.iter().filter_map(|g| g.group)),
            ClaimIr::ForbidReaches {
                src: SetIr::Group(g),
                dst: SetIr::EffectCarriers(d),
                ..
            } if d.name == "syscall" => groups.extend(g.group),
            _ => {}
        }
    }
    let mut roots = std::collections::BTreeSet::new();
    for m in &model.relations.group_members {
        if text_groups.contains(&m.group) {
            if let EntityRef::Function(id) = m.member {
                let f = &model.entities.functions[id.index()];
                if f.kind == FunctionKind::Free
                    && model.analyses.proof_bodies.text.contains_key(&f.name)
                {
                    roots.insert(f.name.clone());
                }
            }
        }
        if !groups.contains(&m.group) {
            continue;
        }
        let EntityRef::Function(id) = m.member else {
            if let EntityRef::LocusDecl(id) = m.member {
                let name = &model.entities.loci[id.index()].name;
                for (g, field) in &readers {
                    if *g == m.group
                        && model
                            .analyses
                            .proof_bodies
                            .unsigned
                            .contains_key(&(name.clone(), (*field).clone()))
                    {
                        roots.insert(read_symbol(name, field));
                    }
                }
                if let Some(Ok(state)) = model.analyses.proof_bodies.states.get(name) {
                    roots.extend(state.updates.iter().map(|w| format!("{name}.{}", w.method)));
                    // A child's methods change the parent's state too, so
                    // a linked proof of the parent needs their bodies.
                    for (_, child) in &state.children {
                        if let Some(Ok(inner)) = model.analyses.proof_bodies.states.get(child) {
                            roots.extend(
                                inner.updates.iter().map(|w| format!("{child}.{}", w.method)),
                            );
                        }
                    }
                }
            }
            continue;
        };
        let f = &model.entities.functions[id.index()];
        if f.kind == FunctionKind::Free
            && f.name != "main"
            && model
                .analyses
                .proof_bodies
                .functions
                .get(&f.name)
                .is_some_and(|b| !b.export && (b.has_projection() || model.analyses.proof_bodies.ordered(&f.name)))
        {
            roots.insert(f.name.clone());
        }
    }
    // A method with a model step is held to it on its linked body,
    // whether or not a claim names its locus.
    let facts = &model.analyses.proof_bodies;
    let stepped = facts
        .methods
        .iter()
        .filter(|(_, step)| step.is_ok())
        .map(|(id, _)| id)
        .chain(
            // A caller the model composes a step for is held to it too.
            facts
                .adapters
                .iter()
                .filter(|(_, step)| step.is_ok())
                .map(|(id, _)| id),
        );
    for id in stepped {
        roots.insert(model.entities.functions[id.index()].name.replace("::", "."));
    }
    roots.extend(inline_callers(model, &roots));
    roots.into_iter().collect()
}

/// A retained callee is not evidence about its copies. Also select the
/// enclosing word functions and check their complete optimized bodies.
pub fn inline_callers(
    model: &ApplicationModel,
    roots: &std::collections::BTreeSet<String>,
) -> Vec<String> {
    let mut incoming = std::collections::BTreeMap::<&str, Vec<&str>>::new();
    for call in &model.relations.calls {
        let f = &model.entities.functions[call.from.index()];
        let dep = &model.entities.functions[call.to.index()];
        if f.kind == FunctionKind::Free
            && f.name != "main"
            && dep.kind == FunctionKind::Free
            && model
                .analyses
                .proof_bodies
                .functions
                .get(&dep.name)
                .is_some_and(|b| !b.export)
            && model
                .analyses
                .proof_bodies
                .functions
                .get(&f.name)
                .is_some_and(|b| !b.export && (b.term.is_ok() || b.ranked_value.is_some()))
        {
            incoming.entry(&dep.name).or_default().push(&f.name);
        }
    }
    let mut seen = roots.clone();
    let mut queue: Vec<&str> = roots.iter().map(String::as_str).collect();
    let mut callers = vec![];
    while let Some(next) = queue.pop() {
        for &caller in incoming.get(next).into_iter().flatten() {
            if seen.insert(caller.to_owned()) {
                callers.push(caller.to_owned());
                queue.push(caller);
            }
        }
    }
    callers
}

fn signature(f: &FnDecl) -> Result<(), &'static str> {
    let int = |t: &TypeExpr| matches!(t, TypeExpr::Primitive(PrimType::Int, _));
    if f.ffi.is_some()
        || f.fallible.is_some()
        || !f.generics.is_empty()
        || !f.ret.as_ref().is_some_and(int)
        || f.params.iter().any(|p| !int(&p.ty) || p.default.is_some())
    {
        return Err("needs a concrete, non-fallible Int signature without default arguments");
    }
    Ok(())
}

// The value evaluator may inline calls or discard unused bindings.
// Only charge its tree as source work when it represents the entire
// execution. A source branch must not disappear from a timing proof.
fn straight_line(f: &FnDecl) -> bool {
    fn expression(x: &Expr) -> bool {
        match x {
            Expr::Literal(..) | Expr::Ident(_) => true,
            Expr::Unary { operand, .. } => expression(operand),
            Expr::Binary { left, right, .. } => expression(left) && expression(right),
            _ => false,
        }
    }
    match (&f.body.stmts[..], &f.body.tail) {
        ([Stmt::Return(Some(x), _)], None) => expression(x),
        ([], Some(x)) => expression(x),
        _ => false,
    }
}

fn scale(mut a: Affine, k: i64) -> Affine {
    a.constant = a.constant.wrapping_mul(k);
    for c in &mut a.coefficients {
        *c = c.wrapping_mul(k);
    }
    a
}

fn affine(term: &Term, n: usize) -> Result<Affine, Refusal> {
    let literal = |constant| Affine {
        constant,
        coefficients: vec![0; n],
    };
    match term {
        Term::BitAnd(..) | Term::BitOr(..) | Term::BitXor(..) | Term::Shl(..) | Term::Shr(..) | Term::BitNot(..) => Err(Missing("bit operation outside affine arithmetic".into())),
        Term::If(..) | Term::Repeat(..) => Err(Missing("needs branch analysis".into())),
        Term::Lit(k) => Ok(literal(*k)),
        Term::Arg(i) => {
            let mut a = literal(0);
            a.coefficients[*i] = 1;
            Ok(a)
        }
        Term::Neg(x) => Ok(scale(affine(x, n)?, -1)),
        Term::Add(x, y) | Term::Sub(x, y) => {
            let mut a = affine(x, n)?;
            let b = scale(
                affine(y, n)?,
                if matches!(term, Term::Sub(..)) { -1 } else { 1 },
            );
            a.constant = a.constant.wrapping_add(b.constant);
            for (x, y) in a.coefficients.iter_mut().zip(b.coefficients) {
                *x = x.wrapping_add(y);
            }
            Ok(a)
        }
        Term::Mul(x, y) => {
            let (a, b) = (affine(x, n)?, affine(y, n)?);
            if a.coefficients.iter().all(|c| *c == 0) {
                Ok(scale(b, a.constant))
            } else if b.coefficients.iter().all(|c| *c == 0) {
                Ok(scale(a, b.constant))
            } else {
                Err(Missing("needs a proof for non-affine arithmetic".into()))
            }
        }
    }
}

/// Different proof engines use the same request and result boundary.
/// A machine profile belongs to the checker, never to the source law.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Engine {
    Value,
    State,
    History,
    Product,
    Progress,
    Timing,
}

impl Engine {
    pub fn for_predicate(p: &Predicate) -> Self {
        use Predicate::*;
        match p {
            Ensures(..) | Contract(_) | IllFormed(_) => Self::Value,
            State(_) | Preserves(_) => Self::State,
            Invariant(..) => Self::State,
            ExactlyOnce(_) | SessionOnce(_) | Linearizable(_) => Self::History,
            Equivalent | Noninterference(_) | Refines(_) => Self::Product,
            Terminates | DeadlockFree => Self::Progress,
            Budget { .. } | StepBound(_) | Deadline(_) | ConstantTime(_) => Self::Timing,
            Theorem(_) | Index(_) | InvalidIndex(_) => Self::Value,
        }
    }
    pub fn name(self) -> &'static str {
        match self {
            Self::Value => "value",
            Self::State => "state",
            Self::History => "history",
            Self::Product => "product",
            Self::Progress => "progress",
            Self::Timing => "timing",
        }
    }
}

#[derive(Debug)]
pub enum Refusal {
    Invalid(String),
    Violated(String),
    Restart { key: i64, reason: String },
    KeyedRestart(String),
    Missing(String),
    Open(Box<hale_syntax::error::ProofDiagnostic>),
}
use Refusal::*;
type Answer = Result<(), Refusal>;

/// Every group member must be covered. A locus cannot silently disappear
/// through an expansion that enumerates only summarized functions.
fn members(m: &ApplicationModel, group: GroupId) -> Result<Vec<EntityRef>, Refusal> {
    if m.relations.group_selectors.iter().any(|r| {
        r.group == group && matches!(r.selector, hale_model::SelectorForm::StdModule { .. })
    }) {
        return Err(Missing("needs stdlib body summaries".into()));
    }
    let xs: Vec<_> = m
        .relations
        .group_members
        .iter()
        .filter(|r| r.group == group)
        .map(|r| r.member)
        .collect();
    if xs.is_empty() {
        return Err(Invalid("requires a nonempty domain".into()));
    }
    Ok(xs)
}

fn free(m: &ApplicationModel, id: EntityRef) -> Result<(&str, &Body), Refusal> {
    let EntityRef::Function(f) = id else {
        return Err(Missing(
            "needs a proof over locus methods and lifecycle hooks".into(),
        ));
    };
    let f = &m.entities.functions[f.index()];
    if f.kind != FunctionKind::Free {
        return Err(Missing("requires free functions".into()));
    }
    let b = m
        .analyses
        .proof_bodies
        .functions
        .get(&f.name)
        .ok_or_else(|| Missing(format!("no checked body for `{}`", f.display)))?;
    Ok((&f.display, b))
}

fn value<'a>(name: &str, b: &'a Body) -> Result<&'a Term, Refusal> {
    b.term
        .as_ref()
        .map_err(|why| diagnostic::projection(name, why, b.projection_issue.as_ref()))
}

fn argument(name: &str, b: &Body, arg: &str) -> Result<usize, Refusal> {
    b.inputs
        .iter()
        .position(|n| n == arg)
        .ok_or_else(|| Invalid(format!("`{name}` has no parameter `{arg}`")))
}

/// A differing constant separates the functions at zero. Otherwise the
/// first differing coefficient separates them at the corresponding unit vector.
fn equal(name: &str, a: &Affine, b: &Affine) -> Answer {
    if a == b {
        return Ok(());
    }
    if a.coefficients.len() != b.coefficients.len() {
        return Err(Invalid("different parameter counts".into()));
    }
    let mut args = vec![0i64; a.coefficients.len()];
    let (mut x, mut y) = (a.constant, b.constant);
    if x == y {
        let i = a
            .coefficients
            .iter()
            .zip(&b.coefficients)
            .position(|(x, y)| x != y)
            .unwrap();
        args[i] = 1;
        x = x.wrapping_add(a.coefficients[i]);
        y = y.wrapping_add(b.coefficients[i]);
    }
    Err(Violated(format!(
        "`{name}` on {args:?} returns {x}, expected {y}"
    )))
}

/// Evidence for one member. Lean replays the original operands, never
/// the normalized result used to decide the verdict here.
#[derive(Debug)]
pub enum Evidence<'a> {
    Algebra(Box<hale_model::proof::algebra::Proof>),
    Measured {
        domain: &'a hale_model::proof::meaning::Scalar,
        goal: Condition<usize>,
        inputs: usize,
    },
    Conversion {
        source: &'a hale_model::proof::meaning::Scalar,
        target: &'a hale_model::proof::meaning::Scalar,
        d: u64,
        reference: hale_model::FunctionId,
        implementations: Vec<hale_model::FunctionId>,
    },
    Index(index::Candidate),
    Structural(Box<structural::Proof<'a>>),
    Buffer {
        source: &'a hale_model::proof::Buffer,
        function: hale_model::FunctionId,
        post: Condition<usize>,
        scalar: Box<Evidence<'a>>,
    },
    /// An array routine has a result for every memory, every scalar and
    /// every address of its arrays, so each access is in bounds.
    Returns {
        function: hale_model::FunctionId,
    },
    Position(Box<index::word::Proof>),
    Projection(Box<projection::Projection<'a>>),
    /// Projected outcome variables follow the entry words and binders.
    Invocation {
        function: hale_model::FunctionId,
        method: &'a hale_model::proof::Method,
        inputs: usize,
        post: Condition<usize>,
    },
    Refinement {
        group: GroupId,
        inputs: usize,
        reference: (hale_model::FunctionId, &'a Term),
        entries: Vec<(
            hale_model::FunctionId,
            &'a Term,
            Option<hale_model::proof::algebra::Proof>,
        )>,
    },
    Linear {
        update: &'a Term,
        spec: &'a Term,
    },
    Universal {
        inputs: usize,
        goal: Condition<usize>,
        interval: Option<Box<interval::Certificate>>,
    },
    Equal {
        inputs: usize,
        actual: &'a Term,
        expected: Term,
    },
    Independent {
        inputs: usize,
        term: &'a Term,
        slot: usize,
    },
    Range {
        width: u8,
        minimum: i64,
    },
    ConstantTrace {
        term: &'a Term,
    },
    Steps {
        term: &'a Term,
        limit: i64,
    },
    Cost {
        term: &'a Term,
        ns: i64,
        step: i64,
        delay: i64,
    },
    Inductive {
        state: &'a hale_model::proof::StateMachine,
        inputs: usize,
        property: Condition<usize>,
        strengthened: bool,
    },
    KeyedSession {
        handler: hale_model::FunctionId,
        key: &'a str,
        rule: &'a hale_model::proof::KeyedLedger,
        requests: Vec<&'a hale_model::Publish>,
        reply: &'a hale_model::Publish,
        worker: &'a hale_model::Subscribe,
        listener: &'a hale_model::Subscribe,
    },
    Session {
        key: i64,
        rule: &'a hale_model::proof::Ledger,
        reply: i64,
    },
    Ranked(&'a hale_model::proof::Ranking),
    NoWaitGraph {
        graph: Vec<Vec<usize>>,
    },
    StraightLine {
        term: &'a Term,
        no_wait: bool,
    },
}

pub fn evaluate<'a>(
    table: &ClaimIrTable,
    m: &'a ApplicationModel,
    q: &Goal,
) -> Result<Vec<Evidence<'a>>, Refusal> {
    evaluate_with_search(false, table, m, q)
}

/// Search is an input to a judgment, never to executable lowering.
pub fn evaluate_with_search<'a>(
    search: bool,
    table: &ClaimIrTable,
    m: &'a ApplicationModel,
    q: &Goal,
) -> Result<Vec<Evidence<'a>>, Refusal> {
    Evaluation::new(search, table, m).evaluate(q)
}

/// A judgment or replay owns one immutable law selection. The structural
/// worklist is lazy, so even an opted-in check pays for it only after
/// direct and independent rewriting have left an open equation.
pub struct Evaluation<'a, 't> {
    search: bool,
    table: &'t ClaimIrTable,
    model: &'a ApplicationModel,
    reuse: structural::Reuse<'a>,
}

impl<'a, 't> Evaluation<'a, 't> {
    pub fn new(search: bool, table: &'t ClaimIrTable, model: &'a ApplicationModel) -> Self {
        Self { search, table, model, reuse: structural::Reuse::default() }
    }

    pub fn evaluate(&self, q: &Goal) -> Result<Vec<Evidence<'a>>, Refusal> {
        evaluate_row(self, q)
    }
}

fn evaluate_row<'a>(batch: &Evaluation<'a, '_>, q: &Goal) -> Result<Vec<Evidence<'a>>, Refusal> {
    let (search, table, m) = (batch.search, batch.table, batch.model);
    let mut evidence = Vec::new();
    use Predicate::*;
    if q.predicate.arity() != (q.groups.len(), q.topics.len()) {
        return Err(Invalid("wrong proof arity".into()));
    }
    if let InvalidIndex(reason) = &q.predicate {
        return Err(Invalid(reason.clone()));
    }
    if let Index(s) = &q.predicate {
        return proposition::evaluate(s, search).map(|proof| vec![Evidence::Index(proof)]);
    }
    let groups = q
        .groups
        .iter()
        .map(|g| {
            let id = g
                .group
                .filter(|_| domain_is_judgable(table, g))
                .ok_or_else(|| Invalid(format!("unknown or invalid group `{}`", g.name.display)))?;
            members(m, id)
        })
        .collect::<Result<Vec<_>, _>>()?;
    if let ExactlyOnce(key) | SessionOnce(key) = &q.predicate {
        let mut ty = None;
        for t in &q.topics {
            let id = t
                .topic
                .ok_or_else(|| Invalid(format!("unknown topic `{}`", t.name.display)))?;
            let k = m.entities.topics[id.index()]
                .key
                .as_ref()
                .filter(|k| &k.field == key)
                .ok_or_else(|| {
                    Invalid(format!("topic `{}` must be keyed_by {key}", t.name.display))
                })?;
            if k.ty == "?" {
                return Err(Missing("unresolved key type".into()));
            }
            if ty.replace(&k.ty).is_some_and(|x| x != &k.ty) {
                return Err(Invalid("correlation keys have different types".into()));
            }
        }
        let domain = ty.and_then(|name| history::keyed::correlation(
            &m.analyses.proof_bodies.meanings, q, key, name,
        ));
        if matches!(q.predicate, SessionOnce(_)) {
            let domain = domain.ok_or_else(|| Missing(
                "session needs an Int correlation key or one shared distinct Int identity".into(),
            ))?;
            return history::session(m, q, key, domain);
        }
        // For a recognized private ledger we can exhibit a
        // restart that loses the marker. Never infer this for an
        // unrecognized store or deployment.
        if let Some(domain) = domain {
            match history::session(m, q, key, domain) {
                Ok(rows) => {
                    if let [Evidence::KeyedSession { .. }] = rows.as_slice() {
                        return Err(KeyedRestart(format!("recovery counterexample for any {key}: deliver, lose acknowledgement, restart with the private ledger cleared, retry. Two replies are published")));
                    }
                    if let [Evidence::Session { key: k, .. }] = rows.as_slice() {
                        return Err(Restart {
                            key: *k,
                            reason: format!("recovery counterexample for {key}={k}: deliver, lose acknowledgement, restart with the private flag cleared, retry. Two replies are published"),
                        });
                    }
                }
                Err(e @ (Violated(_) | Invalid(_))) => return Err(e),
                Err(_) => {}
            }
        }
        return Err(Missing(format!("per-{key} histories need request identity, retry, acknowledgement and recovery evidence")));
    }
    let xs = &groups[0];
    match &q.predicate {
        ExactlyOnce(_) | SessionOnce(_) | InvalidIndex(_) | Index(_) => unreachable!("handled before group selection"),
        IllFormed(why) => return Err(Invalid(why.clone())),
        State(spec) | Preserves(spec) => {
            for x in xs {
                evidence.extend(state::obligations(
                    m,
                    *x,
                    spec,
                    matches!(&q.predicate, Preserves(_)),
                )?);
            }
        }
        Refines(spec) => {
            // The operand is rewritten in the declaring seed. Only a unique
            // free function with that canonical identity can supply its body.
            let mut ids = m.entities.functions.iter().enumerate()
                .filter(|(_, f)| f.kind == FunctionKind::Free && &f.name == spec)
                .map(|(i, _)| hale_model::FunctionId(i as u32));
            let Some(id) = ids.next() else {
                let name = hale_syntax::ast::unbound_group_name(spec).unwrap_or(spec);
                return Err(Missing(format!("no resolved reference function `{name}`")));
            };
            if ids.next().is_some() {
                return Err(Invalid(format!("ambiguous reference function `{spec}`")));
            }
            let (label, reference) = free(m, EntityRef::Function(id))?;
            if let Some(result) = structural::try_refinement(batch, q.groups[0].group.unwrap(), id, xs) {
                return result.map(|e| vec![e]);
            }
            let facts = &m.analyses.proof_bodies;
            if matches!(facts.measured.get(&id).map(|m| &m.operation), Some(hale_model::proof::Measured::Conversion { .. })) {
                return quantity::conversion(facts, id, xs).map(|e| vec![e]);
            }
            let fast_refines = (|| -> Result<Evidence<'a>, Refusal> {
                let expected = value(label, reference)?;
                let inputs = reference.inputs.len();
                let mut entries = Vec::new();
                for member in xs {
                    let (name, arity, actual) = if let Some(step) = subject::get(m, *member) {
                        let (name, body) = step?;
                        (name, body.fields.len() + body.arguments.len(), subject::reply(name, body)?)
                    } else {
                        let (name, b) = free(m, *member)?;
                        (name, b.inputs.len(), value(name, b)?)
                    };
                    let EntityRef::Function(f) = *member else { unreachable!() };
                    if inputs != arity {
                        return Err(Invalid(format!("different parameter counts for `{name}` and `{label}`")));
                    }
                    equivalence(name, inputs, actual, expected.clone())?;
                    if let Some(step) = subject::get(m, *member) {
                        let (_, method) = step?;
                        let post = Condition::Compare(hale_model::proof::Compare::Eq,
                            Term::Arg(inputs + method.fields.len()), expected.clone());
                        evidence.push(Evidence::Invocation { function: f, method, inputs, post });
                    }
                    entries.push((f, actual, None));
                }
                // The group table in the package is in FunctionId order.
                entries.sort_by_key(|(f, ..)| f.index());
                entries.dedup_by_key(|(f, ..)| f.index());
                Ok(Evidence::Refinement {
                    group: q.groups[0].group.expect("resolved before evaluation"),
                    inputs,
                    reference: (id, expected),
                    entries,
                })
            })();
            let comparison = match fast_refines {
                Ok(ev) => ev,
                Err(e)
                    if !search
                        || reference.projection_issue.is_some()
                        || matches!(e, Invalid(_) | Violated(_))
                        || xs.iter().any(|x| subject::get(m, *x).is_some()) =>
                {
                    return Err(e);
                }
                Err(fast_err) => {
                    let mut entries = Vec::with_capacity(xs.len());
                    for member in xs {
                        let (name, b) = free(m, *member)?;
                        if b.inputs.len() != reference.inputs.len() {
                            return Err(Invalid(format!(
                                "different parameter counts for `{name}` and `{label}`"
                            )));
                        }
                        if b.projection_issue.is_some() {
                            return Err(fast_err);
                        }
                        let EntityRef::Function(fid) = *member else {
                            unreachable!()
                        };
                        let mut proof = match algebra_equivalence_proof(
                            m, fid, name, b, id, reference,
                        ) {
                            Ok(p) => p,
                            Err(e) => {
                                return Err(prefer_fast_refusal(
                                    fast_err,
                                    e,
                                    b.term.is_ok() && reference.term.is_ok(),
                                ));
                            }
                        };
                        // `HaleIR.Refines` asserts unconstrained agreement over all `Inputs n`.
                        // When a signature carries enforced `Kind::Range` refinements, verify
                        // unconstrained word equality as well before emitting `HaleIR.checked`.
                        if proof.domains.iter().any(|d| d.range.is_some()) {
                            let mut unconstrained = proof.domains.clone();
                            for d in &mut unconstrained {
                                d.range = None;
                            }
                            let unconstrained_ret = proof.result_domain.clone().map(|mut rd| {
                                rd.range = None;
                                rd
                            });
                            let Ok(unconstrained_proof) = algebra::prove_typed_with_result(
                                &unconstrained,
                                unconstrained_ret,
                                &proof.goal,
                                hale_model::proof::algebra::Limits::default(),
                            ) else {
                                return Err(fast_err);
                            };
                            proof = unconstrained_proof;
                        }
                        let (Some(actual_term), Some(_)) = (
                            refinement_term(m, fid, b),
                            refinement_term(m, id, reference),
                        ) else {
                            return Err(fast_err);
                        };
                        entries.push((fid, actual_term, Some(proof)));
                    }
                    let Some(expected_term) = refinement_term(m, id, reference) else {
                        return Err(fast_err);
                    };
                    entries.sort_by_key(|(f, ..)| f.index());
                    entries.dedup_by_key(|(f, ..)| f.index());
                    Evidence::Refinement {
                        group: q.groups[0].group.expect("resolved before evaluation"),
                        inputs: reference.inputs.len(),
                        reference: (id, expected_term),
                        entries,
                    }
                }
            };
            if let Evidence::Refinement { entries, .. } = &comparison {
                let roots = std::iter::once(id).chain(entries.iter().map(|(f, ..)| *f));
                if let Some(p) = projection::collect(m, roots) {
                    evidence.push(Evidence::Projection(Box::new(p)));
                }
            }
            evidence.push(comparison);
        }
        Equivalent => {
            let ([a], [b]) = (&xs[..], &groups[1][..]) else {
                return Err(Invalid("equivalent requires two singleton groups".into()));
            };
            let (an, ab) = free(m, *a)?;
            let (bn, bb) = free(m, *b)?;
            let inputs = ab.inputs.len();
            if inputs != bb.inputs.len() {
                return Err(Invalid("different parameter counts".into()));
            }
            let fast = match (value(an, ab), value(bn, bb)) {
                (Ok(actual), Ok(expected)) => equivalence(an, inputs, actual, expected.clone()),
                (Err(e), _) | (_, Err(e)) => Err(e),
            };
            match fast {
                Ok(ev) => evidence.push(ev),
                Err(e)
                    if !search
                        || ab.projection_issue.is_some()
                        || bb.projection_issue.is_some()
                        || matches!(e, Invalid(_) | Violated(_)) =>
                {
                    return Err(e);
                }
                Err(fast_err) => {
                    let (EntityRef::Function(aid), EntityRef::Function(bid)) = (*a, *b) else {
                        unreachable!()
                    };
                    match algebra_equivalence(m, aid, an, ab, bid, bb) {
                        Ok(ev) => evidence.push(ev),
                        Err(e) => {
                            return Err(prefer_fast_refusal(
                                fast_err,
                                e,
                                ab.term.is_ok() && bb.term.is_ok(),
                            ));
                        }
                    }
                }
            }
        }
        Invariant(field, k) => {
            for x in xs {
                match invariant(m, *x, field, *k) {
                    Ok(ev) => evidence.push(ev),
                    Err(Missing(_)) => {
                        use hale_model::proof::{Formula, Reference, Word};
                        let spec = Formula {
                            binders: vec![],
                            body: Condition::Compare(
                                Compare::Ge,
                                Word::Arg(Reference::Current(field.clone())),
                                Word::Lit(*k),
                            ),
                        };
                        evidence.extend(state::obligations(m, *x, &spec, false)?);
                    }
                    Err(e) => return Err(e),
                }
            }
        }
        Linearizable(spec) => {
            let reference =
                m.analyses.proof_bodies.functions.get(spec).ok_or_else(|| {
                    let name = hale_syntax::ast::unbound_group_name(spec).unwrap_or(spec);
                    Missing(format!("no sequential body `{name}` for linearization"))
                })?;
            if reference.inputs.len() != 2 {
                return Err(Invalid(
                    "sequential specification expects state and argument".into(),
                ));
            }
            let expected = value(spec, reference)?;
            for member in xs {
                let (name, machine) = state::machine(m, *member)?;
                let [write] = machine.writes.as_slice() else {
                    return Err(Missing(format!(
                        "`{name}` needs a unique linearization point"
                    )));
                };
                if machine.composed || machine.updates.len() != 1 || machine.fields.len() != 1 || write.parameters != 1
                {
                    return Err(Missing("linearization needs one serialized single-field unit update with one argument".into()));
                }
                let actual = &write.after[0];
                equivalence(name, 2, actual, expected.clone())?;
                evidence.push(Evidence::Linear {
                    update: actual,
                    spec: expected,
                });
            }
        }
        Deadline(n) => {
            return Err(Missing(format!(
                "the {n} ns deadline needs a target cost model and scheduling bounds"
            )))
        }
        Theorem(lemma) => {
            let (arity, condition) =
                m.analyses
                    .proof_bodies
                    .predicates
                    .get(lemma)
                    .ok_or_else(|| {
                        let name = hale_syntax::ast::unbound_group_name(lemma).unwrap_or(lemma);
                        Missing(format!(
                            "`{name}` needs a checked Hale Bool body over Int inputs and result"
                        ))
                    })?;
            for member in xs {
                let (name, b) = free(m, *member)?;
                let n = b.inputs.len();
                if *arity != n + 1 {
                    return Err(Invalid(format!(
                        "`{lemma}` expects the inputs of `{name}` followed by its result"
                    )));
                }
                let actual = value(name, b)?;
                let mut fuel = 16384usize;
                let goal = condition.bind(&mut |i| {
                    if *i == n {
                        fuel = fuel
                            .checked_sub(actual.nodes())
                            .ok_or_else(|| Missing("expanded predicate too large".into()))?;
                        Ok(actual.clone())
                    } else {
                        Ok(Term::Arg(*i))
                    }
                })?;
                let fast = decide::check(name, n, goal.clone());
                match fast {
                    Ok(ev) => evidence.push(ev),
                    Err(open_err @ Open(_)) if search => {
                        let EntityRef::Function(fid) = *member else {
                            unreachable!()
                        };
                        let Ok((domains, ret_dom)) = algebra::validate_function_meanings(
                            &m.analyses.proof_bodies.meanings,
                            fid,
                            b,
                        ) else {
                            return Err(open_err);
                        };
                        let int_dom = hale_model::proof::algebra::InputDomain::int_word();
                        if ret_dom.is_none()
                            || domains
                                .iter()
                                .chain(&ret_dom)
                                .any(|d| d.check_compatible(&int_dom).is_err())
                        {
                            return Err(open_err);
                        }
                        let names: Vec<_> = b.inputs.iter().map(String::as_str).collect();
                        let proof = algebra::prove_typed_with_result(
                            &domains,
                            ret_dom,
                            &goal,
                            hale_model::proof::algebra::Limits::default(),
                        )
                        .map_err(|f| {
                            prefer_fast_refusal(open_err, algebra_refusal(name, &names, f), true)
                        })?;
                        evidence.push(algebra_admit(proof)?);
                    }
                    Err(e) => return Err(e),
                }
            }
        }
        ConstantTime(arg) => {
            for x in xs {
                let (name, b) = free(m, *x)?;
                argument(name, b, arg)?;
                if !b.straight_line {
                    return Err(Missing(format!(
                        "needs a leakage model for `{name}` outside straight-line integer expressions"
                    )));
                }
                evidence.push(Evidence::ConstantTrace {
                    term: value(name, b)?,
                });
            }
        }
        StepBound(limit) => {
            for x in xs {
                let (name, b) = free(m, *x)?;
                if !b.straight_line {
                    return Err(Missing(format!(
                        "no step model for `{name}` outside straight-line integer expressions"
                    )));
                }
                let term = value(name, b)?;
                let count = term.nodes();
                if count as u128 > *limit as u128 {
                    return Err(Violated(format!(
                        "`{name}` needs {count} source steps, exceeding the bound of {limit}"
                    )));
                }
                evidence.push(Evidence::Steps {
                    term,
                    limit: *limit,
                });
            }
        }
        Budget { ns, step, delay } => {
            for x in xs {
                let (name, b) = free(m, *x)?;
                if !b.straight_line {
                    return Err(Missing(format!(
                        "no cost model for `{name}` outside straight-line integer expressions"
                    )));
                }
                let term = value(name, b)?;
                let cost = *step as u128 * term.nodes() as u128 + *delay as u128;
                if cost > *ns as u128 {
                    return Err(Missing(format!(
                        "`{name}` needs {cost} ns under the selected model, exceeding {ns} ns"
                    )));
                }
                evidence.push(Evidence::Cost {
                    term,
                    ns: *ns,
                    step: *step,
                    delay: *delay,
                });
            }
        }
        Contract(_) | Ensures(..) | Noninterference(_) | Terminates | DeadlockFree => {
            for x in xs {
                if let (Contract(spec), EntityRef::Function(id)) = (&q.predicate, *x) {
                    let facts = &m.analyses.proof_bodies;
                    if let Some((owner, index, params)) = facts.unit_steps.get(&id) {
                        let state = facts.states[owner].as_ref().expect("checked receiver update");
                        let update = &state.updates[*index];
                        evidence.extend(state::laws(owner, state, spec, true, Some((update, params)))?);
                        continue;
                    }
                }
                if let Some(step) = subject::get(m, *x) {
                    let (name, step) = step?;
                    let EntityRef::Function(id) = *x else { unreachable!() };
                    evidence.push(subject::contract(name, id, step, &q.predicate)?);
                    continue;
                }
                let (name, b) = free(m, *x)?;
                if let (Terminates, EntityRef::Function(id)) = (&q.predicate, *x) {
                    if let Some(within) = array_bounds(m, id) {
                        if !within {
                            return Err(Missing(format!(
                                "`{name}` has an array subscript that is not shown to be in bounds on every path"
                            )));
                        }
                        evidence.push(Evidence::Returns { function: id });
                        continue;
                    }
                }
                if let (Contract(spec), EntityRef::Function(id)) = (&q.predicate, x) {
                    let symbol = &m.entities.functions[id.index()].name;
                    if let Some(projection) = m.analyses.proof_bodies.buffers.get(symbol) {
                        let buf = projection.as_ref().map_err(|why| {
                            diagnostic::projection(name, why, b.projection_issue.as_ref())
                        })?;
                        evidence.push(decide::buffer(
                            search,
                            &m.analyses.proof_bodies.meanings,
                            *id,
                            name,
                            b,
                            buf,
                            spec,
                        )?);
                        continue;
                    }
                }
                if let (Contract(spec), EntityRef::Function(id)) = (&q.predicate, *x) {
                    let facts = &m.analyses.proof_bodies;
                    let fast = if facts.measured.contains_key(&id) {
                        quantity::contract(facts, id, name, b, spec)
                    } else {
                        function(&q.predicate, name, b)
                    };
                    match fast {
                        Ok(ev) => evidence.push(ev),
                        Err(e)
                            if !search
                                || b.projection_issue.is_some()
                                || matches!(e, Invalid(_) | Violated(_)) =>
                        {
                            return Err(e);
                        }
                        Err(fast_err) => match algebra_contract(m, id, name, b, spec) {
                            Ok(ev) => evidence.push(ev),
                            Err(e) => return Err(prefer_fast_refusal(fast_err, e, b.term.is_ok())),
                        },
                    }
                    continue;
                }
                if let (Ensures(arg, k), EntityRef::Function(id)) = (&q.predicate, *x) {
                    let fast = function(&q.predicate, name, b);
                    match fast {
                        Ok(ev) => evidence.push(ev),
                        Err(e)
                            if !search
                                || b.projection_issue.is_some()
                                || matches!(e, Invalid(_) | Violated(_)) =>
                        {
                            return Err(e);
                        }
                        Err(fast_err) => {
                            let spec = hale_model::proof::Formula {
                                binders: vec![],
                                body: Condition::Compare(
                                    Compare::Eq,
                                    hale_model::proof::Word::Arg(
                                        hale_model::proof::Reference::Result,
                                    ),
                                    hale_model::proof::Word::Mul(
                                        hale_model::proof::Word::Arg(
                                            hale_model::proof::Reference::Current(arg.clone()),
                                        )
                                        .into(),
                                        hale_model::proof::Word::Lit(*k).into(),
                                    ),
                                ),
                            };
                            match algebra_contract(m, id, name, b, &spec) {
                                Ok(ev) => evidence.push(ev),
                                Err(e) => {
                                    return Err(prefer_fast_refusal(fast_err, e, b.term.is_ok()));
                                }
                            }
                        }
                    }
                    continue;
                }
                if b.term.is_err() && matches!(q.predicate, DeadlockFree) {
                    let EntityRef::Function(id) = x else {
                        unreachable!()
                    };
                    evidence.push(progress::closure(
                        &m.analyses.proof_bodies,
                        &m.entities.functions[id.index()].name,
                    )?);
                } else {
                    evidence.push(function(&q.predicate, name, b)?);
                }
            }
        }
    }
    Ok(evidence)
}

/// Whether an array function with ordered steps stays in bounds.
fn array_bounds(m: &ApplicationModel, id: hale_model::FunctionId) -> Option<bool> {
    let facts = &m.analyses.proof_bodies;
    let symbol = &m.entities.functions[id.index()].name;
    if let Some(s) = facts.sequences.get(symbol) {
        return Some(bounds::hold(s));
    }
    let buffer = facts.buffers.get(symbol)?.as_ref().ok()?;
    let source = buffer.source.as_ref()?.as_ref().ok()?;
    Some(bounds::covered(&buffer.widths, source))
}

fn invariant<'a>(
    m: &'a ApplicationModel,
    member: EntityRef,
    field: &str,
    minimum: i64,
) -> Result<Evidence<'a>, Refusal> {
    let EntityRef::LocusDecl(id) = member else {
        return Err(Invalid("a state invariant requires loci".into()));
    };
    let l = &m.entities.loci[id.index()];
    if !l.params.iter().any(|f| f.name == field) {
        return Err(Invalid(format!("`{}` has no field `{field}`", l.display)));
    }
    let width = m
        .analyses
        .proof_bodies
        .unsigned
        .get(&(l.name.clone(), field.to_owned()))
        .filter(|_| minimum <= 0)
        .ok_or_else(|| {
            Missing(format!(
                "needs an initial-state proof and induction over writes to `{}.{field}`",
                l.display
            ))
        })?;
    Ok(Evidence::Range {
        width: *width,
        minimum,
    })
}

fn equivalence<'a>(
    name: &str,
    inputs: usize,
    actual: &'a Term,
    expected: Term,
) -> Result<Evidence<'a>, Refusal> {
    match (affine(actual, inputs), affine(&expected, inputs)) {
        (Ok(a), Ok(b)) => {
            equal(name, &a, &b)?;
            Ok(Evidence::Equal {
                inputs,
                actual,
                expected,
            })
        }
        _ => decide::check(
            name,
            inputs,
            Condition::Compare(Compare::Eq, actual.clone(), expected),
        ),
    }
}

fn function<'a>(property: &Predicate, name: &str, b: &'a Body) -> Result<Evidence<'a>, Refusal> {
    use Predicate::*;
    let inputs = b.inputs.len();
    match property {
        Contract(spec) => decide::contract(name, b, spec),
        Ensures(arg, k) => {
            let i = argument(name, b, arg)?;
            let actual = value(name, b)?;
            let expected = Term::Mul(Box::new(Term::Arg(i)), Box::new(Term::Lit(*k)));
            equivalence(name, inputs, actual, expected)
        }
        Noninterference(arg) => {
            let slot = argument(name, b, arg)?;
            let term = value(name, b)?;
            let Ok(a) = affine(term, inputs) else {
                let paired = term.bind(&mut |i| {
                    Ok::<_, Refusal>(Term::Arg(if *i == slot { inputs } else { *i }))
                })?;
                return decide::check(
                    name,
                    inputs + 1,
                    Condition::Compare(Compare::Eq, term.clone(), paired),
                );
            };
            if a.coefficients[slot] != 0 {
                return Err(Violated(format!(
                    "`{name}` changes its return from {} to {} when only `{arg}` changes from 0 to 1 at zero",
                    a.constant, a.constant.wrapping_add(a.coefficients[slot])
                )));
            }
            Ok(Evidence::Independent { inputs, term, slot })
        }
        Terminates | DeadlockFree => {
            if let (Terminates, Some(ranking)) = (property, b.ranking.as_ref()) {
                return Ok(Evidence::Ranked(ranking));
            }
            let no_wait = matches!(property, DeadlockFree);
            let term = b.term.as_ref().map_err(|why| {
                if no_wait {
                    Missing(format!(
                        "needs a wait graph and blocking semantics for `{name}`"
                    ))
                } else {
                    Missing(format!("`{name}` {why} or a decreasing ranking"))
                }
            })?;
            Ok(Evidence::StraightLine { term, no_wait })
        }
        _ => unreachable!("only function predicates are dispatched here"),
    }
}

fn algebra_admit<'a>(
    proof: hale_model::proof::algebra::Proof,
) -> Result<Evidence<'a>, Refusal> {
    if !proof
        .domains
        .iter()
        .chain(&proof.result_domain)
        .all(hale_model::proof::algebra::InputDomain::is_wrapping_i64)
    {
        return Err(Missing(
            "Lean word replay currently requires 64-bit wrapping Carrier::INT domains".into(),
        ));
    }
    Ok(Evidence::Algebra(Box::new(proof)))
}

fn algebra_refusal(name: &str, names: &[&str], failure: algebra::Failure) -> Refusal {
    use hale_model::proof::algebra::DomainError;
    let leaf_assumptions = |assumptions: &[(Condition<usize>, bool)]| -> Vec<String> {
        assumptions
            .iter()
            .filter(|(c, pos)| {
                !matches!(
                    (c, pos),
                    (Condition::And(..), true)
                        | (Condition::Or(..), false)
                        | (Condition::Not(..), _)
                )
            })
            .map(|(f, p)| diagnostic::render(f, *p, names))
            .collect()
    };
    match failure {
        algebra::Failure::Counterexample(xs) => {
            Violated(format!("`{name}` on {xs:?} falsifies the contract"))
        }
        algebra::Failure::InvalidFormula(s) => Invalid(s),
        algebra::Failure::InvalidDomain(de) => match de {
            DomainError::IncompatibleCarrier { .. }
            | DomainError::IncompatibleKind { .. }
            | DomainError::IncompatibleRange { .. }
            | DomainError::IncompatibleDimension { .. }
            | DomainError::IncompatibleScale { .. }
            | DomainError::IncompatibleOrigin { .. }
            | DomainError::InvalidRange { .. } => Invalid(de.to_string()),
            _ => Missing(de.to_string()),
        },
        algebra::Failure::Exhausted {
            obligation,
            positive,
            assumptions,
            budgets,
        } => Open(Box::new(hale_syntax::error::ProofDiagnostic {
            ordinal: 0,
            kind: "exhausted",
            obligation: diagnostic::render(&obligation, positive, names),
            assumptions: leaf_assumptions(&assumptions),
            budgets,
            unsupported: vec![],
            detail: format!("`{name}` reached a search limit"),
        })),
        algebra::Failure::Unresolved {
            obligation,
            positive,
            assumptions,
            unsupported,
            budgets,
        } => {
            let (kind, why) = if unsupported.is_empty() {
                ("unresolved", "has no proof from the available facts")
            } else {
                ("unsupported", "could not establish the signed comparison")
            };
            Open(Box::new(hale_syntax::error::ProofDiagnostic {
                ordinal: 0,
                kind,
                obligation: diagnostic::render(&obligation, positive, names),
                assumptions: leaf_assumptions(&assumptions),
                budgets,
                unsupported,
                detail: format!("`{name}` {why}"),
            }))
        }
    }
}

fn prefer_fast_refusal(fast_err: Refusal, alg_err: Refusal, has_fast_term: bool) -> Refusal {
    if has_fast_term && matches!(alg_err, Missing(_)) {
        return fast_err;
    }
    if matches!(&fast_err, Open(d) if d.kind == "exhausted")
        && matches!(&alg_err, Open(ad) if ad.kind != "exhausted")
    {
        return fast_err;
    }
    alg_err
}

fn algebra_contract<'a>(
    m: &'a ApplicationModel,
    id: hale_model::FunctionId,
    name: &str,
    b: &'a Body,
    spec: &hale_model::proof::Formula,
) -> Result<Evidence<'a>, Refusal> {
    let names: Vec<_> = b
        .inputs
        .iter()
        .chain(&spec.binders)
        .map(String::as_str)
        .collect();
    let proof = algebra::prove_function_contract(
        &m.analyses.proof_bodies.meanings,
        id,
        b,
        spec,
        hale_model::proof::algebra::Limits::default(),
    )
    .map_err(|f| algebra_refusal(name, &names, f))?;
    algebra_admit(proof)
}

fn refinement_term<'a>(
    m: &'a ApplicationModel,
    fid: hale_model::FunctionId,
    b: &'a Body,
) -> Option<&'a Term> {
    use hale_model::proof::meaning::Returned;
    match (m.analyses.proof_bodies.meanings.returns.get(&fid), &b.term) {
        (Some(Returned::Cast { .. }), _) => None,
        (Some(Returned::Expression(ret_term)), Ok(body_term)) => {
            (ret_term == body_term).then_some(ret_term)
        }
        (Some(Returned::Expression(ret_term)), Err(_)) => Some(ret_term),
        (None, Ok(body_term)) => Some(body_term),
        (None, Err(_)) => None,
    }
}

fn algebra_equivalence_proof(
    m: &ApplicationModel,
    lhs_id: hale_model::FunctionId,
    lhs_name: &str,
    lhs_body: &Body,
    rhs_id: hale_model::FunctionId,
    rhs_body: &Body,
) -> Result<hale_model::proof::algebra::Proof, Refusal> {
    let names: Vec<_> = lhs_body.inputs.iter().map(String::as_str).collect();
    let proof = algebra::prove_function_equivalence(
        &m.analyses.proof_bodies.meanings,
        lhs_id,
        lhs_body,
        rhs_id,
        rhs_body,
        hale_model::proof::algebra::Limits::default(),
    )
    .map_err(|f| algebra_refusal(lhs_name, &names, f))?;
    if !proof
        .domains
        .iter()
        .chain(&proof.result_domain)
        .all(hale_model::proof::algebra::InputDomain::is_wrapping_i64)
    {
        return Err(Missing(
            "Lean word replay currently requires 64-bit wrapping Carrier::INT domains".into(),
        ));
    }
    Ok(proof)
}

fn algebra_equivalence<'a>(
    m: &'a ApplicationModel,
    lhs_id: hale_model::FunctionId,
    lhs_name: &str,
    lhs_body: &'a Body,
    rhs_id: hale_model::FunctionId,
    rhs_body: &'a Body,
) -> Result<Evidence<'a>, Refusal> {
    let proof = algebra_equivalence_proof(m, lhs_id, lhs_name, lhs_body, rhs_id, rhs_body)?;
    Ok(Evidence::Algebra(Box::new(proof)))
}

pub fn judge(table: &ClaimIrTable, m: &ApplicationModel, bases: &[u32]) -> Vec<Judged> {
    judge_with_search(false, table, m, bases)
}

pub(crate) fn judge_with_search(
    search: bool,
    table: &ClaimIrTable,
    m: &ApplicationModel,
    bases: &[u32],
) -> Vec<Judged> {
    let batch = Evaluation::new(search, table, m);
    table
        .rows
        .iter()
        .filter_map(|row| {
            let ClaimIr::Proof(q) = &row.law else {
                return None;
            };
            let (verdict, diags) = match batch.evaluate(q) {
                Ok(_) => (Verdict::Holds, vec![]),
                Err(e) => {
                    let report = e.diagnostic(row.ordinal, q);
                    let (v, why) = match e {
                        Invalid(s) => (Verdict::Invalid, s),
                        Violated(s) | KeyedRestart(s) | Restart { reason: s, .. } => (Verdict::Violated, s),
                        Missing(_) | Open(_) => (Verdict::Uncertified, diagnostic::describe(&report)),
                    };
                    let engine = Engine::for_predicate(&q.predicate).name();
                    let span = span_of(&table.provenance, bases, row.provenance);
                    let mut d = if report.kind == "unchecked" {
                        Diag::warn(span, format!("claim `{}` unchecked. {}", row.name, report.detail))
                    } else {
                        Diag::ty(span, format!("claim `{}` {} ({engine}): {why}", row.name, v.as_str()))
                    };
                    if v == Verdict::Uncertified { d.proof = Some(Box::new(report)); }
                    (v, vec![d])
                }
            };
            Some(Judged {
                ordinal: row.ordinal,
                verdict,
                diags,
                foreign: Vec::new(),
            })
        })
        .collect()
}
