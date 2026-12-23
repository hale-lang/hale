//! Reuse unconditional equations between fully projected functions.
//! The worklist never receives a verdict as a proof. It can propose
//! earlier facts, whose proofs are reconstructed in the current program.
use super::{reduce, visit, Derivation, Equations, Op, Program, Rewrite, Sort, Value};
use crate::proof::diagnostic::limit;
use hale_syntax::error::ProofBudget;

pub(super) const MAX_PAIRS: usize = 32;
const MAX_USES: usize = 64;
use crate::proof::closure::{self, Fact, Limits, Rule, Source, Statement, Table, Term};
use std::collections::{BTreeMap, BTreeSet};

struct Pair {
    entry: usize,
    reference: usize,
    left: Value,
    right: Value,
}

fn sort(t: Sort) -> String {
    match t {
        Sort::Word => "hale:BitVec64".into(),
        Sort::Data(i) => format!("hale:data:{i}"),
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

// Only variable substitutions, including weakening and permutation.
// Rebuild the two actual endpoints before using an edge. An occurrence
// in a context is replaced once, leaving every other argument untouched.
fn rename(v: &Value, args: &[Value]) -> Option<Value> {
    let children = |xs: &[Value]| xs.iter().map(|x| rename(x, args)).collect::<Option<_>>();
    Some(match v {
        Value::Slot(i) => args.get(*i)?.clone(),
        Value::Lit(n) => Value::Lit(*n),
        Value::Construct(t, k, xs) => Value::Construct(*t, *k, children(xs)?),
        Value::Apply(i, xs) => Value::Apply(*i, children(xs)?),
        Value::Binary(op, x, y) => {
            Value::Binary(*op, rename(x, args)?.into(), rename(y, args)?.into())
        }
        _ => return None,
    })
}

impl Selection<'_> {
    // A seed may itself compose independently derivable equations.
    // The ordinary rewrite pass accepts only freshly rediscovered proofs.
    // It does not consult the worklist or call closure discovery.
    fn seed(&self, row: &Pair, order: &mut Vec<usize>) -> Option<Derivation> {
        for i in [row.entry, row.reference] {
            visit(self.ir, i, order, &mut BTreeSet::new()).ok()?;
        }
        reduce::discover(self.ir, row.entry, row.reference, order)
            .ok()
            .or_else(|| {
                reduce::rewrite::seed(self.ir, row.entry, row.reference, order, &self.candidates)
            })
    }

    fn check(&self, id: &str, rule: Option<&Rule>) -> bool {
        let Some(row) = self.rows.get(id) else {
            return false;
        };
        match rule {
            None => self.seed(row, &mut vec![]).is_some(),
            Some(rule) => self.links(row, rule).is_some(),
        }
    }

    fn links<'a>(&self, row: &Pair, rule: &'a Rule) -> Option<Vec<Use<'a>>> {
        let Rule::Equality { path, argument } = rule else {
            return None;
        };
        let hole = self.ir.functions[row.entry].inputs.len();
        let (start, end, context) = if let Some(slot) = argument {
            let (Value::Apply(i, xs), Value::Apply(j, ys)) = (&row.left, &row.right) else {
                return None;
            };
            if i != j
                || xs.len() != ys.len()
                || xs
                    .iter()
                    .zip(ys)
                    .enumerate()
                    .any(|(n, (x, y))| n != *slot && x != y)
            {
                return None;
            }
            let mut fields = xs.clone();
            *fields.get_mut(*slot)? = Value::Slot(hole);
            (xs.get(*slot)?, ys.get(*slot)?, Value::Apply(*i, fields))
        } else {
            (&row.left, &row.right, Value::Slot(hole))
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
            let src = self.rows.get(id)?;
            if !hypotheses.is_empty()
                || arguments.len() != self.ir.functions[src.entry].inputs.len()
            {
                return None;
            }
            let args = arguments
                .iter()
                .zip(&self.ir.functions[src.entry].inputs)
                .map(|(t, ty)| {
                    let Term::Var(i) = t else { return None };
                    (self.ir.functions[row.entry].inputs.get(*i) == Some(ty))
                        .then_some(Value::Slot(*i))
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
                id,
                reverse: edge.reverse,
                context: context.clone(),
                args,
            });
        }
        (!uses.is_empty() && &current == end).then_some(uses)
    }

    fn derive(
        &self,
        id: &str,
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
            let proof = self.seed(row, order)?;
            // A rewrite seed also expands to a tree of auxiliary proofs.
            if matches!(
                proof,
                Derivation::Fold { .. } | Derivation::FoldPrefixes { .. }
            ) {
                *used += 1;
                if *used > MAX_USES {
                    return None;
                }
            }
            if let Derivation::Rewrite { steps, .. } = &proof {
                let auxiliaries = steps
                    .iter()
                    .filter(|step| {
                        matches!(
                            step.proof,
                            Derivation::Fold { .. } | Derivation::FoldPrefixes { .. }
                        )
                    })
                    .count();
                *used += (steps.len() + auxiliaries).min(MAX_USES + 1 - *used);
                if *used > MAX_USES {
                    return None;
                }
            }
            return Some(proof);
        };
        for i in [row.entry, row.reference] {
            visit(self.ir, i, order, &mut BTreeSet::new()).ok()?;
        }
        let mut steps = vec![];
        for link in self.links(row, rule)? {
            let source = self.rows.get(link.id)?;
            if facts.get(link.id)?.round >= fact.round {
                return None;
            }
            steps.push(Rewrite {
                entry: source.entry,
                reference: source.reference,
                context: link.context,
                args: link.args,
                reverse: link.reverse,
                proof: self.derive(link.id, facts, order, used)?,
            });
        }
        Some(Derivation::Closure {
            round: fact.round,
            steps,
        })
    }
}

struct Use<'a> {
    id: &'a str,
    reverse: bool,
    context: Value,
    args: Vec<Value>,
}

pub(super) struct Plan<'a> {
    selection: Selection<'a>,
    result: closure::Outcome,
    last_selected: Option<(usize, usize)>,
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
        let result =
            closure::saturate(&table, Limits::default(), |i, r| selection.check(i, r)).ok()?;
        closure::replay(&table, &result.facts, |i, r| selection.check(i, r)).ok()?;
        Some(Self {
            selection,
            result,
            last_selected,
        })
    }

    // Proofs include the dependency order of the current consumer.
    // Share the checked plan, never the consumer's private assumptions.
    pub(super) fn derive(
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
                return Ok(reduce::rewrite::conditional(
                    ir,
                    target,
                    spec,
                    order,
                    &self.selection.candidates,
                ));
            }
            return Ok(None);
        }
        if !self.result.facts.contains_key(&id) && self.result.exhausted {
            let limits = Limits::default();
            if self.result.work == limits.work {
                return Err(limit("closure_work", limits.work, limits.work + 1));
            }
            return Err(limit("closure_rounds", limits.rounds, limits.rounds + 1));
        }
        let mut deps = order.clone();
        let mut used = 0;
        let d = self
            .selection
            .derive(&id, &self.result.facts, &mut deps, &mut used);
        if used > MAX_USES {
            return Err(limit("closure_replay_uses", MAX_USES, used));
        }
        if d.is_some() {
            *order = deps;
        }
        Ok(d)
    }
}
