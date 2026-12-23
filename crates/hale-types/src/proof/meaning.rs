//! Read the checker’s ordinary value domains alongside proof bodies. Signatures
//! use the same minted declarations as calls. The only unit algebra here is
//! expressing already resolved scales and origins in one reference unit.
use crate::{
    listener_window::{visit_block, Visited},
    model_builder::ModelInputs,
    placement::SiteUniverse,
    resolve::TopScope,
    symbol::{Bundle, TopSymbol, TypeKind},
    ty::Ty,
    typed_bodies::{self as checked, Discharge, SiteKind},
    unit_graph::{Denom, Ratio as Factor},
    unit_values::ScalarTypes,
    units::{RoundPolicy, ScalarKindRow, UnitRows},
};
use hale_model::{proof::meaning::*, FunctionId, ProvenanceId, Topic, TopicId};
use hale_syntax::{
    ast::{FnDecl, LocusMember, NodeId, PrimType, TopDecl},
    Span,
};
use num_rational::BigRational;

/// Keep the tree from the declaration independent of any later inlining
/// or arithmetic projection. Equal spans and types do not identify an
/// operator. A single result has no intervening binders or assignments.
fn returned(f: &FnDecl, sig: &Signature) -> Option<Returned> {
    use hale_model::proof::Term;
    use hale_syntax::ast::{BinOp, Expr, Stmt, UnaryOp};
    fn term(e: &Expr, sig: &Signature, depth: u8) -> Option<Term> {
        let d = depth.checked_sub(1)?;
        let sub = |e| term(e, sig, d).map(Box::new);
        Some(match e {
            Expr::Ident(x) => Term::Arg(sig.params.iter().position(|p| p.name == x.name)?),
            Expr::Literal(hale_syntax::ast::Literal::Int(n), _) => Term::Lit(*n),
            Expr::Unary {
                op: UnaryOp::Neg,
                operand,
                ..
            } => Term::Neg(sub(operand)?),
            Expr::Binary {
                op, left, right, ..
            } => match op {
                BinOp::Add => Term::Add(sub(left)?, sub(right)?),
                BinOp::Sub => Term::Sub(sub(left)?, sub(right)?),
                BinOp::Mul => Term::Mul(sub(left)?, sub(right)?),
                _ => return None,
            },
            _ => return None,
        })
    }
    let expr = match (&f.body.stmts[..], f.body.tail.as_deref()) {
        ([Stmt::Return(Some(e), _)], None) | ([], Some(e)) => e,
        _ => return None,
    };
    if let Some(value) = term(expr, sig, 128) {
        return Some(Returned::Expression(value));
    }
    let call = match expr {
        Expr::Or { inner, .. } => &**inner,
        _ => expr,
    };
    let Expr::Call {
        callee, args, id, ..
    } = call
    else {
        return None;
    };
    let input = match (&**callee, &args[..]) {
        (Expr::Field { receiver, name, .. }, [_]) if name.name == "in" => &**receiver,
        (Expr::Ident(_) | Expr::Path(_), [value]) => value,
        _ => return None,
    };
    Some(Returned::Cast {
        site: id.0,
        input: term(input, sig, 128)?,
    })
}

fn rounding(policy: RoundPolicy) -> Rounding {
    match policy {
        RoundPolicy::Floor => Rounding::Floor,
        RoundPolicy::Ceil => Rounding::Ceil,
        RoundPolicy::Trunc => Rounding::Trunc,
        RoundPolicy::HalfEven => Rounding::HalfEven,
        RoundPolicy::HalfUp => Rounding::HalfUp,
    }
}

fn carrier(p: PrimType) -> Option<Carrier> {
    let (bits, signed) = match p {
        PrimType::U256 | PrimType::I256 => (256, p == PrimType::I256),
        _ => p.machine_int()?,
    };
    let overflow = if p == PrimType::Int {
        Overflow::Wrap
    } else {
        Overflow::Violate
    };
    Some(Carrier {
        bits,
        signed,
        overflow,
    })
}

fn ratio(value: &Factor) -> Ratio {
    Ratio {
        numerator: value.numerator().to_string(),
        denominator: value.denominator().to_string(),
    }
}

struct Reader<'a> {
    rows: &'a UnitRows,
    top: &'a TopScope,
    types: ScalarTypes<'a>,
    source: &'a mut dyn FnMut(Span) -> ProvenanceId,
    out: Meanings,
}

impl Reader<'_> {
    /// Reuse the operator checker's nominal roots, inherited policy, exact
    /// denominator, origin frame and synthesized meet denominations.
    fn scalar(&mut self, ty: &Ty) -> Option<Scalar> {
        let index = self.types.index(ty);
        let quantity = self.types.quantity(ty);
        let i = index.or_else(|| quantity.as_ref().map(|q| q.row))?;
        let rows = self.rows;
        let row = &rows.scalars[i];
        let name = |i: usize| rows.scalars[i].name.clone();
        let mut scalar = Scalar {
            declaration: row.name.clone(),
            provenance: (row.site.universe == SiteUniverse::User).then(|| (self.source)(row.span)),
            carrier: carrier(row.int)?,
            kind: match row.kind {
                ScalarKindRow::Quantity => Kind::Quantity,
                ScalarKindRow::Point => Kind::Point,
                ScalarKindRow::Identity => Kind::Identity,
                ScalarKindRow::Range => Kind::Range,
            },
            parent: row.parent.map(name),
            identity: index.and_then(|j| self.types.identity_root(j)).map(name),
            range: index.and_then(|j| self.types.range(j)),
            principal: false,
            of: row.of.map(name),
            dimension: None,
            unit: None,
            multiple: None,
            scale: None,
            frame: None,
            origin: None,
            rounding: None,
        };
        if let Some(q) = quantity {
            let reference = rows.units.get(q.component)?;
            let unit = rows.units.iter().find(|u| u.site == q.denom.unit)?;
            let factor = |d: &Denom| {
                if reference.dimensionless {
                    rows.pure_value(d)
                } else {
                    self.types.factor(
                        d,
                        &Denom {
                            unit: reference.site,
                            multiple: Factor::one(),
                        },
                    )
                }
            };
            scalar.dimension = Some(if reference.dimensionless {
                "1".into()
            } else {
                reference.name.clone()
            });
            scalar.unit = Some(unit.name.clone());
            scalar.multiple = Some(ratio(&q.denom.multiple));
            scalar.scale = Some(ratio(&factor(&q.denom)?));
            scalar.principal = row.principal && !q.synthesized;
            scalar.range = q.range;
            scalar.rounding = q.policy.map(rounding);
            if q.synthesized {
                scalar.parent = None;
                scalar.of = Some(name(q.base));
            }
            if scalar.kind == Kind::Point {
                let frame = &rows.scalars[q.base];
                let scale = factor(frame.denomination.as_ref()?)?;
                let origin = match (&frame.origin, &frame.written.origin) {
                    (Some(value), _) => {
                        value
                            * BigRational::new(
                                scale.numerator().clone(),
                                scale.denominator().clone(),
                            )
                    }
                    (None, None) => BigRational::from_integer(0.into()),
                    (None, Some(_)) => return None,
                };
                scalar.frame = Some(name(q.base));
                scalar.origin = Some(Ratio {
                    numerator: origin.numer().to_string(),
                    denominator: origin.denom().to_string(),
                });
            }
        }
        Some(scalar)
    }

    fn meaning(&mut self, ty: &Ty) -> Meaning {
        let name = match ty {
            Ty::Prim(PrimType::Time | PrimType::Duration) => ty.display(),
            Ty::Prim(PrimType::Bool) => return Meaning::Bool,
            Ty::Prim(PrimType::Float) => return Meaning::Float,
            Ty::Prim(PrimType::Decimal(scale)) => return Meaning::Decimal(*scale),
            Ty::Prim(p) => return carrier(*p).map_or(Meaning::Unknown, Meaning::Integer),
            Ty::Named(n) => {
                match self.top.lookup(n) {
                    Some(TopSymbol::Type(t)) if matches!(t.kind, TypeKind::Struct(_)) => {
                        return Meaning::Record(n.clone())
                    }
                    Some(TopSymbol::Type(t)) if matches!(t.kind, TypeKind::Enum(_)) => {
                        return Meaning::Enum(n.clone())
                    }
                    Some(TopSymbol::Locus(_)) => return Meaning::Locus(n.clone()),
                    _ => {}
                }
                n.clone()
            }
            Ty::Unit => return Meaning::Unit,
            Ty::Array(t, n) => return Meaning::Array(Box::new(self.meaning(t)), *n),
            Ty::Bounded(t, n) => return Meaning::Bounded(Box::new(self.meaning(t)), *n),
            Ty::Tuple(parts) => {
                return Meaning::Tuple(parts.iter().map(|t| self.meaning(t)).collect())
            }
            _ => return Meaning::Unknown,
        };
        if !self.out.scalars.contains_key(&name) {
            let Some(s) = self.scalar(ty) else {
                return Meaning::Unknown;
            };
            self.out.scalars.insert(name.clone(), s);
        }
        Meaning::Scalar(name)
    }

    fn slot(&mut self, name: &str, ty: &Ty, span: Span) -> Slot {
        Slot {
            name: name.to_owned(),
            ty: self.meaning(ty),
            provenance: (self.source)(span),
        }
    }

    fn conversion(
        &mut self,
        key: &checked::ConversionSite,
        row: &checked::ConversionRow,
    ) -> Conversion {
        let site = match key.kind {
            SiteKind::Cast(id) => Site::Cast(id),
            SiteKind::Operator { .. } => Site::Operator,
            SiteKind::Value { .. } => Site::Value,
            SiteKind::Divide { .. } => Site::Divide,
            SiteKind::Printed { .. } => Site::Printed,
        };
        let kind = match row.kind {
            checked::ConversionKind::Widening => ConversionKind::Widening,
            checked::ConversionKind::Narrowing => ConversionKind::Narrowing,
            checked::ConversionKind::Total => ConversionKind::Total,
        };
        let policy = row.policy.map(|p| match p {
            Discharge::Substitute => Policy::Substitute,
            Discharge::Clamp => Policy::Clamp,
            Discharge::Wrap => Policy::Wrap,
            Discharge::Handler => Policy::Handler,
            Discharge::Raise => Policy::Raise,
            Discharge::Fail => Policy::Fail,
            Discharge::Discard => Policy::Discard,
            Discharge::Round { policy, from_type } => Policy::Round {
                policy: rounding(policy),
                from_type,
            },
        });
        Conversion {
            provenance: (self.source)(row.span),
            start: row.span.start.0,
            end: row.span.end.0,
            path: key.path.clone(),
            site,
            from: self.meaning(&row.from),
            to: self.meaning(&row.to),
            kind,
            range: row.range,
            policy,
            scale: row.scale.as_ref().map(|s| ratio(&s.factor)),
            offset: row.scale.as_ref().map_or(0, |s| s.offset),
            count: row.count,
            split: row.split,
            printed: row.printed.clone(),
        }
    }

    fn function(
        &mut self,
        f: &FnDecl,
        id: FunctionId,
        owner: Option<&str>,
        typed: &checked::TypedBodies,
        view: Option<&checked::ViewTypes>,
    ) {
        if !f.generics.is_empty() {
            return;
        }
        let (name, params, ret, error) = match owner {
            Some(owner) => {
                let Some(TopSymbol::Locus(l)) = self.top.lookup(owner) else {
                    return;
                };
                let mut candidates = l.methods.iter().filter(|m| m.name == f.name.name);
                let Some(m) = candidates.next() else { return };
                if candidates.next().is_some() {
                    return;
                }
                (
                    format!("{owner}::{}", m.name),
                    m.params.iter().collect::<Vec<_>>(),
                    &m.ret,
                    &m.fallible,
                )
            }
            None => {
                let Some(TopSymbol::Fn(sig)) = self.top.lookup(&f.name.name) else {
                    return;
                };
                (
                    sig.name.clone(),
                    sig.params.iter().map(|(_, ty)| ty).collect(),
                    &sig.ret,
                    &sig.fallible,
                )
            }
        };
        if params.len() != f.params.len() || f.fallible.is_some() != error.is_some() {
            return;
        }
        let sig = Signature {
            name,
            provenance: (self.source)(f.span),
            params: f
                .params
                .iter()
                .zip(params)
                .map(|(p, ty)| self.slot(&p.name.name, ty, p.ty.span()))
                .collect(),
            result: self.slot(
                "result",
                ret,
                f.ret.as_ref().map_or(f.name.span, |t| t.span()),
            ),
            error: f
                .fallible
                .as_ref()
                .zip(error.as_ref())
                .map(|(t, e)| self.slot("error", e, t.span())),
        };
        let result = returned(f, &sig);
        self.out.functions.insert(id, sig);
        let expression = |out: &mut Meanings, start, end, ty: Meaning| {
            out.expressions
                .entry((id, start, end))
                .and_modify(|old| {
                    if *old != ty {
                        *old = Meaning::Unknown;
                    }
                })
                .or_insert(ty);
        };
        if let Some(view) = view {
            visit_block(&f.body, &mut |v| {
                if let Visited::Expr(e) = v {
                    let span = e.span();
                    if let Some(ty) = view.typed(e) {
                        let ty = self.meaning(ty);
                        expression(&mut self.out, span.start.0, span.end.0, ty);
                    }
                }
            });
        }
        if let Some(body) = typed.body(f.id) {
            for (site, row) in &body.conversions {
                let conversion = self.conversion(site, row);
                if conversion.path.is_empty()
                    && matches!(conversion.site, Site::Operator | Site::Divide)
                {
                    expression(
                        &mut self.out,
                        conversion.start,
                        conversion.end,
                        conversion.to.clone(),
                    );
                }
                self.out.conversions.entry(id).or_default().push(conversion);
            }
        }
        if let Some(result) = result {
            if let Returned::Cast { site, .. } = &result {
                if !self.out.conversions.get(&id).is_some_and(|rows| {
                    rows.iter()
                        .any(|c| c.site == Site::Cast(*site) && c.path.is_empty())
                }) {
                    return;
                }
            }
            self.out.returns.insert(id, result);
        }
    }
}

pub(crate) fn derive(
    bundle: &Bundle<'_>,
    inputs: &ModelInputs<'_>,
    topics: &[Topic],
    function: impl Fn(NodeId) -> Option<FunctionId>,
    mut source: impl FnMut(Span) -> ProvenanceId,
) -> Meanings {
    let top = inputs.top;
    let typed = inputs.typed_bodies;
    let mut reader = Reader {
        rows: inputs.units,
        top,
        types: ScalarTypes::new(inputs.units, top),
        source: &mut source,
        out: Meanings::default(),
    };
    for scalar in &inputs.units.scalars {
        reader.meaning(&scalar.ty());
    }
    for (i, topic) in topics.iter().enumerate() {
        let Some(TopSymbol::Topic(t)) = top.lookup(&topic.name) else {
            continue;
        };
        let id = TopicId(i as u32);
        let slot = reader.slot(&topic.name, &t.payload, t.span);
        reader.out.topics.insert(id, slot);
        if let Some(key) = &topic.key {
            if t.keyed_by.as_ref() == Some(&key.field) {
                reader.out.keys.insert(id, key.field.clone());
            }
        }
    }
    for (name, program) in &bundle.programs {
        let views = typed.views().get(name);
        for (i, item) in program.items.iter().enumerate() {
            let view = views.and_then(|v| v.get(i)).map(|v| v.as_ref());
            let add = |r: &mut Reader<'_>, f: &FnDecl, owner| {
                if let Some(id) = function(f.id) {
                    r.function(f, id, owner, typed, view);
                }
            };
            match item {
                TopDecl::Type(t) if t.generics.is_empty() => {
                    let Some(TopSymbol::Type(info)) = top.lookup(&t.name.name) else {
                        continue;
                    };
                    if let TypeKind::Enum(cases) = &info.kind {
                        let variants = cases
                            .iter()
                            .map(|v| Variant {
                                name: v.name.clone(),
                                provenance: (reader.source)(v.span),
                                fields: v.fields.iter().map(|ty| reader.meaning(ty)).collect(),
                            })
                            .collect();
                        reader.out.enums.insert(info.name.clone(), variants);
                        continue;
                    }
                    let TypeKind::Struct(fields) = &info.kind else {
                        continue;
                    };
                    let slots = fields
                        .iter()
                        .map(|f| (f.name.clone(), reader.slot(&f.name, &f.ty, f.span)))
                        .collect();
                    reader.out.records.insert(info.name.clone(), slots);
                }
                TopDecl::Locus(l) if l.generics.is_empty() => {
                    let Some(TopSymbol::Locus(info)) = top.lookup(&l.name.name) else {
                        continue;
                    };
                    let slots = info
                        .params
                        .iter()
                        .map(|p| (p.name.clone(), reader.slot(&p.name, &p.ty, p.span)))
                        .collect();
                    reader.out.loci.insert(info.name.clone(), slots);
                    for member in &l.members {
                        if let LocusMember::Fn(f) = member {
                            add(&mut reader, f, Some(&l.name.name));
                        }
                    }
                }
                TopDecl::Fn(f) => add(&mut reader, f, None),
                _ => {}
            }
        }
    }
    reader.out
}
