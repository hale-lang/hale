//! A complete method step, independent of the other operations of the
//! receiver. The law quantifies over *every* state, so no constructor or
//! invariant of a different method can silently discharge an obligation.
pub(crate) mod adapter;
use super::{decide, execute::Evaluator, state};
use hale_model::{
    proof::{Compare, Condition, Facts, Method, Term},
    FunctionId,
};
use hale_syntax::ast::{
    FnDecl, LocusDecl, LocusMember, NodeId, PrimType, Program, Stmt, TopDecl, TypeExpr,
};
use std::collections::BTreeMap;

type Result<T> = std::result::Result<T, &'static str>;

/// Evaluate a term in the current symbolic snapshot. A saved local
/// keeps the value at its definition even across subsequent writes.
fn apply(term: &Term, slots: &[Term], fuel: &mut usize) -> Result<Term> {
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

/// These assertions stand on their own, even without a claims block.
pub(crate) fn derive(
    programs: &[&Program],
    facts: &mut Facts,
    method_id: impl Fn(NodeId) -> Option<FunctionId>,
) {
    for item in programs.iter().flat_map(|p| &p.items) {
        let TopDecl::Locus(l) = item else { continue };
        if l.repo.is_none() {
            continue;
        }
        for member in &l.members {
            let LocusMember::Fn(f) = member else { continue };
            if f.decorators.iter().any(|d| d.name == "idempotent") {
                if let Some(id) = method_id(f.id) {
                    facts.methods.insert(id, project(l, f));
                }
            }
        }
    }
}

fn project(l: &LocusDecl, f: &FnDecl) -> Result<Method> {
    if !l.generics.is_empty()
        || l.export
        || !l.annotations.is_empty()
        || !f.generics.is_empty()
        || f.export
        || f.rpc.is_some()
        || f.ffi.is_some()
        || f.fallible.is_some()
        || f.decorators
            .iter()
            .any(|d| !matches!(d.name.as_str(), "effects" | "idempotent"))
    {
        return Err("needs a local, monomorphic, infallible method");
    }
    let mut fields = vec![];
    let mut scope = BTreeMap::new();
    for m in &l.members {
        if let LocusMember::Params(b) = m {
            for p in &b.params {
                if !matches!(p.ty, Some(TypeExpr::Primitive(PrimType::Int, _))) || p.serve.is_some()
                {
                    return Err("needs an Int receiver state");
                }
                scope.insert(format!("self.{}", p.name.name), Term::Arg(fields.len()));
                fields.push(p.name.name.clone());
            }
        }
    }
    let mut arguments = vec![];
    for p in &f.params {
        if p.default.is_some() || !matches!(p.ty, TypeExpr::Primitive(PrimType::Int, _)) {
            return Err("needs explicit Int arguments");
        }
        scope.insert(
            p.name.name.clone(),
            Term::Arg(fields.len() + arguments.len()),
        );
        arguments.push(p.name.name.clone());
    }
    if fields.is_empty() || fields.len() + arguments.len() > 32 || f.body.stmts.len() > 64 {
        return Err("method state or body outside projection bounds");
    }
    let (stmts, reply) = match (&f.body.stmts[..], &f.body.tail, &f.ret) {
        (
            [xs @ .., Stmt::Return(Some(e), _)],
            None,
            Some(TypeExpr::Primitive(PrimType::Int, _)),
        ) => (xs, Some(e)),
        (xs, Some(e), Some(TypeExpr::Primitive(PrimType::Int, _))) => (xs, Some(e.as_ref())),
        (xs, None, None) => (xs, None),
        _ => return Err("needs a unit or final Int return"),
    };
    // No callees are assumed pure. An unmodeled call even in a
    // discarded binding or a reply leaves the marker on trust.
    let mut eval = Evaluator::new(BTreeMap::new());
    let mut slots: Vec<_> = (0..fields.len() + arguments.len()).map(Term::Arg).collect();
    let mut fuel = 4096usize;
    for stmt in stmts {
        if let Stmt::Let {
            name,
            value,
            ty: None | Some(TypeExpr::Primitive(PrimType::Int, _)),
            ..
        } = stmt
        {
            let value = apply(&eval.expression(value, &scope)?, &slots, &mut fuel)?;
            scope.insert(name.name.clone(), Term::Arg(slots.len()));
            slots.push(value);
        } else {
            let (i, rhs) = state::assignment(stmt, &mut eval, &scope, &fields, &BTreeMap::new())?;
            slots[i] = apply(&rhs, &slots, &mut fuel)?;
        }
    }
    let reply = reply
        .map(|e| apply(&eval.expression(e, &scope)?, &slots, &mut fuel))
        .transpose()?;
    slots.truncate(fields.len());
    Ok(Method {
        fields,
        arguments,
        after: slots,
        reply,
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
            if let Some(xs) = decide::counterexample(&goal, n) {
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
            Term::BitAnd(..) | Term::BitOr(..) | Term::BitXor(..) | Term::Shl(..) | Term::Shr(..) | Term::BitNot(..) | Term::Repeat(..) => return None,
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
