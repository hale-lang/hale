//! A compact footprint over immutable fixed arrays. An input slot
//! identifies the same original parameter and element across nested
//! calls, repeated reads and local accumulator updates.
use super::*;
use hale_model::proof::Buffer;

#[derive(Default)]
pub(super) struct Accesses {
    widths: Vec<Option<usize>>,
    reads: Vec<(usize, Option<usize>)>,
    ports: BTreeMap<String, usize>,
    loads: Vec<(usize, Term, usize)>,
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
        if scope.contains_key(&id.name) {
            return Err("array parameter shadowed by a local");
        }
        self.ports
            .get(&id.name)
            .copied()
            .ok_or("no array input at this binding")
    }

    pub(super) fn load(&mut self, x: &Expr, scope: &Scope, index: Term) -> Result<Term> {
        let arg = self.port(x, scope)?;
        // Even a branch that evaluates to zero at the origin may have
        // a different subscript elsewhere. Require a closed term first.
        index.bind(&mut |_| Err::<Term, _>("array subscript depends on input data"))?;
        let n = index.eval(&|_| unreachable!("closed index"));
        let item = usize::try_from(n).map_err(|_| "negative array subscript")?;
        if !matches!(self.widths[arg], Some(n) if item < n) {
            return Err("array subscript exceeds the fixed input extent");
        }
        let Term::Arg(slot) = self.slot(arg, Some(item)) else {
            unreachable!("a slot is always a variable")
        };
        self.loads.push((arg, index, slot));
        Ok(Term::Arg(slot))
    }
}

impl Evaluator<'_> {
    pub(in crate::proof) fn buffer(&mut self, f: &FnDecl) -> Result<Buffer> {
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
        Ok(Buffer {
            widths: a.widths,
            reads: a.reads,
            loads: a.loads,
            value: value?,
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
        for (p, arg) in f.params.iter().zip(args) {
            if let Some(n) = width(&p.ty)? {
                let a = self.accesses.as_ref().unwrap();
                let i = a.port(arg, caller)?;
                if a.widths[i] != Some(n) {
                    return Err("array argument extent mismatch");
                }
                ports.insert(p.name.name.clone(), i);
            } else {
                scope.insert(p.name.name.clone(), self.word(arg, caller, d)?);
            }
        }
        let old = std::mem::replace(&mut self.accesses.as_mut().unwrap().ports, ports);
        let result = self.buffer_body(f, scope, d);
        self.accesses.as_mut().unwrap().ports = old;
        result
    }
}
