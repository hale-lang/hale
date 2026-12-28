//! Signed field invariants and two-state laws. Constructors are roots.
//! One assignment is one transition. A write is evaluated from arbitrary
//! pre-state and arguments, without assuming a particular caller.
mod child;
mod service;
use super::{decide, execute::Evaluator, Evidence, Refusal};
pub(super) mod bounded;
use crate::listener_window::{for_each_expression_root, visit_block, visit_expr, Root, Visited};
use hale_model::{
    proof::{Condition, Formula, Reference, StateMachine, Term, Write},
    ApplicationModel, EntityRef,
};
use hale_syntax::ast::*;
use std::collections::{BTreeMap, BTreeSet};
use Refusal::{Invalid, Missing, Violated};
pub(super) mod records;

#[derive(Default)]
pub(super) struct Sites<'a> {
    renames: &'a [(Vec<String>, String)],
    pub(super) loci: BTreeMap<&'a str, Vec<&'a LocusDecl>>,
    sends: Vec<(hale_syntax::Span, &'a Expr)>,
    pub(super) types: BTreeMap<&'a str, Vec<&'a TypeDecl>>,
    outside_records: BTreeSet<&'a str>,
    outside_lists: BTreeSet<&'a str>,
    indirect_fields: BTreeSet<&'a str>,
    pub(super) literals: BTreeMap<&'a str, Vec<&'a [StructInit]>>,
    pub(super) external: BTreeSet<&'a str>,
    pub(super) callers: BTreeMap<NodeId, (Vec<String>, Write)>,
}

impl<'a> Sites<'a> {
    // Canonical names are the same post-merge symbols used to key
    // declarations. Dropping a qualifier loses imported overrides and
    // can also attach them to an unrelated local locus of the same name.
    pub(super) fn resolve<'p>(&'p self, path: &'p QualifiedName) -> Option<&'p str> {
        Self::resolve_with(self.renames, path)
    }

    pub(super) fn imported<'p>(
        renames: &'p [(Vec<String>, String)],
        path: &QualifiedName,
    ) -> Result<&'p str, &'static str> {
        // The complete path includes the seed-scoped alias. A
        // local function of the same spelling is never a fallback.
        let mut symbols = renames.iter().filter_map(|(parts, symbol)| {
            parts
                .iter()
                .eq(path.segments.iter().map(|s| &s.name))
                .then_some(symbol.as_str())
        });
        let name = symbols.next().ok_or("no resolved imported function")?;
        if symbols.any(|other| other != name) {
            return Err("ambiguous import");
        }
        Ok(name)
    }

    pub(super) fn imported_function(&self, path: &QualifiedName) -> Result<&str, &'static str> {
        Self::imported(self.renames, path)
    }

    fn resolve_with<'p>(
        renames: &'p [(Vec<String>, String)],
        path: &'p QualifiedName,
    ) -> Option<&'p str> {
        if let [id] = path.segments.as_slice() {
            return Some(&id.name);
        }
        renames
            .iter()
            .find(|(key, _)| {
                key.iter()
                    .map(String::as_str)
                    .eq(path.segments.iter().map(|id| id.name.as_str()))
            })
            .map(|(_, raw)| raw.as_str())
    }

    pub fn collect(programs: &[&'a Program], renames: &'a [(Vec<String>, String)]) -> Self {
        Self::collect_with_ordered_writes(programs, renames, &BTreeSet::new())
    }

    // Only the lifecycle reader accounts for these individual stores
    // as ordered barriers and invalidates the affected slots. All state
    // and method consumers retain the whole-program alias guard.
    pub(super) fn collect_with_ordered_writes(
        programs: &[&'a Program],
        renames: &'a [(Vec<String>, String)],
        ordered: &BTreeSet<u32>,
    ) -> Self {
        let mut sites = Self {
            renames,
            ..Self::default()
        };
        for p in programs {
            for d in &p.items {
                if let TopDecl::Locus(l) = d {
                    sites.loci.entry(&l.name.name).or_default().push(l);
                }
                if let TopDecl::Type(t) = d {
                    sites.types.entry(&t.name.name).or_default().push(t);
                }
            }
            let mut collect = |v: Visited<'a>| match v {
                Visited::Stmt(Stmt::Send { value, span, .. }) => sites.sends.push((*span, value)),
                Visited::Expr(e @ Expr::Call { .. }) => {
                    if let Some(field) = bounded::external(e) {
                        sites.outside_lists.insert(field);
                    }
                }
                Visited::Expr(Expr::Struct { path, inits, .. }) => {
                    if let Some(name) = Self::resolve_with(renames, path) {
                        sites.literals.entry(name).or_default().push(inits);
                    }
                }
                Visited::Stmt(Stmt::Assign { id: site, target, .. })
                    if target.head.name != "self" || target.tail.len() != 1 =>
                {
                    if let Some(LValueSeg::Field(id)) = target.tail.last() {
                        sites.external.insert(&id.name);
                        // Unlike a local copy, a record parameter can
                        // alias a caller's field. The receiver may have
                        // a different name at every intervening call.
                        if target.head.name != "self" && !ordered.contains(&site.0) {
                            sites.indirect_fields.insert(&id.name);
                        }
                        // A write through another receiver can change a
                        // nested slot even though its last name is a leaf.
                        if let [.., LValueSeg::Field(row), LValueSeg::Field(_)] = &target.tail[..] {
                            if target.head.name != "self" || target.tail.len() != 2 {
                                sites.outside_records.insert(&row.name);
                            }
                        }
                    }
                }
                _ => {}
            };
            for_each_expression_root(&p.items, &mut |root| match root {
                Root::Expr(e) => visit_expr(e, &mut collect),
                Root::Block(b) => visit_block(b, &mut collect),
            });
        }
        sites
    }

    pub(super) fn list(&self, name: &str, elem: &TypeExpr, cap: usize, init: &ParamInit) -> Result<(), &'static str> {
        if !matches!(elem, TypeExpr::Primitive(PrimType::Int, _))
            || !matches!(init, ParamInit::Inferred)
            || !(1..=16).contains(&cap)
            || self.outside_lists.contains(name)
            || self.outside_lists.contains("")
        {
            return Err("needs an unaliased empty bounded[Int; 1..16] field");
        }
        Ok(())
    }

    pub fn sent_fields(&self, site: hale_syntax::Span) -> Option<BTreeMap<String, i64>> {
        let mut hits = self
            .sends
            .iter()
            .filter(|(s, _)| s.start <= site.start && s.end >= site.end);
        let (_, Expr::Struct { inits, .. }) = hits.next()? else {
            return None;
        };
        if hits.next().is_some() {
            return None;
        }
        Some(
            inits
                .iter()
                .filter_map(|i| match &i.value {
                    Expr::Literal(Literal::Int(n), _) => Some((i.name.name.clone(), *n)),
                    _ => None,
                })
                .collect(),
        )
    }

    pub fn project(
        &self,
        l: &LocusDecl,
        eval: &mut Evaluator<'_>,
        typed: Option<&crate::typed_bodies::TypedBodies>,
    ) -> Result<StateMachine, &'static str> {
        if !l.generics.is_empty() || l.export || !l.annotations.is_empty() {
            return Err("needs a closed monomorphic locus");
        }
        let mut fields = vec![];
        let mut bounded = BTreeMap::new();
        let mut framed = BTreeMap::new();
        let mut default = vec![];
        let mut methods = vec![];
        let mut layouts = BTreeMap::new();
        let mut children = BTreeMap::new();
        for member in &l.members {
            match member {
                LocusMember::Params(b) => {
                    for p in &b.params {
                        if p.serve.is_some() {
                            return Err("needs local scalar fields");
                        }
                        if self.external.contains(p.name.name.as_str()) {
                            return Err("possible external field write");
                        }
                        if let Some(TypeExpr::Bounded { elem, cap, .. }) = &p.ty {
                            let name = &p.name.name;
                            self.list(name, elem, *cap as usize, &p.init)?;
                            bounded.insert(name.clone(), (fields.len(), *cap as usize));
                            fields.push(format!("{name}.count()"));
                            fields.extend((0..*cap).map(|i| format!("{name}[{i}]")));
                            default.resize(fields.len(), Term::Lit(0));
                            continue;
                        }
                        let ParamInit::Value(e) = &p.init else {
                            return Err("missing initial value");
                        };
                        if let Some(TypeExpr::Named {
                            path, generic_args, ..
                        }) = &p.ty
                        {
                            if !generic_args.is_empty()
                                || self.outside_records.contains(p.name.name.as_str())
                            {
                                return Err("generic record or possible external record write");
                            }
                            if let Some(defs) =
                                self.resolve(path).and_then(|name| self.loci.get(name))
                            {
                                let [definition] = defs.as_slice() else {
                                    return Err("ambiguous child locus");
                                };
                                if typed.is_none() || self.types.contains_key(definition.name.name.as_str())
                                    || l.members.iter().any(|m| matches!(m, LocusMember::Type(t) if t.name.name == definition.name.name)) {
                                    return Err("needs an unambiguous direct child locus");
                                }
                                let child =
                                    child::Child::new(self, definition, fields.len(), eval)?;
                                default.extend(child.initial(self, e, eval)?);
                                for (path, (base, cap)) in &child.state.bounded {
                                    bounded.insert(format!("{}.{path}", p.name.name), (child.offset + base, *cap));
                                }
                                fields.extend(
                                    child
                                        .state
                                        .fields
                                        .iter()
                                        .map(|n| format!("{}.{n}", p.name.name)),
                                );
                                children.insert(p.name.name.as_str(), child);
                                continue;
                            }
                            let ty = records::layout(self, l, path)?;
                            for (name, value) in records::values(self, ty, &p.name.name, e, eval)? {
                                fields.push(name);
                                default.push(value);
                            }
                            layouts.insert(p.name.name.as_str(), ty);
                            continue;
                        }
                        // Values in other primitive slots cannot appear
                        // in the signed relation. Refuse an effectful
                        // initializer and keep these names out of both
                        // the input scope and the writable field set.
                        if !matches!(p.ty, Some(TypeExpr::Primitive(PrimType::Int, _))) {
                            let Some(TypeExpr::Primitive(ty, _)) = p.ty else {
                                return Err("needs scalar storage");
                            };
                            let Expr::Literal(lit, _) = e else {
                                return Err("unsupported adjacent field initializer");
                            };
                            let value = match (ty, lit) {
                                (PrimType::Bool, Literal::Bool(b)) => (1, u64::from(*b)),
                                (PrimType::Float, Literal::Float(x)) => (8, x.to_bits()),
                                (PrimType::U64, Literal::U64(x)) => (8, *x),
                                (t, Literal::Int(x)) if t.machine_int().is_some() => {
                                    let (bits, _) = t.machine_int().unwrap();
                                    (bits / 8, *x as u64 & (u64::MAX >> (64 - bits)))
                                }
                                _ => return Err("unsupported adjacent field storage"),
                            };
                            framed.insert(p.name.name.clone(), value);
                            continue;
                        }
                        fields.push(p.name.name.clone());
                        default.push(eval.expression(e, &BTreeMap::new())?);
                    }
                }
                LocusMember::Fn(f)
                    if f.decorators.iter().all(|d| matches!(d.name.as_str(), "effects" | "idempotent"))
                        && f.rpc.is_none()
                        && f.generics.is_empty()
                        && f.ffi.is_none()
                        && !f.export =>
                {
                    methods.push(f)
                }
                LocusMember::Lifecycle(lc)
                    if lc.synthesized && lc.body.stmts.is_empty() && lc.body.tail.is_none() => {}
                LocusMember::Claims(_) | LocusMember::Const(_) | LocusMember::Type(_) => {}
                _ => return Err("needs transitions for every lifecycle, handler and method"),
            }
        }
        if fields.is_empty() || fields.len() > 64 {
            return Err("expected one to 64 signed fields");
        }
        let mut initial = vec![default.clone()];
        for inits in self
            .literals
            .get(l.name.name.as_str())
            .into_iter()
            .flatten()
        {
            if inits.is_empty() {
                continue;
            }
            let mut values = default.clone();
            for init in *inits {
                if let Some(child) = children.get(init.name.name.as_str()) {
                    let slots = child.initial(self, &init.value, eval)?;
                    values[child.offset..child.offset + slots.len()].clone_from_slice(&slots);
                    continue;
                }
                if let Some(ty) = layouts.get(init.name.name.as_str()) {
                    for (name, value) in
                        records::values(self, ty, &init.name.name, &init.value, eval)?
                    {
                        let i = fields
                            .iter()
                            .position(|x| x == &name)
                            .ok_or("unknown record field")?;
                        values[i] = value;
                    }
                    continue;
                }
                if framed.contains_key(init.name.name.as_str())
                    && matches!(init.value, Expr::Literal(..))
                {
                    continue;
                }
                let pos = fields
                    .iter()
                    .position(|s| s == &init.name.name)
                    .ok_or("unknown constructor field")?;
                values[pos] = eval.expression(&init.value, &BTreeMap::new())?;
            }
            if !initial.contains(&values) {
                initial.push(values)
            }
            if initial.len() > 128 {
                return Err("too many initial states");
            }
        }
        let mut writes = vec![];
        let mut updates = vec![];
        // Overapproximate interleavings. All child writes (including
        // calls made outside this parent) must preserve the invariant.
        for (name, child) in &children {
            child.lift(name, fields.len(), &mut writes)?;
        }
        if !children.is_empty() {
            methods = child::ordered(methods)?;
        }
        let mut composed = !children.is_empty();
        for f in methods {
            // A checked pure caller contributes a complete method outcome
            // but no new writes. All its callee writes are already lifted,
            // even when another caller can invoke the child independently.
            if let Some((layout, operation)) = self.callers.get(&f.id) {
                if layout != &fields {
                    return Err("caller and receiver layouts differ");
                }
                composed = true;
                updates.push(operation.clone());
                continue;
            }
            if f.fallible.is_some() || !f.decorators.is_empty() {
                composed = true;
                updates.push(service::operation(self, l, f, &fields, &mut writes)?);
                continue;
            }
            let normalized;
            let f = if layouts.is_empty() {
                f
            } else {
                normalized = records::write_paths(f);
                &normalized
            };
            // An ordinary accessor has no state transition. Never drop
            // a statement, a call, or a computed return in this case.
            if f.params.is_empty()
                && f.ret.is_some()
                && f.body.tail.is_none()
                && matches!(&f.body.stmts[..], [Stmt::Return(Some(Expr::Field{receiver,name,..}),_)]
                    if matches!(receiver.as_ref(),Expr::KwSelf(_)) &&
                        (framed.contains_key(name.name.as_str()) || fields.contains(&name.name)))
            {
                continue;
            }
            if f.ret.is_some() || f.body.tail.is_some() {
                composed = true;
                updates.push(service::operation(self, l, f, &fields, &mut writes)?);
                continue;
            }
            let mut scope: BTreeMap<_, _> = fields
                .iter()
                .enumerate()
                .map(|(i, x)| (format!("self.{x}"), Term::Arg(i)))
                .collect();
            for (i, p) in f.params.iter().enumerate() {
                if !matches!(p.ty, TypeExpr::Primitive(PrimType::Int, _)) || p.default.is_some() {
                    return Err("expected explicit Int arguments");
                }
                scope.insert(p.name.name.clone(), Term::Arg(fields.len() + i));
            }
            let mut snapshot: Vec<_> = (0..fields.len()).map(Term::Arg).collect();
            let mut budget = 16384usize;
            for (index, stmt) in f.body.stmts.iter().enumerate() {
                if !bounded.is_empty() {
                    if let Some(after) = bounded::write(stmt, &bounded, eval, &scope, fields.len())?
                    {
                        let mut next = vec![];
                        for v in &after {
                            budget = budget
                                .checked_sub(v.nodes())
                                .ok_or("list update exceeds projection budget")?;
                            next.push(v.bind(&mut |i| {
                                let arg = snapshot.get(*i);
                                budget = budget
                                    .checked_sub(arg.map_or(1, Term::nodes))
                                    .ok_or("list substitution exceeds projection budget")?;
                                Ok::<_, &'static str>(arg.cloned().unwrap_or(Term::Arg(*i)))
                            })?);
                        }
                        snapshot = next;
                        writes.push(Write {
                            method: f.name.name.clone(),
                            parameters: f.params.len(),
                            after,
                        });
                        if writes.len() > 256 {
                            return Err("too many writes");
                        }
                        continue;
                    }
                }
                if !children.is_empty() {
                    if matches!(stmt, Stmt::Return(None, _)) && index + 1 == f.body.stmts.len() {
                        continue;
                    }
                    if let Stmt::Let {
                        name,
                        value,
                        is_mut: false,
                        ty: None | Some(TypeExpr::Primitive(PrimType::Int, _)),
                        ..
                    } = stmt
                    {
                        // Restrict saved locals to immutable inputs. A reference
                        // to mutable storage would need its own captured slot.
                        let immutable = scope
                            .iter()
                            .filter(|(n, _)| !n.starts_with("self."))
                            .map(|(n, v)| (n.clone(), v.clone()))
                            .collect();
                        let local = eval.expression(value, &immutable)?;
                        budget = budget
                            .checked_sub(local.nodes())
                            .ok_or("too many saved inputs")?;
                        scope.insert(name.name.clone(), local);
                        continue;
                    }
                }
                if let Stmt::Expr(call @ Expr::Call { .. }) = stmt {
                    if children.is_empty() {
                        return Err("unmodeled state transition");
                    }
                    child::invoke(
                        &children,
                        (l, &updates),
                        typed.ok_or("nested child call")?,
                        call,
                        eval,
                        &scope,
                        &mut snapshot,
                        &mut budget,
                    )?;
                    continue;
                }
                let (i, value) = assignment(stmt, eval, &scope, &fields, &framed)?;
                let mut after: Vec<_> = (0..fields.len()).map(Term::Arg).collect();
                after[i] = value;
                // Local assignments compose in source order. Keep the per-write
                // rows too, since state claims must hold at each visible write.
                let next = after[i].bind(&mut |x| {
                    let value = snapshot.get(*x);
                    budget = budget
                        .checked_sub(value.map_or(1, Term::nodes))
                        .ok_or("sequential update exceeds projection budget")?;
                    Ok::<_, &'static str>(value.cloned().unwrap_or(Term::Arg(*x)))
                })?;
                snapshot[i] = next;
                writes.push(Write {
                    method: f.name.name.clone(),
                    parameters: f.params.len(),
                    after,
                });
                if writes.len() > 256 {
                    return Err("too many writes");
                }
            }
            updates.push(Write {
                method: f.name.name.clone(),
                parameters: f.params.len(),
                after: snapshot,
            });
        }
        Ok(StateMachine {
            saturation: super::saturate::infer(&initial, &writes, bounded.values().copied()),
            composed,
            children: children
                .iter()
                .map(|(param, child)| (param.to_string(), child.locus().to_owned()))
                .collect(),
            fields,
            framed,
            bounded,
            initial,
            updates,
            writes,
        })
    }
}

/// One direct or guarded receiver write, expressed in its pre-state.
pub(super) fn assignment(
    stmt: &Stmt,
    eval: &mut Evaluator<'_>,
    scope: &BTreeMap<String, Term>,
    fields: &[String],
    framed: &BTreeMap<String, (u32, u64)>,
) -> Result<(usize, Term), &'static str> {
    // A skipped write is the identity step. This keeps both
    // paths in the relation even if LLVM selects a value.
    let (guard, stmt, other) = if let Stmt::If(branch) = stmt {
        let [write] = &branch.then_block.stmts[..] else {
            return Err("expected one guarded field assignment");
        };
        if branch.then_block.tail.is_some() {
            return Err("unsupported state continuation");
        }
        let other = match branch.else_block.as_deref() {
            None => None,
            Some(ElseBranch::Else(b)) if b.tail.is_none() && b.stmts.len() == 1 => {
                Some(&b.stmts[0])
            }
            _ => return Err("expected one alternative field assignment"),
        };
        (Some(eval.condition(&branch.cond, scope)?), write, other)
    } else {
        (None, stmt, None)
    };
    let Stmt::Assign {
        target, op, value, ..
    } = stmt
    else {
        return Err("unmodeled state transition");
    };
    let [LValueSeg::Field(field)] = &target.tail[..] else {
        return Err("expected a single field write");
    };
    if target.head.name != "self" {
        return Err("expected a self write");
    }
    if framed.contains_key(&field.name) {
        return Err("a method writes a field outside the signed projection");
    }
    let i = fields
        .iter()
        .position(|s| s == &field.name)
        .ok_or("unknown field")?;
    let mut assign = |op: &AssignOp, value: &Expr| {
        let rhs = eval.expression(value, scope)?;
        let prior = Box::new(Term::Arg(i));
        Ok(match op {
            AssignOp::Eq => rhs,
            AssignOp::PlusEq => Term::Add(prior, rhs.into()),
            AssignOp::MinusEq => Term::Sub(prior, rhs.into()),
            AssignOp::StarEq => Term::Mul(prior, rhs.into()),
            _ => return Err("unsupported update operator"),
        })
    };
    let yes = assign(op, value)?;
    let value = if let Some(p) = guard {
        let no = match other {
            None => Term::Arg(i),
            Some(Stmt::Assign {
                target, op, value, ..
            }) if target.head.name == "self"
                && matches!(&target.tail[..],[LValueSeg::Field(g)] if g.name==field.name) =>
            {
                assign(op, value)?
            }
            _ => return Err("both branches must assign the same receiver field"),
        };
        Term::If(p.into(), yes.into(), no.into())
    } else {
        yes
    };
    Ok((i, value))
}

pub(super) fn machine(
    m: &ApplicationModel,
    member: EntityRef,
) -> Result<(&str, &StateMachine), Refusal> {
    let EntityRef::LocusDecl(id) = member else {
        return Err(Invalid("a state law requires loci".into()));
    };
    let l = &m.entities.loci[id.index()];
    let state = m
        .analyses
        .proof_bodies
        .states
        .get(&l.name)
        .ok_or_else(|| Missing("no checked state machine".into()))?
        .as_ref()
        .map_err(|why| Missing(format!("induction over `{}`: {why}", l.display)))?;
    Ok((&l.display, state))
}

pub(super) fn obligations<'a>(
    m: &'a ApplicationModel,
    member: EntityRef,
    spec: &Formula,
    two_state: bool,
) -> Result<Vec<Evidence<'a>>, Refusal> {
    let (name, state) = machine(m, member)?;
    laws(name, state, spec, two_state, None)
}

/// A receiver law quantifies over each write. A method contract sees
/// only that method's composed update from entry to normal return.
pub(super) fn laws<'a>(
    name: &str,
    state: &'a StateMachine,
    spec: &Formula,
    two_state: bool,
    method: Option<(&'a Write, &[String])>,
) -> Result<Vec<Evidence<'a>>, Refusal> {
    let params = method.map_or(&[][..], |(_, names)| names);
    if params
        .iter()
        .any(|p| p == "result" || spec.binders.contains(p))
    {
        return Err(Invalid("shadowed method parameter".into()));
    }
    let fields = &state.fields;
    if fields.iter().any(|x| {
        let base = x.split('.').next().unwrap_or(x);
        base == "result" || spec.binders.iter().chain(params).any(|b| b == base)
    }) {
        return Err(Invalid("shadowed field in invariant".into()));
    }
    let n = fields.len() + spec.binders.len();
    let bind = |values: &[Term], extra: usize| {
        let mut fuel = 16384usize;
        spec.body.bind(&mut |v| match v {
            Reference::Count(name, old) | Reference::Element(name, old, _, _) => {
                let index = match v {
                    Reference::Element(_, _, i, k) => Some((*i, *k)),
                    _ => None,
                };
                let term = bounded::observe(&state.bounded, name, *old, index, two_state, values)?;
                fuel = fuel
                    .checked_sub(term.nodes())
                    .ok_or_else(|| Missing("list observation exceeds projection budget".into()))?;
                Ok(term)
            }
            Reference::Current(x) | Reference::Old(x) if params.contains(x) => Ok(Term::Arg(
                fields.len() + params.iter().position(|s| s == x).unwrap(),
            )),
            Reference::Current(x) => {
                if let Some(i) = fields.iter().position(|s| s == x) {
                    fuel = fuel.checked_sub(values[i].nodes()).ok_or_else(|| {
                        Missing("state condition exceeds projection budget".into())
                    })?;
                    Ok(values[i].clone())
                } else {
                    spec.binders
                        .iter()
                        .position(|s| s == x)
                        .map(|i| Term::Arg(fields.len() + extra + i))
                        .ok_or_else(|| Invalid(format!("`{name}` has no field `{x}`")))
                }
            }
            Reference::Old(x) if two_state => fields
                .iter()
                .position(|s| s == x)
                .map(Term::Arg)
                .ok_or_else(|| Invalid(format!("unknown old field `{x}`"))),
            _ => Err(Invalid(
                "old(field) requires preserves and result requires ensures".into(),
            )),
        })
    };
    let mut rows = vec![];
    if !two_state {
        for init in &state.initial {
            let goal = bind(init, 0)?;
            rows.push(decide::check(&format!("{name} initialization"), n, goal)?);
        }
    }
    let before: Vec<_> = (0..fields.len()).map(Term::Arg).collect();
    let validity = bounded::valid(&state.bounded, &before).filter(|_| two_state);
    if let Some(p) = &validity {
        for init in &state.initial {
            decide::check(name, fields.len(), bounded::valid(&state.bounded, init).unwrap())?;
        }
        for w in &state.writes {
            let post = bounded::valid(&state.bounded, &w.after).unwrap();
            let goal = Condition::Implies(p.clone().into(), post.into());
            if !decide::follows(&goal, &[], fields.len() + w.parameters) {
                return Err(Missing(
                    "could not prove the list representation invariant".into(),
                ));
            }
        }
        rows.push(Evidence::Inductive {
            state,
            inputs: fields.len(),
            property: p.clone(),
            strengthened: false,
        });
    }
    let mut strengthened = false;
    let steps = method.map_or(state.writes.as_slice(), |(step, _)| {
        std::slice::from_ref(step)
    });
    for w in steps {
        let after = bind(&w.after, w.parameters)?;
        let goal = if let Some(p) = &validity {
            Condition::Implies(p.clone().into(), after.into())
        } else if two_state {
            after
        } else {
            Condition::Implies(bind(&before, w.parameters)?.into(), after.into())
        };
        let checked = decide::check(
            &format!("{name}.{}", w.method),
            n + w.parameters,
            goal.clone(),
        );
        if !two_state
            && checked.is_err()
            && !state.saturation.basis.is_empty()
            && decide::follows(&goal, &state.saturation.basis, n + w.parameters)
        {
            strengthened = true;
            continue;
        }
        match checked {
            Err(Violated(reason)) if !two_state => {
                return Err(Missing(format!(
                    "induction step failed (reachability unknown): {reason}"
                )))
            }
            row => rows.push(row?),
        }
    }
    if rows.is_empty() || (two_state && steps.is_empty()) {
        return Err(Missing("preserves needs at least one checked write".into()));
    }
    if two_state {
        Ok(rows)
    } else {
        // The constructor and preservation checks above establish
        // inductiveness. State the resulting theorem on reachable states.
        Ok(vec![Evidence::Inductive {
            state,
            inputs: n,
            property: bind(&before, 0)?,
            strengthened,
        }])
    }
}
