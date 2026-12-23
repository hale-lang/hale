//! A child has its own receiver. Lift each of its individual writes
//! into the parent's field space, leaving every other slot unchanged.
//! Calls additionally compose the exact sequential updates for the
//! caller, with their arguments captured once on entry.
use super::*;
use crate::typed_bodies::TypedBodies;

type Checked<T> = Result<T, &'static str>;

pub(super) struct Child<'a> {
    pub offset: usize,
    pub state: StateMachine,
    decl: &'a LocusDecl,
}

impl<'a> Child<'a> {
    pub fn new(
        sites: &Sites<'_>,
        decl: &'a LocusDecl,
        offset: usize,
        eval: &mut Evaluator<'_>,
    ) -> Checked<Self> {
        let state = sites.project(decl, eval, None)?;
        if !state.framed.is_empty() {
            return Err("needs a fully projected child receiver");
        }
        if offset + state.fields.len() > 64 {
            return Err("composed receiver exceeds field budget");
        }
        Ok(Self {
            offset,
            state,
            decl,
        })
    }

    /// The locus this child is an instance of.
    pub fn locus(&self) -> &str {
        &self.decl.name.name
    }

    pub fn initial(
        &self,
        sites: &Sites<'_>,
        value: &Expr,
        eval: &mut Evaluator<'_>,
    ) -> Checked<Vec<Term>> {
        let Expr::Struct { path, inits, .. } = value else {
            return Err("needs a freshly constructed child");
        };
        if sites.resolve(path) != Some(self.decl.name.name.as_str()) {
            return Err("different child constructor");
        }
        let mut slots = self
            .state
            .initial
            .first()
            .ok_or("missing child defaults")?
            .clone();
        for init in inits {
            let i = self
                .state
                .fields
                .iter()
                .position(|f| f == &init.name.name)
                .ok_or("unknown child field")?;
            slots[i] = eval.expression(&init.value, &BTreeMap::new())?;
        }
        Ok(slots)
    }

    pub fn lift(&self, name: &str, width: usize, writes: &mut Vec<Write>) -> Checked<()> {
        let n = self.state.fields.len();
        for w in &self.state.writes {
            if writes.len() >= 256 {
                return Err("too many composed writes");
            }
            let mut after: Vec<_> = (0..width).map(Term::Arg).collect();
            for (i, value) in w.after.iter().enumerate() {
                after[self.offset + i] = value.bind(&mut |x| {
                    Ok::<_, &'static str>(Term::Arg(if *x < n {
                        self.offset + *x
                    } else {
                        width + *x - n
                    }))
                })?;
            }
            writes.push(Write {
                method: format!("{name}.{}", w.method),
                parameters: w.parameters,
                after,
            });
        }
        Ok(())
    }
}

fn substitute(term: &Term, slots: &[Term], budget: &mut usize) -> Checked<Term> {
    *budget = budget
        .checked_sub(term.nodes())
        .ok_or("child update exceeds projection budget")?;
    term.bind(&mut |i| {
        let v = slots.get(*i).ok_or("unknown child input")?;
        *budget = budget
            .checked_sub(v.nodes())
            .ok_or("child substitution exceeds projection budget")?;
        Ok(v.clone())
    })
}

/// Process callers after their callees. Reject cycles rather than
/// treating recursive self calls as identities.
pub(super) fn ordered(mut methods: Vec<&FnDecl>) -> Checked<Vec<&FnDecl>> {
    if methods.len() > 256 {
        return Err("too many parent methods");
    }
    let mut done = BTreeSet::new();
    let mut ordered = Vec::new();
    while !methods.is_empty() {
        let before = methods.len();
        methods.retain(|f| {
            let waiting = f.body.stmts.iter().any(|s| {
                let Stmt::Expr(Expr::Call { callee, .. }) = s else {
                    return false;
                };
                matches!(callee.as_ref(), Expr::Field {receiver, name, ..}
                    if matches!(receiver.as_ref(), Expr::KwSelf(_)) && !done.contains(&name.name))
            });
            if !waiting {
                ordered.push(*f);
                done.insert(f.name.name.clone());
            }
            waiting
        });
        if methods.len() == before {
            return Err("recursive or unresolved receiver calls");
        }
    }
    Ok(ordered)
}

pub(super) fn invoke(
    children: &BTreeMap<&str, Child<'_>>,
    parent: (&LocusDecl, &[Write]),
    typed: &TypedBodies,
    call: &Expr,
    eval: &mut Evaluator<'_>,
    scope: &BTreeMap<String, Term>,
    snapshot: &mut [Term],
    budget: &mut usize,
) -> Checked<()> {
    let Expr::Call {
        callee, args, id, ..
    } = call
    else {
        return Err("expected a call");
    };
    let Expr::Field { receiver, name, .. } = callee.as_ref() else {
        return Err("needs a method call");
    };
    let (decl, updates, range) = match receiver.as_ref() {
        Expr::KwSelf(_) => (parent.0, parent.1, 0..snapshot.len()),
        Expr::Field {
            receiver,
            name: field,
            ..
        } if matches!(receiver.as_ref(), Expr::KwSelf(_)) => {
            let child = children.get(field.name.as_str()).ok_or("unmodeled child")?;
            (
                child.decl,
                child.state.updates.as_slice(),
                child.offset..child.offset + child.state.fields.len(),
            )
        }
        _ => return Err("needs a child or same-receiver call"),
    };
    let mut methods = decl.members.iter().filter_map(|m| match m {
        LocusMember::Fn(f) if f.name.name == name.name => Some(f),
        _ => None,
    });
    let target = methods.next().ok_or("unknown child operation")?;
    if methods.next().is_some()
        || id.is_none()
        || target.id.is_none()
        || !typed
            .omitted_args()
            .calls_at(id.0, &[])
            .is_some_and(|rows| {
                rows.len() == 1
                    && rows
                        .iter()
                        .all(|r| r.from.is_none() && r.callee == Some(target.id.0))
            })
    {
        return Err("expected a single statically resolved child method");
    }
    let update = updates
        .iter()
        .find(|u| u.method == name.name)
        .ok_or("unknown child update")?;
    if target.fallible.is_some() || target.ret.is_some() || args.len() != update.parameters {
        return Err("needs every child argument explicitly");
    }
    let mut inputs = snapshot[range.clone()].to_vec();
    for arg in args {
        let t = eval.expression(arg, scope)?;
        // Parent parameters follow the fields and are immutable.
        let actual = t.bind(&mut |i| {
            let value = snapshot.get(*i).cloned().unwrap_or(Term::Arg(*i));
            *budget = budget
                .checked_sub(value.nodes())
                .ok_or("argument projection exceeds budget")?;
            Ok::<_, &'static str>(value)
        })?;
        inputs.push(actual);
    }
    for (dst, value) in snapshot[range].iter_mut().zip(&update.after) {
        *dst = substitute(value, &inputs, budget)?;
    }
    Ok(())
}
