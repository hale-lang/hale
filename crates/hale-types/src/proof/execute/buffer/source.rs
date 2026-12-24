//! Recover an ordered execution independently of the expanded buffer
//! expression. Keep locals as slots and calls as actual invocations.
//! A missing trace must never discard a separate arithmetic proof.
use super::*;
use crate::typed_bodies::TypedBodies;
use hale_model::proof::{BufferSource, BufferStep};
use hale_syntax::ast::NodeId;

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
        if self.read_back {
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
