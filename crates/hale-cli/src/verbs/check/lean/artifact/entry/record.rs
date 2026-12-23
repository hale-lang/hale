//! Link a state-machine law over record fields to the runs of the
//! linked methods. A receiver holds a pointer to each record it owns.
//! Lean follows each method's instructions, derives what the method
//! leaves in every record word and proves that against the projected
//! transition. The premises are separation and that the routines a
//! method calls keep the records. Ownership supplies both from a live
//! layout and a bound on the calls’ writes.
use super::*;
use hale_model::proof::StateMachine;

const RECORD: &str = include_str!("../../../../../../../../lean/Verification/Record.lean");

/// What a method may call. The analysis resolves each call to one of
/// these and takes it to leave the receiver's records alone.
const CALLS: [&str; 4] = [
    "lotus_arena_create_subregion",
    "lotus_caller_arena_or_global",
    "lotus_arena_destroy",
    "lotus_set_caller_arena",
];
const PANIC: &str = "lotus_root_panic";

/// Signed state that sits in records behind the receiver's pointers.
pub(super) fn applies(machine: &StateMachine) -> bool {
    machine.fields.iter().any(|f| f.contains('.'))
}

/// The record word of each signed field: the offset of the receiver's
/// pointer to the record, and the offset of the word in the record. A
/// record is a flat row of `Int` fields in declaration order and the
/// receiver holds one pointer to it, after its header word. The linked
/// methods are checked against these offsets, so a method that keeps
/// its records anywhere else is refused there.
pub(super) fn cells(
    model: &ApplicationModel,
    name: &str,
    machine: &StateMachine,
) -> Result<Vec<(usize, usize)>, String> {
    let layout = model
        .analyses
        .proof_bodies
        .layouts
        .get(name)
        .ok_or("missing receiver layout")?;
    let mut rows = vec![];
    for field in &machine.fields {
        let (row, _) = field.split_once('.').ok_or_else(|| {
            format!("`{name}` mixes scalar and record state, which has no linked proof yet")
        })?;
        rows.push(row);
    }
    let pointer = |row: &str| -> Result<usize, String> {
        let mut cursor = 8usize;
        for (key, size) in layout {
            let n = match size {
                Some(n) => *n as usize,
                None if rows.contains(&key.as_str()) => 8,
                None => return Err(format!("unsupported storage before {name}.{row}")),
            };
            cursor = cursor.next_multiple_of(n);
            if key == row {
                return Ok(cursor);
            }
            cursor += n;
        }
        Err(format!("missing receiver field {name}.{row}"))
    };
    rows.iter()
        .enumerate()
        .map(|(i, row)| {
            let inner = rows[..i].iter().filter(|r| r == &row).count();
            Ok((pointer(row)?, 8 * inner))
        })
        .collect()
}

#[allow(clippy::too_many_arguments)]
pub(super) fn emit(
    model: &ApplicationModel,
    target: TargetSpec,
    bytes: &[u8],
    text: &mut String,
    entries: &mut Vec<serde_json::Value>,
    l: usize,
    s: &StateMachine,
    cells: &[(usize, usize)],
) -> Result<(), String> {
    let name = &model.entities.loci[l].name;
    // The decoder, the register the receiver arrives in, the stack
    // pointer's number and the registers the arguments arrive in.
    let (decode, receiver, stack, registers): (&str, u32, u32, &[u32]) =
        match (target.arch, target.os) {
            (TargetArch::X86_64, TargetOs::Linux) => ("decodeSysV", 7, 4, &[6, 2, 1, 8, 9]),
            (TargetArch::Aarch64, TargetOs::MacOs) => ("decodeARM", 0, 31, &[1, 2, 3, 4, 5, 6, 7]),
            _ => {
                return Err(format!(
                    "`{name}` keeps its state in records, which has a linked proof on Linux x86-64 and macOS ARM64 only"
                ))
            }
        };
    session::readers(text);
    if !text.contains(RECORD) {
        text.push_str(RECORD);
        let handles = include_str!("../../../../../../../../lean/HaleCore/Language/Handles.lean");
        let regions = include_str!("../../../../../../../../lean/HaleCore/Language/Regions.lean");
        // Artifact imports Proofs, which already imports HaleCore.
        text.push_str(handles.strip_prefix("import HaleCore.Semantics\n").unwrap());
        text.push_str(regions.strip_prefix("import Language.Handles\n").unwrap());
        text.push_str(include_str!("../../../../../../../../lean/Verification/Owned.lean"));
    }
    let address = |s: &str| window(target, bytes, s, true).map(|w| w.address);
    let panic = address(PANIC)?;
    let mut targets = BTreeMap::new();
    for c in CALLS {
        // A routine the link left out cannot be called.
        if let Ok(a) = address(c) {
            targets.insert(c.to_owned(), a);
        }
    }
    let calls = lean_list(&targets.values().copied().collect::<Vec<_>>());
    let scope = cells
        .iter()
        .map(|(p, i)| format!("⟨{p}, {i}⟩"))
        .collect::<Vec<_>>();
    writeln!(
        text,
        "
/-- The record words of `{name}`'s state, in field order. -/
def scope_l{l} : List HaleTrace.Cell := {}",
        lean_list(&scope)
    )
    .unwrap();
    let d = s.fields.len();
    for (i, u) in s.updates.iter().enumerate() {
        let arity = u.parameters;
        if arity > registers.len() {
            return Err(format!(
                "`{name}.{}` takes more arguments than arrive in registers",
                u.method
            ));
        }
        let symbol = format!("{name}.{}", u.method);
        let method_name = format!("{name}::{}", u.method);
        let id = model
            .entities
            .functions
            .iter()
            .position(|f| f.name == method_name)
            .ok_or_else(|| format!("missing model method `{method_name}`"))?;
        let w = window_size(target, bytes, &symbol, false, 512)?;
        let k = heap::key(l, i);
        let args = arguments(d + arity);
        let vars = args.join(" ");
        let list = lean_list(&args);
        let expected = heap::words(&u.after);
        let regs = lean_list(&registers[..arity]);
        let holes = vec!["_"; d + arity].join(" ");
        writeln!(
            text,
            "
def method_{k} : List Nat := {}
def tree_{k} : HaleTrace.Tree := HaleTrace.{decode} {} ⟨0, {panic}, [], []⟩ method_{k}
def code_{k} : Option (List HaleTrace.Pos) :=
  HaleTrace.program {receiver} {calls} scope_l{l} {regs} tree_{k}

/-- The projected transition of `{symbol}`: the state words after it,
    from the state words at entry followed by the arguments. It comes
    from the source alone and is the same for every artifact built
    from it. -/
def transition_{k} (all : List W) : List W :=
  match all with
  | {list} => {expected}
  | _ => []

/-- What the linked method leaves in the state words is the projected
    transition, for every state and every argument. -/
theorem update_{k} ({vars} : W) : HaleTrace.run {d} code_{k} {list} = some {expected} := by
  conv => lhs; arg 2; cbv
  simp [HaleTrace.run, HaleTrace.Pos.eval, HaleTrace.Rel.holds, List.getD, BitVec.slt, BitVec.sle] <;>
    (repeat' split) <;> (try simp_all) <;> first | (apply BitVec.eq_of_toInt_eq; omega) | grind

/-- The linked method realizes the projected transition. Every run of
    it, replayed on the memory it started with, returns and leaves the
    state words as the transition gives them: whatever the registers
    at entry and whatever each untracked load and each call returns.
    The premises are in `HaleTrace.Realizes`: the record words and the
    receiver's pointers to them share no byte, and the called routines
    leave them unchanged. The statement names no instruction. -/
theorem commit_{k} :
    HaleTrace.Realizes {receiver} {stack} scope_l{l} {regs} tree_{k} transition_{k} :=
  HaleTrace.realizes_of_program {stack} fun _ _ => update_{k} {holes}

/-- The same transition given the allocation map and a bound on the
    bytes that may change during each call. -/
theorem owned_{k} :
    HaleTrace.Owned {receiver} {stack} scope_l{l} {regs} tree_{k} transition_{k} :=
  HaleTrace.Realizes.owned commit_{k}",
            lean_list(w.bytes),
            w.address,
        )
        .unwrap();
        targets.insert(PANIC.to_owned(), panic);
        entries.push(json!({"function":id,"abi":"hale-record-receiver",
            "evidence":"instruction-semantics","locus":l,"symbol":symbol,"arity":arity,
            "fields":s.fields,"cells":cells,"registers":&registers[..arity],
            "transition":format!("transition_{k}"),"update":format!("update_{k}"),
            "execution":format!("commit_{k}"),
            "ownership":format!("owned_{k}"),
            "ownership_requires":"live receiver, allocation map covering each pointer and record byte, and called routines confined to other allocations",
            "address":w.address,"offset":w.offset,"window":w.bytes.len(),
            "runtime":{"targets":targets},
            "requires":"the record words and the receiver's pointers to them share no byte, and the called routines leave them unchanged"}));
        targets.remove(PANIC);
    }
    Ok(())
}
