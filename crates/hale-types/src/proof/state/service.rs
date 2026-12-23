//! Lift each visible prefix of a projected operation. The current
//! receiver must be the preceding prefix on the same admitted request.
//! Private bindings keep their entry values after a receiver mutation.
use super::*;
use crate::proof::method;
use hale_model::proof::{Compare, Method};

type Result<T> = std::result::Result<T, &'static str>;

pub(super) fn operation(
    sites: &Sites<'_>,
    l: &LocusDecl,
    f: &FnDecl,
    fields: &[String],
    writes: &mut Vec<Write>,
) -> Result<Write> {
    let mut prefixes = Vec::new();
    let method = method::project_writes(sites, l, f, |s| prefixes.push(s.to_vec()))?;
    if method.fields != fields {
        return Err("operation and receiver layouts differ");
    }
    let mut fuel = 32768;
    let initial: Vec<_> = (0..fields.len()).map(Term::Arg).collect();
    let mut before = initial.as_slice();
    for after in &prefixes {
        if writes.len() >= 256 {
            return Err("too many writes");
        }
        writes.push(transition(&method, f, before, after, &mut fuel)?);
        before = after;
    }
    transition(&method, f, &initial, &method.after, &mut fuel)
}

fn transition(
    m: &Method,
    f: &FnDecl,
    before: &[Term],
    after: &[Term],
    fuel: &mut usize,
) -> Result<Write> {
    let d = before.len();
    let mut parameters = m.arguments.len();
    let mut entry: Vec<_> = (0..d + parameters).map(Term::Arg).collect();
    // A slot that has changed since entry needs a fresh witness for
    // its prior value. Every other slot still contains its entry word.
    for (i, t) in before.iter().enumerate() {
        if t != &Term::Arg(i) {
            entry[i] = Term::Arg(d + parameters);
            parameters += 1;
        }
    }
    let mut skip = Vec::new();
    for case in &m.rejections {
        skip.push(
            case.guard
                .bind(&mut |i| method::apply(&Term::Arg(*i), &entry, fuel))?,
        );
    }
    for (i, t) in before.iter().enumerate() {
        if t != &Term::Arg(i) {
            skip.push(Condition::Compare(
                Compare::Ne,
                Term::Arg(i),
                method::apply(t, &entry, fuel)?,
            ));
        }
    }
    let skip = skip
        .into_iter()
        .reduce(|a, b| Condition::Or(a.into(), b.into()));
    let mut updated: Vec<_> = (0..d).map(Term::Arg).collect();
    for (i, t) in after.iter().enumerate() {
        if t == &before[i] {
            continue;
        }
        let rhs = method::apply(t, &entry, fuel)?;
        updated[i] = match &skip {
            None => rhs,
            Some(cond) => {
                *fuel = fuel
                    .checked_sub(cond.nodes() + 1)
                    .ok_or("write guard budget exhausted")?;
                Term::If(cond.clone().into(), Term::Arg(i).into(), rhs.into())
            }
        };
    }
    Ok(Write {
        method: f.name.name.clone(),
        parameters,
        after: updated,
    })
}
