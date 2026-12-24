//! Recover an ordered execution independently of the expanded buffer
//! expression. Keep locals as slots and calls as actual invocations.
//! A missing trace must never discard a separate arithmetic proof.
use super::*;
use crate::typed_bodies::TypedBodies;
use hale_model::proof::{BufferSource, BufferStep, Compare, Sequence};
use hale_syntax::ast::NodeId;
use std::collections::BTreeSet;

pub(super) struct Frame {
    params: Vec<usize>,
    next: usize,
    steps: Vec<BufferStep>,
}

impl Frame {
    fn new(params: Vec<usize>) -> Self {
        Self {
            next: params.len(),
            params,
            steps: Vec::new(),
        }
    }

    fn close(self, result: Term) -> BufferSource {
        BufferSource {
            params: self.params,
            steps: self.steps,
            result,
        }
    }
}

pub(super) struct Recording {
    frame: Frame,
    calls: Vec<(NodeId, NodeId)>,
    wrote: bool,
    read_back: bool,
    remaining: usize,
    paths: Option<Paths>,
}

/// Present when the steps are recorded for their own sake. Without a
/// symbolic buffer to compare with, any order of accesses is recorded,
/// and a branch forks the steps.
#[derive(Default)]
struct Paths {
    /// What follows the enclosing arms, innermost last, with the names
    /// that are in scope there.
    after: Vec<(Block, BTreeSet<String>)>,
}

impl Recording {
    pub(super) fn push(&mut self, step: BufferStep) -> Result<Term> {
        self.remaining = self
            .remaining
            .checked_sub(1)
            .ok_or("ordered execution consumed its 128-operation limit")?;
        if matches!(&step, BufferStep::Range(_, hi, _) if *hi < 0) {
            return Err("ordered ranges require natural endpoints");
        }
        let slot = self.frame.next;
        if step.binds() {
            self.frame.next += 1;
        }
        self.frame.steps.push(step);
        Ok(Term::Arg(slot))
    }

    pub(super) fn store(&mut self, p: usize, i: Term, value: Term) -> Result<()> {
        if self.read_back && self.paths.is_none() {
            return Err("a write after a readback needs an intermediate memory relation");
        }
        self.wrote = true;
        self.push(BufferStep::Store(p, i, value))?;
        Ok(())
    }

    pub(super) fn load(&mut self, p: usize, i: Term) -> Result<Term> {
        self.read_back |= self.wrote;
        self.push(BufferStep::Load(p, i))
    }

    pub(super) fn enter(&mut self, params: Vec<usize>) -> Frame {
        std::mem::replace(&mut self.frame, Frame::new(params))
    }

    /// Hide the caller's continuations from a callee's body.
    pub(super) fn outer(&mut self, hidden: Vec<(Block, BTreeSet<String>)>) -> Vec<(Block, BTreeSet<String>)> {
        self.paths
            .as_mut()
            .map_or_else(Vec::new, |p| std::mem::replace(&mut p.after, hidden))
    }

    pub(super) fn leave(
        &mut self,
        parent: Frame,
        f: &FnDecl,
        args: Vec<Term>,
        result: Term,
    ) -> Result<Term> {
        let body = std::mem::replace(&mut self.frame, parent).close(result);
        self.push(BufferStep::Call(f.name.name.clone(), args, Box::new(body)))
    }
}

impl Accesses {
    pub(in crate::proof::execute) fn recording(&self) -> bool {
        self.record.is_some()
    }

    pub(in crate::proof::execute) fn call(&mut self, site: NodeId, target: NodeId) {
        if let Some(r) = &mut self.record {
            r.calls.push((site, target));
        }
    }
}

impl Evaluator<'_> {
    pub(in crate::proof::execute) fn buffer_step(
        &mut self,
        step: BufferStep,
    ) -> Result<Option<Term>> {
        self.accesses
            .as_mut()
            .and_then(|a| a.record.as_mut())
            .map(|r| r.push(step))
            .transpose()
    }

    fn steps(&mut self) -> Option<&mut Recording> {
        self.accesses.as_mut()?.record.as_mut()
    }

    fn paths(&mut self) -> Option<&mut Paths> {
        self.steps()?.paths.as_mut()
    }

    pub(in crate::proof::execute) fn forks(&mut self) -> bool {
        self.paths().is_some()
    }

    /// Continue after the arm that ends here.
    pub(in crate::proof::execute) fn resume(
        &mut self,
        scope: &Scope,
        depth: u8,
    ) -> Option<Result<Term>> {
        let (rest, names) = self.paths()?.after.pop()?;
        let mut scope = scope.clone();
        scope.retain(|x, _| names.contains(x));
        let result = self.block(&rest, scope, None, depth);
        if let Some(p) = self.paths() {
            p.after.push((rest, names));
        }
        Some(result)
    }

    /// Both arms with everything that follows them.
    pub(in crate::proof::execute) fn fork(
        &mut self,
        b: &IfStmt,
        scope: &Scope,
        rest: Block,
        depth: u8,
    ) -> Result<Term> {
        let names = scope.keys().cloned().collect();
        self.paths().expect("paths are recorded").after.push((rest, names));
        let result = self.arms(b, scope, depth);
        if let Some(p) = self.paths() {
            p.after.pop();
        }
        result
    }

    fn arms(&mut self, b: &IfStmt, scope: &Scope, depth: u8) -> Result<Term> {
        let next = self.descend(depth, "branch depth exceeds the projection budget")?;
        let arm = |s: &mut Self, block: &Block| {
            let shadows = |x: &Stmt| matches!(x, Stmt::Let { name, .. } if scope.contains_key(&name.name));
            if block.stmts.iter().any(shadows) {
                return Err("an arm shadows a local of the enclosing block");
            }
            s.block(block, scope.clone(), None, next)
        };
        self.decide(
            &b.cond,
            scope,
            &|s| arm(s, &b.then_block),
            &|s| match b.else_block.as_deref() {
                Some(ElseBranch::Else(e)) => arm(s, e),
                Some(ElseBranch::ElseIf(e)) => s.arms(e, scope, next),
                None => s
                    .resume(scope, next)
                    .unwrap_or(Err("a conditional path has no return value")),
            },
            next,
        )
    }

    /// The right operand of `&&` and `||` is evaluated only where the
    /// left one leaves the answer open. Its reads belong to that path.
    fn decide(
        &mut self,
        cond: &Expr,
        scope: &Scope,
        yes: &dyn Fn(&mut Self) -> Result<Term>,
        no: &dyn Fn(&mut Self) -> Result<Term>,
        depth: u8,
    ) -> Result<Term> {
        let next = self.descend(depth, "guard exceeds the projection budget")?;
        match cond {
            Expr::Binary { op: BinOp::Or, left, right, .. } => {
                self.decide(left, scope, yes, &|s| s.decide(right, scope, yes, no, next), next)
            }
            Expr::Binary { op: BinOp::And, left, right, .. } => {
                self.decide(left, scope, &|s| s.decide(right, scope, yes, no, next), no, next)
            }
            Expr::Unary { op: UnaryOp::Not, operand, .. } => {
                self.decide(operand, scope, no, yes, next)
            }
            _ => match self.guard(cond, scope, next)? {
                Guard::Bool(true) => yes(self),
                Guard::Bool(false) => no(self),
                Guard::Compare(Compare::Ne, a, b) => {
                    self.exit(Guard::Compare(Compare::Eq, a, b), no, yes)
                }
                guard => self.exit(guard, yes, no),
            },
        }
    }

    fn exit(
        &mut self,
        guard: Guard,
        yes: &dyn Fn(&mut Self) -> Result<Term>,
        no: &dyn Fn(&mut Self) -> Result<Term>,
    ) -> Result<Term> {
        let r = self.steps().ok_or("no ordered recording")?;
        let next = r.frame.next;
        let parent = std::mem::replace(&mut r.frame, Frame { params: Vec::new(), next, steps: Vec::new() });
        let result = yes(self)?;
        let r = self.steps().ok_or("no ordered recording")?;
        let body = std::mem::replace(&mut r.frame, parent).close(result);
        r.push(BufferStep::Exit(guard, Box::new(body)))?;
        no(self)
    }

    /// Record a function whose symbolic buffer is unavailable.
    pub(in crate::proof) fn array_steps(&mut self, f: &FnDecl, typed: &TypedBodies) -> Option<Sequence> {
        let widths = f.params.iter().map(|p| width(&p.ty)).collect::<Result<Vec<_>>>().ok()?;
        let (issue, scratch) = (self.issue.take(), self.scratch);
        let source = self.recorded(f, &widths, typed, Some(Paths::default()));
        self.issue = issue;
        self.scratch = scratch;
        Some(Sequence { widths, source: source.ok()? })
    }

    pub(in crate::proof::execute) fn saved(&mut self, value: Term) -> Result<Term> {
        if let Some(r) = self.accesses.as_mut().and_then(|a| a.record.as_mut()) {
            r.push(BufferStep::Save(value))
        } else {
            Ok(value)
        }
    }

    pub(super) fn ordered(
        &mut self,
        f: &FnDecl,
        widths: &[Option<usize>],
        typed: &TypedBodies,
    ) -> Result<BufferSource> {
        self.recorded(f, widths, typed, None)
    }

    fn recorded(
        &mut self,
        f: &FnDecl,
        widths: &[Option<usize>],
        typed: &TypedBodies,
        paths: Option<Paths>,
    ) -> Result<BufferSource> {
        let mut a = Accesses {
            widths: widths.to_vec(),
            ..Default::default()
        };
        let mut scope = Scope::new();
        let mut params = Vec::new();
        for (i, p) in f.params.iter().enumerate() {
            let name = p.name.name.clone();
            if widths[i].is_some() {
                a.ports.insert(name, i);
            } else {
                scope.insert(name, Term::Arg(params.len()));
                params.push(i);
            }
        }
        a.record = Some(Recording {
            frame: Frame::new(params),
            calls: Vec::new(),
            wrote: false,
            read_back: false,
            remaining: 128,
            paths,
        });
        self.remaining = WORK;
        self.accesses = Some(a);
        let result = self.buffer_body(f, scope, DEPTH);
        let rec = self.accesses.take().unwrap().record.unwrap();
        let value = result?;
        for (site, target) in rec.calls {
            let Some(row) = typed
                .omitted_args()
                .calls_at(site.0, &[])
                .filter(|rows| rows.len() == 1)
                .and_then(|rows| rows.first())
            else {
                return Err("ambiguous ordered call");
            };
            if row.callee != Some(target.0) || row.from.is_some() {
                return Err("ordered call target or arguments changed");
            }
        }
        Ok(rec.frame.close(value))
    }
}
