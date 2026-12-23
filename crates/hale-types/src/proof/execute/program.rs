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
pub(super) fn check_target(site: NodeId, target: NodeId, typed: &TypedBodies) -> Result<()> {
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
        if !f.decorators.is_empty() || f.rpc.is_some() || f.params.len() > 32 {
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
            &f.body.stmts,
            f.body.tail.as_deref(),
            scope,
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
        stmts: &[Stmt],
        tail: Option<&Expr>,
        mut scope: Scope,
        params: usize,
        typed: &TypedBodies,
        depth: u8,
    ) -> Result<Routine> {
        let d = depth.checked_sub(1).ok_or("control depth")?;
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
                    let p = self.record(&mut frame, typed, |e| e.guard(&b.cond, &scope, 128))?;
                    // No assumed fall-through. Both paths must deliver a result.
                    let t = &b.then_block;
                    let yes = self.sequence(
                        &t.stmts,
                        t.tail.as_deref(),
                        scope.clone(),
                        frame.next(),
                        typed,
                        d,
                    )?;
                    let (rest, end) = match b.else_block.as_deref() {
                        Some(ElseBranch::Else(no)) if i + 1 == stmts.len() && tail.is_none() => {
                            (no.stmts.as_slice(), no.tail.as_deref())
                        }
                        None => (&stmts[i + 1..], tail),
                        _ => return Err("branch requires a continuation"),
                    };
                    let no = self.sequence(rest, end, scope, frame.next(), typed, d)?;
                    return Ok(frame.close(Routine::Branch(p, yes.into(), no.into())));
                }
                _ => return Err("no sequential execution for this statement"),
            }
        }
        let expr = tail.ok_or("missing result")?;
        let rhs = self.record(&mut frame, typed, |e| e.word(expr, &scope, 128))?;
        Ok(frame.close(Routine::Result(rhs)))
    }
}
