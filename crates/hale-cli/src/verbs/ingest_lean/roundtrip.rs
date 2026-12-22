//! Check what the ordinary frontend read back from the emitted Hale.
//! This is structural correspondence, independent of proof discovery.
use hale_frontend::{
    frontend::LoadMode,
    snapshot::{Config, Snapshot},
    source::Overlay,
};
use hale_model::{
    proof::{Formula, Predicate, Term},
    ClaimIr, ClaimOrigin, EntityRef, FunctionKind, GroupSelection,
};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::PathBuf,
};

pub(super) fn check(
    src: &str,
    functions: &BTreeMap<String, (Vec<String>, Term)>,
    claims: &BTreeMap<String, Formula>,
) -> Result<(), String> {
    // Load the complete one-file seed through the production frontend.
    // The source stays in memory until all correspondence checks pass.
    let entry = PathBuf::from("/hale-translation/main.hl");
    let buffers = BTreeMap::from([(entry.clone(), src.to_owned())]);
    let snapshot = Snapshot::load(
        &entry,
        LoadMode::WholeSeed,
        &Overlay::new(&buffers),
        Config::check(true, false),
    )
    .map_err(|_| "cannot load translated Hale")?
    .settled();
    let blocked = |e: &hale_frontend::snapshot::Blocked| format!("translation blocked: {e:?}");
    let entry = snapshot.demand_entry().map_err(blocked)?;
    if entry.fn_main.is_none() || entry.entry().map(|m| m.name.as_str()) != Some("LeanTranslation")
    {
        return Err("missing translation entry".into());
    }
    let model = snapshot.demand_model().map_err(blocked)?;
    let bodies = &model.analyses.proof_bodies.functions;
    for (name, (args, term)) in functions {
        let body = bodies
            .get(name)
            .ok_or_else(|| format!("missing function `{name}`"))?;
        if !body.export || &body.inputs != args || body.term.as_ref() != Ok(term) {
            return Err(format!("function projection mismatch for `{name}`"));
        }
    }
    for f in &model.entities.functions {
        if f.kind == FunctionKind::Free
            && f.name != "main"
            && (claims.is_empty() || f.name != "lean_anchor")
            && !functions.contains_key(&f.name)
        {
            return Err(format!("unexpected function `{}`", f.name));
        }
    }
    let selection = snapshot.demand_law_selection().map_err(blocked)?;
    let table = hale_types::claim_lowering::lower_claims_over(&snapshot.bundle(), model, selection);
    if !table.issues.is_empty() || table.rows.len() != claims.len() {
        return Err("claim inventory mismatch".into());
    }
    if claims.is_empty() {
        return Ok(());
    }

    // A nullary subject leaves precisely the formula's universal binders.
    let anchor = bodies.get("lean_anchor").ok_or("missing claim subject")?;
    if !anchor.inputs.is_empty() || anchor.term != Ok(Term::Lit(0)) {
        return Err("claim subject mismatch".into());
    }
    let [member] = model.relations.group_members.as_slice() else {
        return Err("expected exactly one claim subject".into());
    };
    let EntityRef::Function(id) = member.member else {
        return Err("claim subject is not a function".into());
    };
    if model.entities.functions[id.index()].name != "lean_anchor"
        || model.entities.groups[member.group.index()].name != "lean_domain"
        || table.group_selection.get("lean_domain") != Some(&GroupSelection::Resolved)
    {
        return Err("claim domain mismatch".into());
    }
    let mut seen = BTreeSet::new();
    for row in &table.rows {
        let ClaimIr::Proof(goal) = &row.law else {
            return Err(format!("unexpected claim form for `{}`", row.name));
        };
        if row.origin != ClaimOrigin::Main
            || !seen.insert(&row.name)
            || !matches!(goal.groups.as_slice(), [g] if g.group == Some(member.group))
            || !goal.topics.is_empty()
            || !matches!(&goal.predicate, Predicate::Contract(f) if claims.get(&row.name) == Some(f))
        {
            return Err(format!("claim projection mismatch for `{}`", row.name));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use hale_model::proof::{Compare, Condition, Reference, Word};

    #[test]
    fn rejects_changes_to_projected_terms_binders_and_domain() {
        let src = r#"
            @export fn triple(x: Int) -> Int { return x * 3; }
            fn lean_anchor() -> Int { return 0; }
            group lean_domain = { lean_anchor };
            main locus LeanTranslation {
                claims { law: require ensures(all lean_domain, forall(k, k <= k)); }
            }
            fn main() { LeanTranslation { }; }
        "#;
        let mul = Term::Mul(Term::Arg(0).into(), Term::Lit(3).into());
        let functions = BTreeMap::from([("triple".into(), (vec!["x".into()], mul))]);
        let k = Word::Arg(Reference::Current("k".into()));
        let formula = Formula {
            binders: vec!["k".into()],
            body: Condition::Compare(Compare::Le, k.clone(), k),
        };
        let claims = BTreeMap::from([("law".into(), formula)]);
        check(src, &functions, &claims).unwrap();
        for (before, after) in [
            ("x * 3", "x + 3"),
            ("k <= k", "k < k"),
            ("forall(k,", "forall(j,"),
            ("{ lean_anchor }", "{ triple }"),
        ] {
            assert!(check(&src.replace(before, after), &functions, &claims).is_err());
        }
    }
}
