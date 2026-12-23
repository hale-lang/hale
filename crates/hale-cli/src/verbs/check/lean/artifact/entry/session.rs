//! The live compiled subscription wrapper of a keyed session. The
//! compiler resolves symbols and mapped literal addresses. Lean follows
//! the wrapper's instructions and holds every path to the handler's
//! rules: the guard, the payload, the route, the dispatch call and the
//! ledger commit.
#[path = "wasm_session.rs"]
mod wasm;
use super::*;
use hale_types::proof::{evaluate, Evidence};

const SPEC: &str = include_str!("../../../../../../../../lean/Verification/Session.lean");
const EVENTS: &str = include_str!("../../../../../../../../lean/Verification/Events.lean");
const NATIVE_EVENTS: &str =
    include_str!("../../../../../../../../lean/Verification/NativeEvents.lean");
const TRACE: &str = include_str!("../../../../../../../../lean/Verification/Trace.lean");

pub(super) struct Law {
    ordinal: u32,
    index: usize,
    owner: String,
    wrapper: String,
    key: i64,
    subject: String,
    senders: Vec<crate::shared::wasm_sender::Sender>,
}

/// Targets with an instruction reader for keyed handler wrappers.
fn interpreted(target: TargetSpec) -> bool {
    matches!(
        (target.arch, target.os),
        (TargetArch::X86_64, TargetOs::Linux)
            | (TargetArch::Aarch64, TargetOs::MacOs)
            | (TargetArch::Wasm32, _)
    )
}

pub(super) fn select(
    model: &ApplicationModel,
    table: &ClaimIrTable,
    theorems: &[Theorem],
    target: TargetSpec,
) -> Result<Vec<Law>, String> {
    let mut laws = vec![];
    if !interpreted(target) {
        return Ok(laws);
    }
    for t in theorems {
        let Some(row) = table.rows.iter().find(|r| r.ordinal == t.ordinal) else {
            continue;
        };
        let ClaimIr::Proof(q) = &row.law else {
            continue;
        };
        let Predicate::SessionOnce(field) = &q.predicate else {
            continue;
        };
        let evidence = evaluate(table, model, q).map_err(|_| "missing keyed session proof")?;
        // The literal wrapper interpreter does not establish a collection
        // operation on a dynamic key. Preserve its model theorem only.
        if matches!(&evidence[..], [Evidence::KeyedSession { .. }]) {
            continue;
        }
        let [Evidence::Session { key, .. }] = &evidence[..] else {
            return Err("missing keyed handler".into());
        };
        // The wrapper passes the key as a zero-extended literal: 32 bits
        // on x86-64. A wider or negative key is refused by the check on
        // ARM64, where one MOVZ carries 16.
        if !(0..1 << 31).contains(key) {
            continue;
        }
        let input = q.topics[0].topic.ok_or("missing request")?;
        let reply = q.topics[1].topic.ok_or("missing reply")?;
        let output = &model.entities.topics[reply.index()];
        // The monitor checks a single eight-byte key. Filter by the
        // declared payload, including fields defaulted at the send.
        // Never recover a missing proof by inspecting the artifact.
        if target.arch == TargetArch::Wasm32
            && !crate::shared::wasm_sender::word_payload(model, reply, field)
        {
            continue;
        }
        let subject = &model.entities.subjects[output.subject.index()].pattern;
        if subject.is_empty() || subject.as_bytes().contains(&0) {
            return Err("invalid subject".into());
        }
        let sub = model
            .relations
            .subscribes
            .iter()
            .find(|s| s.declared_topic == Some(input))
            .ok_or("missing handler")?;
        let index = sub.handler.index();
        let handler = &model.entities.functions[index];
        let (owner, method) = handler
            .name
            .rsplit_once("::")
            .ok_or("missing handler owner")?;
        laws.push(Law {
            ordinal: t.ordinal,
            index,
            owner: owner.to_owned(),
            wrapper: format!("__hwrap_{owner}_{method}"),
            key: *key,
            subject: subject.clone(),
            senders: if target.arch == TargetArch::Wasm32 {
                crate::shared::wasm_sender::select(model, input, field)
            } else {
                vec![]
            },
        });
    }
    Ok(laws)
}

/// The event tree and the two native instruction readers, once in a
/// package. Every proof that follows linked code reads it with these.
pub(super) fn events(text: &mut String) {
    if !text.contains(EVENTS) {
        text.push_str(EVENTS);
        text.push_str(NATIVE_EVENTS);
    }
}

/// The session model and its check on a wrapper's tree, once in a
/// package. The record proofs name a method's tree through it.
pub(super) fn readers(text: &mut String) {
    events(text);
    if !text.contains(TRACE) {
        text.push_str(SPEC);
        text.push_str(TRACE);
        text.push_str(include_str!("../../../../../../../../lean/Verification/Abort.lean"));
    }
}

pub(super) fn emit(
    laws: &[Law],
    target: TargetSpec,
    bytes: &[u8],
    text: &mut String,
    entries: &mut Vec<serde_json::Value>,
    bindings: &mut Vec<serde_json::Value>,
) -> Result<(), String> {
    if laws.is_empty() {
        return Ok(());
    }
    readers(text);
    if target.arch == TargetArch::Wasm32 {
        wasm::emit(laws, text, entries, bindings);
        return Ok(());
    }
    const DISPATCH: &str = "lotus_bus_dispatch_keyed_fallible_flat";
    const PANIC: &str = "lotus_root_panic";
    // What else the wrapper may call. The check resolves each call to
    // one of these and claims nothing about what they do.
    const OTHER: [&str; 6] = [
        "lotus_arena_create_subregion",
        "lotus_caller_arena_or_global",
        "lotus_obs_note_publisher",
        "lotus_arena_destroy",
        "lotus_set_caller_arena",
        "lotus_bus_stop_failed_self",
    ];
    // The receiver's retired word, and the marker, its first field.
    let retired = 32;
    let off = 8;
    for Law {
        ordinal: n,
        index,
        owner,
        wrapper,
        key,
        subject,
        ..
    } in laws
    {
        let mut literal = subject.as_bytes().to_vec();
        literal.push(0);
        let entry = window_size(target, bytes, wrapper, false, 320)?;
        let address = |s: &str, global| window(target, bytes, s, global).map(|w| w.address);
        let dispatch = address(DISPATCH, true)?;
        let panic = address(PANIC, true)?;
        let mut targets = BTreeMap::new();
        for s in OTHER {
            // A routine the link left out cannot be called.
            if let Ok(a) = address(s, true) {
                targets.insert(s.to_owned(), a);
            }
        }
        let reclaim = format!("__reclaim_{owner}");
        if let Ok(a) = address(&reclaim, false) {
            targets.insert(reclaim, a);
        }
        let other = targets.values().copied().collect::<Vec<_>>();
        let literals = command::literal_addresses(bytes, &literal)?;
        targets.insert(DISPATCH.to_owned(), dispatch);
        targets.insert(PANIC.to_owned(), panic);
        // The session decoder, the tree it checks, the register the
        // receiver arrives in and the stack pointer's number.
        let (decoder, tree, receiver, stack) = if target.arch == TargetArch::Aarch64 {
            ("sessionARM", "decodeARM", 0, 31)
        } else {
            ("sessionSysV", "decodeSysV", 7, 4)
        };
        let info = json!({"function":index,"symbol":wrapper,"abi":"keyed-handler",
            "evidence":"instruction-semantics","subject":subject,"key":key,
            "address":entry.address,"offset":entry.offset,"window":entry.bytes.len(),
            "runtime":{"symbol":DISPATCH,"theorem":format!("c_{n}_bytes"),
                "execution":format!("c_{n}_runs"),"abort":format!("c_{n}_abort"),
                "targets":targets,"literals":literals},
            "abort_requires":"held receiver, marker represents the ledger, external deliveries bounded only by the supplied dispatch contract",
            "requires":"live session, exclusive handler, stable local route, successful arena and dispatch calls"});
        writeln!(
            text,
            "
def wrapper_{n} : List Nat := {}
def runtime_{n} : HaleTrace.Runtime := ⟨{dispatch},{panic},{},{}⟩

def handler_{n} : Option HaleSession.Handler :=
  HaleTrace.{decoder} {address} runtime_{n} {retired} {off} {key} wrapper_{n}

theorem c_{n}_bytes : HaleTrace.live handler_{n} ({key} : BitVec 64) :=
  HaleTrace.live_checked (by decide +kernel) c_{n}.1

/-- Every run of the linked wrapper follows the live-session protocol,
    whatever the registers at entry and whatever each load and each
    call returns. -/
theorem c_{n}_runs (e : HaleTrace.Env) :
    HaleTrace.accepts
      (HaleTrace.spec runtime_{n} {receiver}
        ⟨(({retired} : Nat) : Int), (({off} : Nat) : Int), {key}, {key}⟩ e)
      ((HaleTrace.{tree} {address} runtime_{n} wrapper_{n}).run {stack} e 0 fun _ => 8).1
      ((HaleTrace.{tree} {address} runtime_{n} wrapper_{n}).run {stack} e 0 fun _ => 8).2 {{}} = true :=
  HaleTrace.{decoder}_runs c_{n}_bytes.1 e

/-- A terminal publication failure preserves the marker. Any further
    claim about external deliveries needs a dispatch contract. -/
theorem c_{n}_abort (e : HaleTrace.Env)
    (halt : ((HaleTrace.{tree} {address} runtime_{n} wrapper_{n}).run {stack} e 0 fun _ => 8).2 = .halt) :
    HaleTrace.Stops ⟨{key}⟩
      (HaleTrace.spec runtime_{n} {receiver}
        ⟨(({retired} : Nat) : Int), (({off} : Nat) : Int), {key}, {key}⟩ e)
      ((HaleTrace.{tree} {address} runtime_{n} wrapper_{n}).run {stack} e 0 fun _ => 8).1 := by
  have accepted := c_{n}_runs e
  rw [halt] at accepted
  exact HaleTrace.run_aborts _ rfl accepted",
            lean_list(entry.bytes),
            lean_list(&other),
            lean_list(&literals),
            address = entry.address
        )
        .unwrap();
        entries.push(info);
        bindings.push(
            json!({"ordinal":n,"function":index,"symbol":wrapper,"theorem":format!("c_{n}_bytes"),
          "observation":"session-publication","delivery":"successful keyed local dispatch"}),
        );
    }
    Ok(())
}
