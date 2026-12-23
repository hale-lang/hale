//! One level of owned, signed record storage. Keep the order from the
//! resolved declaration, even when a constructor lists fields out of order.
use super::*;

pub(in crate::proof) fn layout<'a>(
    sites: &Sites<'a>,
    locus: &LocusDecl,
    path: &QualifiedName,
) -> Result<&'a TypeDecl, &'static str> {
    let Some(name) = sites.resolve(path) else {
        return Err("needs a resolved record type");
    };
    if locus
        .members
        .iter()
        .any(|m| matches!(m, LocusMember::Type(t) if t.name.name == name))
    {
        return Err("needs an unambiguous top-level record");
    }
    let Some([ty]) = sites.types.get(name).map(Vec::as_slice) else {
        return Err("needs scalar storage or a known record type");
    };
    let TypeDeclBody::Struct(fields) = &ty.body else {
        return Err("needs a record declaration");
    };
    if !ty.generics.is_empty()
        || fields.is_empty()
        || fields.len() > 64
        || fields.iter().any(|f| {
            !matches!(f.ty, TypeExpr::Primitive(PrimType::Int, _))
                || !matches!(f.optional, FieldOptional::No)
        })
    {
        return Err("needs a flat record of required Int fields");
    }
    if fields
        .iter()
        .any(|f| sites.indirect_fields.contains(f.name.name.as_str()))
    {
        return Err("possible write through a borrowed record");
    }
    Ok(*ty)
}

pub(super) fn values(
    sites: &Sites<'_>,
    ty: &TypeDecl,
    prefix: &str,
    value: &Expr,
    eval: &mut Evaluator<'_>,
) -> Result<Vec<(String, Term)>, &'static str> {
    let (TypeDeclBody::Struct(fields), Expr::Struct { path, inits, .. }) = (&ty.body, value) else {
        return Err("needs a closed record constructor");
    };
    if sites.resolve(path) != Some(ty.name.name.as_str()) || inits.len() != fields.len() {
        return Err("expected every record field explicitly");
    }
    fields
        .iter()
        .map(|f| {
            let init = inits
                .iter()
                .find(|i| i.name.name == f.name.name)
                .ok_or("missing record field")?;
            let t = eval.expression(&init.value, &BTreeMap::new())?;
            Ok((format!("{prefix}.{}", f.name.name), t))
        })
        .collect()
}

// Normalize just the destinations of the same assignments the scalar
// transition reader consumes. An index, call or whole record assignment
// remains visible to that reader and cannot turn into a scalar store.
pub(in crate::proof) fn write_paths(f: &FnDecl) -> FnDecl {
    fn change(stmt: &mut Stmt) {
        let Stmt::Assign { target, .. } = stmt else {
            return;
        };
        if target.head.name != "self" {
            return;
        }
        if let [LValueSeg::Field(row), LValueSeg::Field(field)] = &mut target.tail[..] {
            row.name.push('.');
            row.name.push_str(&field.name);
            target.tail.truncate(1);
        }
    }
    let mut out = f.clone();
    for stmt in &mut out.body.stmts {
        if let Stmt::If(b) = stmt {
            b.then_block.stmts.iter_mut().for_each(change);
            if let Some(ElseBranch::Else(alt)) = b.else_block.as_deref_mut() {
                alt.stmts.iter_mut().for_each(change);
            }
        } else {
            change(stmt);
        }
    }
    out
}
