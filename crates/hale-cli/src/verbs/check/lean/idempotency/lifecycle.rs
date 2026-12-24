//! Keep the ordered source trace separate from the endpoint graph.
//! A directly reached segment can use the already checked method history.
use super::super::lean_string;
use hale_model::{
    proof::lifecycle::{Barrier, Reply, Step, Trace, Value},
    ApplicationModel, DispatchKind, FunctionId, FunctionKind,
};
use serde_json::{json, Value as Json};
use std::fmt::Write;

fn path(names: &[String]) -> String {
    format!(
        "[{}]",
        names
            .iter()
            .map(|n| lean_string(n))
            .collect::<Vec<_>>()
            .join(", ")
    )
}

// Keep the complete description of an opaque argument in the trace.
// Only the word and single-field literal constructors can supply input.
fn description(v: &Value) -> String {
    match v {
        Value::Int(n) => format!("Int({n})"),
        Value::Local(i) => format!("Local({i})"),
        Value::Record { name, fields } => {
            let fields = fields
                .iter()
                .map(|(key, value)| format!("({}, {})", lean_string(key), description(value)))
                .collect::<Vec<_>>()
                .join(", ");
            format!(
                "Record {{ name: {}, fields: [{fields}] }}",
                lean_string(name)
            )
        }
    }
}

fn operand(v: &Value) -> String {
    match v {
        Value::Int(n) => return format!("(.word ({} : BitVec 64))", *n as u64),
        Value::Local(slot) => return format!("(.slot {slot})"),
        Value::Record { name, fields } => {
            if let [(field, Value::Int(n))] = &fields[..] {
                return format!(
                    "(.record {} {} ({} : BitVec 64))",
                    lean_string(name),
                    lean_string(field),
                    *n as u64
                );
            }
        }
    }
    format!("(.other {})", lean_string(&description(v)))
}

fn reason(b: &Barrier) -> String {
    match b {
        Barrier::Assertion => "Assertion".into(),
        Barrier::Write(fields) => format!("Write({})", path(fields)),
        Barrier::Mutable => "Mutable".into(),
        Barrier::Alias => "Alias".into(),
        Barrier::Unresolved => "Unresolved".into(),
        Barrier::Unsupported => "Unsupported".into(),
    }
}

fn reply(r: Reply) -> Option<u32> {
    match r {
        Reply::Bind(i) => Some(i),
        Reply::Discard => None,
    }
}

fn op(s: &Step) -> String {
    match s {
        Step::Bind { slot, value } => format!("(.bind {slot} {})", operand(value)),
        Step::Barrier(b) => format!("(.barrier {})", lean_string(&reason(b))),
        Step::Increment { path: p, by } => {
            format!("(.increment ⟨{}, ({} : BitVec 64)⟩)", path(p), *by as u64)
        }
        Step::Invoke { .. } => format!("(.invoke {})", call(s).expect("invoke case")),
    }
}

fn call(s: &Step) -> Option<String> {
    let Step::Invoke {
        call,
        receiver,
        args,
        reply: r,
        fallback,
    } = s
    else {
        return None;
    };
    let use_result = reply(*r).map_or(".discard".into(), |i| format!("(.bind {i})"));
    let otherwise = fallback
        .as_ref()
        .map_or("none".into(), |v| format!("(some {})", operand(v)));
    let arguments = args.iter().map(operand).collect::<Vec<_>>().join(", ");
    Some(format!(
        "⟨{}, {}, {}, [{arguments}], {use_result}, {otherwise}⟩",
        call.site,
        call.to.index(),
        path(receiver)
    ))
}

fn trace(out: &mut String, hook: usize, t: &Trace, calls: &[&hale_model::Call]) {
    let sites = calls
        .iter()
        .map(|c| format!("({}, {})", c.site, c.to.index()))
        .collect::<Vec<_>>()
        .join(", ");
    let code = t.steps.iter().map(op).collect::<Vec<_>>().join(",\n    ");
    writeln!(
        out,
        "open HaleCore.Retry.Lifecycle in
def lifecycleTrace_{hook} : Trace := ⟨{}, {hook}, [{sites}], [
    {code}]⟩",
        t.owner.index()
    )
    .unwrap();
}

fn request(input: &Value, args: &[String]) -> Option<i64> {
    let [arg] = args else { return None };
    match input {
        Value::Int(n) if !arg.contains('.') => Some(*n),
        Value::Record { fields, .. } => match &fields[..] {
            [(key, Value::Int(n))] if arg.split_once('.')?.1 == key => Some(*n),
            _ => None,
        },
        _ => None,
    }
}

fn pair(
    model: &ApplicationModel,
    lower: &[(usize, usize)],
    proved: &[Json],
    hook: FunctionId,
    calls: &[&hale_model::Call],
    t: &Trace,
    at: usize,
) -> Option<(Json, String)> {
    let [Step::Bind { slot, value }, a @ Step::Invoke {
        call: first,
        receiver,
        args,
        reply: r,
        fallback: None,
    }, rest @ ..] = &t.steps[at..]
    else {
        return None;
    };
    let (b, change, increment) = match rest {
        [Step::Increment { path: p, by }, b, ..]
            if !p.is_empty() && p.first() != receiver.first() =>
        {
            (
                b,
                format!("(some ⟨{}, ({} : BitVec 64)⟩)", path(p), *by as u64),
                json!({"path":p,"by":by}),
            )
        }
        [b, ..] => (b, "none".to_string(), Json::Null),
        _ => return None,
    };
    let Step::Invoke {
        call: second,
        receiver: other,
        args: again,
        reply: s,
        fallback: None,
    } = b
    else {
        return None;
    };
    let target = first.to;
    let id = target.index();
    let owner = t.owner.index();
    let h = hook.index();
    if receiver.is_empty()
        || receiver != other
        || args.as_slice() != [Value::Local(*slot)]
        || args != again
        || first.site >= second.site
        || first.to != second.to
        || reply(*r) == Some(*slot)
        || reply(*s) == Some(*slot)
        || (r == s && r != &Reply::Discard)
        || [first, second].iter().any(|c| {
            c.from != hook
                || c.in_loop
                || c.unbounded
                || !matches!(c.dispatch, DispatchKind::Direct)
        })
        || lower.binary_search(&(h, id)).is_err()
    {
        return None;
    }
    let ordinal = calls.windows(2).position(|w| w == [first, second])?;
    let method = model
        .analyses
        .proof_bodies
        .subjects
        .get(&target)?
        .as_ref()
        .ok()?;
    let word = request(value, &method.arguments)?;
    let proof = proved.iter().find(|v| v["function"] == id)?;
    if proof["retry"]["invocations"].is_null() && proof["direct_repetition"]["status"] != "proved" {
        return None;
    }
    let theorem = format!("lifecycle_{h}_{at}_{id}");
    let desc = json!({"owner":owner,"hook":h,"function":id,"position":at,"ordinal":ordinal,
        "slot":slot,"request":word,"receiver":receiver,"first_site":first.site,"second_site":second.site,
        "first_reply":reply(*r),"second_reply":reply(*s),"increment":increment,"theorem":theorem});
    let behavior = if proof.get("callee").is_some() {
        format!("method_behavior_{id}.1")
    } else {
        format!("method_behavior_{id}")
    };
    let assertion = format!(
        "open HaleCore.Retry.Lifecycle in
def {theorem}_segment : Pair :=
  ⟨{at}, {ordinal}, {slot}, {}, {}, {change}, {}⟩
theorem {theorem} :
    HaleCore.Retry.Lifecycle.Checked Functional.invoke_{id} Functional.method_{id}
      lower full lifecycleTrace_{h} {theorem}_segment {id} (({} : BitVec 64), ()) :=
  HaleCore.Retry.Lifecycle.check (by decide +kernel) (by decide +kernel) (by decide +kernel)
    (HaleIR.ReturnsStep.at_call {behavior}) invocations_{id} lost_retry_{id}\n",
        operand(value),
        call(a)?,
        call(b)?,
        word as u64
    );
    Some((desc, assertion))
}

pub(super) fn emit(
    model: &ApplicationModel,
    out: &mut String,
    lower: &[(usize, usize)],
    proved: &[Json],
) -> String {
    let mut rows = vec![];
    for (&hook, t) in &model.analyses.proof_bodies.lifecycles {
        let f = &model.entities.functions[hook.index()];
        if f.kind != FunctionKind::Hook || f.owner != Some(t.owner) {
            continue;
        }
        let mut calls = model
            .relations
            .calls
            .iter()
            .filter(|c| c.from == hook)
            .collect::<Vec<_>>();
        calls.sort_by_key(|c| c.site);
        let mut emitted = false;
        for at in 0..t.steps.len() {
            if let Some((row, proof)) = pair(model, lower, proved, hook, &calls, t, at) {
                if rows.is_empty() {
                    out.push_str(include_str!(
                        "../../../../../../../lean/Verification/Lifecycle.lean"
                    ));
                }
                if !emitted {
                    trace(out, hook.index(), t, &calls);
                    emitted = true;
                }
                out.push_str(&proof);
                rows.push(row);
            }
        }
    }
    if rows.is_empty() {
        String::new()
    } else {
        format!("  \"lifecycle_pairs\": {},\n", json!(rows))
    }
}
