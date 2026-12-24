//! Functional observations use the resolved immediate call, independent of
//! whether repetition was requested at the leaf or could be established.
use crate::{
    proof::{method, state::Sites},
    typed_bodies::TypedBodies,
};
use hale_model::{
    proof::{Adapter, Condition, Facts, Method, MethodSource, Term},
    Call, DispatchKind, FunctionId,
};
use hale_syntax::ast::{FnDecl, LocusDecl};
use std::collections::{BTreeMap, BTreeSet};

type Step = Result<Method, &'static str>;
type Declarations<'a> = BTreeMap<FunctionId, (&'a LocusDecl, &'a FnDecl)>;

pub(super) fn derive(
    sites: &Sites<'_>,
    typed: &TypedBodies,
    decls: &Declarations<'_>,
    calls: &[Call],
    selected: &BTreeSet<FunctionId>,
    facts: &mut Facts,
) {
    let mut outgoing = BTreeMap::<FunctionId, Vec<&Call>>::new();
    for call in calls {
        if decls.contains_key(&call.from) {
            outgoing.entry(call.from).or_default().push(call);
        }
    }
    for &start in selected {
        let mut id = start;
        let mut chain = Vec::new();
        let mut seen = BTreeSet::new();
        while !facts.subjects.contains_key(&id) {
            let Some(&(l, f)) = decls.get(&id) else { break };
            if !seen.insert(id) || chain.len() == 16 {
                break;
            }
            let direct = if let Some(leaf) = facts.methods.get(&id) {
                leaf.clone()
            } else {
                method::project(sites, l, f)
            };
            if direct.is_err() {
                if let Some([call]) = outgoing.get(&id).map(Vec::as_slice) {
                    if matches!(call.dispatch, DispatchKind::Direct)
                        && !call.in_loop
                        && !call.unbounded
                    {
                        if let Some(&dest) = decls.get(&call.to) {
                            if let Ok(a) =
                                method::adapter::project(sites, typed, (l, f), dest, call.to)
                            {
                                chain.push((id, a));
                                id = call.to;
                                continue;
                            }
                        }
                    }
                }
            }
            facts.subjects.insert(id, direct);
            break;
        }
        for (caller, a) in chain.into_iter().rev() {
            let step = match facts.subjects.get(&a.target) {
                Some(Ok(callee)) => instantiate(a, callee),
                Some(Err(reason)) => Err(*reason),
                None => Err("recursive or excessively deep method chain"),
            };
            facts.subjects.insert(caller, step);
        }
    }
}

/// Insert the child at its declaration position. The adapter cannot
/// inspect the callee state. Its inputs are outer fields then arguments,
/// with the reply visible only after invocation.
fn instantiate(a: Adapter, target: &Method) -> Step {
    let [result] = target.reply.as_slice() else {
        return Err("expected a single return value");
    };
    if a.fallback.is_some() == target.rejections.is_empty()
        || target.reply_fields.is_some()
        || a.prepare.len() != target.arguments.len()
    {
        return Err("needs a handled signed result with matching parameters");
    }
    let width = target.fields.len();
    let d = width + a.frame.len();
    if d + a.arguments.len() > 64 || a.offset > a.frame.len() {
        return Err("composed method frame exceeds the projection budget");
    }
    let mut fields = a.frame.clone();
    fields.splice(
        a.offset..a.offset,
        target.fields.iter().map(|s| match &a.child {
            Some(child) => format!("{child}.{s}"),
            None => s.clone(),
        }),
    );
    let mut fuel = 16384usize;
    let mut outer: Vec<_> = (0..a.frame.len() + a.arguments.len())
        .map(|i| Term::Arg(if i < a.offset { i } else { i + width }))
        .collect();
    let mut input: Vec<_> = (a.offset..a.offset + width).map(Term::Arg).collect();
    for t in &a.before {
        outer.push(method::apply(t, &outer, &mut fuel)?);
    }
    for t in &a.prepare {
        input.push(method::apply(t, &outer, &mut fuel)?);
    }
    let mut after: Vec<_> = (0..d).map(Term::Arg).collect();
    for (i, t) in target.after.iter().enumerate() {
        after[a.offset + i] = method::apply(t, &input, &mut fuel)?;
    }
    let mut reply = method::apply(result, &input, &mut fuel)?;
    if let Some(fallback) = &a.fallback {
        // All typed failures select the same expression. The executable
        // leaf retains the first matching tag for its own observers.
        let mut tests = Vec::new();
        for case in &target.rejections {
            let test = case
                .guard
                .bind(&mut |i| method::apply(&Term::Arg(*i), &input, &mut fuel))?;
            tests.push(test);
        }
        let rejected = tests
            .into_iter()
            .reduce(|a, b| Condition::Or(a.into(), b.into()))
            .ok_or("missing admission condition")?;
        let fail = method::apply(fallback, &outer, &mut fuel)?;
        let mut select = |no: Term, yes: Term| {
            fuel = fuel
                .checked_sub(rejected.nodes() + 1)
                .ok_or("guarded projection budget exhausted")?;
            Ok::<_, &'static str>(Term::If(rejected.clone().into(), no.into(), yes.into()))
        };
        for (i, word) in after.iter_mut().enumerate().skip(a.offset).take(width) {
            if *word != Term::Arg(i) {
                *word = select(Term::Arg(i), word.clone())?;
            }
        }
        reply = select(fail, reply)?;
    }
    outer.push(reply);
    for t in &a.after {
        outer.push(method::apply(t, &outer, &mut fuel)?);
    }
    let bounded = target
        .bounded
        .iter()
        .map(|(path, (base, cap))| {
            let path = a
                .child
                .as_ref()
                .map_or_else(|| path.clone(), |child| format!("{child}.{path}"));
            (path, (base + a.offset, *cap))
        })
        .collect();
    Ok(Method {
        fields,
        bounded,
        arguments: a.arguments.clone(),
        after,
        reply: vec![method::apply(&a.response, &outer, &mut fuel)?],
        reply_fields: a.result_field.clone().map(|name| vec![name]),
        program: MethodSource::Call(a),
        rejections: vec![],
    })
}
