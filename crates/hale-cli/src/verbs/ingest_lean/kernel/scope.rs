//! Check declaration-local references before projecting kernel data. Lean
//! supplies typing judgments. This pass checks their graph and scope only.
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

fn index(v: &Value) -> Result<usize, String> {
    v.as_u64()
        .and_then(|n| n.try_into().ok())
        .ok_or_else(|| "expected a node index".into())
}

fn array(v: &Value) -> Result<&[Value], String> {
    v.as_array()
        .map(Vec::as_slice)
        .ok_or_else(|| "expected a graph array".into())
}

fn fields(node: &Value) -> Result<&'static [&'static str], String> {
    Ok(match node["op"].as_str().ok_or("missing expression tag")? {
        "app" => &["fn", "arg"],
        "lam" | "forall" => &["type", "body"],
        "let" => &["type", "value", "body"],
        "proj" => &["body"],
        "const" | "sort" | "bvar" | "fvar" | "mvar" | "nat" | "str" | "literal" => &[],
        _ => return Err("unknown expression tag".into()),
    })
}

pub(super) fn validate(row: &Value) -> Result<(), String> {
    let nodes = array(&row["nodes"])?;
    let syntax = index(&row["syntax_nodes"])?;
    let contexts = array(&row["contexts"])?;
    let occurrences = array(&row["occurrences"])?;
    let error = row.get("kernel_error");
    let value_occ = row
        .get("value_occurrence")
        .ok_or("missing value occurrence")?;
    let type_occ = row
        .get("type_occurrence")
        .ok_or("missing type occurrence")?;
    if syntax > nodes.len() {
        return Err("invalid syntax prefix".into());
    }
    // Compute the minimum number of surrounding binders each open term
    // needs, including the inferred types. Never expand the DAG into a tree.
    let mut needed = Vec::<usize>::new();
    let mut used = vec![false; nodes.len()];
    for (i, node) in nodes.iter().enumerate() {
        let mut need = match node["op"].as_str() {
            Some("bvar") => index(&node["index"])?
                .checked_add(1)
                .ok_or("binder overflow")?,
            Some("fvar" | "mvar") if error.is_none() => return Err("unresolved variable".into()),
            _ => 0,
        };
        for &field in fields(node)? {
            let child = index(&node[field])?;
            let depth = needed.get(child).ok_or("expression not in postorder")?;
            let binds = field == "body" && node["op"] != "proj";
            need = need.max(depth.saturating_sub(usize::from(binds)));
            if i < syntax || child >= syntax {
                used[child] = true;
            }
        }
        needed.push(need);
    }

    // A rule RHS is an additional root, never a child of the recursor type.
    // On annotation failure the raw roots survive without any typed uses.
    let rules = array(&row["rule_roots"])?;
    let uses = array(&row["rule_occurrences"])?;
    let count = match (row["kind"].as_str(), row.get("recursor_rules")) {
        (Some("recursor"), Some(metadata)) => array(metadata)?.len(),
        (Some("recursor"), None) | (_, Some(_)) => return Err("invalid recursor metadata".into()),
        _ => 0,
    };
    if rules.len() != count || uses.len() != if error.is_some() { 0 } else { count } {
        return Err("recursor rule root count mismatch".into());
    }
    let mut roots = vec![index(&row["type"])?];
    let mut root_uses = vec![type_occ];
    if !row.get("value").ok_or("missing value field")?.is_null() {
        roots.push(index(&row["value"])?);
        root_uses.push(value_occ);
    } else if !value_occ.is_null() {
        return Err("unexpected value occurrence".into());
    }
    for rule in rules {
        roots.push(index(rule)?);
    }
    root_uses.extend(uses);
    for &expr in &roots {
        if expr >= syntax {
            return Err("root outside syntax prefix".into());
        }
        used[expr] = true;
    }
    if let Some(err) = error {
        if err.as_str().unwrap_or("").is_empty()
            || !contexts.is_empty()
            || !occurrences.is_empty()
            || !type_occ.is_null()
            || !value_occ.is_null()
            || syntax != nodes.len()
            || used.contains(&false)
        {
            return Err("invalid graph after kernel error".into());
        }
        return Ok(());
    }

    let mut depths = vec![0usize];
    let mut scopes = BTreeMap::new();
    for c in contexts {
        let key = (index(&c["parent"])?, index(&c["binder"])?);
        let depth = depths.get(key.0).ok_or("context parent out of order")? + 1;
        if scopes.insert(key, depths.len()).is_some() {
            return Err("duplicate binder scope".into());
        }
        depths.push(depth);
    }
    let mut pairs = Vec::new();
    let mut unique = BTreeSet::new();
    let mut linked = vec![false; occurrences.len()];
    for occ in occurrences {
        let expr = index(&occ["expr"])?;
        let ctx = index(&occ["context"])?;
        let ty = index(&occ["type"])?;
        let depth = depths.get(ctx).ok_or("unknown context")?;
        if expr >= syntax || ty >= nodes.len() || needed[expr] > *depth || needed[ty] > *depth {
            return Err("expression or inferred type out of scope".into());
        }
        if ty >= syntax {
            used[ty] = true;
        }
        if !unique.insert((expr, ctx)) {
            return Err("duplicate contextual occurrence".into());
        }
        let node = &nodes[expr];
        let binder = matches!(node["op"].as_str(), Some("lam" | "forall"));
        match occ.get("proof_binder") {
            Some(Value::Bool(_)) if binder => (),
            None if !binder => (),
            _ => return Err("invalid proof binder annotation".into()),
        }
        let children = array(&occ["children"])?;
        let roles = fields(node)?;
        if roles.len() != children.len() {
            return Err("wrong occurrence arity".into());
        }
        for (&role, child) in roles.iter().zip(children) {
            let scope = if role == "body" && (binder || node["op"] == "let") {
                scopes.remove(&(ctx, expr)).ok_or("missing binder scope")?
            } else {
                ctx
            };
            let id = index(child)?;
            if pairs.get(id) != Some(&(index(&node[role])?, scope)) {
                return Err("wrong occurrence child or scope".into());
            }
            linked[id] = true;
        }
        pairs.push((expr, ctx));
    }
    for (expr, occ) in roots.into_iter().zip(root_uses) {
        let id = index(occ)?;
        if pairs.get(id) != Some(&(expr, 0)) {
            return Err("wrong declaration root occurrence".into());
        }
        linked[id] = true;
    }
    if !scopes.is_empty() || linked.contains(&false) || used.contains(&false) {
        return Err("unreachable expression, context or occurrence".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn graph() -> Value {
        json!({
            "syntax_nodes":3, "nodes":[{"op":"sort"}, {"op":"bvar","index":0},
                {"op":"forall","type":0,"body":1}, {"op":"sort"}],
            "type":2, "value":null, "type_occurrence":2, "value_occurrence":null,
            "rule_roots":[], "rule_occurrences":[],
            "contexts":[{"parent":0, "binder":2}],
            "occurrences":[
                {"expr":0,"context":0,"type":3,"children":[]},
                {"expr":1,"context":1,"type":0,"children":[]},
                {"expr":2,"context":0,"type":0,"children":[0,1],"proof_binder":false}
            ]
        })
    }

    #[test]
    fn rule_roots_follow_metadata_and_require_matching_empty_context_uses() {
        let mut row = graph();
        row["kind"] = json!("recursor");
        row["recursor_rules"] = json!([{}]);
        row["rule_roots"] = json!([0]);
        row["rule_occurrences"] = json!([0]);
        validate(&row).unwrap();
        for (key, value) in [
            ("recursor_rules", json!([])),
            ("rule_roots", json!([3])),
            ("rule_occurrences", json!([])),
            ("rule_occurrences", json!([2])),
        ] {
            let mut bad = row.clone();
            bad[key] = value;
            assert!(validate(&bad).is_err(), "{key}");
        }
        row["rule_roots"] = json!([1]);
        row["rule_occurrences"] = json!([1]);
        assert!(validate(&row).is_err());
    }

    #[test]
    fn rejects_bad_edges_and_scope_escape() {
        validate(&graph()).unwrap();
        for (path, value) in [
            ("/nodes/2/body", json!(2)),
            ("/contexts/0/parent", json!(1)),
            ("/occurrences/1/context", json!(0)),
            ("/occurrences/2/type", json!(1)),
            ("/occurrences/2/children", json!([1, 0])),
            ("/type_occurrence", json!(0)),
        ] {
            let mut row = graph();
            *row.pointer_mut(path).unwrap() = value;
            assert!(validate(&row).is_err(), "{path}");
        }
    }
}
