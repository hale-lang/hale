//! A physical implementation can change its journal on a retry. Lift
//! only its declared state observation through the actual method edges.
use super::{ty, Method};
use hale_model::proof::Adapter;
use serde_json::{json, Value};
use std::fmt::Write;

#[derive(Clone)]
pub(super) struct Contract {
    leaf: usize,
    input: usize,
    fields: usize,
    guarded: bool,
}

pub(super) fn rules(out: &mut String) {
    out.push_str(include_str!(
        "../../../../../../../lean/HaleCore/Language/Adapter.lean"
    ));
    let boundary = include_str!("../../../../../../../lean/HaleCore/Language/Boundary.lean");
    out.push_str(
        boundary
            .strip_prefix("import HaleCore.Model\nimport Language.Adapter\n")
            .unwrap(),
    );
    let attempts = include_str!("../../../../../../../lean/HaleCore/Language/Attempt.lean");
    out.push_str(attempts.strip_prefix("import Language.Boundary\n").unwrap());
    let private = include_str!("../../../../../../../lean/HaleCore/Language/Private.lean");
    out.push_str(private.strip_prefix("import Language.Attempt\n").unwrap());
}

pub(super) struct Bindings {
    store: String,
    requires: String,
    run: String,
    effects: String,
    pub(super) signature: String,
}

impl Contract {
    pub(super) fn new(leaf: usize, m: &Method) -> Self {
        Self {
            leaf,
            input: m.arguments.len(),
            fields: m.fields.len(),
            guarded: !m.rejections.is_empty(),
        }
    }

    pub(super) fn bindings(&self) -> Bindings {
        let Self {
            leaf,
            input,
            fields,
            guarded,
        } = *self;
        let args = ty(input);
        let state = ty(fields);
        let store =
            format!("{{Store : Type}} (b : HaleCore.Retry.Boundary Store ({args}) ({state}))");
        let source = if guarded {
            format!("(HaleRetry.guarded admission_{leaf} execute_{leaf})")
        } else {
            format!("execute_{leaf}")
        };
        let requires = format!("(h : HaleCore.Retry.Implements b {leaf} {source})");
        // Reported attempts carry the complete projected reply, including
        // error variants. This is a stronger assumption than state alone.
        let run = format!("(run : HaleCore.Retry.Attempt Store Event {source})");
        let effects = format!("(events : ({state}) → ({args}) → List Event)");
        let stopped = format!("(stopped : ({state}) → ({args}) → List Event)");
        let reject = if guarded {
            format!("(fun s x => admission_{leaf} s x ≠ none)")
        } else {
            "(fun _ _ => False)".to_owned()
        };
        let info = format!(
            "(info : HaleCore.Retry.ReportsWith b {leaf} run {source} events stopped {reject})"
        );
        let signature =
            format!("{store} {requires} {{Event : Type}} {run} {effects} {stopped} {info}");
        Bindings {
            store,
            requires,
            run,
            effects,
            signature,
        }
    }

    pub(super) fn emit(
        &self,
        out: &mut String,
        row: &mut Value,
        id: usize,
        call: Option<&Adapter>,
    ) {
        let leaf = self.leaf;
        let Bindings {
            store,
            requires,
            run,
            effects,
            signature,
        } = self.bindings();
        let (view, proof, stable) = if let Some(a) = call {
            let target = a.target.index();
            let rule = if a.child.is_some() {
                "child"
            } else {
                "localCall"
            };
            (
                format!("HaleCore.Retry.Boundary.{rule} (boundary_{target} b) {id} {target} prepare_{id}"),
                format!("HaleCore.Retry.Implements.{rule} (implements_{target} b h) {id} prepare_{id} reply_{id}"),
                format!("idempotent_{id}.1"),
            )
        } else {
            (
                "b".to_owned(),
                format!("by\n  rw [method_projection_{id}] at h\n  exact h"),
                format!("idempotent_{id}"),
            )
        };
        writeln!(
            out,
            "
def boundary_{id} {store} := {view}

theorem implements_{id} {store} {requires} :
    HaleCore.Retry.Implements (boundary_{id} b) {id} method_{id} :=
  {proof}

theorem after_commit_{id} {store} {requires} :
    HaleCore.Retry.AfterCommit (boundary_{id} b) {id} :=
  HaleCore.Retry.Implements.retries (implements_{id} b h) {stable}"
        )
        .unwrap();
        let kept = if self.guarded {
            format!("rw [← method_projection_{id}]\n  exact HaleRetry.guarded_rejection _ _")
        } else {
            "exact fun _ _ no => False.elim no".to_owned()
        };
        let (actual, visible, trace) = if let Some(a) = call {
            let target = a.target.index();
            let (rule, route) = if a.child.is_some() {
                (
                    "child",
                    format!("fun s x => events_{target} events (Prod.snd s) (prepare_{id} (Prod.fst s) x)"),
                )
            } else {
                (
                    "localCall",
                    format!("fun s x => events_{target} events s (prepare_{id} x)"),
                )
            };
            (
                format!("HaleCore.Retry.Action.{rule} (action_{target} run) prepare_{id} reply_{id}"),
                route,
                format!("HaleCore.Retry.Simulates.{rule} (reports_{target} b h run events stopped info) prepare_{id} reply_{id}"),
            )
        } else {
            (
                "run".to_owned(),
                "events".to_owned(),
                format!("by\n  rw [method_projection_{id}] at info\n  refine HaleCore.Retry.Implements.reportsWith (implements_{id} b h) info ?_\n  {kept}"),
            )
        };
        writeln!(
            out,
            "
def action_{id} {{Store Event : Type}} {run} := {actual}
def events_{id} {{Event : Type}} {effects} := {visible}

theorem reports_{id} {signature} :
    HaleCore.Retry.Simulates (boundary_{id} b).observe (action_{id} run)
      (HaleCore.Retry.allowedWith method_{id} (events_{id} events) (events_{id} stopped)) :=
  {trace}

theorem history_{id} {signature} :
    HaleCore.Retry.ServiceWith (boundary_{id} b).observe (action_{id} run)
      method_{id} (events_{id} events) (events_{id} stopped) :=
  HaleCore.Retry.Simulates.service (reports_{id} b h run events stopped info) {stable}"
        )
        .unwrap();
        row["storage"] = json!({
            "history":{
                "status":"conditional",
                "reports":format!("reports_{id}"), "theorem":format!("history_{id}"),
                "requires":"every attempt reports a completed operation or a refusal before execution, including possible loss and the selected ordered trace for that path",
                "events":{"completed":"events","refused":"stopped","route":format!("events_{id}")},
                "uncommitted_rejection":if self.guarded { Some(format!("admission_{leaf}")) } else { None },
                "scope":"finite serialized attempts of the same request including the first, with no intervening writes"
            },
            "status":"conditional", "operation":leaf,
            "projection":format!("implements_{id}"), "theorem":format!("after_commit_{id}"),
            "requires":"every committed action of the named store operation realizes the observed state of its projected execution",
            "scope":"one known commit followed by zero or more immediate retries of the same request, each committed or unchanged on the observation"
        });
    }
}
