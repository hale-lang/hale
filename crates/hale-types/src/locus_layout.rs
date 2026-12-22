//! Shared physical user-field order for lowering and linked state proofs.
use hale_syntax::ast::*;

/// F.32-1b (2026-05-25): walk every method body in a locus and
/// count `self.<field>` accesses per field name. Used by
/// `declare_locus_struct` to reorder user-declared param fields
/// by access frequency — high-access fields move to the front
/// of the struct so they land on the first cache line of `self`,
/// reducing per-method L1 miss rate.
///
/// Counts LEXICAL occurrences, not runtime invocations. The
/// walk threads a loop-depth counter through `for`/`while`
/// bodies and weights each access by `10^depth`: an access at
/// depth 0 counts as 1, depth 1 (inside one loop) as 10, depth
/// 2 (doubly nested) as 100. Saturating arithmetic protects
/// against pathological nesting depths; ordering is what
/// matters for the sort, not absolute magnitudes.
///
/// Includes reads (`self.x`) and writes (`self.x = ...`),
/// counted equally — both touch the cache line. Self-field
/// accesses on the assignment LHS (`self.x = ...` and
/// `self.x.y = ...`) count the head field once each.
fn count_self_field_accesses_in_locus(l: &LocusDecl) -> std::collections::BTreeMap<String, u32> {
    let mut counts: std::collections::BTreeMap<String, u32> = std::collections::BTreeMap::new();
    for member in &l.members {
        let body_opt: Option<&Block> = match member {
            LocusMember::Lifecycle(lc) => Some(&lc.body),
            LocusMember::Fn(fd) => Some(&fd.body),
            LocusMember::Failure(fl) => Some(&fl.body),
            _ => None,
        };
        if let Some(body) = body_opt {
            count_self_fields_in_block(body, &mut counts, 0);
        }
    }
    counts
}

fn weight_for_depth(depth: u32) -> u32 {
    10u32.saturating_pow(depth)
}

fn bump_count(counts: &mut std::collections::BTreeMap<String, u32>, name: &str, depth: u32) {
    let w = weight_for_depth(depth);
    let slot = counts.entry(name.to_string()).or_insert(0);
    *slot = slot.saturating_add(w);
}

fn count_self_fields_in_block(
    b: &Block,
    counts: &mut std::collections::BTreeMap<String, u32>,
    depth: u32,
) {
    for s in &b.stmts {
        count_self_fields_in_stmt(s, counts, depth);
    }
}

fn count_self_fields_in_stmt(
    s: &Stmt,
    counts: &mut std::collections::BTreeMap<String, u32>,
    depth: u32,
) {
    match s {
        Stmt::Let { value, .. } | Stmt::LetTuple { value, .. } => {
            count_self_fields_in_expr(value, counts, depth);
        }
        Stmt::Assign { value, target, .. } => {
            count_self_fields_in_expr(value, counts, depth);
            // Count the LHS head field if the target is `self.field...`.
            // LValue.head is an Ident — check by name.
            if target.head.name == "self" {
                if let Some(LValueSeg::Field(name)) = target.tail.first() {
                    bump_count(counts, &name.name, depth);
                }
            }
            for seg in &target.tail {
                if let LValueSeg::Index(e) = seg {
                    count_self_fields_in_expr(e, counts, depth);
                }
            }
        }
        Stmt::If(s) => count_self_fields_in_if(s, counts, depth),
        Stmt::Match(m) => count_self_fields_in_match(m, counts, depth),
        Stmt::For { iter, body, .. } => {
            // Iter expr executes once at loop entry — keep depth.
            // Body executes per-iteration — bump depth.
            count_self_fields_in_expr(iter, counts, depth);
            count_self_fields_in_block(body, counts, depth.saturating_add(1));
        }
        Stmt::While { cond, body, .. } => {
            // Cond executes per-iteration too — bump for both.
            let inner = depth.saturating_add(1);
            count_self_fields_in_expr(cond, counts, inner);
            count_self_fields_in_block(body, counts, inner);
        }
        Stmt::Return(Some(e), _) => count_self_fields_in_expr(e, counts, depth),
        Stmt::Fail { value, .. } => count_self_fields_in_expr(value, counts, depth),
        Stmt::Block(b) => count_self_fields_in_block(b, counts, depth),
        Stmt::Recovery { args, .. } => {
            for a in args {
                count_self_fields_in_expr(a, counts, depth);
            }
        }
        Stmt::Violate { payload, .. } => {
            if let Some(p) = payload {
                count_self_fields_in_expr(p, counts, depth);
            }
        }
        Stmt::Send { subject, value, .. } => {
            count_self_fields_in_expr(subject, counts, depth);
            count_self_fields_in_expr(value, counts, depth);
        }
        Stmt::ShmWrite { max, body, .. } => {
            count_self_fields_in_expr(max, counts, depth);
            count_self_fields_in_block(body, counts, depth);
        }
        Stmt::Expr(e) => count_self_fields_in_expr(e, counts, depth),
        Stmt::Return(None, _)
        | Stmt::Break(_)
        | Stmt::Continue(_)
        | Stmt::Yield(_)
        | Stmt::Terminate(_) => {}
    }
}

fn count_self_fields_in_if(
    s: &IfStmt,
    counts: &mut std::collections::BTreeMap<String, u32>,
    depth: u32,
) {
    count_self_fields_in_expr(&s.cond, counts, depth);
    count_self_fields_in_block(&s.then_block, counts, depth);
    match s.else_block.as_deref() {
        None => {}
        Some(ElseBranch::Else(b)) => count_self_fields_in_block(b, counts, depth),
        Some(ElseBranch::ElseIf(inner)) => count_self_fields_in_if(inner, counts, depth),
    }
}

fn count_self_fields_in_match(
    m: &MatchStmt,
    counts: &mut std::collections::BTreeMap<String, u32>,
    depth: u32,
) {
    count_self_fields_in_expr(&m.scrutinee, counts, depth);
    for a in &m.arms {
        if let Some(g) = &a.guard {
            count_self_fields_in_expr(g, counts, depth);
        }
        match &a.body {
            MatchArmBody::Expr(e) => count_self_fields_in_expr(e, counts, depth),
            MatchArmBody::Block(b) => count_self_fields_in_block(b, counts, depth),
        }
    }
}

fn count_self_fields_in_expr(
    e: &Expr,
    counts: &mut std::collections::BTreeMap<String, u32>,
    depth: u32,
) {
    match e {
        Expr::Field { receiver, name, .. } => {
            if matches!(receiver.as_ref(), Expr::KwSelf(_)) {
                bump_count(counts, &name.name, depth);
            }
            count_self_fields_in_expr(receiver, counts, depth);
        }
        Expr::Literal(_, _) | Expr::Ident(_) | Expr::Path(_) | Expr::KwSelf(_) => {}
        Expr::Binary { left, right, .. } => {
            count_self_fields_in_expr(left, counts, depth);
            count_self_fields_in_expr(right, counts, depth);
        }
        Expr::Unary { operand, .. } => count_self_fields_in_expr(operand, counts, depth),
        Expr::Call { callee, args, .. } => {
            count_self_fields_in_expr(callee, counts, depth);
            for a in args {
                count_self_fields_in_expr(a, counts, depth);
            }
        }
        Expr::Index {
            receiver, index, ..
        } => {
            count_self_fields_in_expr(receiver, counts, depth);
            count_self_fields_in_expr(index, counts, depth);
        }
        Expr::Path2 { receiver, .. } => count_self_fields_in_expr(receiver, counts, depth),
        Expr::Tuple(parts, _) | Expr::Array(parts, _) => {
            for p in parts {
                count_self_fields_in_expr(p, counts, depth);
            }
        }
        Expr::Struct { inits, .. } => {
            for i in inits {
                count_self_fields_in_expr(&i.value, counts, depth);
            }
        }
        Expr::Block(b) => count_self_fields_in_block(b, counts, depth),
        Expr::If(s) => count_self_fields_in_if(s, counts, depth),
        Expr::Match(m) => count_self_fields_in_match(m, counts, depth),
        // F.32-1b v2 (2026-05-25): closing the conservative-
        // undercount gaps from v1. None of these are common
        // on hot paths today, but a `self.<field>` reference
        // inside them used to count as 0 — now it counts
        // honestly with the prevailing depth weight.
        Expr::Sum(inner, _) | Expr::Prod(inner, _) => {
            count_self_fields_in_expr(inner, counts, depth);
        }
        Expr::Approx {
            left,
            right,
            tolerance,
            ..
        } => {
            // Closure-assertion shape — appears inside closure
            // bodies which evaluate at substrate epoch
            // boundaries, not per-method-call. Treat as the
            // same depth as the enclosing expression; if the
            // closure sits at depth 0, this stays at depth 0.
            count_self_fields_in_expr(left, counts, depth);
            count_self_fields_in_expr(right, counts, depth);
            count_self_fields_in_expr(tolerance, counts, depth);
        }
        Expr::Range { lo, hi, .. } => {
            count_self_fields_in_expr(lo, counts, depth);
            count_self_fields_in_expr(hi, counts, depth);
        }
        Expr::ArrayRepeat { val, .. } => {
            // `[expr; N]` evaluates `expr` once at allocation
            // time, not N times — keep depth as-is.
            count_self_fields_in_expr(val, counts, depth);
        }
        Expr::Or {
            inner, disposition, ..
        } => {
            count_self_fields_in_expr(inner, counts, depth);
            match disposition {
                OrDisposition::Substitute(rhs) => {
                    count_self_fields_in_expr(rhs, counts, depth);
                }
                OrDisposition::Fail(payload, _) => {
                    count_self_fields_in_expr(payload, counts, depth);
                }
                OrDisposition::Raise(_) | OrDisposition::Discard(_) | OrDisposition::Wait(_) => {}
            }
        }
    }
}

/// Sort a declaration-order list using the lowering permutation.
/// Stable sorting preserves declaration order when counts tie.
pub fn physical_order(l: &LocusDecl, names: &[String]) -> Vec<usize> {
    let counts = count_self_field_accesses_in_locus(l);
    let mut order: Vec<_> = (0..names.len()).collect();
    order.sort_by_key(|i| std::cmp::Reverse(counts.get(&names[*i]).copied().unwrap_or(0)));
    order
}
