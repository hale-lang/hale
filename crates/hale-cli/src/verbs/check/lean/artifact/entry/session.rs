//! Validate the live compiled subscription wrapper. The compiler resolves
//! symbols and mapped literal addresses. Lean checks the branch destinations,
//! payload, route, dispatch call and ledger commit in the target bytes.
use super::*;
use hale_types::proof::{evaluate, Evidence};

const SPEC: &str = include_str!("../../../../../../../../lean/Verification/Session.lean");
const MACH: &str = include_str!("../../../../../../../../lean/Verification/NativeSession.lean");
const WASM_SESSION: &str =
    include_str!("../../../../../../../../lean/Verification/WasmSession.lean");

pub(super) struct Law {
    ordinal: u32,
    index: usize,
    wrapper: String,
    key: i64,
    subject: String,
}

pub(super) fn select(
    model: &ApplicationModel,
    table: &ClaimIrTable,
    theorems: &[Theorem],
) -> Result<Vec<Law>, String> {
    let mut laws = vec![];
    for t in theorems {
        let Some(row) = table.rows.iter().find(|r| r.ordinal == t.ordinal) else {
            continue;
        };
        let ClaimIr::Proof(q) = &row.law else {
            continue;
        };
        if !matches!(q.predicate, Predicate::SessionOnce(_)) {
            continue;
        }
        let evidence = evaluate(table, model, q).map_err(|_| "missing keyed session proof")?;
        let [Evidence::Session { key, .. }] = &evidence[..] else {
            return Err("missing keyed handler".into());
        };
        let input = q.topics[0].topic.ok_or("missing request")?;
        let reply = q.topics[1].topic.ok_or("missing reply")?;
        let output = &model.entities.topics[reply.index()];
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
            wrapper: format!("__hwrap_{owner}_{method}"),
            key: *key,
            subject: subject.clone(),
        });
    }
    Ok(laws)
}

pub(super) fn literal_addresses(bytes: &[u8], literal: &[u8]) -> Result<Vec<u64>, String> {
    let file = object::File::parse(bytes).map_err(|e| e.to_string())?;
    let mut addresses = vec![];
    for segment in file.segments() {
        let immutable = match segment.flags() {
            object::SegmentFlags::Elf { p_flags } => p_flags & 6 == 4,
            object::SegmentFlags::MachO { initprot, .. } => initprot & 3 == 1,
            _ => false,
        };
        if !immutable {
            continue;
        }
        let data = segment.data().map_err(|e| e.to_string())?;
        for (i, w) in data.windows(literal.len()).enumerate() {
            if w == literal {
                addresses.push(
                    segment
                        .address()
                        .checked_add(i as u64)
                        .ok_or("unmapped literal")?,
                );
                if addresses.len() > 128 {
                    return Err("ambiguous route data".into());
                }
            }
        }
    }
    Ok(addresses)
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
    let wasm = target.arch == TargetArch::Wasm32;
    text.push_str(SPEC);
    text.push_str(if wasm { WASM_SESSION } else { MACH });
    const OBS: &str = "lotus_obs_note_publisher";
    const DISPATCH: &str = "lotus_bus_dispatch_keyed_fallible_flat";
    let mut names = vec![
        "lotus_arena_create_subregion",
        "lotus_caller_arena_or_global",
        DISPATCH,
        "lotus_arena_destroy",
        "lotus_set_caller_arena",
        "lotus_root_panic",
    ];
    if !wasm {
        names.insert(2, OBS)
    }
    for Law {
        ordinal: n,
        index,
        wrapper,
        key,
        subject,
    } in laws
    {
        let mut literal = subject.as_bytes().to_vec();
        literal.push(0);
        let mut info = json!({"function":index,"symbol":wrapper,"abi":"keyed-handler","evidence":"template","subject":subject,
           "key":key,"runtime":{"symbol":DISPATCH,"theorem":format!("c_{n}_bytes")},
           "requires":"live session, exclusive handler, stable local route, successful arena and dispatch calls"});
        let code = if wasm {
            let symbols = names
                .iter()
                .map(|s| lean_list(s.as_bytes()))
                .collect::<Vec<_>>();
            format!(
                "HaleWasm.sessionHandler artifactBytes {} {} {}",
                lean_list(wrapper.as_bytes()),
                lean_list(&literal),
                lean_list(&symbols)
            )
        } else {
            let entry = window_size(target, bytes, wrapper, false, 320)?;
            let addresses = names
                .iter()
                .map(|s| window(target, bytes, s, true).map(|w| w.address))
                .collect::<Result<Vec<_>, _>>()?;
            let literals = literal_addresses(bytes, &literal)?;
            info["address"] = json!(entry.address);
            info["offset"] = json!(entry.offset);
            info["window"] = json!(entry.bytes.len());
            info["runtime"]["targets"] =
                json!(names.iter().zip(&addresses).collect::<BTreeMap<_, _>>());
            info["runtime"]["literals"] = json!(literals);
            let args = addresses
                .iter()
                .map(u64::to_string)
                .collect::<Vec<_>>()
                .join(",");
            let decoder = if target.arch == TargetArch::Aarch64 {
                "sessionARM"
            } else {
                "sessionSysV"
            };
            format!(
                "HaleWord.{decoder} ⟨{args},{}⟩ {} {}",
                lean_list(&literals),
                entry.address,
                lean_list(entry.bytes)
            )
        };
        let off = if wasm { 4 } else { 8 };
        writeln!(
            text,
            "
def handler_{n} : Option HaleSession.Handler := {code}

theorem c_{n}_bytes : HaleSession.certified handler_{n} {off} ({key} : BitVec 64) :=
  HaleSession.checked (by decide +kernel) c_{n}.1"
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
