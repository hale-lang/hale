//! Present a checked statement using transparent names. Only model proofs
//! get this view. Lean still checks the original proof against the new type.
use super::super::replay;
use super::{component, Names};
use hale_model::proof::{Goal, Predicate, Reference, Term};
use hale_model::{ApplicationModel, ClaimIr, EntityRef, FunctionKind, TopicIrRef};
use hale_types::proof::Evidence;
use std::collections::{BTreeMap, BTreeSet};

fn path(s: &str) -> Option<String> {
    Some(
        s.split("::")
            .map(component)
            .collect::<Option<Vec<_>>>()?
            .join("."),
    )
}

fn binder(s: &str) -> Option<String> {
    component(s)?;
    // Escaping a Lean keyword does not prevent it shadowing a global
    // used by the word renderer. Keep the positional view in that case.
    match s {
        "_" | "_root_" | "BitVec" | "Nat" | "HaleControl" | "True" | "False" => None,
        _ if s.len() == 1 && s.as_bytes()[0].is_ascii_lowercase() => Some(s.into()),
        _ => Some(format!("«{s}»")),
    }
}

fn literal(k: i64) -> String {
    format!("({k} : BitVec 64)")
}

#[derive(Default)]
struct View {
    definitions: BTreeMap<String, String>,
    goals: Vec<String>,
}

impl View {
    fn define(&mut self, name: String, value: String) -> Option<String> {
        if self
            .definitions
            .insert(name.clone(), value.clone())
            .is_some_and(|old| old != value)
        {
            return None;
        }
        Some(format!("_root_.{name}"))
    }

    fn route(&mut self, t: &TopicIrRef, model: &str) -> Option<()> {
        let topic = self.define(
            format!("HaleTopics.{}", path(&t.name.display)?),
            format!(" : HaleCore.Topic := {}", t.topic?.index()),
        )?;
        self.goals.push(format!(
            "HaleCore.Claim.holds _root_.{} (.noSilentLoss {topic})",
            component(model)?
        ));
        Some(())
    }

    fn terms(&mut self, m: &ApplicationModel, q: &Goal, evidence: &[Evidence<'_>]) -> Option<()> {
        // Requests, replies and the correlation field identify the projection.
        // The checked rule itself only operates on keys. Do not introduce
        // topic arguments or discard the storage and recovery clauses.
        if let (Predicate::SessionOnce(key), [Evidence::KeyedSession { rule, .. }]) =
            (&q.predicate, evidence)
        {
            let [request, reply] = q.topics.as_slice() else {
                return None;
            };
            let rule_name = self.define(
                format!(
                    "HaleSessionRules.{}.{}.{}.session",
                    path(&request.name.display)?,
                    path(&reply.name.display)?,
                    component(key)?
                ),
                " : HaleHistory.Keyed.Rule := HaleHistory.Keyed.direct".into(),
            )?;
            let predicate = match &rule.identity {
                Some(domain) => format!(
                    "HaleHistory.Keyed.Identified {}",
                    super::super::lean_string(domain)
                ),
                None => "HaleHistory.Keyed.Checked".into(),
            };
            self.goals.push(format!("{predicate} {rule_name}"));
            return Some(());
        }

        let Predicate::Contract(formula) = &q.predicate else {
            return None;
        };
        let [group] = q.groups.as_slice() else {
            return None;
        };
        let id = group.group?;
        let mut members = m.relations.group_members.iter().filter(|r| r.group == id);
        for ev in evidence {
            let Evidence::Universal { inputs, goal, .. } = ev else {
                return None;
            };
            let EntityRef::Function(f) = members.next()?.member else {
                return None;
            };
            let f = &m.entities.functions[f.index()];
            if f.kind != FunctionKind::Free {
                return None;
            }
            let body = m.analyses.proof_bodies.functions.get(&f.name)?;
            let result = body.term.as_ref().ok()?;
            let vars = body
                .inputs
                .iter()
                .chain(&formula.binders)
                .map(|s| binder(s))
                .collect::<Option<Vec<_>>>()?;
            if vars.len() != *inputs || vars.iter().collect::<BTreeSet<_>>().len() != vars.len() {
                return None;
            }

            // Keep an explicit result slot until rendering. Structural
            // equality with the body cannot identify which occurrences
            // in a postcondition came from the result.
            let post = formula
                .body
                .bind(&mut |r| match r {
                    Reference::Result => Ok(Term::Arg(*inputs)),
                    Reference::Current(s) | Reference::Old(s) => body
                        .inputs
                        .iter()
                        .chain(&formula.binders)
                        .position(|name| name == s)
                        .map(Term::Arg)
                        .ok_or(()),
                    _ => Err(()),
                })
                .ok()?;
            let expanded = post
                .bind(&mut |i| {
                    Ok::<_, ()>(if i == inputs {
                        result.clone()
                    } else {
                        Term::Arg(*i)
                    })
                })
                .ok()?;
            if &expanded != goal {
                return None;
            }

            let params = &vars[..body.inputs.len()];
            let rhs = replay::named_word(result, &|i| params[i].clone(), literal);
            let args = params.join(" ");
            let bind = if args.is_empty() {
                String::new()
            } else {
                format!(" ({args} : BitVec 64)")
            };
            let fun = self.define(
                format!("HaleFunctions.{}", path(&f.display)?),
                format!("{bind} : BitVec 64 := {rhs}"),
            )?;
            let call = if args.is_empty() {
                fun
            } else {
                format!("({fun} {args})")
            };
            let prop = replay::named_condition(
                &post,
                &|i| {
                    if i == *inputs {
                        call.clone()
                    } else {
                        vars[i].clone()
                    }
                },
                literal,
            );
            self.goals.push(if vars.is_empty() {
                prop
            } else {
                format!("(∀ {} : BitVec 64, {prop})", vars.join(" "))
            });
        }
        members.next().is_none().then_some(())
    }
}

impl Names<'_> {
    fn display(&mut self, n: u32, render: impl FnOnce(&mut View) -> Option<()>) {
        let Some(claim) = self.claims.get_mut(&n) else {
            return;
        };
        let mut view = View::default();
        if render(&mut view).is_none()
            || view.goals.is_empty()
            || view
                .definitions
                .iter()
                .any(|(k, v)| self.definitions.get(k).is_some_and(|old| old != v))
        {
            return;
        }
        self.definitions.extend(view.definitions);
        claim.statement = Some(view.goals.join(" ∧ "));
    }

    pub(in crate::verbs::check::lean) fn terms(
        &mut self,
        n: u32,
        m: &ApplicationModel,
        q: &Goal,
        evidence: &[Evidence<'_>],
    ) {
        self.display(n, |view| view.terms(m, q, evidence));
    }
    pub(in crate::verbs::check::lean) fn graph(&mut self, n: u32, law: &ClaimIr, model: &str) {
        if let ClaimIr::RequireNoSilentLossTopic { topic } = law {
            self.display(n, |view| view.route(topic, model));
        }
    }
    pub(in crate::verbs::check::lean) fn definitions(&self) -> String {
        self.definitions
            .iter()
            .map(|(k, v)| format!("\nabbrev {k}{v}\n"))
            .collect()
    }
}
