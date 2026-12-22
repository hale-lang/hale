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

    pub(super) fn emit(
        &self,
        out: &mut String,
        row: &mut Value,
        id: usize,
        call: Option<&Adapter>,
    ) {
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
        row["storage"] = json!({
            "status":"conditional", "operation":leaf,
            "projection":format!("implements_{id}"), "theorem":format!("after_commit_{id}"),
            "requires":"every committed action of the named store operation realizes the observed state of its projected execution",
            "scope":"one known commit followed by zero or more immediate retries of the same request, each committed or unchanged on the observation"
        });
    }
}
