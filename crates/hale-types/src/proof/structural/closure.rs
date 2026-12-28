//! Reuse unconditional equations between fully projected functions,
//! falling back to bounded backward decomposition and synthesized
//! intermediate equations only for remaining open goals under opt-in
//! derivation. The worklist never receives a verdict as a proof. It can
//! propose earlier facts and synthesized lemmas, whose proofs are
//! reconstructed in the current program.
use super::super::Evaluation;
use super::{hints, reduce, visit, Derivation, Equations, Op, Program, Rewrite, Sort, Value};
use crate::proof::diagnostic::limit;
use hale_syntax::error::ProofBudget;

pub(super) const MAX_PAIRS: usize = 32;
pub(super) const MAX_USES: usize = 64;
use crate::proof::closure::{
    self, Fact, Limits, Rule, SearchLimits, Source, Statement, Table, Term,
};
use std::collections::{BTreeMap, BTreeSet};

mod peer;

struct Pair {
    entry: usize,
    reference: usize,
    left: Value,
    right: Value,
}

struct Equation {
    inputs: Vec<Sort>,
    left: Value,
    right: Value,
}

fn sort(t: Sort) -> String {
    match t {
        Sort::Word => "hale:BitVec64".into(),
        Sort::Data(i) => format!("hale:data:{i}"),
    }
}

fn parse_sort(ir: &Program, s: &str) -> Option<Sort> {
    if s == "hale:BitVec64" {
        return Some(Sort::Word);
    }
    let idx: usize = s.strip_prefix("hale:data:")?.parse().ok()?;
    (idx < ir.families.len()).then_some(Sort::Data(idx))
}

fn parse_op(s: &str) -> Option<Op> {
    Some(match s {
        "Add" => Op::Add,
        "Sub" => Op::Sub,
        "Mul" => Op::Mul,
        "Rem" => Op::Rem,
        "BitAnd" => Op::BitAnd,
        "BitOr" => Op::BitOr,
        "BitXor" => Op::BitXor,
        "Shl" => Op::Shl,
        "Shr" => Op::Shr,
        _ => return None,
    })
}

fn valid_binary_rhs(op: Op, rhs: &Value) -> bool {
    match op {
        Op::Rem => matches!(rhs, Value::Lit(1..)),
        Op::Shl | Op::Shr => matches!(rhs, Value::Lit(0..=63)),
        _ => true,
    }
}

// Symbols and sorts are relative to one immutable program. In particular
// distinct tagged families never agree just because their layouts do.
fn term(ir: &Program, v: &Value) -> Option<Term> {
    let (ty, symbol, children): (_, _, &[Value]) = match v {
        Value::Slot(i) => return Some(Term::Var(*i)),
        Value::Lit(x) => (Sort::Word, format!("hale:word:{x}"), &[]),
        Value::Construct(t, k, xs) => (Sort::Data(*t), format!("hale:ctor:{t}:{k}"), xs),
        Value::Apply(i, xs) => (ir.functions[*i].result, format!("hale:function:{i}"), xs),
        // Preserve the exact operation and both operands as an opaque
        // application. This gives congruence no arithmetic axioms.
        Value::Binary(op, x, y) => {
            return Some(Term::App {
                sort: sort(Sort::Word),
                symbol: match op {
                    Op::Add => "hale:binary:Add",
                    Op::Sub => "hale:binary:Sub",
                    Op::Mul => "hale:binary:Mul",
                    Op::Rem => "hale:binary:Rem",
                    Op::BitAnd => "hale:binary:BitAnd",
                    Op::BitOr => "hale:binary:BitOr",
                    Op::BitXor => "hale:binary:BitXor",
                    Op::Shl => "hale:binary:Shl",
                    Op::Shr => "hale:binary:Shr",
                }
                .into(),
                args: vec![term(ir, x)?, term(ir, y)?],
            })
        }
        Value::Branch(..) => return None,
    };
    Some(Term::App {
        sort: sort(ty),
        symbol,
        args: children
            .iter()
            .map(|x| term(ir, x))
            .collect::<Option<_>>()?,
    })
}

fn parse_value(ir: &Program, inputs: &[Sort], t: &Term) -> Option<(Value, Sort)> {
    match t {
        Term::Var(i) => {
            let ty = *inputs.get(*i)?;
            Some((Value::Slot(*i), ty))
        }
        Term::App {
            sort: ty_s,
            symbol,
            args,
        } => {
            let ty = parse_sort(ir, ty_s)?;
            if let Some(w) = symbol.strip_prefix("hale:word:") {
                if ty != Sort::Word || !args.is_empty() {
                    return None;
                }
                let n: i64 = w.parse().ok()?;
                return Some((Value::Lit(n), Sort::Word));
            }
            if let Some(rest) = symbol.strip_prefix("hale:ctor:") {
                let (t_s, k_s) = rest.split_once(':')?;
                let fam: usize = t_s.parse().ok()?;
                let tag: usize = k_s.parse().ok()?;
                if ty != Sort::Data(fam) {
                    return None;
                }
                let variant = ir.families.get(fam)?.variants.get(tag)?;
                if args.len() != variant.1.len() {
                    return None;
                }
                let mut vals = Vec::with_capacity(args.len());
                for (arg, expected) in args.iter().zip(&variant.1) {
                    let (v, s) = parse_value(ir, inputs, arg)?;
                    if s != *expected {
                        return None;
                    }
                    vals.push(v);
                }
                return Some((Value::Construct(fam, tag, vals), Sort::Data(fam)));
            }
            if let Some(f_s) = symbol.strip_prefix("hale:function:") {
                let idx: usize = f_s.parse().ok()?;
                let func = ir.functions.get(idx)?;
                if ty != func.result || args.len() != func.inputs.len() {
                    return None;
                }
                let mut vals = Vec::with_capacity(args.len());
                for (arg, expected) in args.iter().zip(&func.inputs) {
                    let (v, s) = parse_value(ir, inputs, arg)?;
                    if s != *expected {
                        return None;
                    }
                    vals.push(v);
                }
                return Some((Value::Apply(idx, vals), func.result));
            }
            if let Some(op_s) = symbol.strip_prefix("hale:binary:") {
                let op = parse_op(op_s)?;
                if ty != Sort::Word || args.len() != 2 {
                    return None;
                }
                let (a, sa) = parse_value(ir, inputs, &args[0])?;
                let (b, sb) = parse_value(ir, inputs, &args[1])?;
                if sa != Sort::Word || sb != Sort::Word || !valid_binary_rhs(op, &b) {
                    return None;
                }
                return Some((Value::Binary(op, Box::new(a), Box::new(b)), Sort::Word));
            }
            None
        }
    }
}

fn parse_equation(ir: &Program, stmt: &Statement) -> Option<Equation> {
    if !stmt.assumptions.is_empty() {
        return None;
    }
    let inputs: Vec<Sort> = stmt
        .binders
        .iter()
        .map(|s| parse_sort(ir, s))
        .collect::<Option<_>>()?;
    let (lhs, rhs) = stmt.conclusion.equality()?;
    let (left, ls) = parse_value(ir, &inputs, lhs)?;
    let (right, rs) = parse_value(ir, &inputs, rhs)?;
    (ls == rs).then_some(Equation {
        inputs,
        left,
        right,
    })
}

fn pair_equation(ir: &Program, row: &Pair) -> Equation {
    Equation {
        inputs: ir.functions[row.entry].inputs.clone(),
        left: row.left.clone(),
        right: row.right.clone(),
    }
}

fn projection(ir: &Program, entry: usize, reference: usize) -> Option<(Pair, Statement)> {
    let f = &ir.functions[entry];
    let g = &ir.functions[reference];
    if f.inputs != g.inputs
        || f.result != g.result
        || !matches!(f.inputs.first(), Some(Sort::Data(_)))
    {
        return None;
    }
    let expand = |i| {
        let args = || (0..f.inputs.len()).map(Value::Slot).collect();
        // A wrapper may expose a call with a conditional definition.
        // Retain its resolved function identity and every input. Direct
        // conditionals continue through the separate two-arm comparison.
        let term = reduce::rewrite::expose(ir, Value::Apply(i, args()), &mut 1024, 48).ok()?;
        if matches!(term, Value::Branch(..))
            && !matches!(
                ir.functions[i].equations,
                Ok(Equations::Return(Value::Branch(..)))
            )
        {
            return reduce::rewrite::expose_at(ir, Value::Apply(i, args()), &mut 1024, 48, true)
                .ok();
        }
        Some(term)
    };
    let (left, right) = (expand(entry)?, expand(reference)?);
    let conclusion = Term::eq(term(ir, &left)?, term(ir, &right)?);
    Some((
        Pair {
            entry,
            reference,
            left,
            right,
        },
        Statement {
            binders: f.inputs.iter().copied().map(sort).collect(),
            assumptions: vec![],
            conclusion,
        },
    ))
}

struct Selection<'a> {
    ir: &'a Program,
    rows: BTreeMap<String, Pair>,
    candidates: Vec<(usize, usize)>,
}

// Substitute well-typed IR values for variable slots.
fn rename(v: &Value, args: &[Value]) -> Option<Value> {
    let children = |xs: &[Value]| xs.iter().map(|x| rename(x, args)).collect::<Option<_>>();
    Some(match v {
        Value::Slot(i) => args.get(*i)?.clone(),
        Value::Lit(n) => Value::Lit(*n),
        Value::Construct(t, k, xs) => Value::Construct(*t, *k, children(xs)?),
        Value::Apply(i, xs) => Value::Apply(*i, children(xs)?),
        Value::Binary(op, x, y) => {
            let lhs = rename(x, args)?;
            let rhs = rename(y, args)?;
            if !valid_binary_rhs(*op, &rhs) {
                return None;
            }
            Value::Binary(*op, lhs.into(), rhs.into())
        }
        _ => return None,
    })
}

// Rename variables 0..inner_arity via `args` while re-indexing the context
// hole from `inner_arity` to `outer_hole`.
fn rename_with_hole(
    v: &Value,
    inner_arity: usize,
    args: &[Value],
    outer_hole: usize,
) -> Option<Value> {
    let children = |xs: &[Value]| {
        xs.iter()
            .map(|x| rename_with_hole(x, inner_arity, args, outer_hole))
            .collect::<Option<_>>()
    };
    Some(match v {
        Value::Slot(i) if *i == inner_arity => Value::Slot(outer_hole),
        Value::Slot(i) => args.get(*i)?.clone(),
        Value::Lit(n) => Value::Lit(*n),
        Value::Construct(t, k, xs) => Value::Construct(*t, *k, children(xs)?),
        Value::Apply(i, xs) => Value::Apply(*i, children(xs)?),
        Value::Binary(op, x, y) => {
            let lhs = rename_with_hole(x, inner_arity, args, outer_hole)?;
            let rhs = rename_with_hole(y, inner_arity, args, outer_hole)?;
            if !valid_binary_rhs(*op, &rhs) {
                return None;
            }
            Value::Binary(*op, lhs.into(), rhs.into())
        }
        _ => return None,
    })
}

// Compose `outer_ctx[Slot(hole) := inner_ctx]`.
fn substitute_hole(outer_ctx: &Value, hole: usize, inner_ctx: &Value) -> Option<Value> {
    let children = |xs: &[Value]| {
        xs.iter()
            .map(|x| substitute_hole(x, hole, inner_ctx))
            .collect::<Option<_>>()
    };
    Some(match outer_ctx {
        Value::Slot(i) if *i == hole => inner_ctx.clone(),
        Value::Slot(i) => Value::Slot(*i),
        Value::Lit(n) => Value::Lit(*n),
        Value::Construct(t, k, xs) => Value::Construct(*t, *k, children(xs)?),
        Value::Apply(i, xs) => Value::Apply(*i, children(xs)?),
        Value::Binary(op, x, y) => {
            let lhs = substitute_hole(x, hole, inner_ctx)?;
            let rhs = substitute_hole(y, hole, inner_ctx)?;
            if !valid_binary_rhs(*op, &rhs) {
                return None;
            }
            Value::Binary(*op, lhs.into(), rhs.into())
        }
        _ => return None,
    })
}

fn visit_value(ir: &Program, v: &Value, order: &mut Vec<usize>) -> Option<()> {
    match v {
        Value::Slot(_) | Value::Lit(_) => Some(()),
        Value::Construct(_, _, xs) => {
            for x in xs {
                visit_value(ir, x, order)?;
            }
            Some(())
        }
        Value::Apply(i, xs) => {
            visit(ir, *i, order, &mut BTreeSet::new()).ok()?;
            for x in xs {
                visit_value(ir, x, order)?;
            }
            Some(())
        }
        Value::Binary(_, a, b) => {
            visit_value(ir, a, order)?;
            visit_value(ir, b, order)
        }
        Value::Branch(_, pair, y, n) => {
            visit_value(ir, &pair[0], order)?;
            visit_value(ir, &pair[1], order)?;
            visit_value(ir, y, order)?;
            visit_value(ir, n, order)
        }
    }
}

fn congruence_context<'a>(
    left: &'a Value,
    right: &'a Value,
    slot: usize,
    hole: usize,
) -> Option<(&'a Value, &'a Value, Value)> {
    match (left, right) {
        (Value::Apply(i, xs), Value::Apply(j, ys)) if i == j && xs.len() == ys.len() => {
            if xs
                .iter()
                .zip(ys)
                .enumerate()
                .any(|(n, (x, y))| n != slot && x != y)
            {
                return None;
            }
            let mut fields = xs.clone();
            *fields.get_mut(slot)? = Value::Slot(hole);
            Some((xs.get(slot)?, ys.get(slot)?, Value::Apply(*i, fields)))
        }
        (Value::Construct(t1, k1, xs), Value::Construct(t2, k2, ys))
            if t1 == t2 && k1 == k2 && xs.len() == ys.len() =>
        {
            if xs
                .iter()
                .zip(ys)
                .enumerate()
                .any(|(n, (x, y))| n != slot && x != y)
            {
                return None;
            }
            let mut fields = xs.clone();
            *fields.get_mut(slot)? = Value::Slot(hole);
            Some((xs.get(slot)?, ys.get(slot)?, Value::Construct(*t1, *k1, fields)))
        }
        (Value::Binary(op1, a1, b1), Value::Binary(op2, a2, b2)) if op1 == op2 => match slot {
            0 if b1 == b2 && valid_binary_rhs(*op1, b1) => Some((
                a1,
                a2,
                Value::Binary(*op1, Value::Slot(hole).into(), b1.clone()),
            )),
            1 if a1 == a2 && !matches!(op1, Op::Rem | Op::Shl | Op::Shr) => Some((
                b1,
                b2,
                Value::Binary(*op1, a1.clone(), Value::Slot(hole).into()),
            )),
            _ => None,
        },
        _ => None,
    }
}

impl Selection<'_> {
    // A seed may itself compose independently derivable equations.
    // The ordinary rewrite pass accepts only freshly rediscovered proofs.
    // It does not consult the worklist or call closure discovery.
    fn seed(&self, row: &Pair, order: &mut Vec<usize>, extended: bool) -> Option<Derivation> {
        for i in [row.entry, row.reference] {
            visit(self.ir, i, order, &mut BTreeSet::new()).ok()?;
        }
        reduce::discover_with_search(self.ir, row.entry, row.reference, order, true)
            .ok()
            .or_else(|| {
                reduce::rewrite::seed(self.ir, row.entry, row.reference, order, &self.candidates)
            })
            .or_else(|| {
                if !extended {
                    return None;
                }
                reduce::rewrite::directed(
                    self.ir,
                    row.entry,
                    row.reference,
                    order,
                    &self.candidates,
                )
            })
    }

    // When expanding a caller duplicates an input, the unfolded equation
    // may exceed the depth available for congruence. Work at the original
    // call instead. For example, to compare f(p(x), n) with the result of
    // a checked peer g(q(x), n), we need universal equalities f = g (unless
    // identical), p = r and q = r, and the peer's own full equation.
    fn caller(
        &self,
        goal: &Pair,
        solved: &closure::SearchOutcome,
        order: &mut Vec<usize>,
        used: &mut usize,
    ) -> Option<Derivation> {
        use Value::{Apply, Slot};
        let entry = &self.ir.functions[goal.entry];
        let Ok(Equations::Return(Apply(f, xs))) = &entry.equations else {
            return None;
        };
        let arity = entry.inputs.len();
        let checked = |a, b| solved.facts.contains_key(&key(a, b));
        for &(peer, reference) in &self.candidates {
            if reference != goal.reference || !checked(peer, reference) {
                continue;
            }
            let Ok(Equations::Return(Apply(g, ys))) = &self.ir.functions[peer].equations else {
                continue;
            };
            if xs.len() != ys.len() || (f != g && !checked(*f, *g)) {
                continue;
            }
            // Only one operand may change. Match the entire input of
            // the two producers, including constants and slot order.
            let mut differences = xs.iter().zip(ys).enumerate().filter(|(_, (x, y))| x != y);
            let Some((slot, (Apply(p, args), Apply(q, other)))) = differences.next() else {
                continue;
            };
            if args != other || differences.next().is_some() {
                continue;
            }
            let Some(&(_, shared)) = self
                .candidates
                .iter()
                .find(|&&(a, b)| a == *p && checked(a, b) && checked(*q, b))
            else {
                continue;
            };

            // Each use reconstructs a lower proof tree under the same
            // 64-use bound. This step cannot recursively call caller
            // or supply any new fact to the worklist.
            let mut deps = order.clone();
            let mut steps = vec![];
            let mut push = |a, b, reverse, context, args| {
                let d = self.derive(
                    &key(a, b),
                    true,
                    &solved.lemmas,
                    &solved.facts,
                    &mut deps,
                    used,
                )?;
                steps.push(Rewrite {
                    entry: a,
                    reference: b,
                    reverse,
                    context,
                    args,
                    proof: super::RewriteProof::Universal(d),
                });
                Some(())
            };
            if f != g {
                push(*f, *g, false, Slot(arity), xs.clone())?;
            }
            let mut fields = xs.clone();
            fields[slot] = Slot(arity);
            let context = Apply(*g, fields);
            push(*p, shared, false, context.clone(), args.clone())?;
            push(*q, shared, true, context, args.clone())?;
            push(
                peer,
                reference,
                false,
                Slot(arity),
                (0..arity).map(Slot).collect(),
            )?;
            *order = deps;
            return Some(Derivation::Rewrite {
                steps,
                through_cases: false,
            });
        }
        None
    }

    fn equation(&self, id: &str, lemmas: &Table) -> Option<Equation> {
        if let Some(row) = self.rows.get(id) {
            return Some(pair_equation(self.ir, row));
        }
        lemmas
            .get(id)
            .and_then(|stmt| parse_equation(self.ir, stmt))
    }

    // Preserve the original forward-only checker for `saturate` / `replay`
    // (variable-only substitutions over `Apply` contexts).
    fn check_forward(&self, id: &str, rule: Option<&Rule>) -> bool {
        let Some(row) = self.rows.get(id) else {
            return false;
        };
        let empty = Table::new();
        match rule {
            None => self.seed(row, &mut vec![], false).is_some(),
            Some(rule) => self
                .links(&pair_equation(self.ir, row), &empty, rule, false)
                .is_some(),
        }
    }

    fn check_search(
        &self,
        id: &str,
        stmt: &Statement,
        lemmas: &Table,
        rule: Option<&Rule>,
    ) -> bool {
        match rule {
            None => self
                .rows
                .get(id)
                .is_some_and(|row| self.seed(row, &mut vec![], true).is_some()),
            Some(rule) => {
                let eq = self
                    .rows
                    .get(id)
                    .map(|row| pair_equation(self.ir, row))
                    .or_else(|| parse_equation(self.ir, stmt));
                eq.is_some_and(|eq| self.links(&eq, lemmas, rule, true).is_some())
            }
        }
    }

    fn links(
        &self,
        eq: &Equation,
        lemmas: &Table,
        rule: &Rule,
        extended: bool,
    ) -> Option<Vec<Use>> {
        let Rule::Equality { path, argument } = rule else {
            return None;
        };
        let hole = eq.inputs.len();
        let (start, end, context) = if let Some(slot) = argument {
            if !extended && !matches!((&eq.left, &eq.right), (Value::Apply(..), Value::Apply(..))) {
                return None;
            }
            congruence_context(&eq.left, &eq.right, *slot, hole)?
        } else {
            (&eq.left, &eq.right, Value::Slot(hole))
        };
        let mut current = start.clone();
        let mut uses = vec![];
        for edge in path {
            let Source::Fact {
                id,
                arguments,
                hypotheses,
            } = &edge.source
            else {
                return None;
            };
            if !hypotheses.is_empty() {
                return None;
            }
            let src = self.equation(id, lemmas)?;
            if arguments.len() != src.inputs.len() {
                return None;
            }
            let args = arguments
                .iter()
                .zip(&src.inputs)
                .map(|(t, ty)| {
                    if !extended && !matches!(t, Term::Var(_)) {
                        return None;
                    }
                    let (v, s) = parse_value(self.ir, &eq.inputs, t)?;
                    (s == *ty).then_some(v)
                })
                .collect::<Option<Vec<_>>>()?;
            let (a, b) = if edge.reverse {
                (&src.right, &src.left)
            } else {
                (&src.left, &src.right)
            };
            if current != rename(a, &args)? {
                return None;
            }
            current = rename(b, &args)?;
            uses.push(Use {
                id: id.clone(),
                reverse: edge.reverse,
                context: context.clone(),
                args,
            });
        }
        (!uses.is_empty() && &current == end).then_some(uses)
    }

    #[allow(clippy::too_many_arguments)]
    fn expand_links(
        &self,
        eq: &Equation,
        current_round: usize,
        rule: &Rule,
        outer_ctx: &Value,
        outer_args: &[Value],
        outer_reverse: bool,
        outer_arity: usize,
        extended: bool,
        lemmas: &Table,
        facts: &BTreeMap<String, Fact>,
        order: &mut Vec<usize>,
        used: &mut usize,
        steps: &mut Vec<Rewrite>,
    ) -> Option<()> {
        let mut links = self.links(eq, lemmas, rule, extended)?;
        if outer_reverse {
            links.reverse();
        }
        for link in links {
            let dep_fact = facts.get(&link.id)?;
            if dep_fact.round >= current_round {
                return None;
            }
            let actual_args: Vec<Value> = link
                .args
                .iter()
                .map(|a| rename(a, outer_args))
                .collect::<Option<_>>()?;
            let inst_ctx =
                rename_with_hole(&link.context, eq.inputs.len(), outer_args, outer_arity)?;
            let composed_ctx = substitute_hole(outer_ctx, outer_arity, &inst_ctx)?;
            let composed_reverse = outer_reverse ^ link.reverse;
            if let Some(source) = self.rows.get(&link.id) {
                visit_value(self.ir, &composed_ctx, order)?;
                for arg in &actual_args {
                    visit_value(self.ir, arg, order)?;
                }
                steps.push(Rewrite {
                    entry: source.entry,
                    reference: source.reference,
                    context: composed_ctx,
                    args: actual_args,
                    reverse: composed_reverse,
                    proof: super::RewriteProof::Universal(
                        self.derive(&link.id, extended, lemmas, facts, order, used)?,
                    ),
                });
            } else if let Some(lemma_stmt) = lemmas.get(&link.id) {
                *used += 1;
                if *used > MAX_USES {
                    return None;
                }
                let lemma_eq = parse_equation(self.ir, lemma_stmt)?;
                let lemma_rule = dep_fact.rule.as_ref()?;
                self.expand_links(
                    &lemma_eq,
                    dep_fact.round,
                    lemma_rule,
                    &composed_ctx,
                    &actual_args,
                    composed_reverse,
                    outer_arity,
                    extended,
                    lemmas,
                    facts,
                    order,
                    used,
                    steps,
                )?;
            } else {
                return None;
            }
        }
        Some(())
    }

    fn derive(
        &self,
        id: &str,
        extended: bool,
        lemmas: &Table,
        facts: &BTreeMap<String, Fact>,
        order: &mut Vec<usize>,
        used: &mut usize,
    ) -> Option<Derivation> {
        // Replay emits a tree with private namespaces. Limit total uses,
        // not just depth, in case a DAG would expand exponentially.
        *used += 1;
        if *used > MAX_USES {
            return None;
        }
        let row = self.rows.get(id)?;
        let fact = facts.get(id)?;
        let Some(rule) = &fact.rule else {
            let proof = self.seed(row, order, extended)?;
            *used += proof.extra_inductions().min(MAX_USES + 1 - *used);
            if *used > MAX_USES {
                return None;
            }
            return Some(proof);
        };
        for i in [row.entry, row.reference] {
            visit(self.ir, i, order, &mut BTreeSet::new()).ok()?;
        }
        let eq = pair_equation(self.ir, row);
        let outer_arity = eq.inputs.len();
        let identity: Vec<Value> = (0..outer_arity).map(Value::Slot).collect();
        let mut steps = vec![];
        self.expand_links(
            &eq,
            fact.round,
            rule,
            &Value::Slot(outer_arity),
            &identity,
            false,
            outer_arity,
            extended,
            lemmas,
            facts,
            order,
            used,
            &mut steps,
        )?;
        Some(Derivation::Closure {
            round: fact.round,
            steps,
        })
    }
}

struct Use {
    id: String,
    reverse: bool,
    context: Value,
    args: Vec<Value>,
}

// When the canonical batch overflows, an open comparison can try a
// selection restricted to the data and functions used by its peers.
// This only filters suggestions. Never reuse a checked goal as a premise.
struct Scope {
    target: Option<usize>,
    consumer: Option<usize>,
    require_connected_calls: bool,
    include_peers: bool,
    primary: Option<BTreeSet<usize>>,
    require_producer_sorts: bool,
    functions: BTreeSet<usize>,
    sorts: BTreeSet<Sort>,
}

#[derive(Clone, Copy)]
enum Focus {
    All,
    Producers,
    Forwarded(usize),
}

impl Scope {
    fn forwards_input(args: &[Value]) -> bool {
        let mut input = args.first();
        while let Some(Value::Apply(_, xs)) = input {
            input = xs.first();
        }
        matches!(input, Some(Value::Slot(0)))
    }

    fn include(&mut self, ir: &Program, i: usize) {
        if self.functions.contains(&i) {
            return;
        }
        let mut deps = Vec::new();
        if visit(ir, i, &mut deps, &mut BTreeSet::new()).is_ok() {
            self.functions.extend(deps);
        }
    }

    // Look through forwarding calls. Keep terminals, conditions and
    // unresolved heads conservatively. A case split stops forwarding.
    fn reaches(&self, ir: &Program, mut i: usize) -> bool {
        for _ in 0..64 {
            if self.functions.contains(&i) {
                return true;
            }
            match &ir.functions[i].equations {
                Ok(Equations::Return(Value::Apply(h, _))) => i = *h,
                Ok(Equations::Cases(_)) => return false,
                _ => return true,
            }
        }
        true
    }

    // In a saturated pipeline an alternative producer can reach a
    // familiar result through an unrelated call. Retain the output
    // comparisons, the actual producers and specializations of calls
    // occurring in the original dependency set, before hint expansion.
    fn on_path(&self, ir: &Program, entry: usize, reference: usize, focus: Focus) -> bool {
        let (Some(target), Some(primary)) = (self.target, &self.primary) else {
            return true;
        };
        let f = &ir.functions[entry];
        let goal = &ir.functions[target];
        if let Focus::Forwarded(spec) = focus {
            // Only a wrapper exposes a callee to distinguish from the
            // requested producer. Keep direct definitions in the same
            // typed selection, even when neither endpoint is the goal.
            if f.result == goal.result
                && f.inputs == goal.inputs
                && matches!(&f.equations, Ok(Equations::Return(Value::Apply(..))))
            {
                return entry == target
                    || reference == spec
                    || entry == spec
                    || reference == target;
            }
        }
        if f.result == goal.result || primary.contains(&entry) {
            return true;
        }
        match focus {
            Focus::All => true,
            Focus::Producers => matches!(&f.equations, Ok(Equations::Return(Value::Apply(h, _)))
                if primary.contains(h)),
            // A wrapper may specialize the implementation of a reference
            // on the path without its worker occurring on the path itself.
            Focus::Forwarded(_) => {
                matches!(&f.equations, Ok(Equations::Return(Value::Apply(h, args)))
                if Self::forwards_input(args) && (primary.contains(h) || primary.contains(&reference)))
            }
        }
    }

    fn admits(&self, ir: &Program, entry: usize, reference: usize) -> bool {
        let f = &ir.functions[entry];
        if f.inputs.iter().any(|s| !self.sorts.contains(s)) {
            return false;
        }
        let to = self.reaches(ir, reference);
        let Some(target) = self.target else {
            return to || self.reaches(ir, entry);
        };
        match &f.equations {
            // A direct conditional contributes no application identity
            // to saturation. When the signature frontier overflows, keep
            // its comparison for a reachable entry or a shared peer.
            Ok(Equations::Return(Value::Branch(..))) => {
                return self.functions.contains(&entry) || self.functions.contains(&reference);
            }
            // Replacing an entire recursive consumer by an unrelated
            // one can erase a pattern needed by a more specific rule.
            Ok(Equations::Cases(_)) => {
                // A reference wrapper may end at a shared parser
                // while the two readers themselves are unrelated.
                return to
                    && (self.functions.contains(&entry) || self.functions.contains(&reference));
            }
            Ok(Equations::Return(Value::Apply(left, args))) => {
                // Prefer specializations whose input follows the same
                // first argument through the producer chain. An adapter
                // that starts with a different input can be relevant
                // when one of its endpoints is a direct dependency.
                if let Some(primary) = &self.primary {
                    // A reference may also describe an adapter whose
                    // intermediate data type never appears on the path
                    // being proved. Keep actual dependencies, including
                    // the requested entry itself, on every pass.
                    if self.require_producer_sorts
                        && !primary.contains(&entry)
                        && args.iter().any(|x| {
                            matches!(x, Value::Apply(h, _)
                            if !self.sorts.contains(&ir.functions[*h].result))
                        })
                    {
                        return false;
                    }
                    if !primary.contains(&entry)
                        && !primary.contains(&reference)
                        && matches!(args.first(), Some(Value::Apply(..)))
                        && args.iter().any(|x| matches!(x, Value::Lit(_)))
                        && !Self::forwards_input(args)
                    {
                        return false;
                    }
                }
                // Two pipelines may share a consumer, yet apply it to
                // different producers. A common case definition can
                // still bridge functions that never call each other.
                if let Ok(Equations::Return(Value::Apply(right, _))) =
                    &ir.functions[reference].equations
                {
                    let known = self.functions.contains(&reference);
                    // A peer can supply the last step of the caller proof
                    // even when it is not a dependency of the implementation.
                    // Keep the same typed call site on the connected pass.
                    let outside = self.require_connected_calls
                        && !self.functions.contains(&entry)
                        && !(self.include_peers
                            && known
                            && f.inputs == ir.functions[target].inputs
                            && f.result == ir.functions[target].result
                            && peer::shared_call(ir, target, entry));
                    // Sharing the outer consumer does not connect a
                    // peer whose input differs inside that consumer.
                    // Keep comparisons on the actual call path.
                    if self.require_producer_sorts
                        && outside
                        && known
                        && left == right
                        && peer::shared_call(ir, entry, reference)
                    {
                        return false;
                    }
                    // On the last pass compare the consumer as well as
                    // the intermediate sorts. An unrelated pipeline may
                    // end at a familiar reference without sharing the
                    // operation on the producer's result.
                    if self.require_producer_sorts
                        && outside
                        && !self.functions.contains(left)
                        && args.iter().any(|x| matches!(x, Value::Apply(..)))
                    {
                        return false;
                    }
                    let same = |i: usize| {
                        let g = &ir.functions[i];
                        f.inputs == g.inputs && f.result == g.result
                    };
                    if (same(target) || self.consumer.is_some_and(same))
                        && (!known
                            || (outside && args.iter().any(|x| matches!(x, Value::Apply(..)))))
                    {
                        return false;
                    }
                    // A terminal operation or a common right-hand
                    // callee does not connect a separate specialization
                    // at literal arguments to the active producer.
                    if outside
                        && !known
                        && !self.functions.contains(left)
                        && (!self.functions.contains(right)
                            || args.iter().any(|a| matches!(a, Value::Lit(_))))
                    {
                        return false;
                    }
                }
                // A law for read(write(xs)) needs the producer as well
                // as the reader. Keep direct dependencies unconditionally.
                if !self.functions.contains(&entry)
                    && !self.functions.contains(&reference)
                    && args
                        .iter()
                        .any(|x| matches!(x, Value::Apply(h, _) if !self.functions.contains(h)))
                {
                    return false;
                }
            }
            _ => {}
        }
        to || self.reaches(ir, entry)
    }
}

#[derive(Default)]
struct PeerSearch {
    // Strict callees of the original implementation, excluding peers.
    callees: Vec<usize>,
    path: Vec<(usize, usize)>,
    count: usize,
    fallback: bool,
}

impl PeerSearch {
    fn pending(&self, f: usize, g: usize) -> bool {
        self.path.contains(&(f, g)) || self.path.contains(&(g, f))
    }

    fn charge(&mut self) -> Result<(), ProofBudget> {
        if self.count >= MAX_USES {
            return Err(limit("closure_peer_expansions", MAX_USES, self.count + 1));
        }
        self.count += 1;
        Ok(())
    }
}

pub(super) struct Plan<'a> {
    selection: Selection<'a>,
    saturated: closure::Outcome,
    synthesized: Option<(closure::SearchOutcome, Option<closure::SearchExhaustion>)>,
    last_selected: Option<(usize, usize)>,
    // An isolated lookup starts from the same two definitions every
    // time in this plan. Cache only misses, never a caller's evidence.
    misses: std::cell::RefCell<BTreeMap<(usize, usize, bool), Option<ProofBudget>>>,
}

fn key(f: usize, g: usize) -> String {
    format!("hale:{f}:refines:{g}")
}

impl<'a> Plan<'a> {
    pub(super) fn new(ir: &'a Program, candidates: &[(usize, usize)]) -> Option<Self> {
        let last_selected = (candidates.len() > MAX_PAIRS).then(|| candidates[MAX_PAIRS - 1]);
        let candidates = &candidates[..candidates.len().min(MAX_PAIRS)];
        let mut selection = Selection {
            ir,
            rows: BTreeMap::new(),
            candidates: candidates.to_vec(),
        };
        let mut table = Table::new();
        for &(f, g) in candidates {
            if let Some((row, statement)) = projection(ir, f, g) {
                selection.rows.insert(key(f, g), row);
                table.insert(key(f, g), statement);
            }
        }
        // Run the original forward saturation path first; fall back to
        // backward decomposition and intermediate lemma synthesis only
        // when at least one selected obligation remains open, preserving
        // checked forward facts even if optional search or replay fails.
        let mut seed_cache = BTreeMap::new();
        let saturated = closure::saturate(&table, Limits::default(), |i, r| {
            let ok = selection.check_forward(i, r);
            if r.is_none() {
                seed_cache.insert(i.to_string(), ok);
            }
            ok
        })
        .ok()?;
        closure::replay(&table, &saturated.facts, |i, r| selection.check_forward(i, r)).ok()?;
        let synthesized = (saturated.facts.len() < table.len())
            .then(|| {
                // A directed initialization proof is a fallback seed
                // only for a goal not settled by forward composition.
                for (id, ok) in &mut seed_cache {
                    if !*ok && !saturated.facts.contains_key(id) {
                        let row = selection.rows.get(id)?;
                        *ok = reduce::rewrite::directed(
                            ir,
                            row.entry,
                            row.reference,
                            &mut vec![],
                            &selection.candidates,
                        )
                        .is_some();
                    }
                }
                let (res, reason) = closure::search_with_reason(
                    &table,
                    SearchLimits::default(),
                    |id, stmt, lemmas, r| match r {
                        None => seed_cache
                            .get(id)
                            .copied()
                            .unwrap_or_else(|| selection.check_search(id, stmt, lemmas, None)),
                        Some(_) => selection.check_search(id, stmt, lemmas, r),
                    },
                )
                .ok()?;
                closure::replay_search(
                    &table,
                    &res.lemmas,
                    &res.facts,
                    |id, stmt, lemmas, r| selection.check_search(id, stmt, lemmas, r),
                )
                .ok()?;
                Some((res, reason))
            })
            .flatten();
        Some(Self {
            selection,
            saturated,
            synthesized,
            last_selected,
            misses: Default::default(),
        })
    }

    fn focused_pairs(
        &self,
        target: usize,
        spec: usize,
        references: &[usize],
        select: impl Fn(&Scope) -> Vec<(usize, usize)>,
    ) -> Option<Vec<(usize, usize)>> {
        self.last_selected?;
        let ir = self.selection.ir;
        // Preserve the original selection and proof rounds whenever
        // the signature-based frontier fits. No proof search runs here.
        let collect = |peers: &BTreeSet<usize>, narrow: bool| {
            let mut scope = Scope {
                target: narrow.then_some(target),
                consumer: None,
                require_connected_calls: false,
                include_peers: false,
                primary: None,
                require_producer_sorts: false,
                functions: BTreeSet::new(),
                sorts: BTreeSet::from([Sort::Word]),
            };
            for &i in peers {
                scope.include(ir, i);
            }
            for &i in &scope.functions {
                let g = &ir.functions[i];
                scope.sorts.extend(g.inputs.iter().copied());
                scope.sorts.insert(g.result);
            }
            scope
        };
        let f = &ir.functions[target];
        let mut peers = BTreeSet::from([target, spec]);
        for &(a, b) in &self.selection.candidates {
            let g = &ir.functions[a];
            if g.inputs == f.inputs && g.result == f.result {
                peers.extend([a, b]);
            }
        }
        let initial = select(&collect(&peers, false));
        if initial.len() <= MAX_PAIRS {
            return Some(initial);
        }
        // Two pipelines can share a signature. For an overflowing
        // frontier follow only comparisons sharing an endpoint.
        let mut peers = BTreeSet::from([target, spec]);
        for _ in 0..self.selection.candidates.len() {
            let before = peers.len();
            for &(a, b) in &self.selection.candidates {
                if peers.contains(&a) || peers.contains(&b) {
                    peers.extend([a, b]);
                }
            }
            if peers.len() == before {
                break;
            }
        }
        let narrow = |consumer: Option<usize>| {
            let mut scope = collect(&peers, true);
            scope.consumer = consumer;
            // An intermediate equation can expose another producer. Close
            // over the original bounded list only, keeping the input sorts
            // fixed. This selects hints, never facts or additional premises.
            for _ in 0..self.selection.candidates.len() {
                let before = scope.functions.len();
                for &(a, b) in &self.selection.candidates {
                    if scope.admits(ir, a, b) {
                        scope.include(ir, a);
                        scope.include(ir, b);
                    }
                }
                if scope.functions.len() == before {
                    break;
                }
            }
            for &reference in references {
                scope.include(ir, reference);
            }
            // A matching guarded peer can expose an operand that
            // never occurs in the public specification. Retain its
            // dependencies before selecting connected applications.
            let mut focused = select(&scope);
            let before = scope.functions.len();
            for &(a, b) in &focused {
                if focused.iter().any(|&(f, g)| {
                    b == g && scope.functions.contains(&f) && peer::guarded_pair(ir, f, a)
                }) {
                    scope.include(ir, a);
                }
            }
            if scope.functions.len() != before {
                focused = select(&scope);
            }
            if focused.len() <= MAX_PAIRS {
                // An exact peer of the caller may be outside the initial
                // prefix. Its differing operand names the inner comparison.
                let before = scope.functions.len();
                for &(a, b) in &focused {
                    if b == spec && peer::shared_call(ir, target, a) {
                        scope.include(ir, a);
                    }
                }
                if scope.functions.len() != before {
                    let linked = select(&scope);
                    if linked.len() <= MAX_PAIRS {
                        return linked;
                    }
                }
                return focused;
            }
            scope.require_connected_calls = true;
            // Add peers only when the entire augmented selection fits.
            // Never drop a dependency to make room for an optional peer.
            let connected_pairs = |scope: &mut Scope| {
                scope.include_peers = true;
                let linked = select(scope);
                scope.include_peers = false;
                if linked.len() <= MAX_PAIRS {
                    linked
                } else {
                    select(scope)
                }
            };
            let connected = connected_pairs(&mut scope);
            if connected.len() <= MAX_PAIRS {
                return connected;
            }
            // If neither selection fits, prefer comparisons forwarding the
            // structural input over unrelated specialized calls. Keep the
            // original dependencies before hints added themselves.
            scope.require_connected_calls = false;
            scope.primary = Some(collect(&peers, true).functions);
            let primary = select(&scope);
            if primary.len() <= MAX_PAIRS {
                return primary;
            }
            scope.require_connected_calls = true;
            let connected = connected_pairs(&mut scope);
            if connected.len() <= MAX_PAIRS {
                return connected;
            }
            scope.require_producer_sorts = true;
            connected_pairs(&mut scope)
        };
        let focused = narrow(None);
        // A wrapper can forward a producer result to a consumer with a
        // different signature. A truncated prefix may admit the wrapper
        // while excluding one of its dependencies. Prefer a complete
        // selection including the wrapper over such a prefix.
        let admitted =
            |pairs: &[(usize, usize)]| pairs.iter().take(MAX_PAIRS).any(|p| *p == (target, spec));
        if focused.len() > MAX_PAIRS {
            if let Ok(Equations::Return(Value::Apply(h, args))) = &f.equations {
                let callee = &ir.functions[*h];
                if (f.inputs != callee.inputs || f.result != callee.result)
                    && args.iter().any(|a| matches!(a, Value::Apply(..)))
                {
                    let alternate = narrow(Some(*h));
                    if admitted(&alternate) && (!admitted(&focused) || alternate.len() <= MAX_PAIRS)
                    {
                        return Some(alternate);
                    }
                }
            }
        }
        Some(focused)
    }

    fn same_frontier(&self, pairs: &[(usize, usize)]) -> bool {
        self.last_selected.is_some() == (pairs.len() > MAX_PAIRS)
            && self.selection.candidates == pairs[..pairs.len().min(MAX_PAIRS)]
    }

    fn matching(
        &self,
        batch: &Evaluation<'a, '_>,
        accept: impl Fn(usize, usize) -> bool,
    ) -> Vec<(usize, usize)> {
        hints(
            batch.model,
            batch.table,
            self.selection.ir,
            true,
            |_, a, b| accept(a, b),
        )
    }

    // Two imports can declare different comparisons on the very same
    // functions. Use the sources of the claims in this table, including
    // every declaration of a repeated pair. A source can suggest equations
    // but cannot establish any of them.
    fn declared_together(
        &self,
        batch: &Evaluation<'a, '_>,
        target: usize,
        spec: usize,
    ) -> Option<Vec<(usize, usize)>> {
        self.last_selected?;
        let source = |row: &hale_model::ClaimRow| {
            let id = row.provenance.index();
            match batch.table.provenance.records.get(id)? {
                hale_model::Provenance::Source { source, .. } => Some(*source),
                _ => None,
            }
        };
        let mut units = BTreeSet::new();
        let ir = self.selection.ir;
        hints(batch.model, batch.table, ir, true, |row, a, b| {
            if (a, b) == (target, spec) && units.len() <= MAX_PAIRS {
                units.extend(source(row));
            }
            false
        });
        if units.is_empty() || units.len() > MAX_PAIRS {
            return None;
        }
        let local = hints(batch.model, batch.table, ir, true, |row, _, _| {
            source(row).is_some_and(|unit| units.contains(&unit))
        });
        (local.len() <= MAX_PAIRS && local.contains(&(target, spec))).then_some(local)
    }

    // A sibling import can fill the global frontier with other callers
    // of the same operations. Try the declarations beside the functions
    // in the two original call trees. Provenance narrows hints only.
    fn dependency_pairs(
        &self,
        batch: &Evaluation<'a, '_>,
        target: usize,
        spec: usize,
    ) -> Option<Vec<(usize, usize)>> {
        self.last_selected?;
        let ir = self.selection.ir;
        let mut order = Vec::new();
        for root in [target, spec] {
            visit(ir, root, &mut order, &mut BTreeSet::new()).ok()?;
        }
        let functions: BTreeSet<_> = order.into_iter().collect();
        // The model and claim table have independent provenance stores.
        fn unit(
            provenance: &hale_model::ProvenanceTable,
            id: hale_model::ProvenanceId,
        ) -> Option<(&str, &str)> {
            let hale_model::Provenance::Source { source, .. } =
                provenance.records.get(id.index())?
            else {
                return None;
            };
            let file = provenance.sources.get(source.index())?;
            Some((&file.path, &file.digest))
        }
        let sources: BTreeSet<_> = batch
            .model
            .entities
            .functions
            .iter()
            .filter_map(|f| {
                let index = ir.symbols.get(&f.name)?;
                functions
                    .contains(index)
                    .then(|| unit(&batch.model.provenance, f.provenance))?
            })
            .collect();
        let pairs = hints(batch.model, batch.table, ir, true, |row, _, _| {
            unit(&batch.table.provenance, row.provenance).is_some_and(|u| sources.contains(&u))
        });
        (pairs.len() <= MAX_PAIRS && pairs.contains(&(target, spec))).then_some(pairs)
    }

    pub(super) fn prove(
        &self,
        batch: &Evaluation<'a, '_>,
        target: usize,
        spec: usize,
        order: &mut Vec<usize>,
        exhausted: &mut Option<ProofBudget>,
    ) -> Option<Derivation> {
        // Preserve every earlier proof, including those assembled across
        // independently focused callees. The last attempt shares the same
        // expansion limit and can use a declaration in either direction.
        let mut work = PeerSearch::default();
        if let Some(d) = self.in_scope(batch, target, spec, order, exhausted, false) {
            return Some(d);
        }
        if self.last_selected.is_some() {
            match self.through_declared(batch, target, spec, order, &mut work) {
                Ok(Some(d)) => return Some(d),
                Err(budget) => {
                    exhausted.get_or_insert(budget);
                }
                Ok(None) => {}
            }
        }
        work.fallback = true;
        if let Some(d) = self.in_scope(batch, target, spec, order, exhausted, true) {
            return Some(d);
        }
        // A comparison through a common result has the same
        // meaning even if all declarations fit the first selection.
        match self.through_declared(batch, target, spec, order, &mut work) {
            Ok(Some(proof)) => return Some(proof),
            Err(budget) => {
                exhausted.get_or_insert(budget);
            }
            Ok(None) => {}
        }
        self.after_call(batch, target, spec, order, &mut work)
            .unwrap_or_else(|budget| {
                exhausted.get_or_insert(budget);
                None
            })
            .or_else(|| {
                self.guarded_call(batch, target, spec, order, &mut work)
                    .unwrap_or_else(|budget| {
                        exhausted.get_or_insert(budget);
                        None
                    })
            })
            .or_else(|| {
                // Focus deeper aligned lookups on actual dependencies.
                // A different implementation of the common result must
                // not spend this budget on its private helpers.
                let mut deps = Vec::new();
                if visit(self.selection.ir, target, &mut deps, &mut BTreeSet::new()).is_ok() {
                    deps.pop(); // target itself
                    work.callees = deps;
                }
                work.path.push((target, spec));
                self.through_declared(batch, target, spec, order, &mut work)
                    .unwrap_or_else(|budget| {
                        exhausted.get_or_insert(budget);
                        None
                    })
            })
            .or_else(|| {
                self.dispatch(batch, target, spec, order, &mut work)
                    .unwrap_or_else(|budget| {
                        exhausted.get_or_insert(budget);
                        None
                    })
            })
    }

    fn in_scope(
        &self,
        batch: &Evaluation<'a, '_>,
        target: usize,
        spec: usize,
        order: &mut Vec<usize>,
        exhausted: &mut Option<ProofBudget>,
        local_only: bool,
    ) -> Option<Derivation> {
        let mut derive = |p: &Self| {
            let mut checked = |proof: Result<Option<Derivation>, ProofBudget>| {
                proof.unwrap_or_else(|budget| {
                    exhausted.get_or_insert(budget);
                    None
                })
            };
            checked(p.derive(target, spec, order))
                .or_else(|| checked(p.aligned(target, spec, order)))
        };
        if !local_only {
            if let Some(proof) = derive(self) {
                return Some(proof);
            }
        }
        {
            let ir = self.selection.ir;
            let select = |focus: Focus, references: &[usize]| {
                self.focused_pairs(target, spec, references, |scope| {
                    self.matching(batch, |a, b| {
                        scope.admits(ir, a, b)
                            && (!scope.require_producer_sorts || scope.on_path(ir, a, b, focus))
                    })
                })
            };
            let mut attempt = |pairs: &[(usize, usize)]| {
                if self.same_frontier(pairs) {
                    return None;
                }
                let mut cached = batch.reuse.focused.borrow_mut();
                // Alternating between producers would otherwise saturate
                // the same sets over and over. A key includes the ordered
                // pairs and overflow state in this immutable program.
                const RECENT: usize = 8;
                let plan = if let Some(i) = cached.iter().rposition(|p| p.same_frontier(pairs)) {
                    cached.remove(i)
                } else {
                    if cached.len() == RECENT {
                        cached.remove(0);
                    }
                    Self::new(ir, pairs)?
                };
                cached.push(plan);
                derive(cached.last()?)
            };
            if local_only {
                let local = self.declared_together(batch, target, spec);
                if let Some(proof) = local.as_ref().and_then(|pairs| attempt(pairs)) {
                    return Some(proof);
                }
                let dependencies = self.dependency_pairs(batch, target, spec)?;
                if local.as_ref() == Some(&dependencies) {
                    return None;
                }
                return attempt(&dependencies);
            }
            let pairs = select(Focus::All, &[])?;
            attempt(&pairs)
                .or_else(|| {
                    // Narrowing can recover a producer after the canonical
                    // cutoff. Its reference may expose another operation
                    // that was invisible when we walked the original prefix.
                    // Follow one layer, keeping the same sorts and every
                    // previously selected pair. Reprove all hints as usual.
                    if pairs.len() >= MAX_PAIRS || !pairs.contains(&(target, spec)) {
                        return None;
                    }
                    let last = self.last_selected?;
                    let references: Vec<_> = pairs
                        .iter()
                        .filter(|&&(a, b)| {
                            (a, b) > last && ir.functions[a].result != ir.functions[target].result
                        })
                        .map(|&(_, b)| b)
                        .collect();
                    if references.is_empty() {
                        return None;
                    }
                    let linked = select(Focus::All, &references)?;
                    if linked.len() > MAX_PAIRS
                        || linked.len() <= pairs.len()
                        || !pairs.iter().all(|p| linked.contains(p))
                    {
                        return None;
                    }
                    attempt(&linked)
                })
                .or_else(|| {
                    if pairs.len() <= MAX_PAIRS {
                        return None;
                    }
                    let mut direct = select(Focus::Producers, &[])?;
                    if direct.len() > MAX_PAIRS {
                        // Prefer the requested endpoints and specializations
                        // on the corresponding input. This only selects hints.
                        direct = select(Focus::Forwarded(spec), &[])?;
                    }
                    if direct.len() > MAX_PAIRS || !direct.contains(&(target, spec)) {
                        return None;
                    }
                    attempt(&direct)
                })
                .or_else(|| {
                    if pairs.len() <= MAX_PAIRS {
                        return None;
                    }
                    // Comparing two implementations can require a different
                    // set of laws than comparing either one with a reference.
                    // First keep exactly the pairs inside the two call trees.
                    let path = |root| {
                        let mut deps = Vec::new();
                        visit(ir, root, &mut deps, &mut BTreeSet::new()).ok()?;
                        Some(deps.into_iter().collect::<BTreeSet<_>>())
                    };
                    let left = path(target)?;
                    let right = path(spec)?;
                    let on_path = |i| left.contains(&i) || right.contains(&i);
                    let inside = |a, b| on_path(a) && on_path(b);
                    let exact = self.matching(batch, inside);
                    if exact.len() > MAX_PAIRS || !exact.contains(&(target, spec)) {
                        return None;
                    }
                    attempt(&exact).or_else(|| {
                        // Reference proofs can also use an intermediate
                        // returning the same result, or a specialization
                        // of a helper used on just one side. Exclude other
                        // wrappers with the public signature, as in Forwarded.
                        let goal = &ir.functions[target];
                        let related = self.matching(batch, |a, b| {
                            if inside(a, b) {
                                return true;
                            }
                            let f = &ir.functions[a];
                            if let Ok(Equations::Return(Value::Apply(h, _))) = &f.equations {
                                if left.contains(h) != right.contains(h) {
                                    return true;
                                }
                                if f.inputs == goal.inputs && !on_path(a) {
                                    return false;
                                }
                            }
                            f.result == goal.result
                        });
                        if related.len() > MAX_PAIRS || related == exact {
                            return None;
                        }
                        attempt(&related)
                    })
                })
        }
    }

    // Proofs include the dependency order of the current consumer.
    // Share the checked plan, never the consumer's private assumptions.
    fn derive(
        &self,
        target: usize,
        spec: usize,
        order: &mut Vec<usize>,
    ) -> Result<Option<Derivation>, ProofBudget> {
        // An exhausted saturation attempt must not obscure a direct
        // comparison through a selected and independently checked call.
        match self.known(target, spec, order) {
            Ok(None) => self.via_peer(target, spec, order, &mut PeerSearch::default(), None, false),
            Err(previous) if previous.name == "closure_depth" => {
                match self.via_peer(target, spec, order, &mut PeerSearch::default(), None, false) {
                    Ok(Some(proof)) => Ok(Some(proof)),
                    _ => Err(previous),
                }
            }
            result => result,
        }
    }

    fn known(
        &self,
        target: usize,
        spec: usize,
        order: &mut Vec<usize>,
    ) -> Result<Option<Derivation>, ProofBudget> {
        let id = key(target, spec);
        if self.last_selected.is_some_and(|last| (target, spec) > last)
            && projection(self.selection.ir, target, spec).is_some()
        {
            return Err(limit("closure_pairs", MAX_PAIRS, MAX_PAIRS + 1));
        }
        if !self.selection.rows.contains_key(&id) {
            // A conditional expression has no unconditional application
            // identity in the worklist. Use the same bounded candidates
            // to prove it directly, retaining both arms and the guard.
            let ir = self.selection.ir;
            // Either endpoint can be the conditional definition. Preserve
            // the direction of the user's claim in discovery and replay.
            if [target, spec].into_iter().any(|i| {
                matches!(
                    ir.functions[i].equations,
                    Ok(Equations::Return(Value::Branch(..)))
                )
            }) {
                if self.last_selected.is_some_and(|last| (target, spec) > last) {
                    return Err(limit("closure_pairs", MAX_PAIRS, MAX_PAIRS + 1));
                }
                let result = reduce::rewrite::conditional(
                    ir,
                    target,
                    spec,
                    order,
                    &self.selection.candidates,
                );
                if result
                    .as_ref()
                    .is_some_and(|p| p.extra_inductions() >= MAX_USES)
                {
                    return Err(limit("closure_replay_uses", MAX_USES, MAX_USES + 1));
                }
                return Ok(result);
            }
            return Ok(None);
        }
        if self.saturated.facts.contains_key(&id) {
            let empty = Table::new();
            let mut deps = order.clone();
            let mut used = 0;
            let d = self.selection.derive(
                &id,
                false,
                &empty,
                &self.saturated.facts,
                &mut deps,
                &mut used,
            );
            if used > MAX_USES {
                return Err(limit("closure_replay_uses", MAX_USES, used));
            }
            if d.is_some() {
                *order = deps;
            }
            return Ok(d);
        }
        let Some((synth, reason)) = &self.synthesized else {
            if self.saturated.exhausted {
                let limits = Limits::default();
                if self.saturated.work == limits.work {
                    return Err(limit("closure_work", limits.work, limits.work + 1));
                }
                return Err(limit("closure_rounds", limits.rounds, limits.rounds + 1));
            }
            return Ok(None);
        };
        if !synth.facts.contains_key(&id) {
            let mut used = 1;
            if let Some(row) = self.selection.rows.get(&id) {
                if let Some(proof) = self.selection.caller(row, synth, order, &mut used) {
                    return Ok(Some(proof));
                }
                if used > MAX_USES {
                    return Err(limit("closure_replay_uses", MAX_USES, used));
                }
            }
            if synth.exhausted {
                let limits = SearchLimits::default();
                return Err(match reason {
                    Some(closure::SearchExhaustion::Work) => {
                        limit("closure_work", limits.work, limits.work + 1)
                    }
                    Some(closure::SearchExhaustion::Rounds) => {
                        limit("closure_rounds", limits.rounds, limits.rounds + 1)
                    }
                    Some(closure::SearchExhaustion::Subgoals) => {
                        limit("closure_subgoals", limits.subgoals, limits.subgoals + 1)
                    }
                    Some(closure::SearchExhaustion::TermSize) => {
                        limit("closure_term_depth", 64, 65)
                    }
                    Some(closure::SearchExhaustion::Depth) | None => {
                        limit("closure_depth", limits.depth, limits.depth + 1)
                    }
                });
            }
            return Ok(None);
        }
        let mut deps = order.clone();
        let mut used = 0;
        let d = self.selection.derive(
            &id,
            true,
            &synth.lemmas,
            &synth.facts,
            &mut deps,
            &mut used,
        );
        if used > MAX_USES {
            return Err(limit("closure_replay_uses", MAX_USES, used));
        }
        if d.is_some() {
            *order = deps;
        }
        Ok(d)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shift_and_remainder_keep_valid_literal_right_operands_under_parse_and_congruence() {
        let ir = Program::default();
        let inputs = vec![Sort::Word];
        let word = |n: i64| Term::App {
            sort: sort(Sort::Word),
            symbol: format!("hale:word:{n}"),
            args: vec![],
        };
        let bin = |op: &str, a: Term, b: Term| Term::App {
            sort: sort(Sort::Word),
            symbol: format!("hale:binary:{op}"),
            args: vec![a, b],
        };

        assert!(parse_value(&ir, &inputs, &bin("Shl", Term::Var(0), word(0))).is_some());
        assert!(parse_value(&ir, &inputs, &bin("Shr", Term::Var(0), word(63))).is_some());
        assert!(parse_value(&ir, &inputs, &bin("Shl", Term::Var(0), word(-1))).is_none());
        assert!(parse_value(&ir, &inputs, &bin("Shr", Term::Var(0), word(64))).is_none());
        assert!(parse_value(&ir, &inputs, &bin("Shl", Term::Var(0), Term::Var(0))).is_none());

        assert!(parse_value(&ir, &inputs, &bin("Rem", Term::Var(0), word(7))).is_some());
        assert!(parse_value(&ir, &inputs, &bin("Rem", Term::Var(0), word(0))).is_none());
        assert!(parse_value(&ir, &inputs, &bin("Rem", Term::Var(0), word(-3))).is_none());
        assert!(parse_value(&ir, &inputs, &bin("Rem", Term::Var(0), Term::Var(0))).is_none());

        // Congruence on slot 0 of Shl/Shr/Rem is permitted when the right literal matches,
        // while slot 1 is refused so a context hole never enters a shift count or modulus.
        let shl_a = Value::Binary(Op::Shl, Value::Slot(0).into(), Value::Lit(3).into());
        let shl_b = Value::Binary(Op::Shl, Value::Lit(9).into(), Value::Lit(3).into());
        assert!(congruence_context(&shl_a, &shl_b, 0, 1).is_some());
        let shl_c = Value::Binary(Op::Shl, Value::Slot(0).into(), Value::Lit(4).into());
        assert!(congruence_context(&shl_a, &shl_c, 1, 1).is_none());

        let rem_a = Value::Binary(Op::Rem, Value::Slot(0).into(), Value::Lit(5).into());
        let rem_b = Value::Binary(Op::Rem, Value::Lit(9).into(), Value::Lit(5).into());
        assert!(congruence_context(&rem_a, &rem_b, 0, 1).is_some());
        let rem_c = Value::Binary(Op::Rem, Value::Slot(0).into(), Value::Lit(7).into());
        assert!(congruence_context(&rem_a, &rem_c, 1, 1).is_none());

        // Ordinary word operations still permit congruence in either operand position.
        let add_a = Value::Binary(Op::Add, Value::Slot(0).into(), Value::Lit(3).into());
        let add_c = Value::Binary(Op::Add, Value::Slot(0).into(), Value::Lit(4).into());
        assert!(congruence_context(&add_a, &add_c, 1, 1).is_some());
    }
}
