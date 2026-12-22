//! Closed, single-root audit sources only. Rebuild the numbered declaration graph
//! without retaining expanded names on edges. Parse the actual bytes, one item at a
//! time, after comparing with the canonical emitter. No coverage metadata is trusted.
use super::{
    audit, flags,
    tower::{Tower, Vertex},
    Decl, EFFECTS,
};
use hale_syntax::ast::*;
use std::{
    collections::{BTreeMap, HashMap},
    fs::File,
    io::{BufRead, BufReader, Read},
    path::Path,
};

#[derive(Default)]
pub(super) struct Node {
    pub out: [Vec<u32>; 2],
    pub flags: u8,
}

pub(super) struct Graph {
    pub nodes: Vec<Node>,
    pub root: usize,
    pub tower: Tower,
    pub dump_digest: [u8; 32],
    pub hale_digest: [u8; 32],
}

fn scan(path: &Path, mut row: impl FnMut(Decl) -> Result<(), String>) -> Result<[u8; 32], String> {
    let mut file = BufReader::new(File::open(path).map_err(|e| e.to_string())?);
    let mut hash = openssl::sha::Sha256::new();
    let mut raw = String::new();
    for i in 1usize.. {
        raw.clear();
        if file.read_line(&mut raw).map_err(|e| e.to_string())? == 0 {
            break;
        }
        hash.update(raw.as_bytes());
        if !raw.trim().is_empty() {
            row(serde_json::from_str(&raw).map_err(|e| format!("row {i}: {e}"))?)?;
        }
    }
    Ok(hash.finish())
}

fn inventory(path: &Path, root: &str) -> Result<Graph, String> {
    // Keep only lookup metadata for the existing binding validator. In particular,
    // do not keep the millions of use/consumer/provider names between passes.
    let mut rows = BTreeMap::new();
    let digest = scan(path, |mut d| {
        let name = std::mem::take(&mut d.name);
        if name.is_empty()
            || d.module.is_empty()
            || d.type_uses.contains("")
            || d.proof_uses.contains("")
        {
            return Err("empty declaration, module or reference".into());
        }
        d.type_uses.clear();
        d.proof_uses.clear();
        d.bindings.clear();
        d.signature = String::new();
        if rows.insert(name, d).is_some() {
            return Err("duplicate declaration".into());
        }
        Ok(())
    })?;
    if !rows.get(root).is_some_and(Decl::theorem) || rows.len() > u32::MAX as usize {
        return Err("expected an unfolded dump with one selected theorem or lemma".into());
    }
    let ids: HashMap<_, _> = rows
        .keys()
        .enumerate()
        .map(|(i, n)| (n.as_str(), i as u32))
        .collect();
    let root = *ids.get(root).ok_or("unknown root")? as usize;
    let mut nodes: Vec<Node> = rows.values().map(|_| Node::default()).collect();
    if scan(path, |d| {
        d.validate_bindings(&rows)?;
        let i = *ids.get(d.name.as_str()).ok_or("dump changed")? as usize;
        let node = &mut nodes[i];
        for tag in flags(&d.name, Some(&d)) {
            if tag == "hole" {
                return Err(format!("incomplete declaration {}", d.name));
            }
            node.flags |= 1
                << EFFECTS
                    .iter()
                    .position(|&name| tag == name)
                    .ok_or("unknown audit effect")?;
        }
        for (out, edges) in node.out.iter_mut().zip([d.type_uses, d.proof_uses]) {
            out.reserve_exact(edges.len());
            for name in edges {
                out.push(
                    *ids.get(name.as_str())
                        .ok_or_else(|| format!("unresolved dependency {name}"))?,
                );
            }
        }
        Ok(())
    })? != digest
    {
        return Err("declaration dump changed during verification".into());
    }
    drop(ids);

    let mut seen = vec![false; rows.len()];
    let mut todo = vec![root];
    seen[root] = true;
    while let Some(i) = todo.pop() {
        for &to in nodes[i].out.iter().flatten() {
            if !std::mem::replace(&mut seen[to as usize], true) {
                todo.push(to as usize);
            }
        }
    }
    if seen.contains(&false) {
        return Err("dump has unreachable declarations".into());
    }
    // The standard tower computes the same SCCs, layer ranks and owner
    // assignments as generation. These temporary adjacency sets die here.
    let vertices = rows
        .into_iter()
        .enumerate()
        .map(|(i, (name, d))| {
            let mut v = Vertex::new(&d.module, &name, d.theorem(), i == root, false);
            v.edges
                .extend(nodes[i].out.iter().flatten().map(|&to| to as usize));
            v
        })
        .collect::<Vec<_>>();
    Ok(Graph {
        nodes,
        root,
        tower: Tower::new(&vertices),
        dump_digest: digest,
        hale_digest: [0; 32],
    })
}

fn ident(e: &Expr, s: &str) -> bool {
    matches!(e, Expr::Ident(n) if n.name == s)
}
fn num(e: &Expr, k: i64) -> bool {
    matches!(e, Expr::Literal(Literal::Int(n), _) if *n == k)
}
fn path(p: &QualifiedName, s: &str) -> bool {
    matches!(p.segments.as_slice(), [i] if i.name == s)
}
fn named(ty: &TypeExpr, s: &str) -> bool {
    matches!(ty, TypeExpr::Named { path: p, generic_args, .. } if generic_args.is_empty() && path(p, s))
}
fn param(p: &ParamDecl, name: &str, ty: &str) -> bool {
    p.name.name == name
        && p.ty.as_ref().is_some_and(|t| named(t, ty))
        && matches!(&p.init, ParamInit::Value(Expr::Struct { path: t, inits, .. }) if path(t, ty) && inits.is_empty())
}

fn call(stmt: &Stmt) -> Option<(&Expr, &str, &Expr)> {
    let Stmt::Expr(Expr::Call { callee, args, .. }) = stmt else {
        return None;
    };
    let Expr::Field { receiver, name, .. } = callee.as_ref() else {
        return None;
    };
    let [arg] = args.as_slice() else { return None };
    Some((receiver, &name.name, arg))
}

fn signature(f: &FnDecl, name: &str, flags: u8) -> Option<()> {
    let mut mask = 0u8;
    for effect in &f.effects {
        let EffectAssert::Carries(tags) = effect else {
            return None;
        };
        for tag in tags {
            let EffectClass::User(i) = tag else {
                return None;
            };
            let bit = 1u8.checked_shl((*i).into())?;
            if mask & bit != 0 {
                return None;
            }
            mask |= bit;
        }
    }
    let depth = name != "main";
    let (tower, args) = if name == "headline_entry" {
        let [t, rest @ ..] = f.params.as_slice() else {
            return None;
        };
        (
            t.name.name == "tower" && named(&t.ty, "ProofArchitecture"),
            rest,
        )
    } else {
        (true, f.params.as_slice())
    };
    let params = match args {
        [p] => {
            depth && p.name.name == "depth" && matches!(p.ty, TypeExpr::Primitive(PrimType::Int, _))
        }
        [] => !depth,
        _ => false,
    };
    (f.name.name == name
        && f.body.tail.is_none()
        && f.ret.is_none()
        && f.fallible.is_none()
        && tower
        && params
        && f.generics.is_empty()
        && f.params.iter().all(|p| p.default.is_none() && !p.secret)
        && f.bounded_by.as_deref() == depth.then_some("depth")
        && mask == flags)
        .then_some(())
}

fn guard(stmt: &Stmt) -> bool {
    matches!(stmt, Stmt::If(g) if g.else_block.is_none() && g.then_block.tail.is_none()
        && matches!(&g.cond, Expr::Binary { op: BinOp::LtEq, left, right, .. } if ident(left, "depth") && num(right, 0))
        && matches!(g.then_block.stmts.as_slice(), [Stmt::Return(None, _)]))
}

fn method<'a>(
    members: &mut std::slice::Iter<'a, LocusMember>,
    name: &str,
    flags: u8,
) -> Option<&'a [Stmt]> {
    let LocusMember::Fn(f) = members.next()? else {
        return None;
    };
    signature(f, name, flags)?;
    Some(&f.body.stmts)
}

impl Graph {
    fn theory(&self, i: usize, l: &LocusDecl) -> Option<()> {
        let locus = self.tower.loci.get(i)?;
        let mut members = l.members.iter();
        let LocusMember::Params(p) = members.next()? else {
            return None;
        };
        if l.name.name != locus.symbol
            || !l.sealed
            || l.is_main
            || p.params.len() != locus.callees.len()
        {
            return None;
        }
        for (q, &to) in p.params.iter().zip(&locus.callees) {
            let child = self.tower.loci.get(to)?;
            if child.layer >= locus.layer || !param(q, &child.param_symbol, &child.symbol) {
                return None;
            }
        }
        // Consume exactly the expected methods once, in canonical id and relation
        // order. A receiver is determined by its target's own declaration.
        for &id in &locus.members {
            let n = self.nodes.get(id)?;
            let body = method(&mut members, &format!("decl_{id}"), n.flags)?;
            if n.out.iter().all(Vec::is_empty) {
                if !matches!(body, [Stmt::Let { is_mut: false, name, ty: None, value, .. }]
                    if name.name == "_" && ident(value, "depth"))
                {
                    return None;
                }
                continue;
            }
            let mut calls = body.iter();
            for (label, out) in ["statement", "proof"].into_iter().zip(&n.out) {
                if out.is_empty() {
                    continue;
                }
                let name = format!("{label}_{id}");
                let (r, m, a) = call(calls.next()?)?;
                if !matches!(r, Expr::KwSelf(_)) || m != name || !ident(a, "depth") {
                    return None;
                }
                let (g, edges) = method(&mut members, &name, 0)?.split_first()?;
                if !guard(g) || edges.len() != out.len() {
                    return None;
                }
                for (stmt, &to) in edges.iter().zip(out) {
                    let (r, m, a) = call(stmt)?;
                    if m.strip_prefix("decl_")?.parse::<u32>().ok()? != to
                        || !matches!(a, Expr::Binary { op: BinOp::Sub, left, right, .. }
                            if ident(left, "depth") && num(right, 1))
                    {
                        return None;
                    }
                    let owner = *self.tower.owners.get(to as usize)?;
                    match r {
                        Expr::KwSelf(_) if owner == i => (),
                        Expr::Field { receiver, name, .. }
                            if matches!(receiver.as_ref(), Expr::KwSelf(_))
                                && locus.callees.contains(&owner)
                                && name.name == self.tower.loci.get(owner)?.param_symbol => {}
                        _ => return None,
                    }
                }
            }
            if calls.next().is_some() {
                return None;
            }
        }
        members.next().is_none().then_some(())
    }
}

fn prohibition<'a>(
    c: &'a ClaimDecl,
    label: &str,
    source: &str,
    gate: Option<&str>,
) -> Option<&'a ClaimSet> {
    let ClaimForm::ForbidReaches {
        src: ClaimSet::Group(group),
        dst,
        via_calls: true,
        via_bus: true,
        during: None,
        avoiding,
    } = &c.form
    else {
        return None;
    };
    (c.name.name == label
        && group.name == source
        && avoiding.as_ref().map(|s| s.name.as_str()) == gate)
        .then_some(dst)
}

fn effect(c: &ClaimDecl, label: &str, i: usize, gate: Option<&str>) -> Option<()> {
    let ClaimSet::Effects {
        class: EffectClass::User(n),
        name,
        ..
    } = prohibition(c, label, "headline", gate)?
    else {
        return None;
    };
    (*n as usize == i && *name == format!("lean_{}", EFFECTS.get(i)?)).then_some(())
}

fn law(c: &ConstitutionDecl, max: usize) -> Option<()> {
    let [sealed, horizon, layers @ ..] = c.entries.as_slice() else {
        return None;
    };
    if c.name.name != "ProofLaw"
        || !c.extends.is_empty()
        || layers.len() != max
        || sealed.name.name != "theories_are_sealed"
        || !matches!(&sealed.form, ClaimForm::RequireSealed { group } if group.name == "theory_loci")
    {
        return None;
    }
    effect(
        horizon,
        "horizon_is_quarantined",
        EFFECTS.iter().position(|n| *n == "hole")?,
        Some("horizon_loci"),
    )?;
    for (i, c) in layers.iter().enumerate() {
        let dst = prohibition(
            c,
            &format!("layer_{i}_no_upward"),
            &format!("layer_{i}_loci"),
            None,
        )?;
        if !matches!(dst, ClaimSet::Group(g) if g.name == format!("upper_from_{}_loci", i+1)) {
            return None;
        }
    }
    Some(())
}

fn binding<'a>(s: &'a Stmt, name: &str, ty: &str) -> Option<&'a [StructInit]> {
    let Stmt::Let {
        is_mut: false,
        name: n,
        ty: None,
        value: Expr::Struct { path: p, inits, .. },
        ..
    } = s
    else {
        return None;
    };
    (n.name == name && path(p, ty)).then_some(inits)
}

impl Graph {
    fn assembly(&self, f: &FnDecl, root: &str, owner: usize) -> Option<()> {
        signature(f, "main", 0)?;
        let [items @ .., tower, entry] = f.body.stmts.as_slice() else {
            return None;
        };
        if items.len() != self.tower.loci.len() {
            return None;
        }
        for (stmt, l) in items.iter().zip(&self.tower.loci) {
            let fields = binding(stmt, &l.param_symbol, &l.symbol)?;
            if fields.len() != l.callees.len() {
                return None;
            }
            for (field, &to) in fields.iter().zip(&l.callees) {
                if field.name.name != self.tower.loci.get(to)?.param_symbol
                    || !ident(&field.value, &field.name.name)
                {
                    return None;
                }
            }
        }
        let [field] = binding(tower, "tower", "ProofArchitecture")? else {
            return None;
        };
        let Stmt::Expr(Expr::Call { callee, args, .. }) = entry else {
            return None;
        };
        (field.name.name == root
            && ident(&field.value, &self.tower.loci.get(owner)?.param_symbol)
            && ident(callee, "headline_entry")
            && matches!(args.as_slice(), [t, d] if ident(t, "tower") && num(d, 1)))
        .then_some(())
    }

    fn group(&self, g: &GroupDecl, i: usize) -> Option<()> {
        let loci = &self.tower.loci;
        let (name, expected) = match i {
            0 => ("headline".into(), &loci[..0]),
            1 => ("horizon_loci".into(), &loci[..0]),
            2 => ("theory_loci".into(), &loci[..]),
            _ => {
                let k = (i - 3) / 2;
                let end = loci.partition_point(|l| l.layer <= k);
                if i % 2 == 1 {
                    (
                        format!("layer_{k}_loci"),
                        &loci[loci.partition_point(|l| l.layer < k)..end],
                    )
                } else {
                    (format!("upper_from_{}_loci", k + 1), &loci[end..])
                }
            }
        };
        let ids = (i == 0)
            .then_some("headline_entry")
            .into_iter()
            .chain(expected.iter().map(|l| l.symbol.as_str()));
        (g.name.name == name
            && matches!(g.base, GroupBase::Members)
            && g.except.is_empty()
            && g.may_be_empty == (i == 1)
            && g.members
                .iter()
                .map(|m| match m.segments.as_slice() {
                    [s] if !m.role && !m.glob => Some(s.name.as_str()),
                    _ => None,
                })
                .eq(ids.map(Some)))
        .then_some(())
    }

    fn item(&self, item: &TopDecl, i: usize) -> Option<()> {
        let loci = &self.tower.loci;
        let max = loci.last()?.layer;
        let Some(pos) = i.checked_sub(loci.len()) else {
            let TopDecl::Locus(l) = item else { return None };
            return self.theory(i, l);
        };
        let owner = *self.tower.owners.get(self.root)?;
        let root = format!("root_theory_{owner}");
        // The entry and three base groups precede a pair of groups per layer
        // boundary. After those come the constitution, main locus and main.
        let end = 4 + 2 * max;
        match item {
            TopDecl::Fn(f) if pos == 0 => {
                signature(f, "headline_entry", 0)?;
                let [stmt] = f.body.stmts.as_slice() else {
                    return None;
                };
                let (r, m, a) = call(stmt)?;
                (matches!(r, Expr::Field { receiver, name, .. } if ident(receiver, "tower") && name.name == root)
                    && m == format!("decl_{}", self.root) && ident(a, "depth")).then_some(())
            }
            TopDecl::Group(g) if (1..end).contains(&pos) => self.group(g, pos - 1),
            TopDecl::Constitution(c) if pos == end => law(c, max),
            TopDecl::Locus(l) if pos == end + 1 => {
                let [LocusMember::Claims(c), LocusMember::Params(p)] = l.members.as_slice() else {
                    return None;
                };
                let [q] = p.params.as_slice() else {
                    return None;
                };
                if !l.is_main
                    || l.name.name != "ProofArchitecture"
                    || !param(q, &root, &loci.get(owner)?.symbol)
                    || !matches!(c.adopts.as_slice(), [a] if a.name == "ProofLaw")
                    || c.lib_tier
                    || c.entries.len() != EFFECTS.len()
                {
                    return None;
                }
                for (i, c) in c.entries.iter().enumerate() {
                    effect(c, &format!("no_{}", EFFECTS.get(i)?), i, None)?
                }
                Some(())
            }
            TopDecl::Fn(f) if pos == end + 2 => self.assembly(f, &root, owner),
            _ => None,
        }
    }
}

pub(super) fn verify(dump: &Path, root: &str, source: &Path) -> Result<Graph, String> {
    let mut graph = inventory(dump, root)?;
    let mut hash = openssl::sha::Sha256::new();
    let mut file = BufReader::new(File::open(source).map_err(|e| e.to_string())?);
    let mut classes = EffectClasses::default();
    let mut offset = 0u32;
    let mut count = 0;
    let mut buf = Vec::new();
    audit::emit_into(&graph.nodes, &[graph.root], &graph.tower, |expected| {
        let old = buf.len();
        let len = old
            .checked_add(expected.len())
            .ok_or("audit chunk too large")?;
        let next = offset
            .checked_add(u32::try_from(len).map_err(|_| "audit chunk too large")?)
            .ok_or("audit exceeds Hale span range")?;
        buf.resize(len, 0);
        file.read_exact(&mut buf[old..])
            .map_err(|e| format!("audit read at {offset}: {e}"))?;
        hash.update(&buf[old..]);
        if &buf[old..] != expected.as_bytes() {
            return Err(format!(
                "noncanonical audit source in bytes {offset}..{next}"
            ));
        }
        // The canonical header defines all effect classes. The formatter emits
        // each locus alone and the entry, laws and assembly together. Split
        // that suffix only at canonical, unindented top-level terminators.
        if offset == 0 && old == 0 {
            return Ok(());
        }
        let src = std::str::from_utf8(&buf).map_err(|e| e.to_string())?;
        let header = offset == 0;
        let mut start = 0;
        let mut end = 0;
        for line in src.split_inclusive('\n') {
            end += line.len();
            if end < src.len()
                && (header || !(line == "}\n" || !line.starts_with(' ') && line.ends_with(";\n")))
            {
                continue;
            }
            let base = offset + start as u32;
            let parsed = hale_syntax::parse_source_at_in(&src[start..end], base, &mut classes)
                .map_err(|_| format!("Hale parser rejected audit source at {base}"))?;
            start = end;
            if !parsed.imports.is_empty() {
                return Err("unexpected audit import".into());
            }
            let [item] = parsed.items.as_slice() else {
                return Err(format!("expected one audit item at {base}"));
            };
            graph
                .item(item, count)
                .ok_or_else(|| format!("invalid audit item {count} at byte {base}"))?;
            count += 1;
        }
        buf.clear();
        offset = next;
        Ok(())
    })?;
    if classes.names != EFFECTS.map(|s| format!("lean_{s}"))
        || !classes.declared.iter().copied().eq(0..EFFECTS.len() as u16)
        || classes.defs.iter().any(Option::is_some)
    {
        return Err("invalid audit effects".into());
    }
    let loci = &graph.tower.loci;
    let max = loci.last().ok_or("no loci")?.layer;
    if count != loci.len() + 7 + 2 * max || !file.fill_buf().map_err(|e| e.to_string())?.is_empty()
    {
        return Err("missing or trailing audit source".into());
    }
    graph.hale_digest = hash.finish();
    Ok(graph)
}
