//! Check what the ordinary frontend read back from the emitted Hale.
//! This is structural correspondence, independent of proof discovery.
use super::translate::application::{constitution, Application, Binding, Body};
use hale_frontend::{
    frontend::LoadMode,
    snapshot::{Config, Snapshot},
    source::Overlay,
};
use hale_model::{
    proof::{Condition, Predicate, Reference, Term},
    ClaimIr, ClaimOrigin, EntityRef, FunctionKind, GroupSelection,
};
use hale_syntax::ast::{Expr, FnDecl, LocusMember, PrimType, Stmt, TopDecl, TypeExpr};
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::PathBuf,
};

// Validate the pointwise Bool against the contract after the frontend
// has projected both trees. Implication is the only connective that
// has no direct spelling in an executable expression.
fn corresponds(contract: &Condition<Reference>, body: &Condition<Reference>) -> bool {
    use Condition::*;
    match (contract, body) {
        (Implies(p, q), Or(left, right)) => {
            matches!(left.as_ref(),Not(x) if corresponds(p,x)) && corresponds(q, right)
        }
        (And(a, b), And(c, d)) | (Or(a, b), Or(c, d)) => corresponds(a, c) && corresponds(b, d),
        (Not(p), Not(q)) => corresponds(p, q),
        _ => contract == body,
    }
}

// The model's value projection covers free exports. Check the method's
// exact return site and argument positions too, as a resolved call edge
// alone cannot distinguish a swapped pair of arguments.
fn method_matches(f: &FnDecl, name: &str, b: &Binding) -> bool {
    let [Stmt::Return(Some(expr), _)] = f.body.stmts.as_slice() else {
        return false;
    };
    if f.body.tail.is_some()
        || f.fallible.is_some()
        || f.params.len() != b.params.len()
        || !f.params.iter().zip(&b.params).all(|(p, n)| {
            &p.name.name == n
                && p.default.is_none()
                && matches!(p.ty, TypeExpr::Primitive(PrimType::Int, _))
        })
    {
        return false;
    }
    match (&b.body, &f.ret) {
        (Body::Function(_), Some(TypeExpr::Primitive(PrimType::Int, _))) => {
            let Expr::Call { callee, args, .. } = expr else {
                return false;
            };
            matches!(callee.as_ref(),Expr::Ident(id) if id.name==name)
                && args.len() == b.params.len()
                && args
                    .iter()
                    .zip(&b.params)
                    .all(|(arg, n)| matches!(arg,Expr::Ident(id) if &id.name==n))
        }
        (Body::Claim(clause), Some(TypeExpr::Primitive(PrimType::Bool, _))) => {
            matches!(hale_types::proof::formula::lower("ensures", expr,None),
                Predicate::Contract(f) if f.binders.is_empty() && corresponds(&clause.body,&f.body))
        }
        _ => false,
    }
}

pub(super) fn load_seed(src: &str, entry: &str, error: &str) -> Result<Snapshot, String> {
    // Load the complete one-file seed through the production frontend.
    // The source stays in memory until all correspondence checks pass.
    let entry = PathBuf::from(entry);
    let buffers = BTreeMap::from([(entry.clone(), src.to_owned())]);
    Ok(Snapshot::load(
        &entry,
        LoadMode::WholeSeed,
        &Overlay::new(&buffers),
        Config::check(true, false),
    )
    .map_err(|_| error)?
    .settled())
}

pub(super) fn check(src: &str, app: &Application) -> Result<BTreeMap<String, Value>, String> {
    let snapshot = load_seed(
        src,
        "/hale-translation/main.hl",
        "cannot load translated Hale",
    )?;
    let blocked = |e: &hale_frontend::snapshot::Blocked| format!("translation blocked: {e:?}");
    let entry = snapshot.demand_entry().map_err(blocked)?;
    if entry.fn_main.is_none() || entry.entry().map(|m| m.name.as_str()) != Some("LeanTranslation")
    {
        return Err("missing translation entry".into());
    }
    let model = snapshot.demand_model().map_err(blocked)?;
    let bodies = &model.analyses.proof_bodies.functions;
    let mut methods = BTreeMap::new();
    for item in &snapshot.program().ok_or("missing translated seed")?.items {
        if let TopDecl::Locus(l) = item {
            for member in &l.members {
                if let LocusMember::Fn(f) = member {
                    methods.insert(format!("{}::{}", l.name.name, f.name.name), f);
                }
            }
        }
    }
    let function = |id: hale_model::FunctionId| model.entities.functions[id.index()].name.as_str();
    let mut calls = BTreeMap::new();
    for call in &model.relations.calls {
        calls
            .entry(function(call.from))
            .or_insert_with(Vec::new)
            .push(function(call.to));
    }
    let mut claims = BTreeMap::new();
    for (name, binding) in &app.bindings {
        let owner = &app.tower.loci[binding.owner];
        let method = format!("{}::{}", owner.symbol, binding.method);
        if !methods
            .remove(&method)
            .is_some_and(|f| method_matches(f, name, binding))
        {
            return Err(format!("method projection mismatch for `{method}`"));
        }
        match &binding.body {
            Body::Function(term) => {
                let body = bodies
                    .get(name)
                    .ok_or_else(|| format!("missing function `{name}`"))?;
                if !body.export
                    || body.inputs != binding.params
                    || body.term.as_ref() != Ok(term)
                    || calls.get(method.as_str()).map(Vec::as_slice) != Some(&[name.as_str()][..])
                {
                    return Err(format!("function projection mismatch for `{name}`"));
                }
            }
            Body::Claim(formula) => {
                claims.insert(name, (constitution(binding.owner), formula));
            }
        }
    }
    if !methods.is_empty() {
        return Err("unexpected theory method".into());
    }
    for f in &model.entities.functions {
        if f.kind == FunctionKind::Free
            && f.name != "main"
            && (claims.is_empty() || f.name != "lean_anchor")
            && !matches!(
                app.bindings.get(&f.name).map(|b| &b.body),
                Some(Body::Function(_))
            )
        {
            return Err(format!("unexpected function `{}`", f.name));
        }
    }
    let selection = snapshot.demand_law_selection().map_err(blocked)?;
    let table = hale_types::claim_lowering::lower_claims_over(&snapshot.bundle(), model, selection);
    let mut architecture = BTreeSet::new();
    if let Some(top) = app.tower.loci.last() {
        architecture.insert("theories_are_sealed".to_owned());
        for layer in 0..top.layer {
            architecture.insert(format!("layer_{layer}_no_upward"));
        }
    }
    if !table.issues.is_empty() || table.rows.len() != claims.len() + architecture.len() {
        return Err("claim inventory mismatch".into());
    }
    if !claims.is_empty() {
        // A nullary subject leaves precisely the formula's universal binders.
        let anchor = bodies.get("lean_anchor").ok_or("missing claim subject")?;
        if !anchor.inputs.is_empty() || anchor.term != Ok(Term::Lit(0)) {
            return Err("claim subject mismatch".into());
        }
        let mut members = model
            .relations
            .group_members
            .iter()
            .filter(|m| model.entities.groups[m.group.index()].name == "lean_domain");
        if !matches!(members.next().map(|m|m.member),Some(EntityRef::Function(id)) if function(id)=="lean_anchor")
            || members.next().is_some()
            || table.group_selection.get("lean_domain") != Some(&GroupSelection::Resolved)
        {
            return Err("claim domain mismatch".into());
        }
    }
    for row in &table.rows {
        let ClaimOrigin::Constitution { name } = &row.origin else {
            return Err(format!("unowned claim `{}`", row.name));
        };
        if name == "ProofLaw" && architecture.remove(&row.name) {
            continue;
        }
        let ClaimIr::Proof(goal) = &row.law else {
            return Err(format!("unexpected claim form for `{}`", row.name));
        };
        let Some((owner, formula)) = claims.remove(&row.name) else {
            return Err(format!("unexpected claim `{}`", row.name));
        };
        if name != &owner
            || !matches!(goal.groups.as_slice(), [g] if g.group.is_some_and(|id|model.entities.groups[id.index()].name=="lean_domain"))
            || !goal.topics.is_empty()
            || !matches!(&goal.predicate, Predicate::Contract(f) if formula==f)
        {
            return Err(format!("claim projection mismatch for `{}`", row.name));
        }
    }
    // Ask the same judge as topology projection, after correspondence is
    // established. Consume the public diagnostic payload verbatim. Older
    // producers have only a verdict, which cannot tell why search stopped.
    let bases: Vec<_> = snapshot.file_bases().iter().map(|b| b.0).collect();
    let mut proofs = BTreeMap::new();
    let names: BTreeMap<_, _> = table.rows.iter().map(|r| (r.ordinal, &r.name)).collect();
    for judgment in hale_types::proof::judge(&table, model, &bases) {
        let ordinal = judgment.ordinal;
        let name = names[&ordinal];
        let verdict = judgment.verdict.as_str();
        let mut result = json!({"ordinal":ordinal, "verdict":verdict});
        for d in &judgment.diags {
            let rendered =
                hale_frontend::diag::render_diag_json(d, snapshot.file_bases(), snapshot.sources());
            let record: Value = serde_json::from_str(&rendered).map_err(|e| e.to_string())?;
            if let Some(report) = record.get("proof") {
                if report["ordinal"] != ordinal {
                    return Err(format!("proof diagnostic ordinal mismatch for {name}"));
                }
                result["diagnostic"] = report.clone();
            }
        }
        proofs.insert(name.clone(), result);
    }
    Ok(proofs)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::verbs::ingest_lean::tower::{Tower, Vertex};
    use hale_model::proof::{Compare, Formula, Word};

    #[test]
    fn rejects_changes_to_projected_terms_binders_and_domain() {
        let k = Word::Arg(Reference::Current("p0".into()));
        let clause = Condition::Compare(Compare::Le, k.clone(), k);
        let formula = Formula {
            binders: vec!["p0".into()],
            body: Condition::Implies(clause.clone().into(), clause.into()),
        };
        let mut trans = Vertex::new("B", "law", true, true, false);
        trans.edges.insert(0);
        let app = Application {
            tower: Tower::new(&[Vertex::new("A", "plus", false, false, false), trans]),
            roots: BTreeSet::from([1]),
            symbols: vec!["plus".into(), "law".into()],
            bindings: BTreeMap::from([
                (
                    "plus".into(),
                    Binding {
                        owner: 0,
                        method: "eval_plus".into(),
                        params: vec!["p0".into(), "p1".into()],
                        body: Body::Function(Term::Add(Term::Arg(0).into(), Term::Arg(1).into())),
                    },
                ),
                (
                    "law".into(),
                    Binding {
                        owner: 1,
                        method: "eval_law".into(),
                        params: formula.binders.clone(),
                        body: Body::Claim(formula),
                    },
                ),
            ]),
        };
        let src = app.source().unwrap();
        check(&src, &app).unwrap();
        for (before, after) in [
            ("p0 + p1", "p0 - p1"),
            ("plus(p0, p1)", "plus(p1, p0)"),
            ("p0 <= p0", "p0 < p0"),
            ("||", "&&"),
            ("forall(p0,", "forall(j,"),
            ("{ lean_anchor }", "{ plus }"),
            ("TheoryLaw_1", "OtherLaw"),
        ] {
            let changed = src.replace(before, after);
            assert_ne!(src, changed, "{before}: {src}");
            assert!(check(&changed, &app).is_err(), "{before}: {src}");
        }
    }
}
