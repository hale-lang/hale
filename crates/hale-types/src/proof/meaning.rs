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

#[cfg(test)]
mod tests {
    use super::*;
    use hale_frontend::snapshot::{Config, Snapshot};
    use hale_model::ApplicationModel;

    fn model(src: &str) -> ApplicationModel {
        let program = hale_syntax::parse_source(src).expect("ordinary Hale");
        let Ok(snap) = Snapshot::from_program(program, vec![], Config::check(true, false)) else {
            panic!("snapshot")
        };
        snap.demand_model().expect("well typed").clone()
    }

    fn fraction(n: &str, d: &str) -> Option<Ratio> {
        Some(Ratio {
            numerator: n.into(),
            denominator: d.into(),
        })
    }

    #[test]
    fn quantity_operators_use_the_checked_result_and_same_nominal_domain() {
        let src = r#"
            unit cent;
            unit USD = 100 cent;
            type Money = quantity Int in cent;
            type Cash = Money;
            type Dollars = Money in USD { round: half_even; }
            fn total(x: Cash, y: Money) -> Money { return x + y; }
            fn report(v: Money) -> Dollars { return Dollars(v); }
            fn main() {}
        "#;
        let model = model(src);
        let m = &model.analyses.proof_bodies.meanings;
        let (&id, total) = m.functions.iter().find(|(_, s)| s.name == "total").unwrap();
        assert_eq!(total.result.ty, Meaning::Scalar("Money".into()));
        assert_eq!(total.params[0].ty, total.result.ty);
        assert_eq!(total.params[1].ty, total.result.ty);
        assert_ne!(total.params[0].provenance, total.params[1].provenance);
        let domain = m.arithmetic(&total.result).unwrap();
        assert_eq!(domain.carrier, Carrier::INT);
        let money = domain.scalar.unwrap();
        assert_eq!(money.kind, Kind::Quantity);
        assert_eq!(money.dimension.as_deref(), Some("cent"));
        assert_eq!(money.scale, fraction("1", "1"));
        let start = src.find("x + y").unwrap() as u32;
        assert_eq!(m.expression(id, start, start + 5), Some(&total.result.ty));
        assert_eq!(
            m.expression(id, start, start + 1),
            Some(&total.params[0].ty)
        );
        let (&fid, report) = m
            .functions
            .iter()
            .find(|(_, s)| s.name == "report")
            .unwrap();
        assert_eq!(m.expression(fid, start, start + 5), None);
        let target = m.scalar(&report.result.ty).unwrap();
        assert_eq!(target.scale, fraction("100", "1"));
        assert_eq!(target.rounding, Some(Rounding::HalfEven));
        let cast = m.conversions[&fid]
            .iter()
            .find(|c| matches!(c.site, Site::Cast(_)))
            .unwrap();
        assert_eq!(cast.to, report.result.ty);
        assert_eq!(cast.kind, ConversionKind::Narrowing);
        assert_eq!(cast.scale, fraction("1", "100"));
        assert_eq!(
            cast.policy,
            Some(Policy::Round {
                policy: Rounding::HalfEven,
                from_type: true
            })
        );
    }

    #[test]
    fn keys_and_calls_keep_distinct_domains_through_composite_fields() {
        let model = model(
            r#"
            type RequestId = distinct Int;
            type Other = distinct Int;
            type Alias = RequestId;
            type Envelope { id: Alias; }
            type Outer { payload: Envelope; }
            topic Requests { payload: Envelope; keyed_by id; }
            fn read_key(m: Outer) -> RequestId { return m.payload.id; }
            fn keep(k: RequestId) -> RequestId { return k; }
            fn project(m: Outer) -> RequestId { return keep(read_key(m)); }
            fn other(k: Other) -> Other { return k; }
            fn main() {}
        "#,
        );
        let m = &model.analyses.proof_bodies.meanings;
        let key = m.topic_key(TopicId(0)).unwrap();
        assert_eq!(key.ty, Meaning::Scalar("RequestId".into()));
        let project = m.signature("project").unwrap();
        assert_eq!(&project.result.ty, &key.ty);
        assert_eq!(
            m.field(&project.params[0].ty, &["payload", "id"]),
            Some(key)
        );
        assert_eq!(m.field(&project.params[0].ty, &["id"]), None);
        let other = m.signature("other").unwrap();
        assert_ne!(other.result.ty, key.ty);
        assert_eq!(m.carrier(&other.result.ty), m.carrier(&key.ty));
        assert_eq!(m.carrier(&key.ty), Some(Carrier::INT));
        assert!(m.arithmetic(key).is_none());
        assert!(m.carrier(&Meaning::Unknown).is_none());
        assert!(m.carrier(&Meaning::Scalar("missing".into())).is_none());
        assert!(m.topic_key(TopicId(100)).is_none());
    }

    #[test]
    fn identity_refinements_and_checked_carriers_are_separate() {
        let model = model(
            r#"
            type Port = distinct U16;
            type Endpoint = Port { range: 0..255; }
            type Index = U8 { range: 0..32; }
            fn restrict(n: U8) -> Index { return Index(n) or clamp; }
            fn select_key(n: Endpoint) -> Endpoint { return n; }
            fn main() {}
        "#,
        );
        let m = &model.analyses.proof_bodies.meanings;
        let slot = &m.signature("select_key").unwrap().result;
        assert!(m.arithmetic(slot).is_none());
        let ty = m.scalar(&slot.ty).unwrap();
        assert_eq!(ty.identity.as_deref(), Some("Port"));
        assert_eq!(ty.range, Some((0, 255)));
        assert_eq!(ty.carrier.bits, 16);
        let index = m
            .arithmetic(&m.signature("restrict").unwrap().result)
            .unwrap();
        assert_eq!(
            index.carrier,
            Carrier {
                bits: 8,
                signed: false,
                overflow: Overflow::Violate
            }
        );
        assert!(m
            .conversions
            .values()
            .flatten()
            .any(|c| c.policy == Some(Policy::Clamp) && c.range == Some((0, 32))));
    }

    #[test]
    fn origins_ratios_and_scale_shifts_are_exact() {
        let model = model(
            r#"
            unit mK;
            unit K = 1000 mK;
            unit bp = 1/10000;
            type Rate = quantity Int in bp;
            type Delta = quantity Int in mK;
            type Kelvin = point Delta;
            type Celsius = point Delta { origin: 273_150 mK; }
            fn translate(c: Celsius) -> Kelvin { return Kelvin(c); }
            fn main() {}
        "#,
        );
        let m = &model.analyses.proof_bodies.meanings;
        assert_eq!(m.scalars["Rate"].scale, fraction("1", "10000"));
        assert_eq!(m.scalars["Celsius"].origin, fraction("273150", "1"));
        assert_eq!(m.scalars["Kelvin"].origin, fraction("0", "1"));
        assert!(m.conversions.values().flatten().any(|c| c.offset == 273150));
    }

    #[test]
    fn unsupported_inputs_and_defaults_never_acquire_an_integer_domain() {
        let model = model(
            r#"
            interface Source { fn value() -> Int; }
            type BatchId = distinct Int;
            type Row { key: BatchId = BatchId(7); }
            type Pair { first: Row = Row {}; second: Row = Row {}; }
            fn ask(s: Source) -> Int { return s.value(); }
            fn main() { let p = Pair {}; println(Int(p.first.key)); }
        "#,
        );
        let m = &model.analyses.proof_bodies.meanings;
        let ask = m.signature("ask").unwrap();
        assert_eq!(ask.params[0].ty, Meaning::Unknown);
        assert!(m.carrier(&ask.params[0].ty).is_none());
        assert_eq!(m.carrier(&ask.result.ty), Some(Carrier::INT));
        let (&id, _) = m.functions.iter().find(|(_, s)| s.name == "main").unwrap();
        let defaults = m.conversions[&id]
            .iter()
            .filter(|c| !c.path.is_empty())
            .collect::<Vec<_>>();
        assert_eq!(defaults.len(), 2);
        assert_ne!(defaults[0].path, defaults[1].path);
        assert_eq!(defaults[0].site, defaults[1].site);
        assert_eq!(defaults[0].to, Meaning::Scalar("BatchId".into()));
        assert_eq!(m.expression(id, defaults[0].start, defaults[0].end), None);
    }

    #[test]
    fn the_selected_method_supplies_the_receiver_fields_and_failure_channel() {
        let model = model(
            r#"
            type Sensor = distinct Int;
            type RangeCode = Int { range: 1..12; }
            locus Device {
                params { serial: Sensor = 1; }
                fn classify(n: Int) -> RangeCode fallible(RangeError) {
                    let code = RangeCode(n) or raise;
                    return code;
                }
            }
            locus Backup {
                fn classify(n: Sensor) -> Sensor { return n; }
            }
            fn main() {}
        "#,
        );
        let m = &model.analyses.proof_bodies.meanings;
        let a = m.signature("Device::classify").unwrap();
        let b = m.signature("Backup::classify").unwrap();
        assert_ne!(a.params[0].ty, b.params[0].ty);
        assert!(m.signature("classify").is_none());
        assert!(a.error.is_some());
        assert!(b.error.is_none());
        let serial = m
            .field(&Meaning::Locus("Device".into()), &["serial"])
            .unwrap();
        assert_eq!(serial.ty, b.result.ty);
        assert_ne!(serial.provenance, b.result.provenance);
    }

    #[test]
    fn recursive_variant_payloads_are_scoped_and_keep_their_domains() {
        let src = include_str!("../../../../tests/lean/verification/variant_domains.hl");
        let checked = model(src);
        let m = &checked.analyses.proof_bodies.meanings;
        let bus = &m.signature("deliver").unwrap().params[0].ty;
        let event = &m.field(bus, &["head"]).unwrap().ty;
        let payment = m.variant(event, "Accepted").unwrap();
        assert_eq!(&payment.fields[2], bus);
        let serial = &payment.fields[0];
        let amount = &payment.fields[1];
        assert_eq!(
            m.scalar(serial).unwrap().identity.as_deref(),
            Some("OrderId")
        );
        assert_eq!(m.scalar(amount).unwrap().unit.as_deref(), Some("cent"));
        assert_eq!(m.carrier(serial), m.carrier(amount));
        assert_ne!(serial, amount);
        assert!(m.variant(event, "Empty").unwrap().fields.is_empty());
        assert!(m.variant(bus, "Accepted").is_none());
        assert!(m.variant(event, "Other").is_none());
        let reply = &m.signature("deliver").unwrap().result.ty;
        let result = m.variant(reply, "Accepted").unwrap();
        assert_ne!(payment.provenance, result.provenance);
        assert_eq!(result.fields.len(), 1);
        assert_ne!(result.fields[0], *serial);
        assert_eq!(m.carrier(&result.fields[0]), m.carrier(serial));
        let changed = model(
            &src.replace("Accepted(OrderId,", "Accepted(RouteId,")
                .replace("OrderId(7)", "RouteId(7)"),
        );
        let other = &changed.analyses.proof_bodies.meanings;
        let alternate = other.variant(event, "Accepted").unwrap();
        assert_ne!(alternate.fields[0], *serial);
        assert_eq!(alternate.fields[1], *amount);
    }

    #[test]
    fn exported_words_without_claims_keep_the_checked_operation_site() {
        let src = "@export fn plus(a: Int, b: Int) -> Int { return a + b; } fn main() {}";
        let exported = model(src);
        let m = &exported.analyses.proof_bodies.meanings;
        let (&id, plus) = m.functions.iter().find(|(_, s)| s.name == "plus").unwrap();
        let word = Meaning::Integer(Carrier::INT);
        assert_eq!(plus.result.ty, word);
        assert!(plus.params.iter().all(|p| p.ty == word));
        let start = src.find("a + b").unwrap() as u32;
        assert_eq!(m.expression(id, start, start + 5), Some(&word));
        let ordinary = model(src.trim_start_matches("@export "));
        let inactive = &ordinary.analyses.proof_bodies.meanings;
        assert!(inactive.functions.is_empty());
        assert!(inactive.expressions.is_empty());
    }
}
