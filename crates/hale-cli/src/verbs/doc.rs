use hale_lsp as lsp;
use std::collections::BTreeMap;
use std::process::ExitCode;
use std::path::{Path, PathBuf};
use std::env;
use std::fs;
/// `hale doc [file | dir | std::<path> | --stdlib [<query>] | --query <q>] [--sigs] [--json] [-o <path>]` — the API-reference
/// generator (spec/testing.md). Zero config: the convention is
/// `///` doc comments on the lines directly above a declaration
/// (decorator lines like `@hot` may sit between); the generator
/// renders every public top-level declaration — fns, loci (with
/// their params, documented methods and claims), types, topics,
/// interfaces, consts, groups and constitutions (with their claims) —
/// as Markdown (default, stdout or `-o`) or JSON records.
/// Names starting with `__` are internal and skipped. A file that
/// doesn't parse is reported and skipped (exit 1). `--sigs` renders the
/// same declarations as a terse outline with no prose (`doc_sigs`).
pub(crate) fn run_doc(rest: &[String]) -> ExitCode {
    let mut json = false;
    let mut sigs = false;
    let mut stdlib = false;
    let mut out_path: Option<PathBuf> = None;
    let mut target: Option<PathBuf> = None;
    // GH #2417: one module, one entry or a word of the standard library,
    // instead of the whole page
    let mut query: Option<String> = None;
    let mut i = 0;
    while i < rest.len() {
        match rest[i].as_str() {
            "--json" => {
                json = true;
                i += 1;
            }
            "--stdlib" => {
                stdlib = true;
                i += 1;
            }
            "--sigs" => {
                sigs = true;
                i += 1;
            }
            // GH #2417: the query as an option that takes its value
            // literally, so a tool forwarding a word can never select a
            // flag with it (review on #2425)
            "--query" => match rest.get(i + 1) {
                Some(v) => {
                    stdlib = true;
                    query = Some(v.clone());
                    i += 2;
                }
                None => {
                    eprintln!("hale doc: --query requires a module, an entry or a word");
                    return ExitCode::from(2);
                }
            },
            "-o" | "--out" => match rest.get(i + 1) {
                Some(v) => {
                    out_path = Some(PathBuf::from(v));
                    i += 2;
                }
                None => {
                    eprintln!("hale doc: {} requires a path", rest[i]);
                    return ExitCode::from(2);
                }
            },
            other if other.starts_with('-') => {
                eprintln!("hale doc: unknown flag {}", other);
                return ExitCode::from(2);
            }
            other if other.starts_with("std::") => {
                stdlib = true;
                query = Some(other.to_string());
                i += 1;
            }
            // after --stdlib the positional is the query, whatever the
            // filesystem holds under that name (review on #2425)
            other if stdlib && query.is_none() => {
                query = Some(other.to_string());
                i += 1;
            }
            // a bare word that names no file or directory is a word of the
            // standard library (`hale doc split`)
            other if !Path::new(other).exists() && !other.contains('/') && !other.ends_with(".hl") => {
                stdlib = true;
                query = Some(other.to_string());
                i += 1;
            }
            other => {
                target = Some(PathBuf::from(other));
                i += 1;
            }
        }
    }
    if stdlib {
        return run_doc_stdlib(json, sigs, out_path, query.as_deref());
    }
    let target = target
        .unwrap_or_else(|| env::current_dir().unwrap_or_else(|_| PathBuf::from(".")));

    // A seed = one directory (F.19): file target docs that file,
    // dir target docs every .hl directly in it.
    let mut files: Vec<PathBuf> = Vec::new();
    if target.is_file() {
        files.push(target.clone());
    } else if target.is_dir() {
        if let Ok(rd) = fs::read_dir(&target) {
            for e in rd.flatten() {
                let p = e.path();
                if p.extension().is_some_and(|x| x == "hl") {
                    files.push(p);
                }
            }
        }
        files.sort();
    } else {
        eprintln!("hale doc: {} not found", target.display());
        return ExitCode::from(1);
    }

    let mut failed = false;
    let mut md = String::new();
    let seed_name = target
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| target.display().to_string());
    md.push_str(&format!("# API — {}\n", seed_name));
    let mut json_items: Vec<serde_json::Value> = Vec::new();
    // `--sigs` resolves a `@form`'s cell against the whole seed, so it
    // reads every file's types first.
    let mut shapes = crate::verbs::doc_sigs::SeedShapes::default();
    if sigs {
        md = format!("// {}: signatures\n", seed_name);
        for f in &files {
            if let Some(program) = fs::read_to_string(f).ok().and_then(|src| hale_syntax::parse_source(&src).ok()) {
                shapes.add(&program);
            }
        }
    }

    for f in &files {
        let src = match fs::read_to_string(f) {
            Ok(s) => s,
            Err(e) => {
                eprintln!("hale doc: could not read {}: {}", f.display(), e);
                failed = true;
                continue;
            }
        };
        let program = match hale_syntax::parse_source(&src) {
            Ok(p) => p,
            Err(_) => {
                eprintln!(
                    "hale doc: {}: does not parse — skipped",
                    f.display()
                );
                failed = true;
                continue;
            }
        };
        if sigs {
            let entries = crate::verbs::doc_sigs::sig_entries_for(&src, &program, &shapes);
            if entries.is_empty() {
                continue;
            }
            // The file by its name: the seed is the directory, and an
            // absolute path is tokens that say nothing.
            let file = f
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| f.display().to_string());
            md.push_str(&format!("\n// {}\n", file));
            for e in &entries {
                e.render(&mut md);
                if json {
                    json_items.push(e.to_json(Some(&file)));
                }
            }
            continue;
        }
        let entries = doc_entries_for(&src, &program);
        if entries.is_empty() {
            continue;
        }
        md.push_str(&format!("\n## {}\n", f.display()));
        for e in &entries {
            md.push_str(&format!("\n### {}\n\n```hale\n{}\n```\n", e.name, e.signature));
            if !e.doc.is_empty() {
                md.push_str(&format!("\n{}\n", e.doc));
            }
            for m in &e.members {
                md.push_str(&format!(
                    "\n- `{}`{}\n",
                    m.signature,
                    if m.doc.is_empty() {
                        String::new()
                    } else {
                        format!(" — {}", m.doc.replace('\n', " "))
                    }
                ));
            }
            if json {
                json_items.push(serde_json::json!({
                    "file": f.display().to_string(),
                    "kind": e.kind,
                    "name": e.name,
                    "signature": e.signature,
                    "doc": e.doc,
                    "members": e.members.iter().map(|m| serde_json::json!({
                        "signature": m.signature, "doc": m.doc
                    })).collect::<Vec<_>>(),
                }));
            }
        }
    }

    let rendered = if json && sigs {
        sigs_json(&json_items)
    } else if json {
        serde_json::to_string_pretty(&json_items)
            .unwrap_or_else(|_| "[]".into())
            + "\n"
    } else {
        md
    };
    match out_path {
        Some(p) => {
            if let Err(e) = fs::write(&p, rendered) {
                eprintln!("hale doc: could not write {}: {}", p.display(), e);
                return ExitCode::from(1);
            }
            eprintln!("wrote {}", p.display());
        }
        None => print!("{}", rendered),
    }
    if failed {
        return ExitCode::from(1);
    }
    ExitCode::SUCCESS
}

/// `hale doc --stdlib [<query>]` / `hale doc std::<path>` — the `std::` API reference (GH #2417:
/// cut to one module, one entry or the entries a word matches). Merges
/// the sources of truth: the rename table (public `std::` path per
/// mangled decl), the bundled stdlib sources (decl shapes + `///`
/// doc comments — public method surface of each locus), the
/// typecheck signature table (the C-primitive-backed free fns that
/// have no .hl decl), the compiler's injected types, and the pages for
/// what the language has built in (`doc_topics`). Grouped by namespace;
/// Markdown or JSON like the seed mode.
pub(crate) fn run_doc_stdlib(json: bool, sigs: bool, out_path: Option<PathBuf>, query: Option<&str>) -> ExitCode {
    use hale_syntax::ast::{LocusMember, TopDecl};
    let mut programs = Vec::new();
    for src in hale_codegen::stdlib_doc_sources() {
        match hale_syntax::parse_source(src) {
            Ok(p) => programs.push((*src, p)),
            Err(_) => {
                eprintln!("hale doc --stdlib: bundled stdlib does not parse (bug)");
                return ExitCode::from(1);
            }
        }
    }
    // mangled name -> public path segments
    let mut public: BTreeMap<&str, String> = BTreeMap::new();
    for (segs, mangled) in hale_codegen::stdlib_path_renames() {
        public.insert(*mangled, segs.join("::"));
    }
    // Signatures written against internal names (a locus param
    // typed `__StdMetricsMap`) display their public paths.
    let demangle = |sig: &str| -> String {
        let mut out = sig.to_string();
        for (mangled, pubpath) in &public {
            if out.contains(mangled) {
                out = out.replace(mangled, pubpath);
            }
        }
        out
    };

    // A type no path names (a transport's own storage): what is declared
    // with it is not the reader's either.
    let internal = |ty: &str| demangle(ty).contains("__");

    // namespace ("std::metrics") -> entries
    let mut groups: BTreeMap<String, Vec<DocEntry>> = BTreeMap::new();
    let ns_of = |path: &str| -> String {
        match path.rfind("::") {
            Some(i) => path[..i].to_string(),
            None => path.to_string(),
        }
    };

    for (src, item) in programs.iter().flat_map(|(src, p)| p.items.iter().map(move |i| (*src, i))) {
        // a declaration a page documents has no entry beside it
        let public: &BTreeMap<&str, String> = match item {
            TopDecl::Locus(l) if public.get(l.name.name.as_str()).is_some_and(|p| super::doc_topics::covers(p)) => continue,
            _ => &public,
        };
        match item {
            TopDecl::Fn(fd) => {
                let Some(path) = public.get(fd.name.name.as_str()) else {
                    continue;
                };
                // Leaf name first (demangle would otherwise expand
                // the fn's own mangled name to its full path), then
                // demangle the param/return types.
                let leaf = path.rsplit("::").next().unwrap_or(path);
                let sig = demangle(
                    &doc_fn_signature(fd).replacen(&fd.name.name, leaf, 1),
                );
                groups.entry(ns_of(path)).or_default().push(DocEntry {
                    kind: "fn",
                    name: path.clone(),
                    signature: sig,
                    doc: doc_comment_above(
                        src,
                        fd.name.span.start.as_usize(),
                    ),
                    members: Vec::new(),
                });
            }
            TopDecl::Type(t) => {
                let Some(path) = public.get(t.name.name.as_str()) else {
                    continue;
                };
                use hale_syntax::ast::TypeDeclBody;
                let leaf = path.rsplit("::").next().unwrap_or(path);
                let sig = match &t.body {
                    TypeDeclBody::Struct(fields) => {
                        let fs = fields
                            .iter()
                            .filter(|f| !f.name.name.starts_with("__") && !internal(&lsp::type_expr_str(&f.ty)))
                            .map(|f| {
                                format!(
                                    "{}: {};",
                                    f.name.name,
                                    demangle(&lsp::type_expr_str(&f.ty))
                                )
                            })
                            .collect::<Vec<_>>()
                            .join(" ");
                        format!("type {} {{ {} }}", leaf, fs)
                    }
                    TypeDeclBody::Enum(vs) => {
                        let names = vs
                            .iter()
                            .map(|v| v.name.name.clone())
                            .collect::<Vec<_>>()
                            .join(" | ");
                        format!("type {} = enum {{ {} }}", leaf, names)
                    }
                    TypeDeclBody::Alias(inner) => format!(
                        "type {} = {}",
                        leaf,
                        demangle(&lsp::type_expr_str(inner))
                    ),
                    TypeDeclBody::Scalar(s) => doc_scalar_signature(
                        leaf,
                        s,
                        demangle(&lsp::type_expr_str(&s.base)),
                        src,
                    ),
                };
                // a field's own `///`, where the type's says "see the field"
                let members = match &t.body {
                    TypeDeclBody::Struct(fields) => fields
                        .iter()
                        .filter(|f| !f.name.name.starts_with("__"))
                        .map(|f| DocMember {
                            signature: format!("{}: {}", f.name.name, demangle(&lsp::type_expr_str(&f.ty))),
                            doc: doc_comment_above(src, f.name.span.start.as_usize()),
                        })
                        .filter(|m| !m.doc.is_empty())
                        .collect(),
                    _ => Vec::new(),
                };
                groups.entry(ns_of(path)).or_default().push(DocEntry {
                    kind: "type",
                    name: path.clone(),
                    signature: sig,
                    doc: doc_comment_above(
                        src,
                        t.name.span.start.as_usize(),
                    ),
                    members,
                });
            }
            TopDecl::Interface(iface) => {
                let Some(path) = public.get(iface.name.name.as_str()) else {
                    continue;
                };
                let leaf = path.rsplit("::").next().unwrap_or(path);
                groups.entry(ns_of(path)).or_default().push(DocEntry {
                    kind: "interface",
                    name: path.clone(),
                    signature: demangle(&doc_interface_signature(iface, leaf, |m| !internal(m))),
                    doc: doc_comment_above(src, iface.name.span.start.as_usize()),
                    members: Vec::new(),
                });
            }
            TopDecl::Locus(l) => {
                let Some(path) = public.get(l.name.name.as_str()) else {
                    continue;
                };
                let mut members = Vec::new();
                let mut params_sig = String::new();
                for m in &l.members {
                    match m {
                        LocusMember::Params(pb) => {
                            // Skip __-named params AND params whose
                            // type demangles to nothing public
                            // (internal owned-storage wiring like
                            // Router's entry list).
                            let ps = pb
                                .params
                                .iter()
                                .filter(|p| !p.name.name.starts_with("__"))
                                .filter_map(|p| match &p.ty {
                                    Some(t) => {
                                        let ty =
                                            demangle(&lsp::type_expr_str(t));
                                        if ty.contains("__") {
                                            None
                                        } else {
                                            Some(format!(
                                                "{}: {}",
                                                p.name.name, ty
                                            ))
                                        }
                                    }
                                    None => Some(p.name.name.clone()),
                                })
                                .collect::<Vec<_>>()
                                .join("; ");
                            params_sig = ps;
                        }
                        LocusMember::Fn(fd) => {
                            let signature = demangle(&doc_fn_signature(fd));
                            if fd.name.name.starts_with("__") || signature.contains("__") {
                                continue;
                            }
                            members.push(DocMember {
                                signature,
                                doc: doc_comment_above(
                                    src,
                                    fd.name.span.start.as_usize(),
                                ),
                            });
                        }
                        _ => {}
                    }
                }
                let leaf = path.rsplit("::").next().unwrap_or(path);
                let sig = if params_sig.is_empty() {
                    format!("locus {}", leaf)
                } else {
                    demangle(&format!(
                        "locus {} {{ params {{ {} }} }}",
                        leaf, params_sig
                    ))
                };
                groups.entry(ns_of(path)).or_default().push(DocEntry {
                    kind: "locus",
                    name: path.clone(),
                    signature: sig,
                    doc: doc_comment_above(
                        src,
                        l.name.span.start.as_usize(),
                    ),
                    members,
                });
            }
            _ => {}
        }
    }

    // Signature-table fns with no .hl decl (C-primitive-backed).
    let covered: std::collections::BTreeSet<String> = groups
        .values()
        .flatten()
        .map(|e| e.name.clone())
        .collect();
    for surface in hale_types::stdlib_surface::SURFACES {
        for entry in surface.public() {
            let f = entry.name;
            if f.starts_with("__") {
                continue;
            }
            let mut segs: Vec<&str> = vec!["std"];
            segs.extend(surface.ns.iter().copied());
            segs.push(f);
            let path = segs.join("::");
            if covered.contains(&path) {
                continue;
            }
            let sig = match hale_types::stdlib_surface::signature_for(&segs)
            {
                Some(sig) => {
                    let ps = sig
                        .params
                        .iter()
                        .map(|t| lsp::sig_ty_str(t).to_string())
                        .collect::<Vec<_>>()
                        .join(", ");
                    let mut d = format!(
                        "fn {}({}) -> {}",
                        f,
                        ps,
                        lsp::sig_ty_str(&sig.ret)
                    );
                    if let Some(e) = sig.fallible {
                        d.push_str(&format!(" fallible({})", e));
                    }
                    d
                }
                None => format!("fn {}(…)", f),
            };
            groups.entry(ns_of(&path)).or_default().push(DocEntry {
                kind: "fn",
                name: path,
                signature: sig,
                doc: String::new(),
                members: Vec::new(),
            });
        }
    }

    // The error types the compiler declares (`KeyError`): a path names
    // one, and no source does.
    for (segs, name) in hale_codegen::stdlib_path_renames() {
        let path = segs.join("::");
        let Some(t) = hale_types::builtin_types::BUILTIN_TYPES.iter().find(|t| t.name == *name) else { continue };
        if groups.values().flatten().any(|e| e.name == path) {
            continue;
        }
        let fields: Vec<String> = t
            .fields
            .iter()
            .map(|(f, p)| format!("{}: {};", f, hale_types::ty::Ty::Prim(*p).display()))
            .collect();
        groups.entry(ns_of(&path)).or_default().push(DocEntry {
            kind: "type",
            name: path,
            signature: format!("type {} {{ {} }}", t.name, fields.join(" ")),
            doc: String::new(),
            members: Vec::new(),
        });
    }
    let topics = super::doc_topics::TOPICS;
    groups.insert(super::doc_topics::GROUP.to_string(), topics.iter().map(|t| t.entry()).collect());

    // GH #2417: the cut. A namespace keeps its group; a full path keeps
    // its entry; anything else is a word, matched case-insensitively
    // against each entry's leaf name, then its path, signature and doc, in
    // that order of closeness. A built-in's page is found by any of its
    // words first, and alone when the query is spelled as only one can be
    // (`@form(vec)`, `ws::Hub`). Nothing matching is exit 1 with the
    // nearest leaf names, so a guess costs one round, not a search.
    let mut title = String::from("# API — std\n");
    let mut ranked: Option<Vec<(String, Vec<DocEntry>)>> = None;
    if let Some(q) = query {
        let ql = q.to_ascii_lowercase();
        let leaf_of = |name: &str| name.rsplit("::").next().unwrap_or(name).to_ascii_lowercase();
        let pages: Vec<DocEntry> = topics.iter().filter(|t| t.named(q)).map(|t| t.entry()).collect();
        if !pages.is_empty() && (q.contains("::") || q.contains('@')) {
            groups = BTreeMap::new();
            groups.insert(super::doc_topics::GROUP.to_string(), pages);
        } else if let Some(entries) = groups.get(q) {
            let kept = entries.clone();
            groups = BTreeMap::new();
            groups.insert(q.to_string(), kept);
        } else if groups.values().flatten().any(|e| e.name == q) {
            let mut kept: BTreeMap<String, Vec<DocEntry>> = BTreeMap::new();
            for (ns, entries) in &groups {
                for e in entries {
                    if e.name == q {
                        kept.entry(ns.clone()).or_default().push(e.clone());
                    }
                }
            }
            groups = kept;
        } else {
            let rank = |e: &DocEntry| -> Option<u8> {
                let leaf = leaf_of(&e.name);
                if leaf == ql || pages.iter().any(|p| p.name == e.name) {
                    Some(0)
                } else if leaf.starts_with(&ql) {
                    Some(1)
                } else if e.name.to_ascii_lowercase().contains(&ql) {
                    Some(2)
                } else if e.signature.to_ascii_lowercase().contains(&ql)
                    || e.members.iter().any(|m| m.signature.to_ascii_lowercase().contains(&ql))
                {
                    // what has a field or a method of that name, before
                    // what only speaks of it
                    Some(3)
                } else if e.doc.to_ascii_lowercase().contains(&ql)
                    || e.members.iter().any(|m| m.doc.to_ascii_lowercase().contains(&ql))
                {
                    Some(4)
                } else {
                    None
                }
            };
            let mut hits: Vec<(u8, String, DocEntry)> = Vec::new();
            for (ns, entries) in &groups {
                for e in entries {
                    // a word that names a page has its answer: only the
                    // entries named like it stand beside it
                    if let Some(r) = rank(e).filter(|r| pages.is_empty() || *r <= 1) {
                        hits.push((r, ns.clone(), e.clone()));
                    }
                }
            }
            if hits.is_empty() {
                let mut near: Vec<String> = groups
                    .values()
                    .flatten()
                    .map(|e| e.name.clone())
                    .filter(|n| {
                        let l = leaf_of(n);
                        (l.len() >= 3 && ql.contains(&l)) || (ql.len() >= 3 && l.contains(&ql))
                    })
                    .collect();
                near.sort();
                near.dedup();
                near.truncate(5);
                eprintln!(
                    "hale doc: no entry of the standard library matches `{}`{}",
                    q,
                    if near.is_empty() {
                        String::new()
                    } else {
                        format!("; near it: {}", near.join(", "))
                    }
                );
                return ExitCode::from(1);
            }
            // a page before an entry whose name is the same word
            let page = |e: &DocEntry| e.kind == "builtin";
            hits.sort_by(|a, b| (a.0, !page(&a.2), &a.2.name).cmp(&(b.0, !page(&b.2), &b.2.name)));
            // the ranking survives rendering: one section per hit, in
            // rank order, instead of the namespace map's order (review on
            // #2425)
            ranked = Some(hits.into_iter().map(|(_, ns, e)| (ns, vec![e])).collect());
        }
        title = format!("# API — std: `{}`\n", q);
    }
    let ordered: Vec<(String, Vec<DocEntry>)> = match ranked {
        Some(r) => r,
        None => groups.into_iter().collect(),
    };
    // Render.
    if sigs {
        return write_rendered(stdlib_sigs(&ordered, query, json), out_path);
    }
    let mut md = title;
    let mut json_items: Vec<serde_json::Value> = Vec::new();
    for (ns, entries) in &ordered {
        md.push_str(&format!("\n## {}\n", ns));
        for e in entries {
            md.push_str(&format!(
                "\n### {}\n\n```hale\n{}\n```\n",
                e.name, e.signature
            ));
            if let Some(cls) = effect_line(&e.name) {
                md.push_str(&format!("\n{}\n", cls));
            }
            if !e.doc.is_empty() {
                md.push_str(&format!("\n{}\n", e.doc));
            }
            for m in &e.members {
                md.push_str(&format!(
                    "\n- `{}`{}\n",
                    m.signature,
                    if m.doc.is_empty() {
                        String::new()
                    } else {
                        format!(" — {}", m.doc.replace('\n', " "))
                    }
                ));
            }
            if json {
                json_items.push(serde_json::json!({
                    "kind": e.kind,
                    "name": e.name,
                    "signature": e.signature,
                    "effects": effect_classes(&e.name),
                    "doc": e.doc,
                    "members": e.members.iter().map(|m| serde_json::json!({
                        "signature": m.signature, "doc": m.doc
                    })).collect::<Vec<_>>(),
                }));
            }
        }
    }
    let rendered = if json {
        serde_json::to_string_pretty(&json_items)
            .unwrap_or_else(|_| "[]".into())
            + "\n"
    } else {
        md
    };
    match out_path {
        Some(p) => {
            if let Err(e) = fs::write(&p, rendered) {
                eprintln!("hale doc: could not write {}: {}", p.display(), e);
                return ExitCode::from(1);
            }
            eprintln!("wrote {}", p.display());
        }
        None => print!("{}", rendered),
    }
    ExitCode::SUCCESS
}

/// `--sigs --json`: one record per line, no indentation, so the outline's
/// size advantage survives the structured form.
fn sigs_json(items: &[serde_json::Value]) -> String {
    let lines: Vec<String> = items.iter().map(|v| v.to_string()).collect();
    if lines.is_empty() {
        return "[]\n".into();
    }
    format!("[\n{}\n]\n", lines.join(",\n"))
}

/// `hale doc --sigs --stdlib`: each entry's signature, a locus's methods
/// under it, a namespace per `//` line, no docs. `--json` keeps the kind,
/// path, signature, members and effects of each.
fn stdlib_sigs(ordered: &[(String, Vec<DocEntry>)], query: Option<&str>, json: bool) -> String {
    let mut out = match query {
        Some(q) => format!("// std: `{}`: signatures\n", q),
        None => "// std: signatures\n".to_string(),
    };
    let mut items = Vec::new();
    for (ns, entries) in ordered {
        out.push_str(&format!("\n// {}\n", ns));
        for e in entries {
            // `locus L { params { … } }`, the full page's one-line head,
            // becomes the outline's head with its params as a member.
            let mut signature = e.signature.clone();
            let mut members: Vec<String> = Vec::new();
            if let Some(inner) = signature
                .strip_prefix("locus ")
                .and_then(|r| r.split_once(" { "))
                .and_then(|(name, rest)| rest.strip_suffix(" }").map(|p| (name.to_string(), p.to_string())))
            {
                signature = format!("locus {}", inner.0);
                members.push(inner.1);
            }
            if e.kind == "fn" && !signature.ends_with(';') {
                signature.push(';');
            }
            // A struct's fields are in its signature, and the members its
            // full entry has beside it are those fields' docs. A form's
            // methods are the compiler's, its signature a whole locus.
            let mut generated = Vec::new();
            match e.kind {
                "type" => {}
                "builtin" => generated = e.members.iter().map(|m| m.signature.clone()).collect(),
                _ => members.extend(e.members.iter().map(|m| format!("{};", m.signature))),
            }
            let entry = crate::verbs::doc_sigs::SigEntry {
                kind: e.kind,
                name: e.name.clone(),
                signature,
                members,
                generated,
            };
            entry.render(&mut out);
            if json {
                let mut v = entry.to_json(None);
                if let Some(fx) = effect_classes(&e.name) {
                    v["effects"] = serde_json::json!(fx);
                }
                items.push(v);
            }
        }
    }
    if json { sigs_json(&items) } else { out }
}

fn write_rendered(rendered: String, out_path: Option<PathBuf>) -> ExitCode {
    match out_path {
        Some(p) => {
            if let Err(e) = fs::write(&p, rendered) {
                eprintln!("hale doc: could not write {}: {}", p.display(), e);
                return ExitCode::from(1);
            }
            eprintln!("wrote {}", p.display());
        }
        None => print!("{}", rendered),
    }
    ExitCode::SUCCESS
}

#[derive(Clone)]
pub(crate) struct DocMember {
    pub(crate) signature: String,
    pub(crate) doc: String,
}

#[derive(Clone)]
pub(crate) struct DocEntry {
    pub(crate) kind: &'static str,
    pub(crate) name: String,
    pub(crate) signature: String,
    pub(crate) doc: String,
    pub(crate) members: Vec<DocMember>,
}

/// The effect classes for a `std::` path, for `--json` consumers.
/// Empty vec = pure; `None` = no registry row (a locus or type).
pub(crate) fn effect_classes(path: &str) -> Option<Vec<String>> {
    let segs: Vec<&str> = path.split("::").collect();
    let set = hale_types::stdlib_surface::effects_for(&segs)?;
    Some(hale_types::frontier::render_effects(set))
}

/// The effect classification for a `std::` path, as a doc line.
///
/// Read straight out of the registry rather than written down here:
/// every surface entry already carries an `EffectSet`, and the
/// generator was walking those entries to print signatures while
/// ignoring the column sitting next to them. Deriving it means the
/// published catalogue cannot drift from what the checker enforces —
/// a hand-maintained table of 327 rows certainly would.
///
/// `None` for anything with no registry row (locus and type paths,
/// which are tracked separately) so those entries render unchanged.
pub(crate) fn effect_line(path: &str) -> Option<String> {
    let segs: Vec<&str> = path.split("::").collect();
    let set = hale_types::stdlib_surface::effects_for(&segs)?;
    let classes = hale_types::frontier::render_effects(set);
    if classes.is_empty() {
        // PURE is a real answer, and a useful one: it is what makes a
        // fn callable from a `@no_syscall` / `@deterministic` context.
        return Some("**Effects:** none — callable under any assertion.".into());
    }
    Some(format!(
        "**Effects:** {}",
        classes
            .iter()
            .map(|c| format!("`{}`", c))
            .collect::<Vec<_>>()
            .join(", ")
    ))
}

/// The `///` block directly above the line holding `anchor`
/// (byte offset). Decorator lines (`@hot`, `@form(...)`) between
/// the docs and the declaration are stepped over.
pub(crate) fn doc_comment_above(src: &str, anchor: usize) -> String {
    let lines: Vec<&str> = src.lines().collect();
    // Line index containing the anchor offset.
    let mut off = 0usize;
    let mut anchor_line = 0usize;
    for (i, l) in lines.iter().enumerate() {
        let end = off + l.len() + 1;
        if anchor < end {
            anchor_line = i;
            break;
        }
        off = end;
    }
    let mut i = anchor_line;
    // Step over decorator-only lines above the decl.
    while i > 0 {
        let prev = lines[i - 1].trim();
        if prev.starts_with('@') {
            i -= 1;
        } else {
            break;
        }
    }
    let mut docs: Vec<&str> = Vec::new();
    while i > 0 {
        let prev = lines[i - 1].trim();
        if let Some(text) = prev.strip_prefix("///") {
            docs.push(text.strip_prefix(' ').unwrap_or(text));
            i -= 1;
        } else {
            break;
        }
    }
    docs.reverse();
    docs.join("\n").trim().to_string()
}

pub(crate) fn doc_fn_signature(fd: &hale_syntax::ast::FnDecl) -> String {
    let ps = fd
        .params
        .iter()
        .map(|p| format!("{}: {}", p.name.name, lsp::type_expr_str(&p.ty)))
        .collect::<Vec<_>>()
        .join(", ");
    let mut sig = format!("fn {}({})", fd.name.name, ps);
    if let Some(r) = &fd.ret {
        sig.push_str(&format!(" -> {}", lsp::type_expr_str(r)));
    }
    if let Some(e) = &fd.fallible {
        sig.push_str(&format!(" fallible({})", lsp::type_expr_str(e)));
    }
    sig
}

/// The source text a span covers, or `fallback` when the span is not
/// in `src`.
fn doc_spelled(src: &str, span: hale_syntax::Span, fallback: impl FnOnce() -> String) -> String {
    src.get(span.start.as_usize()..span.end.as_usize())
        .map(str::to_string)
        .unwrap_or_else(fallback)
}

/// GH #1076: a unit-dialect scalar type's signature, as written:
/// `type Bucket = quantity Int in 100ms { round: floor; }`. `base` is
/// the base type already rendered; each clause is its source text.
fn doc_scalar_signature(
    name: &str,
    s: &hale_syntax::ast::ScalarDecl,
    base: String,
    src: &str,
) -> String {
    use hale_syntax::ast::{ScalarClause, ScalarKind};
    let mut sig = format!("type {name} = ");
    match s.kind {
        Some(ScalarKind::Quantity) => sig.push_str("quantity "),
        Some(ScalarKind::Point) => sig.push_str("point "),
        Some(ScalarKind::Distinct) => sig.push_str("distinct "),
        None => {}
    }
    sig.push_str(&base);
    if let Some(d) = &s.denom {
        sig.push_str(" in ");
        if d.multiple != 1 {
            sig.push_str(&d.multiple.to_string());
        }
        sig.push_str(&d.unit.name);
    }
    if !s.clauses.is_empty() {
        let clauses = s
            .clauses
            .iter()
            .map(|c| {
                let fallback = || match c {
                    ScalarClause::Range { inclusive, .. } => {
                        format!("range: {}", if *inclusive { "..=" } else { ".." })
                    }
                    ScalarClause::Round { policy, .. } => format!("round: {}", policy.name),
                    ScalarClause::Origin { value, unit, .. } => {
                        format!("origin: {value} {}", unit.name)
                    }
                };
                format!("{};", doc_spelled(src, c.span(), fallback))
            })
            .collect::<Vec<_>>()
            .join(" ");
        sig.push_str(&format!(" {{ {clauses} }}"));
    }
    sig
}

/// GH #1076: `unit us = 1_000 ns`, its equation as written.
fn doc_unit_signature(u: &hale_syntax::ast::UnitDecl, src: &str) -> String {
    match &u.equation {
        None => format!("unit {}", u.name.name),
        Some(eq) => {
            let written = doc_spelled(src, eq.span, || {
                let mut f = eq.num.to_string();
                if eq.den != 1 {
                    f.push_str(&format!("/{}", eq.den));
                }
                if let Some(t) = &eq.target {
                    f.push_str(&format!(" {}", t.name));
                }
                f
            });
            format!("unit {} = {}", u.name.name, written)
        }
    }
}

pub(crate) fn doc_entries_for(
    src: &str,
    program: &hale_syntax::ast::Program,
) -> Vec<DocEntry> {
    use hale_syntax::ast::{LocusMember, TopDecl, TypeDeclBody};
    let mut out = Vec::new();
    for item in &program.items {
        match item {
            TopDecl::Fn(fd) => {
                if fd.name.name.starts_with("__")
                    || fd.name.name == "main"
                {
                    continue;
                }
                out.push(DocEntry {
                    kind: "fn",
                    name: fd.name.name.clone(),
                    signature: doc_fn_signature(fd),
                    doc: doc_comment_above(
                        src,
                        fd.name.span.start.as_usize(),
                    ),
                    members: Vec::new(),
                });
            }
            TopDecl::Locus(l) => {
                if l.name.name.starts_with("__") {
                    continue;
                }
                let mut sig = format!("locus {}", l.name.name);
                let mut members = Vec::new();
                for m in &l.members {
                    match m {
                        LocusMember::Params(pb) => {
                            let ps = pb
                                .params
                                .iter()
                                .map(|p| match &p.ty {
                                    Some(t) => format!(
                                        "{}: {}",
                                        p.name.name,
                                        lsp::type_expr_str(t)
                                    ),
                                    None => p.name.name.clone(),
                                })
                                .collect::<Vec<_>>()
                                .join("; ");
                            sig.push_str(&format!(
                                " {{ params {{ {} }} }}",
                                ps
                            ));
                        }
                        LocusMember::Fn(fd) => {
                            if fd.name.name.starts_with("__") {
                                continue;
                            }
                            members.push(DocMember {
                                signature: doc_fn_signature(fd),
                                doc: doc_comment_above(
                                    src,
                                    fd.name.span.start.as_usize(),
                                ),
                            });
                        }
                        // GH #2231: a main's claims, each with its
                        // sentence of intent
                        LocusMember::Claims(cb) => members.extend(doc_claims(src, cb.adopts.iter(), &cb.entries)),
                        _ => {}
                    }
                }
                out.push(DocEntry {
                    kind: "locus",
                    name: l.name.name.clone(),
                    signature: sig,
                    doc: doc_comment_above(
                        src,
                        l.name.span.start.as_usize(),
                    ),
                    members,
                });
            }
            TopDecl::Type(t) => {
                if t.name.name.starts_with("__") {
                    continue;
                }
                let sig = match &t.body {
                    TypeDeclBody::Struct(fields) => {
                        let fs = fields
                            .iter()
                            .map(|f| {
                                format!(
                                    "{}: {};",
                                    f.name.name,
                                    lsp::type_expr_str(&f.ty)
                                )
                            })
                            .collect::<Vec<_>>()
                            .join(" ");
                        format!("type {} {{ {} }}", t.name.name, fs)
                    }
                    TypeDeclBody::Enum(vs) => {
                        let names = vs
                            .iter()
                            .map(|v| v.name.name.clone())
                            .collect::<Vec<_>>()
                            .join(" | ");
                        format!("type {} = enum {{ {} }}", t.name.name, names)
                    }
                    TypeDeclBody::Alias(inner) => format!(
                        "type {} = {}",
                        t.name.name,
                        lsp::type_expr_str(inner)
                    ),
                    TypeDeclBody::Scalar(s) => doc_scalar_signature(
                        &t.name.name,
                        s,
                        lsp::type_expr_str(&s.base),
                        src,
                    ),
                };
                out.push(DocEntry {
                    kind: "type",
                    name: t.name.name.clone(),
                    signature: sig,
                    doc: doc_comment_above(
                        src,
                        t.name.span.start.as_usize(),
                    ),
                    members: Vec::new(),
                });
            }
            TopDecl::Topic(t) => {
                let mut sig = format!(
                    "topic {} {{ payload: {}",
                    t.name.name,
                    lsp::type_expr_str(&t.payload)
                );
                if let Some(k) = &t.keyed_by {
                    sig.push_str(&format!("; keyed_by {}", k.name));
                }
                sig.push_str(" }");
                out.push(DocEntry {
                    kind: "topic",
                    name: t.name.name.clone(),
                    signature: sig,
                    doc: doc_comment_above(
                        src,
                        t.name.span.start.as_usize(),
                    ),
                    members: Vec::new(),
                });
            }
            TopDecl::Interface(iface) => {
                out.push(DocEntry {
                    kind: "interface",
                    name: iface.name.name.clone(),
                    signature: doc_interface_signature(iface, &iface.name.name, |_| true),
                    doc: doc_comment_above(
                        src,
                        iface.name.span.start.as_usize(),
                    ),
                    members: Vec::new(),
                });
            }
            TopDecl::Const(c) => {
                out.push(DocEntry {
                    kind: "const",
                    name: c.name.name.clone(),
                    signature: format!(
                        "const {}: {}",
                        c.name.name,
                        lsp::type_expr_str(&c.ty)
                    ),
                    doc: doc_comment_above(
                        src,
                        c.name.span.start.as_usize(),
                    ),
                    members: Vec::new(),
                });
            }
            TopDecl::Unit(u) => {
                out.push(DocEntry {
                    kind: "unit",
                    name: u.name.name.clone(),
                    signature: doc_unit_signature(u, src),
                    doc: doc_comment_above(
                        src,
                        u.name.span.start.as_usize(),
                    ),
                    members: Vec::new(),
                });
            }
            // GH #2231: the law's vocabulary is documented as it is
            // read: what a group means, what a constitution promises,
            // and each of its claims
            TopDecl::Group(g) => {
                out.push(DocEntry {
                    kind: "group",
                    name: g.name.name.clone(),
                    signature: doc_spelled(src, g.span, || format!("group {}", g.name.name)),
                    doc: doc_comment_above(src, g.name.span.start.as_usize()),
                    members: Vec::new(),
                });
            }
            TopDecl::Constitution(c) => {
                let mut sig = format!("constitution {}", c.name.name);
                if !c.extends.is_empty() {
                    let bases: Vec<&str> = c.extends.iter().map(|b| b.name.as_str()).collect();
                    sig.push_str(&format!(" extends {}", bases.join(", ")));
                }
                out.push(DocEntry {
                    kind: "constitution",
                    name: c.name.name.clone(),
                    signature: sig,
                    doc: doc_comment_above(src, c.name.span.start.as_usize()),
                    members: doc_claims(src, std::iter::empty(), &c.entries),
                });
            }
            _ => {}
        }
    }
    out
}

/// `interface N { fn m(p: T) -> R; … }`, under the name `name`, with the
/// methods whose signature `keep` takes.
fn doc_interface_signature(iface: &hale_syntax::ast::InterfaceDecl, name: &str, keep: impl Fn(&str) -> bool) -> String {
    let methods: Vec<String> = iface
        .methods
        .iter()
        .map(|m| {
            let params: Vec<String> =
                m.params.iter().map(|p| format!("{}: {}", p.name.name, lsp::type_expr_str(&p.ty))).collect();
            let ret = m.ret.as_ref().map(|r| format!(" -> {}", lsp::type_expr_str(r))).unwrap_or_default();
            format!("fn {}({}){};", m.name.name, params.join(", "), ret)
        })
        .filter(|m| keep(m))
        .collect();
    format!("interface {} {{ {} }}", name, methods.join(" "))
}

/// GH #2231: a claims list as members: each `adopt` line, then each
/// claim as written with the `///` doc above it.
fn doc_claims<'a>(
    src: &str,
    adopts: impl Iterator<Item = &'a hale_syntax::ast::Ident>,
    entries: &[hale_syntax::ast::ClaimDecl],
) -> Vec<DocMember> {
    let mut out: Vec<DocMember> =
        adopts.map(|a| DocMember { signature: format!("adopt {};", a.name), doc: String::new() }).collect();
    for e in entries {
        out.push(DocMember {
            signature: doc_spelled(src, e.span, || format!("{}: …;", e.name.name)),
            doc: doc_comment_above(src, e.name.span.start.as_usize()),
        });
    }
    out
}
