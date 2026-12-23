//! Transfer an existing child-frame induction through the checked
//! one-call adapters. Each hop keeps its own receiver, request, reply
//! and source site. A leaf rejection remains observable through all
//! substitutions even if the outermost return is an ordinary record.
use super::{functional, ty, Adapter, ApplicationModel, MethodSource, Value};
use hale_model::{Call, DispatchKind, FunctionId};
use serde_json::json;
use std::collections::{BTreeMap, VecDeque};
use std::fmt::Write;

struct Link<'a> {
    root: String,
    errors: Vec<&'a str>,
}

pub(super) fn emit(
    out: &mut String,
    model: &ApplicationModel,
    locus: usize,
    lower: Option<&[(usize, usize)]>,
    induction: &mut Value,
    mut queue: VecDeque<FunctionId>,
) {
    let methods = &model.analyses.proof_bodies.subjects;
    let mut wrappers = BTreeMap::<_, Vec<_>>::new();
    let mut sites = BTreeMap::<_, Vec<_>>::new();
    for c in &model.relations.calls {
        sites.entry(c.from).or_default().push(c);
    }
    for (&fid, step) in methods {
        let Ok(method) = step else { continue };
        let MethodSource::Call(a) = &method.program else {
            continue;
        };
        if model.entities.functions[fid.index()]
            .owner
            .map(|o| o.index())
            != Some(locus)
        {
            continue;
        }
        if a.child.is_none() {
            wrappers.entry(a.target).or_default().push(fid);
        }
    }

    let mut rows = Vec::new();
    let mut done = BTreeMap::<FunctionId, Link>::new();
    while let Some(fid) = queue.pop_front() {
        let caller = methods[&fid].as_ref().expect("selected method");
        let MethodSource::Call(a) = &caller.program else {
            continue;
        };
        let Some(Ok(callee)) = methods.get(&a.target) else {
            continue;
        };
        let Some([site]) = sites.get(&fid).map(Vec::as_slice) else {
            continue;
        };
        let id = fid.index();
        let target = a.target.index();
        if site.to != a.target
            || site.site != a.site
            || site.in_loop
            || site.unbounded
            || !matches!(site.dispatch, DispatchKind::Direct)
            || lower.is_some_and(|sites| sites.binary_search(&(id, target)).is_err())
        {
            continue;
        }
        let prior = if a.child.is_some() {
            &Link {
                root: format!("frame_result_{id}"),
                errors: callee
                    .rejections
                    .iter()
                    .map(|r| r.variant.as_str())
                    .collect(),
            }
        } else {
            if a.offset != 0
                || !a.frame.is_empty()
                || a.fallback.is_some()
                || caller.fields != callee.fields
                || caller.bounded != callee.bounded
            {
                continue;
            }
            let Some(link) = done.get(&a.target) else {
                continue;
            };
            link
        };
        let hop = Hop {
            site,
            a,
            locus,
            derived: lower.is_some(),
            frame: functional::frame(id, a, callee.fields.len()),
            bind: format!(
                "(s : {}) (a : {})",
                ty(caller.fields.len()),
                ty(caller.arguments.len())
            ),
        };
        let (root, row) = hop.render(out, prior);
        let errors = prior.errors.clone();
        done.insert(fid, Link { root, errors });
        rows.push(row);
        queue.extend(wrappers.remove(&fid).unwrap_or_default());
    }
    if !rows.is_empty() {
        induction["transfers"] = json!(rows);
    }
}

struct Hop<'a> {
    site: &'a Call,
    a: &'a Adapter,
    locus: usize,
    derived: bool,
    frame: functional::Frame,
    bind: String,
}

impl Hop<'_> {
    fn render(&self, out: &mut String, prior: &Link) -> (String, Value) {
        let Self {
            site,
            a,
            locus,
            bind,
            ..
        } = self;
        let id = site.from.index();
        let target = a.target.index();
        let root = format!("frame_transfer_{id}_{}_{target}", a.site);
        let mut row = json!({"function":id, "site":a.site, "callee":target, "theorem":root, "prior":prior.root});
        let mut identity = format!("frame_sites_{id} = [({id}, {}, {target})]", a.site);
        let mut certify = "rfl";
        if self.derived {
            write!(
                identity,
                " ∧ (⟨{id}, {target}⟩ : CallSite) ∈ lower.callSites"
            )
            .unwrap();
            certify = "⟨rfl, by decide +kernel⟩";
        }
        writeln!(
            out,
            "\ndef frame_sites_{id} : List (Nat × Nat × Nat) := [({}, {}, {})]",
            site.from.index(),
            site.site,
            site.to.index()
        )
        .unwrap();
        let functional::Frame {
            before, request, ..
        } = &self.frame;
        let (condition, reject) = if prior.errors.is_empty() {
            (String::new(), String::new())
        } else {
            self.failure(out, &mut row, &prior.errors)
        };
        let source = &prior.root;
        let branch = if condition.is_empty() { "" } else { ", ?_" };
        let proof = format!("refine ⟨{certify}, run, ?_{branch}⟩");
        let reasoning = if a.child.is_some() {
            format!(
                "{proof}
  · exact fun h => ({source} s a h).2"
            )
        } else {
            let reachable = if condition.is_empty() {
                "prior.2.2"
            } else {
                "prior.2.2.1"
            };
            format!(
                "have prior := {source} {before} {request}
  have transfer : (Functional.invoke_{id} s a).map Prod.fst =
      (Functional.invoke_{target} {before} {request}).map Prod.fst := by
    unfold Functional.invoke_{id}
    rw [prior.2.1]
    rfl
  have same := HaleIR.sameReceiver run prior.2.1 transfer
  {proof}
  · rw [same]
    exact {reachable}"
            )
        };
        writeln!(
            out,
            "theorem {root} {bind} :
    ({identity}) ∧
    Functional.invoke_{id} s a = some (Functional.method_{id} s a) ∧
    (frame_reachable_{locus} s → frame_reachable_{locus} (Functional.method_{id} s a).1 ∧
      frame_bounds_{locus} (Functional.method_{id} s a).1){condition} := by
  have run := HaleIR.ReturnsStep.at_call method_behavior_{id}.1 s a
  {reasoning}{reject}"
        )
        .unwrap();
        (root, row)
    }

    fn failure(&self, out: &mut String, row: &mut Value, errors: &[&str]) -> (String, String) {
        let Self { site, a, bind, .. } = self;
        let id = site.from.index();
        let target = a.target.index();
        let functional::Frame {
            parent,
            before,
            request,
            ..
        } = &self.frame;
        let decision = format!("frame_rejection_{id}");
        let fallback = format!("frame_recovery_{id}");
        row["rejections"] = json!(errors);
        row["admission"] = json!(decision);
        row["recovery"] = json!(fallback);
        let (guard, recovery, proof) = if a.child.is_some() {
            (
                format!("Functional.admission_{target} {before} {request}"),
                format!("(adapt_{id} {parent} a (.error e)).get (by rfl)"),
                format!(
                    "unfold {decision} at failed
    constructor
    · simp only [Functional.admission_{target}] at failed
      repeat' split at failed
      all_goals simp at failed
      all_goals subst e; simp
    · unfold Functional.invoke_{id} Functional.invoke_{target}
      simp only [HaleRetry.guarded, failed]
      rfl"
                ),
            )
        } else {
            (
                format!("frame_rejection_{target} {before} {request}"),
                format!("resume_{id} {parent} a (frame_recovery_{target} {before} {request} e)"),
                format!(
                    "have refusal := prior.2.2.2 e failed
    refine ⟨refusal.1, ?_⟩
    unfold Functional.invoke_{id}
    rw [refusal.2]
    rfl"
                ),
            )
        };
        writeln!(
            out,
            "def {decision} {bind} : Option String :=
  {guard}
def {fallback} {bind} (e : String) : BitVec 64 :=
  {recovery}"
        )
        .unwrap();
        let reply = if a.result_field.is_some() {
            format!("({fallback} s a e, ())")
        } else {
            format!("some ({fallback} s a e)")
        };
        (
            format!(
                " ∧
    (∀ e, {decision} s a = some e →
      e ∈ {errors:?} ∧ Functional.invoke_{id} s a = some (s, {reply}))"
            ),
            format!(
                "
  · intro e failed
    {proof}"
            ),
        )
    }
}
