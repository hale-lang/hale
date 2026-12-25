//! Resolve every constructor and every call before accepting structural
//! equations. No matching by spelling of operations or induction examples.
mod command;
use crate::{proof::state::Sites, typed_bodies::TypedBodies};
use hale_model::proof::structural::{Equations, Family, Function, Op, Program as Ir, Sort, Value};
use hale_syntax::ast::*;
use std::collections::BTreeMap;

use hale_model::proof::ProjectionIssue::{self, Unsupported};
type Result<T> = std::result::Result<T, ProjectionIssue>;
const TERM_DEPTH: u8 = 96;
type Scope = BTreeMap<String, (Value, Sort)>;

fn named<'a>(sites: &'a Sites<'_>, t: &'a TypeExpr) -> Option<&'a str> {
    let TypeExpr::Named {
        path, generic_args, ..
    } = t
    else {
        return None;
    };
    if !generic_args.is_empty() {
        return None;
    }
    sites.resolve(path)
}

fn word(t: &TypeExpr) -> bool {
    matches!(t, TypeExpr::Primitive(PrimType::Int, _))
}

fn family(
    sites: &Sites<'_>,
    types: &BTreeMap<&str, Vec<&TypeDecl>>,
    def: &TypeDecl,
    earlier: &BTreeMap<String, usize>,
    id: usize,
) -> Option<Family> {
    let TypeDeclBody::Struct(fs) = &def.body else {
        return None;
    };
    let [f] = fs.as_slice() else { return None };
    if !matches!(f.optional, FieldOptional::No) || !def.generics.is_empty() {
        return None;
    }
    let tags = named(sites, &f.ty)?;
    let [decl] = types.get(tags)?.as_slice() else {
        return None;
    };
    let TypeDeclBody::Enum(vs) = &decl.body else {
        return None;
    };
    if !decl.generics.is_empty() || vs.is_empty() || vs.len() > 32 {
        return None;
    }
    let mut variants = vec![];
    for v in vs {
        if v.member || v.fields.len() > 8 {
            return None;
        }
        let mut args = vec![];
        for t in &v.fields {
            args.push(if word(t) {
                Sort::Word
            } else {
                let name = named(sites, t)?;
                Sort::Data(if name == def.name.name {
                    id
                } else {
                    *earlier.get(name)?
                })
            });
        }
        variants.push((v.name.name.clone(), args));
    }
    if !variants.iter().any(|(_, ts)| !ts.contains(&Sort::Data(id))) {
        return None;
    }
    Some(Family {
        record: def.name.name.clone(),
        field: f.name.name.clone(),
        tags: tags.to_owned(),
        variants,
    })
}

pub(in crate::proof) fn project(
    programs: &[&Program],
    sites: &Sites<'_>,
    typed: &TypedBodies,
) -> Ir {
    let mut ir = Ir::default();
    let mut types: BTreeMap<&str, Vec<_>> = BTreeMap::new();
    let mut functions: BTreeMap<&str, Vec<_>> = BTreeMap::new();
    for d in programs.iter().flat_map(|p| &p.items) {
        match d {
            TopDecl::Type(t) => types.entry(&t.name.name).or_default().push(t),
            TopDecl::Fn(f) => functions.entry(&f.name.name).or_default().push(f),
            _ => (),
        }
    }
    // Preserve the numbering of self-contained families. Each later
    // layer may embed a fully resolved earlier family in any field.
    // Mutually recursive and unresolved dependencies stay outside the
    // projection without hiding the independent families.
    let mut earlier = BTreeMap::new();
    for _ in 0..32 {
        let start = ir.families.len();
        for (&name, defs) in &types {
            if earlier.contains_key(name) {
                continue;
            }
            if let [t] = defs.as_slice() {
                if let Some(f) = family(sites, &types, t, &earlier, ir.families.len()) {
                    ir.families.push(f);
                }
            }
        }
        if start == ir.families.len() {
            break;
        }
        for (i, f) in ir.families.iter().enumerate().skip(start) {
            earlier.insert(f.record.clone(), i);
        }
    }
    if ir.families.is_empty() {
        return ir;
    }
    let sort = |t: &TypeExpr| -> Option<Sort> {
        if word(t) {
            return Some(Sort::Word);
        }
        let name = named(sites, t)?;
        ir.families
            .iter()
            .position(|f| f.record == name)
            .map(Sort::Data)
    };
    let mut decls = vec![];
    for (name, candidates) in functions {
        let [f] = candidates.as_slice() else { continue };
        if f.id.is_none()
            || f.fallible.is_some()
            || !f.generics.is_empty()
            || f.ffi.is_some()
            || !f.decorators.is_empty()
            || f.rpc.is_some()
            || f.params.is_empty()
            || f.params.len() > super::MAX_INPUTS
            || f.params.iter().any(|p| p.default.is_some())
        {
            continue;
        }
        let Some(result) = f.ret.as_ref().and_then(sort) else {
            continue;
        };
        let Some(inputs) = f
            .params
            .iter()
            .map(|p| sort(&p.ty))
            .collect::<Option<Vec<_>>>()
        else {
            continue;
        };
        ir.symbols.insert(name.to_owned(), decls.len());
        decls.push(*f);
        ir.functions.push(Function {
            name: name.to_owned(),
            inputs,
            result,
            equations: Err(Unsupported("unsupported constructor equations")),
        });
    }
    for (index, f) in decls.iter().enumerate() {
        let reader = Reader {
            ir: &ir,
            sites,
            typed,
            index,
            decls: &decls,
        };
        ir.functions[index].equations = reader.read(f);
    }
    // The entry has no structural signature and cannot be a self call.
    ir.command = command::project(
        programs,
        &Reader {
            ir: &ir,
            sites,
            typed,
            index: decls.len(),
            decls: &decls,
        },
    );
    ir
}

struct Reader<'a, 'b> {
    ir: &'a Ir,
    sites: &'a Sites<'b>,
    typed: &'a TypedBodies,
    index: usize,
    decls: &'a [&'a FnDecl],
}

impl Reader<'_, '_> {
    fn tag(&self, data: usize, path: &QualifiedName) -> Result<usize> {
        let mut owner = path.clone();
        let variant = owner.segments.pop().ok_or(Unsupported("missing variant"))?;
        let ty = &self.ir.families[data];
        if self.sites.resolve(&owner) != Some(ty.tags.as_str()) {
            return Err(Unsupported("unresolved enumeration"));
        }
        ty.variants
            .iter()
            .position(|(n, _)| *n == variant.name)
            .ok_or(Unsupported("unknown variant"))
    }

    fn read(&self, f: &FnDecl) -> Result<Equations> {
        let fun = &self.ir.functions[self.index];
        let mut scope = Scope::new();
        for (i, p) in f.params.iter().enumerate() {
            if scope
                .insert(p.name.name.clone(), (Value::Slot(i), fun.inputs[i]))
                .is_some()
            {
                return Err(Unsupported("duplicate argument"));
            }
        }
        let expr = match (&f.body.stmts[..], &f.body.tail) {
            ([Stmt::Return(Some(e), _)], None) => e,
            ([], Some(e)) => e.as_ref(),
            ([Stmt::If(i), Stmt::Return(Some(other), _)], None) if i.else_block.is_none() => {
                let ([Stmt::Return(Some(yes), _)], None) =
                    (&i.then_block.stmts[..], &i.then_block.tail)
                else {
                    return Err(Unsupported(
                        "a guarded arm must explicitly return its value",
                    ));
                };
                return self
                    .choose(&i.cond, yes, other, fun.result, &scope, TERM_DEPTH)
                    .map(Equations::Return);
            }
            _ => return Err(Unsupported("needs a single pure return")),
        };
        let Expr::Match(m) = expr else {
            return self
                .expr(expr, fun.result, &scope, TERM_DEPTH)
                .map(Equations::Return);
        };
        let Sort::Data(data) = fun.inputs[0] else {
            return Err(Unsupported("needs an inductive first input"));
        };
        let ty = &self.ir.families[data];
        if !matches!(&m.scrutinee,Expr::Field {receiver,name,..}
            if name.name == ty.field && matches!(receiver.as_ref(),Expr::Ident(i) if i.name==f.params[0].name.name))
        {
            return Err(Unsupported(
                "match must inspect the first argument's payload",
            ));
        }
        scope.remove(&f.params[0].name.name);
        let mut cases = vec![None; ty.variants.len()];
        for arm in &m.arms {
            let (Pattern::Constructor { path, args, .. }, MatchArmBody::Expr(body), None) =
                (&arm.pattern, &arm.body, &arm.guard)
            else {
                return Err(Unsupported("needs explicit unguarded constructor arms"));
            };
            let index = self.tag(data, path)?;
            let fields = &ty.variants[index].1;
            if args.len() != fields.len() || cases[index].is_some() {
                return Err(Unsupported("ambiguous constructor arm"));
            }
            let mut locals = scope.clone();
            for (i, p) in args.iter().enumerate() {
                let Pattern::Binding(b) = p else {
                    return Err(Unsupported("expected a field binding"));
                };
                if locals
                    .insert(
                        b.name.clone(),
                        (Value::Slot(fun.inputs.len() + i), fields[i]),
                    )
                    .is_some()
                {
                    return Err(Unsupported("shadowed pattern slot"));
                }
            }
            // The original scrutinee remains a value in this branch.
            // Rebuild it from this arm's exact fields, unless a binder
            // shadows it. A reconstructed value is never a strict child.
            locals
                .entry(f.params[0].name.name.clone())
                .or_insert_with(|| {
                    let fields = (0..fields.len())
                        .map(|i| Value::Slot(fun.inputs.len() + i))
                        .collect();
                    (Value::Construct(data, index, fields), Sort::Data(data))
                });
            cases[index] = Some(self.expr(body, fun.result, &locals, TERM_DEPTH)?);
        }
        Ok(Equations::Cases(
            cases
                .into_iter()
                .collect::<Option<_>>()
                .ok_or(Unsupported("missing constructor arm"))?,
        ))
    }

    fn choose(
        &self,
        test: &Expr,
        yes: &Expr,
        no: &Expr,
        ty: Sort,
        scope: &Scope,
        d: u8,
    ) -> Result<Value> {
        let Expr::Binary {
            op, left, right, ..
        } = test
        else {
            return Err(Unsupported("expected a word comparison"));
        };
        use hale_model::proof::Compare;
        let (op, same, different) =
            match crate::proof::formula::comparison(*op).map_err(Unsupported)? {
                Compare::Ne => (Compare::Eq, no, yes),
                other => (other, yes, no),
            };
        Ok(Value::Branch(
            op,
            Box::new([
                self.expr(left, Sort::Word, scope, d)?,
                self.expr(right, Sort::Word, scope, d)?,
            ]),
            self.expr(same, ty, scope, d)?.into(),
            self.expr(different, ty, scope, d)?.into(),
        ))
    }

    fn expr(&self, e: &Expr, ty: Sort, scope: &Scope, depth: u8) -> Result<Value> {
        let d = depth.checked_sub(1).ok_or(ProjectionIssue::Limit(
            "structural_term_depth",
            TERM_DEPTH.into(),
            TERM_DEPTH.into(),
            usize::from(TERM_DEPTH) + 1,
        ))?;
        match e {
            Expr::If(i) => {
                let Some(ElseBranch::Else(other)) = i.else_block.as_deref() else {
                    return Err(Unsupported("conditional expression needs two pure arms"));
                };
                let ([], Some(yes), [], Some(no)) = (
                    &i.then_block.stmts[..],
                    &i.then_block.tail,
                    &other.stmts[..],
                    &other.tail,
                ) else {
                    return Err(Unsupported(
                        "conditional expression arms must contain just a value",
                    ));
                };
                self.choose(&i.cond, yes, no, ty, scope, d)
            }
            Expr::Literal(Literal::Int(x), _) if ty == Sort::Word => Ok(Value::Lit(*x)),
            Expr::Ident(x) => scope
                .get(&x.name)
                .filter(|(_, t)| *t == ty)
                .map(|(v, _)| v.clone())
                .ok_or(Unsupported("unbound or mistyped slot")),
            Expr::Unary {
                op: UnaryOp::Neg,
                operand,
                ..
            } if ty == Sort::Word => Ok(Value::Binary(
                Op::Sub,
                Value::Lit(0).into(),
                self.expr(operand, ty, scope, d)?.into(),
            )),
            Expr::Unary {
                op: UnaryOp::BitNot,
                operand,
                ..
            } if ty == Sort::Word => Ok(Value::Binary(
                Op::BitXor,
                self.expr(operand, ty, scope, d)?.into(),
                Value::Lit(-1).into(),
            )),
            Expr::Binary {
                op, left, right, ..
            } if ty == Sort::Word => {
                let op = match op {
                    BinOp::Add => Op::Add,
                    BinOp::Sub => Op::Sub,
                    BinOp::Mul => Op::Mul,
                    BinOp::Mod if matches!(right.as_ref(), Expr::Literal(Literal::Int(1..), _)) => {
                        Op::Rem
                    }
                    BinOp::BitAnd => Op::BitAnd,
                    BinOp::BitOr => Op::BitOr,
                    BinOp::BitXor => Op::BitXor,
                    BinOp::Shl | BinOp::Shr
                        if matches!(right.as_ref(), Expr::Literal(Literal::Int(0..=63), _)) =>
                    {
                        if matches!(op, BinOp::Shl) {
                            Op::Shl
                        } else {
                            Op::Shr
                        }
                    }
                    BinOp::Mod => {
                        return Err(Unsupported(
                            "signed remainder needs a positive literal modulus",
                        ))
                    }
                    BinOp::Shl | BinOp::Shr => {
                        return Err(Unsupported("shift count needs a literal from 0 to 63"))
                    }
                    _ => return Err(Unsupported("unsupported binary instruction")),
                };
                Ok(Value::Binary(
                    op,
                    self.expr(left, ty, scope, d)?.into(),
                    self.expr(right, ty, scope, d)?.into(),
                ))
            }
            Expr::Struct { path, inits, .. } => {
                let Sort::Data(data) = ty else {
                    return Err(Unsupported("expected a data result"));
                };
                let def = &self.ir.families[data];
                let [init] = inits.as_slice() else {
                    return Err(Unsupported("expected explicit payload"));
                };
                if self.sites.resolve(path) != Some(def.record.as_str())
                    || init.name.name != def.field
                {
                    return Err(Unsupported("wrong wrapper"));
                }
                let (path, args) = match &init.value {
                    Expr::Path(p) => (p, &[][..]),
                    Expr::Call { callee, args, .. } => {
                        let Expr::Path(p) = callee.as_ref() else {
                            return Err(Unsupported("expected a qualified constructor"));
                        };
                        (p, args.as_slice())
                    }
                    _ => return Err(Unsupported("needs a variant value")),
                };
                let tag = self.tag(data, path)?;
                Ok(Value::Construct(
                    data,
                    tag,
                    self.arguments(args, &def.variants[tag].1, scope, d)?,
                ))
            }
            Expr::Call {
                id, callee, args, ..
            } => {
                let Expr::Ident(c) = callee.as_ref() else {
                    return Err(Unsupported("needs a direct free function"));
                };
                let i = *self
                    .ir
                    .symbols
                    .get(&c.name)
                    .ok_or(Unsupported("missing structural signature"))?;
                let f = &self.ir.functions[i];
                if id.is_none()
                    || f.result != ty
                    || scope.contains_key(&c.name)
                    || !self
                        .typed
                        .omitted_args()
                        .calls_at(id.0, &[])
                        .is_some_and(|rs| {
                            rs.len() == 1
                                && rs.iter().all(|r| {
                                    r.from.is_none() && r.callee == Some(self.decls[i].id.0)
                                })
                        })
                {
                    return Err(Unsupported("unresolved structural call"));
                }
                let arguments = self.arguments(args, &f.inputs, scope, d)?;
                if i == self.index
                    && !matches!(arguments.first(),Some(Value::Slot(x)) if *x>=f.inputs.len() && matches!(f.inputs[0],Sort::Data(_)))
                {
                    return Err(Unsupported("recursion must descend to an immediate child"));
                }
                Ok(Value::Apply(i, arguments))
            }
            _ => Err(Unsupported("unsupported equation term")),
        }
    }

    fn arguments(&self, args: &[Expr], types: &[Sort], scope: &Scope, d: u8) -> Result<Vec<Value>> {
        if args.len() != types.len() {
            return Err(Unsupported("needs explicit arguments"));
        }
        args.iter()
            .zip(types)
            .map(|(x, t)| self.expr(x, *t, scope, d))
            .collect()
    }
}
