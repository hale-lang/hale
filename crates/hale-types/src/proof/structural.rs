//! Discovery of structural refinement lemmas for ordinary recursive data.
mod observation;
pub mod range;
mod traversal;
pub use traversal::Traversal;
mod consumption;
pub use consumption::Consumption;
mod expansion;
pub use expansion::{expansion_bound, Expansion, Segment};
pub use reduce::count::{MapCount, MapSize};
pub use reduce::payload::{Payload, PayloadProof};
pub use reduce::reachable::FoldResults;
pub use observation::Observation;
mod project;
pub(super) use project::project;

mod failure;
mod reduce;
pub use reduce::supply;
pub use reduce::spine;
pub use reduce::modular::{Modular, ModularCase};
pub use reduce::cursor;
pub use reduce::concrete::command_succeeds;
mod closure;
use super::{Evidence, Refusal};
use hale_model::{
    proof::structural::{Equations, Op, Program, Sort, Value},
    ApplicationModel, EntityRef, FunctionId, GroupId,
};
// The measurement family is model data (one producer, read by the Lean
// emitter by name): its definitions live in `hale_model::proof::structural`
// and are spelled here unchanged for every reader of this module.
pub use hale_model::proof::structural::{BitLaw, Countdown, Increment, Measure, Repetition};
pub use hale_model::proof::structural::{ByteOutput, Comparison, Offset, Packing, Recovery, ResidueLaw, WordFact};
pub use hale_model::proof::structural::{Capacity, MAX_INPUTS};
pub use hale_model::proof::structural::{Composition, Conversion, Guarded, Inspection, Lemma, Prefix, Stage, Staged, StagedArm, Transport};
pub use hale_model::proof::structural::{Derivation, FoldStep, Rewrite, RewriteProof};
use std::collections::BTreeSet;

use hale_model::proof::{Compare, Condition, Term};

/// Data types needed by these projected definitions, in declaration
/// order. Include fields whose types occur only inside a constructor.
pub fn families(ir: &Program, order: &[usize]) -> BTreeSet<usize> {
    let mut sorts = BTreeSet::new();
    for &i in order {
        let f = &ir.functions[i];
        for t in f.inputs.iter().chain([&f.result]) {
            if let Sort::Data(k) = t {
                sorts.insert(*k);
            }
        }
    }
    // Embedded types may occur only inside a constructor. The
    // projection numbers them before the types that use them.
    for k in (0..ir.families.len()).rev() {
        if sorts.contains(&k) {
            for (_, fields) in &ir.families[k].variants {
                for sort in fields {
                    if let Sort::Data(j) = sort {
                        sorts.insert(*j);
                    }
                }
            }
        }
    }
    sorts
}

#[derive(Debug)]
pub struct Proof<'a> {
    pub program: &'a Program,
    pub family: usize,
    pub group: GroupId,
    pub spec: (FunctionId, usize),
    pub entries: Vec<(FunctionId, usize, Derivation)>,
    pub order: Vec<usize>,
    pub capacity: Option<Capacity>,
    /// When present, the prefix and quota proofs apply in this arm.
    pub quota_case: Option<spine::QuotaCase>,
    /// Outer to inner, each operation keeps a prefix of its selected input.
    pub delivery: Vec<spine::PrefixStep<'a>>,
    pub bytes: Option<range::Plan>,
    /// Additional execution invariants discovered only by opted-in search.
    pub state_guards: Vec<(usize, spine::StateGuard)>,
    pub remainders: Vec<spine::Remainder<'a>>,
    /// The full reader under the declared capacity observation, if any.
    pub observed_reader: Option<spine::ObservedReader>,
    /// An exact size for a writer without an explicit room argument.
    pub expansion: Option<Expansion>,
    /// Output bound inferred from the reader's input consumption.
    pub consumption: Option<Consumption>,
    /// Exact nonterminal count for a fixed expansion or an aligned sequence.
    pub map_size: Option<MapSize>,
    /// Sequence inside a tagged result, including the empty-success case.
    pub payload: Option<Payload>,
    /// Bound by the actual sequence supplied to a chain of passes.
    pub traversal: Option<Traversal<'a>>,
}


// Capacity search. The data and its pure accessors are model (`hale_model::proof::structural`);
// the theorem names moved to the Lean emitter.

pub(super) fn discover_capacity(ir: &Program, subject: usize, with_state: bool) -> Option<Capacity> {
    let f = &ir.functions[subject];
    let Sort::Data(result) = f.result else {
        return None;
    };
    // A specification may bound the output of another traversal.
    // The traversal itself need not have any size invariant.
    let (limiter, budget) = match f.equations.as_ref().ok()? {
        Equations::Cases(_) => (subject, 1),
        Equations::Return(Value::Apply(g, args)) => {
            let [_, Value::Slot(slot), ..] = args.as_slice() else {
                return None;
            };
            if !with_state && args.len() != 2 {
                return None;
            }
            (*g, *slot)
        }
        _ => return None,
    };
    if !(1..MAX_INPUTS).contains(&budget) || f.inputs.get(budget) != Some(&Sort::Word) {
        return None;
    }
    // A chain of checked nonrecursive wrappers can change the data
    // input while passing the budget on unchanged. Keep the original
    // public slot, and never follow arithmetic on that slot.
    let mut limiter = limiter;
    while let Ok(Equations::Return(Value::Apply(next, args))) = &ir.functions[limiter].equations
    {
        if (!with_state && args.len() != 2)
            || !matches!(args.as_slice(), [_, Value::Slot(1), ..])
        {
            return None;
        }
        limiter = *next;
    }
    let g = &ir.functions[limiter];
    let [Sort::Data(input), Sort::Word, ..] = g.inputs[..] else {
        return None;
    };
    if !with_state && g.inputs.len() != 2 {
        return None;
    }
    let Equations::Cases(rows) = g.equations.as_ref().ok()? else {
        return None;
    };
    let tails = Capacity::tails(ir, result)?;
    let c = Capacity {
        subject,
        limiter,
        budget,
        input,
        result,
        tails,
        constructors: BTreeSet::new(),
    };
    check_rows(c, ir, rows, with_state, &Value::Slot(1))
}


// A failure arm may return a terminal before the consumer starts.
// Only the consumer's own capacity matters, even when the test uses
// a different public word. Never infer a bound from the test.
fn guarded_capacity(ir: &Program, subject: usize) -> Option<Capacity> {
    use Value::*;
    let f = &ir.functions[subject];
    let Equations::Return(Branch(_, _, yes, no)) = f.equations.as_ref().ok()? else {
        return None;
    };
    let (callee, args, family, tag) = match (&**yes, &**no) {
        (Apply(i, xs), Construct(k, tag, _)) | (Construct(k, tag, _), Apply(i, xs)) => {
            (i, xs, k, tag)
        }
        _ => return None,
    };
    let mut c = discover_capacity(ir, *callee, true)?;
    if *family != c.result || c.tails.get(*tag)?.is_some() {
        return None;
    }
    let Slot(slot) = args.get(c.budget)? else {
        return None;
    };
    if !(1..MAX_INPUTS).contains(slot) || f.inputs.get(*slot) != Some(&Sort::Word) {
        return None;
    }
    c.subject = subject;
    c.budget = *slot;
    Some(c)
}


// Share the exact same constructor and budget checks for the
// public bound and the internal extents used in indexed lookups.
pub(super) fn check_rows(
    mut c: Capacity,
    ir: &Program,
    rows: &[Value],
    helpers: bool,
    available: &Value,
) -> Option<Capacity> {
    let mut spends = false;
    for v in rows {
        let expanded;
        let row = if helpers {
            expanded = expose(ir, c.limiter, v, &mut c.constructors)?;
            &expanded
        } else {
            v
        };
        if !bound(&c, row, available, false, &mut spends) {
            return None;
        }
    }
    spends.then_some(c)
}


// For a prepend, one slot is already charged. The caller proves
// n != 0. Each emission in the tail must additionally establish
// n - 1 != 0 before instantiating the induction hypothesis there.
pub(super) fn reserve_one(c: Capacity, ir: &Program) -> Option<Capacity> {
    let Equations::Cases(rows) = ir.functions[c.limiter].equations.as_ref().ok()? else {
        return None;
    };
    let rest = Value::Binary(Op::Sub, Value::Slot(1).into(), Value::Lit(1).into());
    check_rows(c, ir, rows, true, &rest)
}


// A recursive emission needs an available slot and must pass one
// less to a child. Traversing without emitting may reuse the budget.
fn bound(c: &Capacity, v: &Value, available: &Value, positive: bool, spends: &mut bool) -> bool {
    use Value::*;
    match v {
        Branch(op, test, yes, no) => {
            let check = *op == Compare::Eq
                && matches!(&**test, [a, Lit(0)] | [Lit(0), a] if a == available);
            bound(c, yes, available, positive, spends)
                && bound(c, no, available, positive || check, spends)
        }
        Apply(i, args) => {
            *i == c.limiter && matches!(args.as_slice(), [Slot(_), Slot(1), ..])
        }
        Construct(t, k, fields) if *t == c.result => {
            let Some(index) = c.tails[*k] else {
                return true;
            };
            let Apply(i, args) = &fields[index] else {
                return false;
            };
            if !positive || *i != c.limiter {
                return false;
            }
            *spends = true;
            matches!(args.as_slice(), [Slot(_), Binary(Op::Sub, x, y), ..]
                if **x == Slot(1) && **y == Lit(1))
        }
        _ => false,
    }
}

// Expose only a direct constructor with positional fields. Replay
// unfolds the corresponding definition in the capacity induction.
fn expose(ir: &Program, i: usize, v: &Value, names: &mut BTreeSet<usize>) -> Option<Value> {
    match v {
        Value::Branch(op, test, x, y) => Some(Value::Branch(
            *op,
            test.clone(),
            expose(ir, i, x, names)?.into(),
            expose(ir, i, y, names)?.into(),
        )),
        Value::Apply(j, xs) if *j != i => {
            let Equations::Return(Value::Construct(k, tag, fields)) =
                ir.functions[*j].equations.as_ref().ok()?
            else {
                return None;
            };
            let actual = fields
                .iter()
                .map(|field| {
                    let Value::Slot(pos) = field else {
                        return None;
                    };
                    xs.get(*pos).cloned()
                })
                .collect::<Option<_>>()?;
            names.insert(*j);
            Some(Value::Construct(*k, *tag, actual))
        }
        _ => Some(v.clone()),
    }
}

fn visit_calls(v: &Value, visit: &mut impl FnMut(usize, &[Value])) {
    use Value::*;
    if let Apply(f, args) = v {
        visit(*f, args);
    }
    match v {
        Apply(_, xs) | Construct(_, _, xs) => xs.iter().for_each(|x| visit_calls(x, visit)),
        Branch(_, test, yes, no) => {
            test.iter().for_each(|x| visit_calls(x, visit));
            visit_calls(yes, visit);
            visit_calls(no, visit);
        }
        Binary(_, a, b) => {
            visit_calls(a, visit);
            visit_calls(b, visit);
        }
        _ => (),
    }
}

fn callees(v: &Value, out: &mut BTreeSet<usize>) {
    visit_calls(v, &mut |f, _| {
        out.insert(f);
    });
}

#[cfg(test)]
mod limits;

// Reject mutual recursion, incomplete arms and unsupported callees
// before attempting a single reduction. Constructors bound self calls.
fn visit(
    ir: &Program,
    f: usize,
    order: &mut Vec<usize>,
    active: &mut BTreeSet<usize>,
) -> Result<(), Refusal> {
    use failure::Failure;
    use hale_model::proof::ProjectionIssue::Unsupported;
    if order.contains(&f) {
        return Ok(());
    }
    let decl = &ir.functions[f];
    let refuse = |error: Failure| error.project(&decl.name);
    if active.contains(&f) {
        return Err(refuse(
            Unsupported("cyclic structural dependency graph").into(),
        ));
    }
    const DEPTH: usize = 64;
    const COUNT: usize = 192;
    if active.len() >= DEPTH {
        return Err(refuse(Failure::limit(
            "structural_dependency_depth",
            DEPTH,
            active.len() + 1,
            "structural dependency depth exceeds 64",
        )));
    }
    if active.len() + order.len() >= COUNT {
        return Err(refuse(Failure::limit(
            "structural_dependency_count",
            COUNT,
            active.len() + order.len() + 1,
            "structural dependency count exceeds 192",
        )));
    }
    active.insert(f);
    let mut needs = BTreeSet::new();
    match decl
        .equations
        .as_ref()
        .map_err(|issue| refuse(issue.clone().into()))?
    {
        Equations::Return(v) => callees(v, &mut needs),
        Equations::Cases(rows) => rows.iter().for_each(|v| callees(v, &mut needs)),
    }
    for dep in needs {
        if dep != f {
            visit(ir, dep, order, active)?;
        }
    }
    active.remove(&f);
    order.push(f);
    Ok(())
}

#[derive(Default)]
pub(super) struct Reuse<'a> {
    hints: std::cell::OnceCell<Vec<(usize, usize)>>,
    plan: std::cell::OnceCell<Option<closure::Plan<'a>>>,
    // Keep the most recent bounded selections in this evaluation only.
    // Never cache a caller's proof, dependency order or search budget.
    focused: std::cell::RefCell<Vec<closure::Plan<'a>>>,
}

// A declaration can suggest a useful intermediate equality without
// having a verdict yet. Resolve both sides in this model and reprove
// any selected pair independently, even for forward references.
fn hints(
    model: &ApplicationModel,
    table: &hale_model::ClaimIrTable,
    ir: &Program,
    canonical: bool,
    mut accept: impl FnMut(&hale_model::ClaimRow, usize, usize) -> bool,
) -> Vec<(usize, usize)> {
    use closure::MAX_PAIRS;
    let mut pairs = vec![];
    let mut selected = BTreeSet::new();
    for row in &table.rows {
        let hale_model::ClaimIr::Proof(goal) = &row.law else {
            continue;
        };
        let hale_model::proof::Predicate::Refines(name) = &goal.predicate else {
            continue;
        };
        let [g] = goal.groups.as_slice() else {
            continue;
        };
        let Some(group) = g
            .group
            .filter(|_| crate::judgment::domain_is_judgable(table, g))
        else {
            continue;
        };
        let Some(&reference) = ir.symbols.get(name) else {
            continue;
        };
        let Ok(members) = super::members(model, group) else {
            continue;
        };
        for member in members {
            let EntityRef::Function(id) = member else {
                continue;
            };
            let decl = &model.entities.functions[id.index()];
            if decl.kind != hale_model::FunctionKind::Free {
                continue;
            }
            let Some(&entry) = ir.symbols.get(&decl.name) else {
                continue;
            };
            let pair = (entry, reference);
            if canonical {
                // The closure frontier depends on model identities, including
                // at the selection limit. Claim ordering must not break ties.
                // Scalar declarations and unavailable projections cannot
                // supply structural equations. Keep one overflow entry
                // so that omitted goals can report the refused operation.
                let (f, g) = (&ir.functions[entry], &ir.functions[reference]);
                if !matches!(f.inputs.first(), Some(Sort::Data(_)))
                    || f.inputs != g.inputs || f.result != g.result
                    || f.equations.is_err() || g.equations.is_err()
                {
                    continue;
                }
                if !accept(row, entry, reference) {
                    continue;
                }
                selected.insert(pair);
                if selected.len() > MAX_PAIRS + 1 {
                    selected.pop_last();
                }
            } else if !pairs.contains(&pair) {
                // Keep the original rewrite path's ordered hints unchanged.
                pairs.push(pair);
                if pairs.len() >= MAX_PAIRS {
                    return pairs;
                }
            }
        }
    }
    if canonical { selected.into_iter().collect() } else { pairs }
}

pub(super) fn try_refinement<'a>(
    batch: &super::Evaluation<'a, '_>,
    group: GroupId,
    reference: FunctionId,
    members: &[EntityRef],
) -> Option<Result<Evidence<'a>, Refusal>> {
    let (model, table) = (batch.model, batch.table);
    let ir = &model.analyses.proof_bodies.structural;
    let key = |id: FunctionId| {
        ir.symbols
            .get(&model.entities.functions[id.index()].name)
            .copied()
    };
    let spec = key(reference)?;
    let decl = &ir.functions[spec];
    let [Sort::Data(family), ..] = &decl.inputs[..] else {
        return None;
    };
    let mut proof = Proof {
        program: ir,
        family: *family,
        group,
        spec: (reference, spec),
        entries: vec![],
        order: vec![],
        capacity: None,
        quota_case: None,
        delivery: vec![],
        bytes: None,
        state_guards: vec![],
        remainders: vec![],
        observed_reader: None,
        expansion: None,
        consumption: None,
        map_size: None,
        payload: None,
        traversal: None,
    };
    Some((|| {
        use Refusal::{Invalid, Missing};
        let mut active = BTreeSet::new();
        visit(ir, spec, &mut proof.order, &mut active)?;
        let mut ids = BTreeSet::new();
        for &member in members {
            super::free(model, member)?;
            let EntityRef::Function(id) = member else {
                return Err(Missing("expected a function".into()));
            };
            ids.insert(id);
        }
        let single = ids.len() == 1;
        let plan = || {
            batch
                .reuse
                .plan
                .get_or_init(|| {
                    closure::Plan::new(ir, &hints(model, table, ir, true, |_, _, _| true))
                })
                .as_ref()
        };
        for id in ids {
            let f = key(id).ok_or_else(|| Missing("unresolved inductive implementation".into()))?;
            let imp = &ir.functions[f];
            if imp.inputs != decl.inputs || imp.result != decl.result {
                return Err(Invalid(format!(
                    "different inductive signatures for `{}` and `{}`",
                    imp.name, decl.name
                )));
            }
            let start = proof.order.len();
            if let Err(reason) = visit(ir, f, &mut proof.order, &mut active) {
                // Keep the ordinary refusal unless both roots fit
                // separately and we can prove a call-site substitution.
                let overflow = matches!(&reason, Refusal::Open(d)
                    if d.budgets.iter().any(|b| b.name == "structural_dependency_count"));
                if batch.search && single && overflow {
                    proof.order.truncate(start);
                    if let Some(d) =
                        plan().and_then(|p| p.forwarding(batch, f, spec, &mut proof.order))
                    {
                        proof.entries.push((id, f, d));
                        continue;
                    }
                }
                return Err(reason);
            }
            let mut exhausted = None;
            let lemma = reduce::discover_with_search(ir, f, spec, &mut proof.order, batch.search)
                .or_else(|why| {
                    let rows = batch
                        .reuse
                        .hints
                        .get_or_init(|| hints(model, table, ir, false, |_, _, _| true));
                    reduce::rewrite::search(ir, f, spec, &mut proof.order, rows)
                        .or_else(|| {
                            if !batch.search {
                                return None;
                            }
                            plan()?.prove(batch, f, spec, &mut proof.order, &mut exhausted)
                        })
                        .ok_or(why)
                })
                .map_err(|why| match reduce::witness(ir, *family, f, spec, batch.search) {
                    Some(example) => Refusal::Violated(example),
                    None => why.report(&imp.name, &decl.name, exhausted),
                })?;
            proof.entries.push((id, f, lemma));
        }
        proof.capacity = discover_capacity(ir, spec, batch.search);
        if batch.search {
            // Every member equality is already established on the complete
            // input tuple. A bound on one side transfers through that equation.
            if proof.capacity.is_none() {
                proof.capacity = proof
                    .entries
                    .iter()
                    .find_map(|&(_, member, _)| discover_capacity(ir, member, true));
            }
            if proof.capacity.is_none() {
                let mut subjects = std::iter::once(spec)
                    .chain(proof.entries.iter().map(|&(_, member, _)| member));
                if let Some((bound, steps)) = subjects.find_map(|i| spine::delivered(ir, i)) {
                    proof.capacity = Some(bound);
                    proof.delivery = steps;
                }
            }
            if decl.inputs.len() == 1 {
                proof.expansion = proof.entries.iter().find_map(|&(_, i, _)| expansion::discover_expansion(ir, i));
                if proof.expansion.is_none() && proof.capacity.is_none() {
                    proof.consumption = proof.entries.iter().find_map(|&(_, i, _)| consumption::discover_consumption(ir, i));
                }
            }
            if proof.capacity.is_none() && proof.expansion.is_none() && proof.consumption.is_none() {
                proof.map_size = reduce::count::discover_map_size(ir, spec);
                if proof.map_size.is_none() {
                    proof.payload = reduce::payload::discover_payload(ir, spec);
                    if proof.payload.is_none() {
                        proof.traversal = Traversal::discover(ir, spec);
                        // Preserve existing size observations. A guarded
                        // bound can add a quota to a byte-only result.
                        if proof.traversal.is_none() {
                            proof.capacity = std::iter::once(spec)
                                .chain(proof.entries.iter().map(|&(_, member, _)| member))
                                .find_map(|i| guarded_capacity(ir, i));
                            if proof.capacity.is_none() {
                                let mut candidates = std::iter::once(spec)
                                    .chain(proof.entries.iter().map(|&(_, f, _)| f));
                                if let Some((bound, case, steps)) =
                                    candidates.find_map(|f| spine::dispatched(ir, f))
                                {
                                    proof.capacity = Some(bound);
                                    proof.quota_case = Some(case);
                                    proof.delivery = steps;
                                }
                            }
                        }
                    }
                }
            }
            proof.bytes = range::discover(&proof);
            proof.observed_reader = spine::observed_reader(&proof);
            for &(_, member, _) in &proof.entries {
                if let Some(guard) = spine::remainder(ir, member) {
                    proof.remainders.push(guard);
                }
                if let Some(guard) = spine::state_guard(ir, member) {
                    proof.state_guards.push((member, guard));
                }
            }
        }
        Ok(Evidence::Structural(Box::new(proof)))
    })())
}
