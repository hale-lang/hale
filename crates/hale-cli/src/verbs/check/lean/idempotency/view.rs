//! Functional execution uses declaration order. Retry uses a pair of
//! parent and child views, possibly nested. Check the conversion in
//! both directions and compare the complete transition and reply.
use super::{
    functional::{frame, slot, Frame},
    tuple, ty,
};
use hale_model::{
    proof::{Method, MethodSource},
    FunctionId,
};
use serde_json::{json, Value};
use std::{collections::BTreeMap, fmt::Write};

/// A total, stable invocation suffices even when the underlying
/// operation has no law on unrestricted requests.
pub(super) fn lost_retry(id: usize, total: &str, stable: &str) -> String {
    format!(
        "theorem lost_retry_{id} : HaleCore.Retry.LostRetry Functional.invoke_{id} Functional.method_{id}
    (fun s x => (Functional.method_{id} (Functional.method_{id} s x).1 x).2) :=
  HaleCore.Retry.lostRetry {total} {stable}"
    )
}

#[derive(Clone)]
struct Layout {
    ty: String,
    /// Projections out of the nested pair, in declaration order.
    slots: Vec<String>,
}

#[derive(Default)]
pub(super) struct Views(BTreeMap<FunctionId, Layout>);

pub(super) fn encoder(m: &Method) -> &'static str {
    if matches!(&m.program, MethodSource::Call(a) if a.result_field.is_some()) {
        "(fun (r : BitVec 64 × Unit) => some r.1)"
    } else {
        "id"
    }
}

impl Views {
    pub(super) fn emit(&mut self, out: &mut String, row: &mut Value, fid: FunctionId, m: &Method) {
        let id = fid.index();
        let width = m.fields.len();
        let flat = ty(width);
        let encode = encoder(m);
        let mut pack = "s".to_owned();
        let mut check = "rfl".to_owned();
        let mut stable = format!("idempotent_{id}");
        let layout = match &m.program {
            MethodSource::Frame(_) => Layout {
                ty: flat.clone(),
                slots: (0..width).map(|i| slot("", i)).collect(),
            },
            MethodSource::Call(a) => {
                let child = &self.0[&a.target];
                let target = a.target.index();
                let Frame {
                    parent,
                    before,
                    request,
                    check: prove,
                } = frame(id, a, child.slots.len());
                stable.push_str(".1");
                let rule = if a.child.is_some() {
                    "throughChild"
                } else {
                    "throughSelf"
                };
                check = format!(
                    "have prior := retry_view_{target}.step {before} {request}
  simp only [pack_{id}, method_{id}, HaleCore.Retry.{rule}, prepare_{id}, reply_{id}]
  rw [← prior]
  {prove}"
                );
                pack = format!("pack_{target} {before}");
                if a.child.is_some() {
                    pack = format!("({parent}, {pack})");
                    let mut slots = (0..a.frame.len())
                        .map(|i| slot(".1", i))
                        .collect::<Vec<_>>();
                    slots.splice(
                        a.offset..a.offset,
                        child.slots.iter().map(|s| format!(".2{s}")),
                    );
                    Layout {
                        ty: format!("({}) × ({})", ty(a.frame.len()), child.ty),
                        slots,
                    }
                } else {
                    child.clone()
                }
            }
        };
        let nested = &layout.ty;
        let args = ty(m.arguments.len());
        let behavior = if matches!(m.program, MethodSource::Call(_)) {
            format!("method_behavior_{id}.1")
        } else {
            format!("method_behavior_{id}")
        };
        let unpack = tuple(width, |i| format!("s{}", layout.slots[i]));
        writeln!(
            out,
            "
def pack_{id} (s : {flat}) : {nested} := {pack}
def unpack_{id} (s : {nested}) : {flat} := {unpack}

theorem retry_view_{id} : HaleRetry.Agrees pack_{id} unpack_{id} {encode}
    Functional.method_{id} method_{id} := by
  refine ⟨fun _ => rfl, fun _ => rfl, ?_⟩
  intro s a
  {check}

theorem functional_retry_{id} :
    HaleRetry.idempotent Functional.method_{id} ∧
    ∀ s a, (Functional.invoke_{id} s a).map (fun o => (pack_{id} o.1, {encode} o.2)) =
      some (method_{id} (pack_{id} s) a) := by
  refine ⟨retry_view_{id}.repetition {stable}, ?_⟩
  intro s a
  rw [HaleIR.ReturnsStep.at_call {behavior}]
  exact congrArg some (retry_view_{id}.step s a)

theorem invocations_{id} : HaleCore.Retry.Invocations Functional.invoke_{id} Functional.method_{id} :=
  HaleCore.Retry.invocations (HaleIR.ReturnsStep.at_call {behavior}) functional_retry_{id}.1

theorem functional_history_{id} {{Store Event : Type}}
    {{observe : Store → ({nested})}}
    {{run : HaleCore.Retry.Attempt Store Event method_{id}}}
    {{emit stopped : ({nested}) → ({args}) → List Event}}
    (h : HaleCore.Retry.Simulates observe run (HaleCore.Retry.allowedWith method_{id} emit stopped)) :
    HaleCore.Retry.ServiceWith (unpack_{id} ∘ observe) run
      (fun s x => ((Functional.method_{id} s x).1, {encode} (Functional.method_{id} s x).2))
      (emit ∘ pack_{id}) (stopped ∘ pack_{id}) := by
  refine HaleCore.Retry.Simulates.service ?_ ?_
  · exact h.reindex retry_view_{id}.repack retry_view_{id}.observation
  · exact fun s x => functional_retry_{id}.1 s x

theorem private_history_{id} {{Store Event : Type}}
    {{observe : Store → ({nested})}}
    {{run : HaleCore.Retry.Attempt Store Event method_{id}}}
    {{inner : HaleCore.Retry.Internal Store ({args}) Event}}
    {{emit stopped : ({nested}) → ({args}) → List Event}}
    (h : HaleCore.Retry.Simulates observe run (HaleCore.Retry.allowedWith method_{id} emit stopped))
    (quiet : HaleCore.Retry.Silent observe inner) :
    HaleCore.Retry.PrivateService (unpack_{id} ∘ observe) run inner
      (fun s x => ((Functional.method_{id} s x).1, {encode} (Functional.method_{id} s x).2))
      (emit ∘ pack_{id}) (stopped ∘ pack_{id}) := by
  refine HaleCore.Retry.Simulates.privateService ?_ (quiet.map unpack_{id}) ?_
  · exact h.reindex retry_view_{id}.repack retry_view_{id}.observation
  · exact fun s x => functional_retry_{id}.1 s x

{}",
            lost_retry(id, &format!("(HaleIR.ReturnsStep.at_call {behavior})"), &format!("functional_retry_{id}.1"))
        )
        .unwrap();
        self.0.insert(fid, layout);
        row["retry"] = json!({
            "agreement":format!("retry_view_{id}"),
            "theorem":format!("functional_retry_{id}"),
            "invocations":format!("invocations_{id}"),
            "lost_retry":format!("lost_retry_{id}"),
            "pack":format!("pack_{id}"), "unpack":format!("unpack_{id}"),
            "history":{
                "status":"conditional", "theorem":format!("functional_history_{id}"),
                "requires":"the physical action simulates the retry step with both selected event traces",
                "provider":format!("reports_{id}"),
                "internal":{
                    "status":"conditional", "theorem":format!("private_history_{id}"),
                    "requires":"every internal step preserves the state observation, emits no notice and has an empty selected event trace"
                }
            }
        });
    }
}
