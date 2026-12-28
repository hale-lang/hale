//! Recover the binding and call structure of an accepted scalar body.
//! The inlined result remains a separate candidate for Lean to check.
use super::*;
use crate::typed_bodies::TypedBodies;
use hale_model::proof::Routine;
use hale_syntax::ast::NodeId;

pub(super) struct Calls {
    pub base: usize,
    pub pending: Vec<(NodeId, NodeId, String, Vec<Term>)>,
}

// NodeId equality deliberately ignores the numeric identity. Compare the
// recorded u32 declaration slots and reject absent or competing answers.
pub(in crate::proof) fn check_target(
    site: NodeId,
    target: NodeId,
    typed: &TypedBodies,
) -> Result<()> {
    if site.is_none() || target.is_none() {
        return Err("missing call or declaration identity");
    }
    let Some(rows) = typed.omitted_args().calls_at(site.0, &[]) else {
        return Err("unresolved call");
    };
    let Some(row) = rows.first().filter(|_| rows.len() == 1) else {
        return Err("ambiguous call");
    };
    if row.callee != Some(target.0) || row.from.is_some() {
        return Err("call target or arguments changed");
    }
    Ok(())
}

enum Bind {
    Save(Term),
    Call(String, Vec<Term>),
}

/// The continuation uses the environment from *before* entering the
/// arm. Branch-local lets and discarded values cannot escape their block.
struct Path<'a> {
    stmts: &'a [Stmt],
    tail: Option<&'a Expr>,
    scope: Scope,
    after: Option<&'a Path<'a>>,
}

struct Frame {
    params: usize,
    steps: Vec<Bind>,
}

impl Frame {
    fn next(&self) -> usize {
        self.params + self.steps.len()
    }

    fn push(&mut self, step: Bind) -> Result<Term> {
        let i = self.next();
        if i >= 64 {
            return Err("binding budget reached");
        }
        self.steps.push(step);
        Ok(Term::Arg(i))
    }

    fn close(self, body: Routine) -> Routine {
        self.steps
            .into_iter()
            .rev()
            .fold(body, |tail, step| match step {
                Bind::Save(rhs) => Routine::Save(rhs, tail.into()),
                Bind::Call(name, args) => Routine::Call(name, args, tail.into()),
            })
    }
}

impl Evaluator<'_> {
    pub(in crate::proof) fn routine(&mut self, f: &FnDecl, typed: &TypedBodies) -> Option<Routine> {
        super::super::signature(f).ok()?;
        if !super::only_effect_restrictions(f) || f.rpc.is_some() || f.params.len() > 32 {
            return None;
        }
        let scope = f
            .params
            .iter()
            .enumerate()
            .map(|(i, p)| (p.name.name.clone(), Term::Arg(i)))
            .collect();
        self.remaining = 4096;
        let result = self.sequence(
            &Path {
                stmts: &f.body.stmts,
                tail: f.body.tail.as_deref(),
                scope,
                after: None,
            },
            f.params.len(),
            typed,
            24,
        );
        self.recording = None;
        result.ok()
    }

    fn record<T>(
        &mut self,
        frame: &mut Frame,
        typed: &TypedBodies,
        lower: impl FnOnce(&mut Self) -> Result<T>,
    ) -> Result<T> {
        self.recording = Some(Calls {
            base: frame.next(),
            pending: vec![],
        });
        let value = lower(self);
        let calls = self.recording.take().unwrap();
        for (site, target, name, args) in calls.pending {
            check_target(site, target, typed)?;
            frame.push(Bind::Call(name, args))?;
        }
        value
    }

    fn sequence(
        &mut self,
        path: &Path<'_>,
        params: usize,
        typed: &TypedBodies,
        depth: u8,
    ) -> Result<Routine> {
        let d = depth.checked_sub(1).ok_or("control depth")?;
        let (stmts, tail, after) = (path.stmts, path.tail, path.after);
        let mut scope = path.scope.clone();
        let mut frame = Frame {
            params,
            steps: vec![],
        };
        for (i, stmt) in stmts.iter().enumerate() {
            self.charge(1)?;
            match stmt {
                Stmt::Let {
                    name,
                    ty: None | Some(TypeExpr::Primitive(PrimType::Int, _)),
                    value,
                    ..
                } => {
                    let rhs = self.record(&mut frame, typed, |e| e.word(value, &scope, 128))?;
                    scope.insert(name.name.clone(), frame.push(Bind::Save(rhs))?);
                }
                Stmt::Assign { .. } if after.is_some() => {
                    return Err("local update across a branch needs a state join")
                }
                Stmt::Assign { target, .. } => {
                    self.record(&mut frame, typed, |e| e.assignment(stmt, &mut scope, 128))?;
                    let x = scope.get_mut(&target.head.name).ok_or("unknown local")?;
                    *x = frame.push(Bind::Save(x.clone()))?;
                }
                Stmt::Return(Some(expr), _) if i + 1 == stmts.len() && tail.is_none() => {
                    let rhs = self.record(&mut frame, typed, |e| e.word(expr, &scope, 128))?;
                    return Ok(frame.close(Routine::Result(rhs)));
                }
                Stmt::If(b) => {
                    // The term evaluator joins assignment-only arms in the
                    // incoming scope. That needs a different routine witness.
                    let writes = |arm: &Block| {
                        arm.tail.is_none()
                            && arm.stmts.iter().all(|s| matches!(s, Stmt::Assign { .. }))
                    };
                    if after.is_none()
                        && writes(&b.then_block)
                        && match b.else_block.as_deref() {
                            None => true,
                            Some(ElseBranch::Else(no)) => writes(no),
                            _ => false,
                        }
                    {
                        return Err("branch needs an assignment join");
                    }
                    let p = self.record(&mut frame, typed, |e| e.guard(&b.cond, &scope, 128))?;
                    let rest = Path {
                        stmts: &stmts[i + 1..],
                        tail,
                        scope,
                        after,
                    };
                    let next = if rest.stmts.is_empty() && tail.is_none() {
                        after
                    } else {
                        Some(&rest)
                    };
                    let mut arm = |body: &Block| {
                        self.sequence(
                            &Path {
                                stmts: &body.stmts,
                                tail: body.tail.as_deref(),
                                scope: rest.scope.clone(),
                                after: next,
                            },
                            frame.next(),
                            typed,
                            d,
                        )
                    };
                    let yes = arm(&b.then_block)?;
                    let no = match b.else_block.as_deref() {
                        Some(ElseBranch::Else(no)) => arm(no)?,
                        None => {
                            self.sequence(next.ok_or("missing result")?, frame.next(), typed, d)?
                        }
                        _ => return Err("unsupported else-if"),
                    };
                    return Ok(frame.close(Routine::Branch(p, yes.into(), no.into())));
                }
                _ => return Err("no sequential execution for this statement"),
            }
        }
        if let Some(next) = after {
            if let Some(expr) = tail {
                // Preserve evaluation (including calls) even though this
                // value is discarded. Only an explicit return skips next.
                let rhs = self.record(&mut frame, typed, |e| e.word(expr, &scope, 128))?;
                frame.push(Bind::Save(rhs))?;
            }
            let body = self.sequence(next, frame.next(), typed, d)?;
            return Ok(frame.close(body));
        }
        let expr = tail.ok_or("missing result")?;
        let rhs = self.record(&mut frame, typed, |e| e.word(expr, &scope, 128))?;
        Ok(frame.close(Routine::Result(rhs)))
    }
}
