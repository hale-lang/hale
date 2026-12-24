//! A compact footprint over fixed arrays. An input slot
//! identifies the same original parameter and element across nested
//! calls, repeated reads and local accumulator updates.
use super::*;
use hale_model::proof::{Assignment, Buffer, WordStore};

mod device;
mod pipeline;
mod source;

struct Pending {
    port: usize,
    stores: Vec<(usize, WordStore)>,
}

#[derive(Default)]
pub(super) struct Accesses {
    widths: Vec<Option<usize>>,
    reads: Vec<(usize, Option<usize>)>,
    ports: BTreeMap<String, usize>,
    loads: Vec<(usize, Term, usize)>,
    write: Option<Pending>,
    record: Option<source::Recording>,
}

fn width(ty: &TypeExpr) -> Result<Option<usize>> {
    match ty {
        TypeExpr::Primitive(PrimType::Int, _) => Ok(None),
        TypeExpr::Array {
            elem,
            size: Some(Expr::Literal(Literal::Int(n), _)),
            ..
        } if matches!(elem.as_ref(), TypeExpr::Primitive(PrimType::Int, _)) => Ok(Some(
            usize::try_from(*n).map_err(|_| "invalid array length")?,
        )),
        _ => Err("expected Int or an Int array of literal length"),
    }
}

impl Accesses {
    fn slot(&mut self, arg: usize, item: Option<usize>) -> Term {
        let read = (arg, item);
        Term::Arg(
            self.reads
                .iter()
                .position(|r| *r == read)
                .unwrap_or_else(|| {
                    self.reads.push(read);
                    self.reads.len() - 1
                }),
        )
    }

    fn port(&self, x: &Expr, scope: &Scope) -> Result<usize> {
        let Expr::Ident(id) = x else {
            return Err("expected a fixed array parameter");
        };
        self.named(&id.name, scope)
    }

    fn named(&self, name: &str, scope: &Scope) -> Result<usize> {
        if scope.contains_key(name) {
            return Err("array parameter shadowed by a local");
        }
        self.ports
            .get(name)
            .copied()
            .ok_or("no array input at this binding")
    }

    fn subscript(&self, arg: usize, index: &Term) -> Result<usize> {
        // Even a branch that evaluates to zero at the origin may have
        // a different subscript elsewhere. Require a closed term first.
        index.bind(&mut |_| Err::<Term, _>("array subscript depends on input data"))?;
        let n = index.eval(&|_| unreachable!("closed index"));
        let item = usize::try_from(n).map_err(|_| "negative array subscript")?;
        if !matches!(self.widths[arg], Some(n) if item < n) {
            return Err("array subscript exceeds the fixed input extent");
        }
        Ok(item)
    }

    pub(super) fn writes(&self) -> usize {
        self.write.as_ref().map_or(0, |w| w.stores.len())
    }

    pub(super) fn store(
        &mut self,
        name: &str,
        scope: &Scope,
        index: Term,
        value: Term,
    ) -> Result<()> {
        let port = self.named(name, scope)?;
        if let Some(trace) = &mut self.record {
            return trace.store(port, index, value);
        }
        let item = self.subscript(port, &index)?;
        if self.reads.iter().any(|(p, _)| *p == port) {
            return Err("output must be unread before the first assignment");
        }
        // Every stored value is computed from the pre-state. Do not
        // evaluate a later RHS in a fabricated immutable snapshot.
        value.bind(&mut |i| {
            (*i < self.reads.len())
                .then_some(Term::Arg(*i))
                .ok_or("assignment depends on a post-state read")
        })?;
        let w = self.write.get_or_insert_with(|| Pending {
            port,
            stores: Vec::new(),
        });
        let offset = |i: usize| (i as u64).wrapping_mul(8);
        if w.port != port || w.stores.iter().any(|(k, _)| offset(*k) == offset(item)) {
            return Err("requires distinct word destinations in one output array");
        }
        w.stores.push((
            item,
            WordStore {
                index,
                value,
                readback: Vec::new(),
            },
        ));
        Ok(())
    }

    pub(super) fn load(&mut self, x: &Expr, scope: &Scope, index: Term) -> Result<Term> {
        let arg = self.port(x, scope)?;
        if let Some(trace) = &mut self.record {
            return trace.load(arg, index);
        }
        let item = self.subscript(arg, &index)?;
        if let Some(w) = &mut self.write {
            // A different argument could identify the same allocation.
            // No pre-state word may be reused after the write.
            let (slot, (_, cell)) = w
                .stores
                .iter_mut()
                .enumerate()
                .find(|(_, (k, _))| arg == w.port && item == *k)
                .ok_or("post-store read needs an alias and frame proof")?;
            cell.readback.push(index);
            return Ok(Term::Arg(self.reads.len() + slot));
        }
        let Term::Arg(slot) = self.slot(arg, Some(item)) else {
            unreachable!("a slot is always a variable")
        };
        self.loads.push((arg, index, slot));
        Ok(Term::Arg(slot))
    }
}

impl Evaluator<'_> {
    pub(in crate::proof) fn buffer(
        &mut self,
        f: &FnDecl,
        typed: &crate::typed_bodies::TypedBodies,
    ) -> Result<Buffer> {
        self.remaining = WORK;
        let widths = f
            .params
            .iter()
            .map(|p| width(&p.ty))
            .collect::<Result<Vec<_>>>()?;
        let mut accesses = Accesses {
            widths,
            ..Default::default()
        };
        let mut scope = Scope::new();
        for (i, p) in f.params.iter().enumerate() {
            let key = p.name.name.clone();
            if accesses.widths[i].is_some() {
                accesses.ports.insert(key, i);
            } else {
                scope.insert(key, accesses.slot(i, None));
            }
        }
        self.accesses = Some(accesses);
        let value = self.buffer_body(f, scope, DEPTH);
        let a = self.accesses.take().unwrap();
        let result = value?;
        let (assignment, value) = if let Some(w) = a.write {
            let expanded = result.bind(&mut |i| {
                if let Some(slot) = i.checked_sub(a.reads.len()) {
                    let (_, cell) = w.stores.get(slot).ok_or("unknown post-state slot")?;
                    self.charge(cell.value.nodes())?;
                    Ok::<_, &'static str>(cell.value.clone())
                } else {
                    Ok(Term::Arg(*i))
                }
            })?;
            (
                Some(Assignment {
                    port: w.port,
                    stores: w.stores.into_iter().map(|(_, cell)| cell).collect(),
                    result,
                }),
                expanded,
            )
        } else {
            (None, result)
        };
        let source = assignment.as_ref().map(|_| {
            let issue = self.issue.take();
            let scratch = self.scratch;
            let result = self.ordered(f, &a.widths, typed);
            self.issue = issue;
            self.scratch = scratch;
            result
        });
        Ok(Buffer {
            source,
            widths: a.widths,
            reads: a.reads,
            loads: a.loads,
            assignment,
            value,
        })
    }

    fn buffer_body(&mut self, f: &FnDecl, scope: Scope, depth: u8) -> Result<Term> {
        if f.ffi.is_some()
            || f.fallible.is_some()
            || f.rpc.is_some()
            || !f.decorators.is_empty()
            || !f.generics.is_empty()
            || !matches!(f.ret, Some(TypeExpr::Primitive(PrimType::Int, _)))
            || f.params.iter().any(|p| p.default.is_some())
            || self.stack.contains(&f.name.name)
        {
            return Err("requires a non-recursive fixed-array function returning Int");
        }
        self.stack.push(f.name.name.clone());
        let result = self.block(&f.body, scope, None, depth);
        self.stack.pop();
        result
    }

    pub(super) fn buffer_call(
        &mut self,
        f: &FnDecl,
        args: &[Expr],
        caller: &Scope,
        d: u8,
    ) -> Result<Term> {
        if args.len() != f.params.len() {
            return Err("a fixed-array call requires every argument");
        }
        let mut scope = Scope::new();
        let mut ports = BTreeMap::new();
        let recording = self.accesses.as_ref().unwrap().recording();
        let mut actuals = Vec::new();
        let mut params = Vec::new();
        for (pos, (p, arg)) in f.params.iter().zip(args).enumerate() {
            if let Some(n) = width(&p.ty)? {
                let a = self.accesses.as_ref().unwrap();
                let i = a.port(arg, caller)?;
                if a.widths[i] != Some(n) {
                    return Err("array argument extent mismatch");
                }
                ports.insert(p.name.name.clone(), i);
            } else {
                let word = self.word(arg, caller, d)?;
                let local = if recording {
                    let slot = Term::Arg(actuals.len());
                    params.push(pos);
                    actuals.push(word);
                    slot
                } else {
                    word
                };
                scope.insert(p.name.name.clone(), local);
            }
        }
        let a = self.accesses.as_mut().unwrap();
        let old = std::mem::replace(&mut a.ports, ports);
        let parent = a.record.as_mut().map(|trace| (trace.enter(params), trace.outer(Vec::new())));
        let result = self.buffer_body(f, scope, d);
        let a = self.accesses.as_mut().unwrap();
        a.ports = old;
        if let Some((frame, after)) = parent {
            let trace = a.record.as_mut().unwrap();
            trace.outer(after);
            trace.leave(frame, f, actuals, result?)
        } else {
            result
        }
    }
}
