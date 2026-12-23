//! A complete method step, independent of the other operations of the
//! receiver. The law quantifies over *every* state, so no constructor or
//! invariant of a different method can silently discharge an obligation.
pub(crate) mod adapter;
use super::{decide, execute::Evaluator, state};
use hale_model::{
    proof::{Compare, Condition, Facts, Method, MethodProgram, Term},
    FunctionId,
};
use hale_syntax::ast::{
    FnDecl, LocusDecl, LocusMember, NodeId, PrimType, Program, Stmt, TopDecl, TypeExpr,
};
use std::collections::BTreeMap;

type Result<T> = std::result::Result<T, &'static str>;

/// Evaluate a term in the current symbolic snapshot. A saved local
/// keeps the value at its definition even across subsequent writes.
pub(super) fn apply(term: &Term, slots: &[Term], fuel: &mut usize) -> Result<Term> {
    let mut charge = |n| {
        *fuel = fuel
            .checked_sub(n)
            .ok_or("method projection budget exhausted")?;
        Ok::<_, &'static str>(())
    };
    charge(term.nodes())?;
    term.bind(&mut |i| {
        let value = slots.get(*i).ok_or("unresolved method slot")?;
        charge(value.nodes())?;
        Ok(value.clone())
    })
}

mod layout;
mod outcome;

/// These assertions stand on their own, even without a claims block.
pub(crate) fn derive<'a>(
    programs: &[&'a Program],
    renames: &'a [(Vec<String>, String)],
    facts: &mut Facts,
    method_id: impl Fn(NodeId) -> Option<FunctionId>,
) {
    let mut sites = None;
    for item in programs.iter().flat_map(|p| &p.items) {
        let TopDecl::Locus(l) = item else { continue };
        if l.repo.is_none() && facts.ledgers.is_empty() {
            continue;
        }
        for member in &l.members {
            let LocusMember::Fn(f) = member else { continue };
            if !facts.ledgers.is_empty() && super::history::sender(l, f) {
                if let Some(id) = method_id(f.id) {
                    facts.senders.insert(id);
                }
            }
            if l.repo.is_some() && f.decorators.iter().any(|d| d.name == "idempotent") {
                if let Some(id) = method_id(f.id) {
                    let sites =
                        sites.get_or_insert_with(|| state::Sites::collect(programs, renames));
                    facts.methods.insert(id, project(sites, l, f));
                    // The linked check of the method places the
                    // receiver's words, with or without a claims block.
                    facts
                        .layouts
                        .entry(l.name.name.clone())
                        .or_insert_with(|| super::layout(l));
                }
            }
        }
    }
}

pub(super) fn project(sites: &state::Sites<'_>, l: &LocusDecl, f: &FnDecl) -> Result<Method> {
    project_writes(sites, l, f, |_| {})
}

/// Observe logical writes at statement boundaries, before a later
/// assignment can hide them. Temporary list slots are private to one
/// operation, so a bounded update has one visible state.
pub(super) fn project_writes(
    sites: &state::Sites<'_>,
    l: &LocusDecl,
    f: &FnDecl,
    mut observe: impl FnMut(&[Term]),
) -> Result<Method> {
    if !l.generics.is_empty()
        || l.export
        || !l.annotations.is_empty()
        || !f.generics.is_empty()
        || f.export
        || f.rpc.is_some()
        || f.ffi.is_some()
        || f.decorators
            .iter()
            .any(|d| !matches!(d.name.as_str(), "effects" | "idempotent"))
    {
        return Err("needs a local, monomorphic method");
    }
    let (fields, bounded, mut scope) = layout::fields(sites, l, f)?;
    let normalized;
    let f = if fields.iter().any(|name| name.contains('.')) {
        normalized = state::records::write_paths(f);
        &normalized
    } else {
        f
    };
    let mut arguments = vec![];
    for p in &f.params {
        if p.default.is_some() {
            return Err("needs explicit arguments");
        }
        let mut add = |name: String| {
            scope.insert(name.clone(), Term::Arg(fields.len() + arguments.len()));
            arguments.push(name);
        };
        if matches!(p.ty, TypeExpr::Primitive(PrimType::Int, _)) {
            add(p.name.name.clone());
        } else {
            for name in outcome::record(sites, l, &p.ty)? {
                add(format!("{}.{name}", p.name.name));
            }
        }
    }
    if fields.is_empty() || fields.len() + arguments.len() > 32 || f.body.stmts.len() > 64 {
        return Err("method state or body outside projection bounds");
    }
    let (stmts, reply) = match (&f.body.stmts[..], &f.body.tail, &f.ret) {
        ([xs @ .., Stmt::Return(Some(e), _)], None, Some(_)) => (xs, Some(e)),
        (xs, Some(e), Some(_)) => (xs, Some(e.as_ref())),
        (xs, None, None) => (xs, None),
        _ => return Err("needs a unit or final return"),
    };
    // No callees are assumed pure. An unmodeled call even in a
    // discarded binding or a reply leaves the marker on trust.
    let mut eval = Evaluator::new(BTreeMap::new());
    let mut slots: Vec<_> = (0..fields.len() + arguments.len()).map(Term::Arg).collect();
    let mut fuel = 4096usize;
    let (rejections, body) = outcome::prefix(sites, l, f, stmts, &mut eval, &scope)?;
    let mut writes = Vec::new();
    let mut list_writes = Vec::new();
    for stmt in body {
        let start = writes.len();
        if layout::write(
            stmt,
            &bounded,
            fields.len(),
            &mut eval,
            &scope,
            &mut slots,
            &mut writes,
            &mut fuel,
        )? {
            list_writes.push((start, writes.len()));
            observe(&slots[..fields.len()]);
            continue;
        }
        if let Stmt::Let {
            name,
            value,
            ty: None | Some(TypeExpr::Primitive(PrimType::Int, _)),
            ..
        } = stmt
        {
            if f.params.iter().any(|p| p.name.name == name.name) {
                return Err("a local shadows an argument");
            }
            let rhs = eval.expression(value, &scope)?;
            let value = apply(&rhs, &slots, &mut fuel)?;
            writes.push((slots.len(), rhs));
            scope.insert(name.name.clone(), Term::Arg(slots.len()));
            slots.push(value);
        } else {
            let (i, rhs) = state::assignment(stmt, &mut eval, &scope, &fields, &BTreeMap::new())?;
            slots[i] = apply(&rhs, &slots, &mut fuel)?;
            writes.push((i, rhs));
            observe(&slots[..fields.len()]);
        }
    }
    let (returns, reply_fields) = match (&f.ret, reply) {
        (None, None) => (vec![], None),
        (Some(TypeExpr::Primitive(PrimType::Int, _)), Some(e)) => {
            (vec![eval.expression(e, &scope)?], None)
        }
        (Some(ty), Some(e)) => {
            let names = outcome::record(sites, l, ty)?;
            let words = outcome::reply(&names, e, &mut eval, &scope)?;
            (words, Some(names))
        }
        _ => return Err("unmodeled reply"),
    };
    let reply = returns
        .iter()
        .map(|t| apply(t, &slots, &mut fuel))
        .collect::<Result<_>>()?;
    let program = MethodProgram {
        width: slots.len(),
        writes,
        list_writes,
        returns,
    };
    slots.truncate(fields.len());
    Ok(Method {
        fields,
        bounded,
        arguments,
        after: slots,
        reply,
        reply_fields,
        program: hale_model::proof::MethodSource::Frame(program),
        rejections,
    })
}

/// Search result over a projected method. The package replays the
/// positive or negative theorem against the method step itself.
pub enum Repetition {
    /// Constant expressions instantiate fresh slots following the arguments.
    Proved {
        symbolic: Box<Method>,
        constants: Vec<Term>,
    },
    /// Concrete pre-state followed by arguments, in declaration order.
    Refuted(Vec<i64>),
    Unresolved(&'static str),
}

/// A concrete witness refutes the step. No witness is success only
/// when discovery has proved every field.
fn search(m: &Method, n: usize) -> Result<Option<Vec<i64>>> {
    let mut slots = m.after.clone();
    slots.extend((m.fields.len()..n).map(Term::Arg));
    let mut fuel = 8192usize;
    let mut open = false;
    for once in &m.after {
        let twice = apply(once, &slots, &mut fuel)?;
        let goal = Condition::Compare(Compare::Eq, twice, once.clone());
        if !decide::follows(&goal, &[], n) {
            // Failure of either call cannot witness a refutation. A
            // first failure repeats identically, a second preserves
            // the state of the first success.
            let goal = outcome::both_succeed(m, &slots, goal, &mut fuel)?;
            if !m.rejections.is_empty() && decide::follows(&goal, &[], n) {
                continue;
            }
            if let Some(xs) = decide::counterexample(&goal, n).filter(|xs| layout::canonical(m, xs))
            {
                return Ok(Some(xs));
            }
            open = true;
        }
    }
    if open {
        Err("no proof or counterexample within the search budget")
    } else {
        Ok(None)
    }
}

/// Kernel reduction of mixed arithmetic such as `x + 2^63` can expand a
/// natural-number recursor once per successor of a known operand. For
/// discovery of a positive result keep large closed operands symbolic.
/// The emitted theorem specializes the stronger result with the original
/// expressions. A witness always concerns the original method.
struct Parameters {
    base: usize,
    terms: Vec<Term>,
}

impl Parameters {
    fn guard(&mut self, p: &mut Condition<usize>) {
        match p {
            Condition::Bool(_) => {}
            Condition::Compare(_, x, y) => {
                self.word(x);
                self.word(y);
            }
            Condition::Not(p) => self.guard(p),
            Condition::And(a, b) | Condition::Or(a, b) | Condition::Implies(a, b) => {
                self.guard(a);
                self.guard(b);
            }
        }
    }

    /// Lift large closed words. A negative word has a large unsigned
    /// representative. Keep single-byte naturals, including 0 and 1,
    /// concrete so simple algebraic identities remain available.
    fn word(&mut self, t: &mut Term) -> Option<i64> {
        let value = match t {
            Term::Arg(_) => return None,
            Term::Lit(v) => *v,
            Term::Neg(x) => self.word(x)?.wrapping_neg(),
            Term::Add(x, y) => {
                let (a, b) = self.word(x).zip(self.word(y))?;
                a.wrapping_add(b)
            }
            Term::Sub(x, y) => {
                let (a, b) = self.word(x).zip(self.word(y))?;
                a.wrapping_sub(b)
            }
            Term::Mul(x, y) => {
                let (a, b) = self.word(x).zip(self.word(y))?;
                a.wrapping_mul(b)
            }
            Term::If(test, x, y) => {
                self.guard(test);
                self.word(x);
                self.word(y);
                return None;
            }
            // A method with a loop is outside this projection.
            Term::BitAnd(..)
            | Term::BitOr(..)
            | Term::BitXor(..)
            | Term::Shl(..)
            | Term::Shr(..)
            | Term::BitNot(..)
            | Term::Repeat(..) => return None,
        };
        if u8::try_from(value).is_ok() {
            return Some(value);
        }
        let index = self.terms.iter().position(|c| c == t).unwrap_or_else(|| {
            self.terms.push(t.clone());
            self.terms.len() - 1
        });
        *t = Term::Arg(self.base + index);
        None
    }
}

pub fn repeated(m: &Method) -> Repetition {
    let n = m.fields.len() + m.arguments.len();
    match search(m, n) {
        Ok(Some(xs)) => return Repetition::Refuted(xs),
        Err(why) => return Repetition::Unresolved(why),
        Ok(None) => {}
    }
    let mut symbolic = m.clone();
    let mut params = Parameters {
        base: n,
        terms: vec![],
    };
    for t in symbolic.after.iter_mut().chain(symbolic.reply.iter_mut()) {
        params.word(t);
    }
    if !params.terms.is_empty()
        && (params.terms.len() > 32
            || !matches!(search(&symbolic, n + params.terms.len()), Ok(None)))
    {
        // Never use a counterexample for arbitrary abstract parameters
        // to refute the original method.
        return Repetition::Unresolved("no proof within the constant abstraction budget");
    }
    Repetition::Proved {
        symbolic: Box::new(symbolic),
        constants: params.terms,
    }
}
