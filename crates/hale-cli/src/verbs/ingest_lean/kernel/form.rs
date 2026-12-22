//! A finite dependent term is ordinary data here. Distinct indices keep
//! syntax, lexical frames and scoped occurrences in different spaces.
//! Only attributes (including names and universe trees) use text.
use super::Result;
use hale_syntax::ast::{Expr, Literal, StructInit};
use serde_json::{json, Value};
use std::{collections::BTreeMap, fmt::Write};

pub(super) const IDS: &str = "type ExprId = distinct Int;
type ContextId = distinct Int;
type UseId = distinct Int;
";

#[derive(Default)]
struct Record {
    layout: String,
    fields: String,
}

impl Record {
    fn field(&mut self, name: &str, ty: &str, value: &str) {
        writeln!(self.layout, "{name}: {ty};").unwrap();
        writeln!(self.fields, "{name}: {value},").unwrap();
    }

    fn link(&mut self, role: &str, ty: &str, index: &Value) -> Result<()> {
        let n = index
            .as_u64()
            .ok_or_else(|| format!("invalid {role} index"))?;
        self.field(role, ty, &format!("{ty}({n})"));
        Ok(())
    }

    fn labels(&mut self, attrs: Value) {
        if attrs.as_object().is_some_and(|obj| !obj.is_empty()) {
            self.field(
                "attributes",
                "String",
                &json!(attrs.to_string()).to_string(),
            );
        }
    }

    // A record shape is shared by all rows of one constructor.
    fn finish(self, types: &mut BTreeMap<String, String>, name: &str) -> Result<String> {
        let def = format!("type {name} {{\n{}}}\n", self.layout);
        if types.entry(name.into()).or_insert_with(|| def.clone()) != &def {
            return Err(format!("inconsistent kernel record {name}"));
        }
        Ok(format!("{name} {{\n{}}}", self.fields))
    }
}

fn take(v: &mut Value, key: &str) -> Result<Value> {
    v.as_object_mut()
        .and_then(|m| m.remove(key))
        .ok_or_else(|| format!("missing {key}"))
}

// Return the tagged syntax record and its named, ordered edges.
fn syntax(mut expr: Value) -> Result<(String, Record)> {
    let tag = take(&mut expr, "op")?;
    let op = tag.as_str().ok_or("missing kernel constructor")?;
    let keys: &[&str] = match op {
        "app" => &["fn", "arg"],
        "forall" | "lam" => &["type", "body"],
        "let" => &["type", "value", "body"],
        "proj" => &["body"],
        "const" | "sort" | "nat" | "str" | "literal" | "bvar" | "fvar" | "mvar" => &[],
        _ => return Err(format!("unknown expression constructor {op}")),
    };
    let mut rec = Record::default();
    for key in keys {
        rec.link(&format!("ref_{key}"), "ExprId", &take(&mut expr, key)?)?;
    }
    if matches!(op, "bvar" | "proj") {
        let n = take(&mut expr, "index")?.as_u64().ok_or("invalid index")?;
        rec.field("position", "Int", &n.to_string());
    }
    rec.labels(expr);
    Ok((format!("Kernel_{op}"), rec))
}

pub(super) fn render(
    row: &Value,
    label: &str,
    types: &mut BTreeMap<String, String>,
) -> Result<String> {
    let mut header = row.clone();
    let nodes = take(&mut header, "nodes")?;
    let scopes = take(&mut header, "contexts")?;
    let uses = take(&mut header, "occurrences")?;
    let mut form = Record::default();
    for (key, ty) in [
        ("type", "ExprId"),
        ("value", "ExprId"),
        ("type_occurrence", "UseId"),
        ("value_occurrence", "UseId"),
    ] {
        let index = take(&mut header, key)?;
        if !index.is_null() {
            form.link(&format!("ref_{key}"), ty, &index)?;
        }
    }
    for (key, role, ty) in [
        ("rule_roots", "rule", "ExprId"),
        ("rule_occurrences", "rule_use", "UseId"),
    ] {
        let list = take(&mut header, key)?;
        for (i, id) in list
            .as_array()
            .ok_or("missing rule table")?
            .iter()
            .enumerate()
        {
            form.link(&format!("{role}_{i}"), ty, id)?;
        }
    }
    form.labels(header);
    for (i, node) in nodes.as_array().ok_or("missing nodes")?.iter().enumerate() {
        let (name, record) = syntax(node.clone())?;
        form.field(&format!("node_{i}"), &name, &record.finish(types, &name)?);
    }
    for (i, scope) in scopes
        .as_array()
        .ok_or("missing contexts")?
        .iter()
        .enumerate()
    {
        let mut rec = Record::default();
        rec.link("parent", "ContextId", &scope["parent"])?;
        rec.link("binder", "ExprId", &scope["binder"])?;
        let name = "KernelContext";
        form.field(
            &format!("context_{}", i + 1),
            name,
            &rec.finish(types, name)?,
        );
    }
    for (i, u) in uses
        .as_array()
        .ok_or("missing occurrences")?
        .iter()
        .enumerate()
    {
        let mut rec = Record::default();
        rec.link("expression", "ExprId", &u["expr"])?;
        rec.link("scope_id", "ContextId", &u["context"])?;
        rec.link("inferred", "ExprId", &u["type"])?;
        let children = u["children"]
            .as_array()
            .ok_or("missing occurrence children")?;
        for (j, child) in children.iter().enumerate() {
            rec.link(&format!("child_{j}"), "UseId", child)?;
        }
        let kind = if let Some(flag) = u["proof_binder"].as_bool() {
            rec.field("proof_binder", "Bool", &flag.to_string());
            "Binder"
        } else {
            "Use"
        };
        let name = format!("Kernel{kind}_{}", children.len());
        form.field(&format!("use_{i}"), &name, &rec.finish(types, &name)?);
    }
    form.finish(types, label)
}

// Read the production frontend's AST back into the source vocabulary.
// This direction is independent of the record builder above.
fn fields(expr: &Expr) -> Result<(&str, &[StructInit])> {
    let Expr::Struct { path, inits, .. } = expr else {
        return Err("expected kernel data".into());
    };
    let [name] = path.segments.as_slice() else {
        return Err("qualified record name".into());
    };
    Ok((&name.name, inits))
}

fn number(expr: &Expr) -> Result<Value> {
    match expr {
        Expr::Literal(Literal::Int(i), _) if *i >= 0 => Ok(json!(i)),
        _ => Err("expected a nonnegative index".into()),
    }
}

fn index(expr: &Expr, ty: &str) -> Result<Value> {
    match expr {
        Expr::Call { callee, args, .. }
            if matches!(callee.as_ref(),Expr::Ident(id) if id.name==ty) && args.len() == 1 =>
        {
            number(&args[0])
        }
        _ => Err(format!("expected a {ty} index")),
    }
}

fn attrs(fields: &[StructInit]) -> Result<Value> {
    let Some(field) = fields.iter().find(|f| f.name.name == "attributes") else {
        return Ok(json!({}));
    };
    let Expr::Literal(Literal::String(s), _) = &field.value else {
        return Err("missing attribute literal".into());
    };
    let v: Value = serde_json::from_str(s).map_err(|e| e.to_string())?;
    if !v.is_object() {
        return Err("invalid attribute object".into());
    }
    Ok(v)
}

fn read_node(expr: &Expr) -> Result<Value> {
    let (kind, fields) = fields(expr)?;
    let mut node = attrs(fields)?;
    node["op"] = json!(kind.strip_prefix("Kernel_").ok_or("expected a term node")?);
    for f in fields {
        match f.name.name.as_str() {
            "attributes" => (),
            "position" => node["index"] = number(&f.value)?,
            key => {
                node[key.strip_prefix("ref_").ok_or("unknown term field")?] =
                    index(&f.value, "ExprId")?
            }
        }
    }
    Ok(node)
}

fn read_use(expr: &Expr) -> Result<Value> {
    let (kind, fields) = fields(expr)?;
    let mut row = json!({});
    let mut children = vec![];
    for f in fields {
        match f.name.name.as_str() {
            "expression" => row["expr"] = index(&f.value, "ExprId")?,
            "scope_id" => row["context"] = index(&f.value, "ContextId")?,
            "inferred" => row["type"] = index(&f.value, "ExprId")?,
            "proof_binder" => {
                let Expr::Literal(Literal::Bool(b), _) = &f.value else {
                    return Err("invalid binder flag".into());
                };
                row["proof_binder"] = json!(b);
            }
            key if key == format!("child_{}", children.len()) => {
                children.push(index(&f.value, "UseId")?)
            }
            _ => return Err("invalid scoped use".into()),
        }
    }
    let expected = if row.get("proof_binder").is_some() {
        "Binder"
    } else {
        "Use"
    };
    if kind != format!("Kernel{expected}_{}", children.len()) {
        return Err("wrong occurrence type".into());
    }
    row["children"] = Value::Array(children);
    Ok(row)
}

pub(super) fn recover(expr: &Expr, label: &str) -> Result<Value> {
    let (ty, columns) = fields(expr)?;
    if ty != label {
        return Err(format!("expected {label}"));
    }
    let mut row = attrs(columns)?;
    for k in ["value", "type_occurrence", "value_occurrence"] {
        row[k] = Value::Null;
    }
    let (mut rules, mut rule_uses) = (vec![], vec![]);
    let (mut nodes, mut contexts, mut uses) = (vec![], vec![], vec![]);
    for f in columns {
        let key = f.name.name.as_str();
        let x = &f.value;
        if let Some(name) = key.strip_prefix("ref_") {
            row[name] = index(
                x,
                if name.ends_with("_occurrence") {
                    "UseId"
                } else {
                    "ExprId"
                },
            )?;
        } else if key == format!("rule_{}", rules.len()) {
            rules.push(index(x, "ExprId")?);
        } else if key == format!("rule_use_{}", rule_uses.len()) {
            rule_uses.push(index(x, "UseId")?);
        } else if key == format!("node_{}", nodes.len()) {
            nodes.push(read_node(x)?);
        } else if key == format!("context_{}", contexts.len() + 1) {
            let ("KernelContext", [parent, binder]) = fields(x)? else {
                return Err("invalid context".into());
            };
            if parent.name.name != "parent" || binder.name.name != "binder" {
                return Err("misplaced context edge".into());
            }
            contexts.push(json!({"parent":index(&parent.value,"ContextId")?,"binder":index(&binder.value,"ExprId")?}));
        } else if key == format!("use_{}", uses.len()) {
            uses.push(read_use(x)?);
        } else if key != "attributes" {
            return Err(format!("unknown form field {key}"));
        }
    }
    row["rule_roots"] = Value::Array(rules);
    row["rule_occurrences"] = Value::Array(rule_uses);
    row["nodes"] = Value::Array(nodes);
    row["contexts"] = Value::Array(contexts);
    row["occurrences"] = Value::Array(uses);
    Ok(row)
}
