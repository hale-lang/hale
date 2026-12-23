//! A bounded list is a count followed by signed slots. Only the
//! live prefix is observable. A single list operation is one write,
//! including the length change and the element installed by push.
use super::*;
use hale_model::proof::Compare;
use hale_syntax::bounded_ops;

type Checked<T> = Result<T, &'static str>;
type Layout = BTreeMap<String, (usize, usize)>;

fn receiver(e: &Expr) -> Option<&str> {
    let Expr::Field { receiver, name, .. } = e else {
        return None;
    };
    matches!(receiver.as_ref(), Expr::KwSelf(_)).then_some(name.name.as_str())
}

pub(super) fn external(e: &Expr) -> Option<&str> {
    let ("push" | "clear" | "set" | "truncate", [place, ..]) = bounded_ops::op_call(e)? else {
        return None;
    };
    if receiver(place).is_some() {
        return None;
    }
    // A formal can alias storage passed by a caller. In that case no
    // field name identifies all affected lists.
    Some(if let Expr::Field { name, .. } = place {
        &name.name
    } else {
        ""
    })
}

fn test(c: Compare, a: Term, b: Term, yes: Term, no: Term) -> Term {
    Term::If(Condition::Compare(c, a, b).into(), yes.into(), no.into())
}

pub(in crate::proof) fn read(
    scope: &BTreeMap<String, Term>,
    list: &Expr,
    query: Option<(Term, Term)>,
) -> Checked<Term> {
    let name = receiver(list).ok_or("needs a local list field")?;
    let count = scope
        .get(&format!("self.{name}.count()"))
        .ok_or("unknown list")?
        .clone();
    let Some((index, mut result)) = query else {
        return Ok(count);
    };
    if let Term::Lit(i) = index {
        // Select the finite address once. Only the live-prefix test
        // remains, exactly as for the same observation in a contract.
        return Ok(match scope.get(&format!("self.{name}[{i}]")) {
            Some(value) => test(Compare::Lt, Term::Lit(i), count, value.clone(), result),
            None => result,
        });
    }
    for i in 0..64 {
        let Some(element) = scope.get(&format!("self.{name}[{i}]")) else {
            break;
        };
        let n = Term::Lit(i);
        let live = Condition::Compare(Compare::Lt, n.clone(), count.clone());
        let at = Condition::Compare(Compare::Eq, index.clone(), n);
        result = Term::If(
            Condition::And(at.into(), live.into()).into(),
            element.clone().into(),
            result.into(),
        );
    }
    Ok(result)
}

pub(in crate::proof) fn write(
    stmt: &Stmt,
    layout: &Layout,
    eval: &mut Evaluator<'_>,
    scope: &BTreeMap<String, Term>,
    width: usize,
) -> Checked<Option<Vec<Term>>> {
    let Stmt::Expr(e) = stmt else { return Ok(None) };
    let (call, discarded) = match e {
        Expr::Or {
            inner,
            disposition: OrDisposition::Discard(_),
            ..
        } => (inner.as_ref(), true),
        _ => (e, false),
    };
    let Some((op, [place, args @ ..])) = bounded_ops::op_call(call) else {
        return Ok(None);
    };
    let name = receiver(place).ok_or("needs a direct list field")?;
    let &(base, cap) = layout.get(name).ok_or("unmodeled list")?;
    let len = Term::Arg(base);
    let mut after: Vec<_> = (0..width).map(Term::Arg).collect();
    match (op, args, discarded) {
        ("clear", [], false) => {
            // Inactive slots use a canonical zero in the logical
            // representation. No physical erasure is assumed.
            after[base..=base + cap].fill(Term::Lit(0));
        }
        ("truncate", [n], false) => {
            let n = eval.expression(n, scope)?;
            let low = test(
                Compare::Lt,
                n.clone(),
                Term::Lit(0),
                Term::Lit(0),
                n.clone(),
            );
            after[base] = test(Compare::Lt, n, len.clone(), low, len);
            for i in 0..cap {
                let dst = base + 1 + i;
                after[dst] = test(
                    Compare::Lt,
                    Term::Lit(i as i64),
                    after[base].clone(),
                    Term::Arg(dst),
                    Term::Lit(0),
                );
            }
        }
        ("push", [x], true) => {
            let x = eval.expression(x, scope)?;
            // Enumerate the finite addresses. No increment can overflow
            // and failure to match any slot leaves the entire list alone.
            let mut count = len.clone();
            for i in (0..cap).rev() {
                let dst = base + i + 1;
                let slot = Term::Lit(i as i64);
                after[dst] = test(
                    Compare::Eq,
                    len.clone(),
                    slot.clone(),
                    x.clone(),
                    Term::Arg(dst),
                );
                count = test(
                    Compare::Eq,
                    len.clone(),
                    slot,
                    Term::Lit(i as i64 + 1),
                    count,
                );
            }
            after[base] = count;
        }
        ("set", [index, x], true) => {
            let index = eval.expression(index, scope)?;
            let x = eval.expression(x, scope)?;
            for i in 0..cap {
                let dst = base + i + 1;
                let slot = Term::Lit(i as i64);
                let live = test(
                    Compare::Lt,
                    slot.clone(),
                    len.clone(),
                    x.clone(),
                    Term::Arg(dst),
                );
                after[dst] = test(Compare::Eq, index.clone(), slot, live, Term::Arg(dst));
            }
        }
        _ => return Err("unsupported list operation or error disposition"),
    }
    Ok(Some(after))
}

pub(in crate::proof) fn observe(
    lists: &Layout,
    field: &str,
    old: bool,
    index: Option<(i64, i64)>,
    two_state: bool,
    values: &[Term],
) -> Result<Term, Refusal> {
    if old && !two_state {
        return Err(Invalid("old needs preserves".into()));
    }
    let &(base, cap) = lists
        .get(field)
        .ok_or_else(|| Invalid(format!("unknown signed list `{field}`")))?;
    let get = |i: usize| if old { Term::Arg(i) } else { values[i].clone() };
    let count = get(base);
    let Some((i, k)) = index else {
        return Ok(count);
    };
    if i < 0 || i >= cap as i64 {
        return Ok(Term::Lit(k));
    }
    Ok(test(
        Compare::Lt,
        Term::Lit(i),
        count,
        get(base + 1 + i as usize),
        Term::Lit(k),
    ))
}

/// Establish the representation invariant over every constructor
/// and every individual write. A two-state law still ranges over all
/// well-formed lists, including otherwise unreachable combinations.
pub(in crate::proof) fn valid(lists: &Layout, values: &[Term]) -> Option<Condition<usize>> {
    lists
        .values()
        .map(|&(base, cap)| {
            let x = values[base].clone();
            Condition::And(
                Condition::Compare(Compare::Le, Term::Lit(0), x.clone()).into(),
                Condition::Compare(Compare::Le, x, Term::Lit(cap as i64)).into(),
            )
        })
        .reduce(|p, q| Condition::And(p.into(), q.into()))
}
