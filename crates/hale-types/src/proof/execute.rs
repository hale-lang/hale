//! Symbolic evaluation of checked functions. Every path must return a
//! word. No unsupported statement or argument can disappear by inlining.
use hale_model::proof::{Condition, ProjectionIssue, RankedValue, Ranking, Term};

mod buffer;

const WORK: usize = 4096;
const DEPTH: u8 = 128;
const LOOP_ITERATIONS: usize = 256;
use hale_syntax::ast::{
    AssignOp, BinOp, Block, ElseBranch, Expr, FnDecl, IfStmt, Literal, PrimType, Stmt, TypeExpr,
    UnaryOp,
};
use std::collections::BTreeMap;

mod program;

type Scope = BTreeMap<String, Term>;
type Guard = Condition<usize>;
mod choice;
type Result<T> = std::result::Result<T, &'static str>;

// These checked prohibitions constrain the call graph. They introduce
// no execution steps and supply no proof premises. Still project every
// statement and argument, including the body of each nested call.
fn only_effect_restrictions(f: &FnDecl) -> bool {
    f.decorators.is_empty()
        || (!f.effects.is_empty()
            && f.effects
                .iter()
                .all(|e| matches!(e, hale_syntax::ast::EffectAssert::Forbid(_)))
            && f.decorators.iter().all(|d| {
                matches!(
                    d.name.as_str(),
                    "deterministic"
                        | "no_syscall"
                        | "no_block"
                        | "no_ffi"
                        | "no_publish"
                        | "no_spawn"
                        | "no_recursion"
                        | "effects"
                )
            }))
}

struct Imports<'a> {
    renames: &'a [(Vec<String>, String)],
    typed: &'a crate::typed_bodies::TypedBodies,
}

pub(super) struct Evaluator<'a> {
    imports: Option<Imports<'a>>,
    pub functions: BTreeMap<&'a str, &'a FnDecl>,
    stack: Vec<String>,
    accesses: Option<buffer::Accesses>,
    remaining: usize,
    pub issue: Option<ProjectionIssue>,
    pub scratch: bool,
    recording: Option<program::Calls>,
    ranked: Option<(usize, Vec<(Ranking, Term)>)>,
}

impl<'a> Evaluator<'a> {
    pub fn new(functions: BTreeMap<&'a str, &'a FnDecl>) -> Self {
        Self {
            imports: None,
            functions,
            stack: Vec::new(),
            accesses: None,
            remaining: 0,
            issue: None,
            scratch: false,
            recording: None,
            ranked: None,
        }
    }

    pub(super) fn with_imports(
        mut self,
        renames: &'a [(Vec<String>, String)],
        typed: &'a crate::typed_bodies::TypedBodies,
    ) -> Self {
        self.imports = Some(Imports { renames, typed });
        self
    }

    fn direct(
        &self,
        site: hale_syntax::ast::NodeId,
        callee: &Expr,
        scope: &Scope,
    ) -> Result<&'a FnDecl> {
        let name = match callee {
            Expr::Ident(c) if scope.contains_key(&c.name) => {
                return Err("indirect call needs a target set");
            }
            Expr::Ident(c) => c.name.as_str(),
            Expr::Path(path) if path.segments.len() > 1 => {
                let imports = self.imports.as_ref().ok_or("no checked import context")?;
                // The complete path includes the seed-scoped alias. A
                // local function of the same spelling is never a fallback.
                let mut symbols = imports.renames.iter().filter_map(|(parts, symbol)| {
                    parts
                        .iter()
                        .eq(path.segments.iter().map(|s| &s.name))
                        .then_some(symbol.as_str())
                });
                let name = symbols.next().ok_or("no resolved imported function")?;
                if symbols.any(|other| other != name) {
                    return Err("ambiguous import");
                }
                let decl = *self
                    .functions
                    .get(name)
                    .ok_or("no imported free function body")?;
                program::check_target(site, decl.id, imports.typed)?;
                return Ok(decl);
            }
            _ => return Err("requires a statically resolved callee"),
        };
        self.functions
            .get(name)
            .copied()
            .ok_or("no checked body for callee")
    }

    pub fn expression(&mut self, x: &Expr, scope: &Scope) -> Result<Term> {
        self.remaining = 4096;
        self.word(x, scope, 128)
    }

    pub(super) fn condition(&mut self, expr: &Expr, scope: &Scope) -> Result<Guard> {
        self.remaining = 4096;
        self.guard(expr, scope, 128)
    }

    pub fn predicate(&mut self, f: &FnDecl) -> Result<Guard> {
        if !matches!(f.ret, Some(TypeExpr::Primitive(PrimType::Bool, _)))
            || f.ffi.is_some()
            || f.fallible.is_some()
            || f.rpc.is_some()
            || !f.decorators.is_empty()
            || !f.generics.is_empty()
            || f.params.iter().any(|p| {
                p.default.is_some() || !matches!(p.ty, TypeExpr::Primitive(PrimType::Int, _))
            })
        {
            return Err("expected a pure Int predicate");
        }
        let body = match (&f.body.stmts[..], &f.body.tail) {
            ([Stmt::Return(Some(x), _)], None) => x,
            ([], Some(x)) => x.as_ref(),
            _ => return Err("expected a Boolean expression"),
        };
        let scope = f
            .params
            .iter()
            .enumerate()
            .map(|(i, p)| (p.name.name.clone(), Term::Arg(i)))
            .collect();
        self.remaining = 4096;
        self.guard(body, &scope, 128)
    }

    pub fn function(&mut self, f: &FnDecl) -> Result<Term> {
        self.remaining = WORK;
        self.scratch = false;
        self.issue = None;
        self.call(f, (0..f.params.len()).map(Term::Arg).collect(), DEPTH)
    }

    /// Keep control facts separate from the straight-line cost and
    /// dependency projections. Evaluate callers with ranked exits bound
    /// to fresh slots only when a regular projection was unavailable.
    pub fn ranked_value(&mut self, f: &FnDecl) -> Option<RankedValue> {
        self.ranked = Some((f.params.len(), Vec::new()));
        let result = self.function(f);
        let (_, calls) = self.ranked.take()?;
        if calls.is_empty() || self.scratch {
            return None;
        }
        Some(RankedValue {
            calls,
            result: result.ok()?,
        })
    }

    fn charge(&mut self, n: usize) -> Result<()> {
        self.remaining = self.remaining.checked_sub(n).ok_or_else(|| {
            let used = WORK - self.remaining;
            self.issue = Some(ProjectionIssue::Limit(
                "execution_nodes",
                WORK,
                used,
                used + n,
            ));
            "symbolic execution exceeds the node budget"
        })?;
        Ok(())
    }

    fn descend(&mut self, depth: u8, why: &'static str) -> Result<u8> {
        depth.checked_sub(1).ok_or_else(|| {
            let n = usize::from(DEPTH);
            self.issue = Some(ProjectionIssue::Limit("execution_depth", n, n, n + 1));
            why
        })
    }

    fn call(&mut self, f: &FnDecl, args: Vec<Term>, depth: u8) -> Result<Term> {
        super::signature(f)?;
        if f.params.len() != args.len() || !only_effect_restrictions(f) || f.rpc.is_some() {
            return Err("requires a resolved pure call with explicit arguments");
        }
        if let Some((base, calls)) = &mut self.ranked {
            if let Some(r) = super::progress::ranking(f) {
                let minimum = r
                    .threshold
                    .checked_add(i64::from(r.strict))
                    .ok_or("threshold overflow")?;
                if r.exit.is_none() && (minimum != 2 || r.amount != 2) {
                    return Err("unsupported ranked exit");
                }
                let slot = *base + calls.len();
                calls.push((r, args.into_iter().next().ok_or("missing counter")?));
                return Ok(Term::Arg(slot));
            }
        }
        if self.stack.contains(&f.name.name) {
            return Err("recursive call needs a decreasing ranking");
        }
        self.stack.push(f.name.name.clone());
        let scope = f
            .params
            .iter()
            .map(|p| p.name.name.clone())
            .zip(args)
            .collect();
        let answer = if let Some((count, acc, step)) = super::progress::recurrence(f) {
            self.recurrence(scope, count, acc, step, depth)
        } else {
            self.block(&f.body, scope, None, depth)
        };
        self.stack.pop();
        answer
    }

    fn recurrence(
        &mut self,
        mut scope: Scope,
        count: &str,
        acc: &str,
        step: &Expr,
        depth: u8,
    ) -> Result<Term> {
        let count = scope.remove(count).ok_or("missing countdown input")?;
        let start = scope.remove(acc).ok_or("missing fold input")?;
        let rate = self.word(step, &scope, depth)?;
        let term = Term::Repeat(count.into(), rate.into(), start.into());
        self.charge(term.nodes())?;
        Ok(term)
    }

    fn assignment(&mut self, stmt: &Stmt, scope: &mut Scope, depth: u8) -> Result<()> {
        let Stmt::Assign {
            target, op, value, ..
        } = stmt
        else {
            return Err("expected a local assignment in the counted loop");
        };
        if let ([hale_syntax::ast::LValueSeg::Index(index)], AssignOp::Eq) =
            (target.tail.as_slice(), op)
        {
            if self.accesses.is_some() {
                let i = self.word(index, scope, depth)?;
                let rhs = self.word(value, scope, depth)?;
                // Pairwise disjointness requires one check per prior write.
                self.charge(self.accesses.as_ref().unwrap().writes())?;
                return self.accesses.as_mut().unwrap()
                    .store(&target.head.name, scope, i, rhs)
                    .inspect_err(|_| self.issue = Some(ProjectionIssue::Unsupported("array_store")));
            }
        }
        if !target.tail.is_empty() {
            return Err("expected a local Int update");
        }
        let name = &target.head.name;
        let old = scope.get(name).ok_or("assignment to an unknown local")?;
        self.charge(old.nodes())?;
        let rhs = self.word(value, scope, depth)?;
        let result = match op {
            AssignOp::Eq => rhs,
            AssignOp::PlusEq => Term::Add(old.clone().into(), rhs.into()),
            AssignOp::MinusEq => Term::Sub(old.clone().into(), rhs.into()),
            AssignOp::StarEq => Term::Mul(old.clone().into(), rhs.into()),
            _ => return Err("unsupported compound assignment"),
        };
        scope.insert(name.clone(), self.saved(result)?);
        Ok(())
    }

    // Both arms fall through. Evaluate them over separate snapshots and
    // join each changed local before projecting the shared continuation.
    fn join(&mut self, b: &IfStmt, scope: &mut Scope, depth: u8) -> Result<bool> {
        let assignments = |arm: &Block| {
            arm.tail.is_none() && arm.stmts.iter().all(|s| matches!(s, Stmt::Assign { .. }))
        };
        if !assignments(&b.then_block) {
            return Ok(false);
        }
        let other = match b.else_block.as_deref() {
            None => None,
            Some(ElseBranch::Else(arm)) if assignments(arm) => Some(arm),
            _ => return Ok(false),
        };
        let p = self.guard(&b.cond, scope, depth)?;
        let mut yes = scope.clone();
        let mut no = scope.clone();
        for s in &b.then_block.stmts {
            self.assignment(s, &mut yes, depth)?
        }
        if let Some(arm) = other {
            for s in &arm.stmts {
                self.assignment(s, &mut no, depth)?
            }
        }
        // Calls can specialize a guard to a closed test. Both arms
        // have already passed the ordinary execution checks. Keep only
        // the chosen state so later substitutions do not expand dead
        // branches on every use of a local.
        if let Ok(test) = p.bind::<std::convert::Infallible, _>(&mut |_| Err(())) {
            *scope = if test.eval(&|v| match *v {}) { yes } else { no };
            return Ok(true);
        }
        for (x, old) in scope {
            let (a, b) = (&yes[x], &no[x]);
            if a != b {
                self.charge(p.nodes() + a.nodes() + b.nodes())?;
                *old = Term::If(p.clone().into(), a.clone().into(), b.clone().into());
            } else {
                *old = a.clone()
            }
        }
        Ok(true)
    }

    fn block(
        &mut self,
        b: &Block,
        mut scope: Scope,
        mut fallback: Option<Term>,
        depth: u8,
    ) -> Result<Term> {
        let next = self.descend(depth, "control depth exceeds the projection budget")?;
        for (i, s) in b.stmts.iter().enumerate() {
            self.charge(1)?;
            match s {
                Stmt::Let {
                    name, ty, value, ..
                } if matches!(ty, None | Some(TypeExpr::Primitive(PrimType::Int, _))) => {
                    let v = self.word(value, &scope, next)?;
                    scope.insert(name.name.clone(), self.saved(v)?);
                }
                // A shared continuation was projected over the incoming
                // environment. A write in one arm requires a new join.
                Stmt::Assign { .. } | Stmt::For { .. } if fallback.is_some() => {
                    return Err("local update across a branch needs a state join")
                }
                Stmt::Assign { .. } => self.assignment(s, &mut scope, next)?,
                // A round that branches has the next one to go on to, and
                // a range that ends at an input a test before each round.
                Stmt::For {
                    name,
                    iter: Expr::Range { lo, hi, inclusive, .. },
                    body,
                    ..
                } if self.forks()
                    && (!matches!(hi.as_ref(), Expr::Literal(..))
                        || body.stmts.iter().any(|s| !matches!(s, Stmt::Assign { .. }))) =>
                {
                    let rest = Block {
                        stmts: b.stmts[i + 1..].to_vec(),
                        tail: b.tail.clone(),
                        ..b.clone()
                    };
                    return self.rounds(&name.name, lo, hi, *inclusive, body, scope, rest, next);
                }
                Stmt::For {
                    name,
                    iter:
                        Expr::Range {
                            lo, hi, inclusive, ..
                        },
                    body,
                    ..
                } => {
                    if matches!(lo.as_ref(), Expr::Literal(Literal::Int(0), _))
                        && !*inclusive
                        && matches!(hi.as_ref(), Expr::Ident(_))
                        && !scope.contains_key(&name.name)
                        && body.tail.is_none()
                    {
                        let [Stmt::Assign {
                            target,
                            op: AssignOp::PlusEq,
                            value,
                            ..
                        }] = &body.stmts[..]
                        else {
                            self.issue =
                                Some(ProjectionIssue::Unsupported("input_dependent_loop_update"));
                            return Err("input-dependent ranges need a single additive update");
                        };
                        if !target.tail.is_empty() {
                            self.issue =
                                Some(ProjectionIssue::Unsupported("nonlocal_loop_accumulator"));
                            return Err("expected a local accumulator");
                        }
                        if self.accesses.as_ref().is_some_and(buffer::Accesses::recording) {
                            return Err("input-dependent ranges require a separate loop simulation");
                        }
                        let count = self.word(hi, &scope, next)?;
                        let x = &target.head.name;
                        let start = scope.remove(x).ok_or("missing accumulator")?;
                        // Neither the induction variable nor the changing
                        // accumulator is available to the increment.
                        let before = self.accesses.as_ref().map(buffer::Accesses::writes);
                        let rate = self.word(value, &scope, next).inspect_err(|_| {
                            // Preserve a more specific refusal inside the increment.
                            self.issue.get_or_insert(ProjectionIssue::Unsupported(
                                "input_dependent_loop_update",
                            ));
                        })?;
                        if before != self.accesses.as_ref().map(buffer::Accesses::writes) {
                            self.issue = Some(ProjectionIssue::Unsupported("repeated_array_store"));
                            return Err("a repeated update cannot be evaluated only once");
                        }
                        let sum = Term::Repeat(count.into(), rate.into(), start.into());
                        self.charge(sum.nodes())?;
                        scope.insert(x.clone(), sum);
                        self.scratch = true;
                        continue;
                    }
                    let (Expr::Literal(Literal::Int(low), _), Expr::Literal(Literal::Int(high), _)) =
                        (lo.as_ref(), hi.as_ref())
                    else {
                        self.issue = Some(ProjectionIssue::Unsupported("dynamic_range_bounds"));
                        return Err("loop bounds need concrete integers");
                    };
                    let Some(end) = high.checked_add(i64::from(*inclusive)) else {
                        self.issue = Some(ProjectionIssue::Unsupported("inclusive_range_overflow"));
                        return Err("range overflows");
                    };
                    if *low < 0 || end < *low {
                        self.issue =
                            Some(ProjectionIssue::Unsupported("negative_or_reversed_range"));
                        return Err("needs an ascending range with nonnegative bounds");
                    }
                    if body.tail.is_some() || scope.contains_key(&name.name) {
                        self.issue = Some(ProjectionIssue::Unsupported("loop_tail_or_shadowing"));
                        return Err("needs an unshadowed loop variable and a statement body");
                    }
                    // The whole range is checked before the first iteration.
                    // Work on the enclosing block belongs to execution_nodes.
                    if end - low > LOOP_ITERATIONS as i64 {
                        self.issue = Some(match usize::try_from(end - low) {
                            Ok(n) => {
                                ProjectionIssue::Limit("loop_iterations", LOOP_ITERATIONS, 0, n)
                            }
                            Err(_) => ProjectionIssue::Unsupported("unrepresentable_range_length"),
                        });
                        return Err("loop exceeds the static unrolling limit");
                    }
                    self.scratch = true;
                    use hale_model::proof::BufferStep;
                    self.buffer_step(BufferStep::Range(*low, *high, *inclusive))?;
                    for k in *low..end {
                        let induction = self.buffer_step(BufferStep::Iteration)?.unwrap_or(Term::Lit(k));
                        scope.insert(name.name.clone(), induction);
                        for stmt in &body.stmts {
                            self.charge(1)?;
                            self.assignment(stmt, &mut scope, next)?;
                        }
                    }
                    self.buffer_step(BufferStep::Done)?;
                    scope.remove(&name.name);
                }
                Stmt::Return(Some(x), _) => return self.word(x, &scope, next),
                Stmt::If(branch) if self.forks() => {
                    let rest = Block {
                        stmts: b.stmts[i + 1..].to_vec(),
                        tail: b.tail.clone(),
                        ..b.clone()
                    };
                    return self.fork(branch, &scope, rest, next);
                }
                Stmt::If(_) if self.accesses.is_some() => {
                    self.issue = Some(ProjectionIssue::Unsupported("conditional_array_access"));
                    return Err("a branching array computation requires a path-sensitive footprint");
                }
                Stmt::If(branch) => {
                    if fallback.is_none() && self.join(branch, &mut scope, next)? {
                        continue;
                    }
                    let rest = Block {
                        stmts: b.stmts[i + 1..].to_vec(),
                        tail: b.tail.clone(),
                        ..b.clone()
                    };
                    fallback = if rest.stmts.is_empty() && rest.tail.is_none() {
                        fallback
                    } else {
                        Some(self.block(&rest, scope.clone(), fallback, next)?)
                    };
                    return self.branch(branch, scope, fallback, next);
                }
                _ => return Err("needs semantics for mutation, loops, state or blocking"),
            }
        }
        if let Some(x) = &b.tail {
            // In a statement arm with a continuation the tail expression
            // is evaluated and discarded. Only explicit returns escape.
            let tail = self.word(x, &scope, next)?;
            if let Some(result) = self.resume(&scope, next) {
                return result;
            }
            return Ok(fallback.unwrap_or(tail));
        }
        if let Some(result) = self.resume(&scope, next) {
            return result;
        }
        fallback.ok_or("a path has no value")
    }

    fn branch(
        &mut self,
        b: &IfStmt,
        scope: Scope,
        fallback: Option<Term>,
        depth: u8,
    ) -> Result<Term> {
        let next = self.descend(depth, "branch depth exceeds the projection budget")?;
        let p = self.guard(&b.cond, &scope, next)?;
        if let Some(t) = &fallback {
            self.charge(t.nodes())?
        }
        let yes = self.block(&b.then_block, scope.clone(), fallback.clone(), next)?;
        let no = match b.else_block.as_deref() {
            Some(ElseBranch::Else(e)) => self.block(e, scope, fallback, next)?,
            Some(ElseBranch::ElseIf(e)) => self.branch(e, scope, fallback, next)?,
            None => fallback.ok_or("a conditional path has no return value")?,
        };
        Ok(Term::If(p.into(), yes.into(), no.into()))
    }

    pub(super) fn word(&mut self, x: &Expr, scope: &Scope, depth: u8) -> Result<Term> {
        let next = self.descend(depth, "expression depth exceeds the projection budget")?;
        self.charge(1)?;
        Ok(match x {
            Expr::If(branch) => self.choice(branch, scope, next)?,
            Expr::Literal(Literal::Int(k), _) => Term::Lit(*k),
            Expr::Index {
                receiver, index, ..
            } if self.accesses.is_some() => {
                let i = self.word(index, scope, next)?;
                let a = self.accesses.as_mut().unwrap();
                let site = if a.writes() != 0 { "array_readback" } else { "array_subscript" };
                a.load(receiver, scope, i).inspect_err(|_| {
                    self.issue = Some(ProjectionIssue::Unsupported(site));
                })?
            }
            Expr::Call { .. }
                if matches!(hale_syntax::bounded_ops::op_call(x), Some(("count", [_]))) =>
            {
                let (_, args) = hale_syntax::bounded_ops::op_call(x).unwrap();
                super::state::bounded::read(scope, &args[0], None)?
            }
            Expr::Or {
                inner,
                disposition: hale_syntax::ast::OrDisposition::Substitute(other),
                ..
            } => {
                let Some(("at", [place, index])) = hale_syntax::bounded_ops::op_call(inner) else {
                    return Err("needs a resolved bounded list read");
                };
                let index = self.word(index, scope, next)?;
                let mut fallback = scope.clone();
                fallback.remove("err");
                let other = self.word(other, &fallback, next)?;
                let term = super::state::bounded::read(scope, place, Some((index, other)))?;
                self.charge(term.nodes())?;
                term
            }
            Expr::Field { receiver, name, .. } if matches!(receiver.as_ref(), Expr::KwSelf(_)) => {
                scope
                    .get(&format!("self.{}", name.name))
                    .ok_or("unmodeled field reference")?
                    .clone()
            }
            Expr::Field { receiver, name, .. } => {
                let key = match receiver.as_ref() {
                    Expr::Ident(owner) => format!("{}.{}", owner.name, name.name),
                    Expr::Field {
                        receiver,
                        name: row,
                        ..
                    } if matches!(receiver.as_ref(), Expr::KwSelf(_)) => {
                        format!("self.{}.{}", row.name, name.name)
                    }
                    _ => return Err("unmodeled field base"),
                };
                let value = scope.get(&key).ok_or("unknown private field")?;
                self.charge(value.nodes())?;
                value.clone()
            }
            Expr::Ident(id) => {
                let value = scope.get(&id.name).ok_or("unmodeled value reference")?;
                self.charge(value.nodes())?;
                value.clone()
            }
            Expr::Unary {
                op: UnaryOp::Neg,
                operand,
                ..
            } => Term::Neg(self.word(operand, scope, next)?.into()),
            Expr::Unary {
                op: UnaryOp::BitNot,
                operand,
                ..
            } => Term::BitNot(self.word(operand, scope, next)?.into()),
            Expr::Binary {
                op, left, right, ..
            } => {
                let a = self.word(left, scope, next)?.into();
                let b: Box<Term> = self.word(right, scope, next)?.into();
                match op {
                    BinOp::Add => Term::Add(a, b),
                    BinOp::Sub => Term::Sub(a, b),
                    BinOp::Mul => Term::Mul(a, b),
                    BinOp::BitAnd => Term::BitAnd(a, b),
                    BinOp::BitOr => Term::BitOr(a, b),
                    BinOp::BitXor => Term::BitXor(a, b),
                    BinOp::Shl | BinOp::Shr => match *b {
                        Term::Lit(k @ 0..=63) => {
                            if matches!(op, BinOp::Shl) {
                                Term::Shl(a, k as u8)
                            } else {
                                Term::Shr(a, k as u8)
                            }
                        }
                        _ => {
                            self.issue = Some(ProjectionIssue::Unsupported("logical_shift_count"));
                            return Err("a proven logical shift requires a count in 0..=63");
                        }
                    },
                    _ => {
                        self.issue = Some(ProjectionIssue::Unsupported(match op {
                            BinOp::Div => "integer_division",
                            BinOp::Mod => "integer_remainder",
                            _ => "word_operator",
                        }));
                        return Err("unsupported arithmetic operator");
                    }
                }
            }
            Expr::Call {
                id, callee, args, ..
            } => {
                let decl = self.direct(*id, callee, scope)?;
                if let Some(a) = &mut self.accesses {
                    a.call(*id, decl.id);
                    return self.buffer_call(decl, args, scope, next);
                }
                let values = args
                    .iter()
                    .map(|a| self.word(a, scope, next))
                    .collect::<Result<Vec<_>>>()?;
                if let Some(rec) = &mut self.recording {
                    if values.len() != decl.params.len() {
                        return Err("missing or extra call argument");
                    }
                    let slot = rec.base + rec.pending.len();
                    rec.pending
                        .push((*id, decl.id, decl.name.name.clone(), values));
                    Term::Arg(slot)
                } else {
                    self.call(decl, values, next)?
                }
            }
            _ => return Err("unmodeled word expression"),
        })
    }

    pub(super) fn guard(&mut self, p: &Expr, scope: &Scope, depth: u8) -> Result<Guard> {
        let next = self.descend(depth, "guard exceeds the projection budget")?;
        self.charge(1)?;
        Ok(match p {
            Expr::Literal(Literal::Bool(b), _) => Guard::Bool(*b),
            Expr::Binary {
                op, left, right, ..
            } => match op {
                BinOp::And => Guard::And(
                    self.guard(left, scope, next)?.into(),
                    self.guard(right, scope, next)?.into(),
                ),
                BinOp::Or => Guard::Or(
                    self.guard(left, scope, next)?.into(),
                    self.guard(right, scope, next)?.into(),
                ),
                _ => Guard::Compare(
                    super::formula::comparison(*op)?,
                    self.word(left, scope, next)?,
                    self.word(right, scope, next)?,
                ),
            },
            Expr::Unary {
                op: UnaryOp::Not,
                operand,
                ..
            } => Guard::Not(self.guard(operand, scope, next)?.into()),
            _ => return Err("needs a boolean branch condition"),
        })
    }
}
