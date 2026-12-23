//! Link a state-machine law over record fields to the runs of the
//! linked methods. A receiver holds a pointer to each record it owns.
//! Lean follows each method's instructions, derives what the method
//! leaves in every record word and proves that against the projected
//! transition. The premises are separation and that the routines a
//! method calls keep the records. Ownership supplies both from a live
//! layout and a bound on the calls’ writes.
use super::*;
use hale_model::proof::{StateMachine, Term, Write as Update};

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

/// Signed state with a field in a record behind one of the receiver's
/// pointers. The receiver's own signed words can sit beside it. A
/// child locus's field has a dotted name as well, so this is also true
/// of a locus with a child, which `cells` refuses.
pub(super) fn applies(machine: &StateMachine) -> bool {
    machine.fields.iter().any(|f| f.contains('.'))
}

/// The reader of a method's instructions, the register the receiver
/// arrives in, the stack pointer's number and the registers the
/// arguments arrive in. The reader is told which routines a method may
/// call: they take their arguments in registers, so a frame word kept
/// across one of them is still there afterwards. Both targets have
/// eight-byte pointers, which is the `.eight` in the theorems. The
/// proofs themselves also take four-byte ones.
pub(super) fn reader(target: TargetSpec) -> Option<(&'static str, u32, u32, &'static [u32])> {
    match (target.arch, target.os) {
        (TargetArch::X86_64, TargetOs::Linux) => Some(("followSysV", 7, 4, &[6, 2, 1, 8, 9])),
        (TargetArch::Aarch64, TargetOs::MacOs) => {
            Some(("followARM", 0, 31, &[1, 2, 3, 4, 5, 6, 7]))
        }
        _ => None,
    }
}

/// Whether the target has a reader for methods that keep state behind
/// a pointer: `emit` refuses every other.
pub(super) fn followed(target: TargetSpec) -> bool {
    reader(target).is_some()
}

/// The readers and the analysis of a method's tree. They need nothing
/// of the session model, so a package with no claim can hold them.
pub(super) fn base(text: &mut String) {
    session::events(text);
    if !text.contains(RECORD) {
        text.push_str(RECORD);
    }
}

/// The Lean a record method's linked proof stands on: the same, and
/// the ownership layout its second theorem is stated over.
pub(super) fn prelude(text: &mut String) {
    session::readers(text);
    base(text);
    let owned = include_str!("../../../../../../../../lean/Verification/Owned.lean");
    if !text.contains(owned) {
        let handles = include_str!("../../../../../../../../lean/HaleCore/Language/Handles.lean");
        let regions = include_str!("../../../../../../../../lean/HaleCore/Language/Regions.lean");
        // Artifact imports Proofs, which already imports HaleCore.
        text.push_str(handles.strip_prefix("import HaleCore.Semantics\n").unwrap());
        text.push_str(regions.strip_prefix("import Language.Handles\n").unwrap());
        text.push_str(owned);
    }
}

/// The address of the routine that does not return, and of each
/// routine a method may call that the link kept.
pub(super) fn routines(
    target: TargetSpec,
    bytes: &[u8],
) -> Result<(u64, BTreeMap<String, u64>), String> {
    let address = |s: &str| window(target, bytes, s, true).map(|w| w.address);
    let panic = address(PANIC)?;
    let mut targets = BTreeMap::new();
    for c in CALLS {
        // A routine the link left out cannot be called.
        if let Ok(a) = address(c) {
            targets.insert(c.to_owned(), a);
        }
    }
    Ok((panic, targets))
}

/// Where a signed field is: a word of the receiver itself, or a word
/// of a record behind one of the receiver's pointers.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Cell {
    Direct(usize),
    Behind(usize, usize),
}

impl Cell {
    pub(super) fn lean(self) -> String {
        match self {
            Cell::Direct(o) => format!(".direct {o}"),
            Cell::Behind(p, i) => format!(".behind {p} {i}"),
        }
    }

    pub(super) fn json(self) -> serde_json::Value {
        match self {
            Cell::Direct(o) => json!([o]),
            Cell::Behind(p, i) => json!([p, i]),
        }
    }
}

/// The word a parameter has in a locus, after its header word, which
/// is a pointer. A parameter with no size of its own is a pointer
/// where `pointer` says so, and anything else unsized ends what can be
/// laid out.
pub(super) fn slot(
    model: &ApplicationModel,
    locus: &str,
    param: &str,
    pointer: &dyn Fn(&str) -> bool,
    pointer_bytes: usize,
) -> Result<usize, String> {
    let layout = model
        .analyses
        .proof_bodies
        .layouts
        .get(locus)
        .ok_or_else(|| format!("missing layout of {locus}"))?;
    let mut cursor = pointer_bytes;
    for (key, size) in layout {
        let n = match size {
            Some(n) => *n as usize,
            None if pointer(key) => pointer_bytes,
            None => return Err(format!("unsupported storage before {locus}.{param}")),
        };
        cursor = cursor
            .checked_next_multiple_of(n)
            .ok_or("oversized receiver")?;
        if key == param {
            // A four-byte scalar can never stand in for a pointer.
            let expected = if pointer(param) { None } else { Some(8) };
            if *size != expected {
                return Err(format!("{locus}.{param} has an inconsistent record layout"));
            }
            return Ok(cursor);
        }
        cursor = cursor.checked_add(n).ok_or("oversized receiver")?;
    }
    Err(format!("missing receiver field {locus}.{param}"))
}

/// The word of each signed field. A field of the receiver is one of
/// its own words. A field of a record is the offset of the receiver's
/// pointer to the record and the offset of the word in the record: a
/// record is a flat row of `Int` fields in declaration order and the
/// receiver holds one pointer to it. The receiver's words follow its
/// header word in its physical order. The linked methods are checked
/// against these offsets, so a method that keeps its state anywhere
/// else is refused there.
///
/// A child locus has its own header. Check its layout again when
/// lifting its updates into the parent. A dotted field alone cannot
/// justify using the record calling convention for a service method.
pub(super) fn cells(
    model: &ApplicationModel,
    name: &str,
    machine: &StateMachine,
    pointer_bytes: usize,
) -> Result<Vec<Cell>, String> {
    // A composed leaf can return a reply through a hidden pointer.
    // Its service updates need their own calling convention proof.
    if machine.composed && machine.children.is_empty() {
        return Err("composed updates require a linked storage proof".into());
    }
    // A child's words are placed from its own layout, which is read
    // where pointers are eight bytes. Elsewhere a locus with a child
    // has no linked storage proof.
    if !machine.children.is_empty() && pointer_bytes != 8 {
        return Err("child receiver offsets require a linked storage proof".into());
    }
    // The record or the child each dotted field is in.
    let rows = machine
        .fields
        .iter()
        .map(|f| f.split_once('.').map(|(row, _)| row))
        .collect::<Vec<_>>();
    let pointer = |key: &str| rows.contains(&Some(key));
    machine
        .fields
        .iter()
        .zip(&rows)
        .enumerate()
        .map(|(i, (field, row))| match row {
            Some(row) => {
                let at = slot(model, name, row, &pointer, pointer_bytes)?;
                let inner = match machine.children.iter().find(|(param, _)| param == row) {
                    // A child locus has a header word and its own
                    // physical order. Its signed words are its own.
                    Some((_, child)) => {
                        let (_, inside) = field.split_once('.').expect("a dotted field");
                        slot(model, child, inside, &|_| false, pointer_bytes)?
                    }
                    // A record is a flat row of words in declaration order.
                    None => 8 * rows[..i].iter().filter(|r| *r == &Some(*row)).count(),
                };
                Ok(Cell::Behind(at, inner))
            }
            None => Ok(Cell::Direct(slot(model, name, field, &pointer, pointer_bytes)?)),
        })
        .collect()
}

/// A child's method as an update of its parent's state.
pub(super) struct Lift {
    /// The child's locus and the method's name in it.
    child: String,
    method: String,
    /// The parent's pointer to the child.
    field: usize,
    /// The parent's position of each of the child's words.
    at: Vec<usize>,
    /// The child's words, as its own.
    cells: Vec<Cell>,
}

/// The parent's updates, then each child's, lifted into the parent's
/// field space: a child's method changes the child's words and leaves
/// the parent's other words. A child can be called on its own, so a
/// claim over the parent has to hold across these too.
pub(super) fn lifted(
    model: &ApplicationModel,
    machine: &StateMachine,
    placed: &[Cell],
) -> Result<(StateMachine, Vec<Option<Lift>>), String> {
    let mut extended = machine.clone();
    let mut lifts: Vec<Option<Lift>> = machine.updates.iter().map(|_| None).collect();
    let d = machine.fields.len();
    for (param, child) in &machine.children {
        let inner = model
            .analyses
            .proof_bodies
            .states
            .get(child)
            .and_then(|r| r.as_ref().ok())
            .ok_or_else(|| format!("missing signed projection of the child `{child}`"))?;
        let own = cells(model, child, inner, 8)?;
        if !own.iter().all(|c| matches!(c, Cell::Direct(_))) {
            return Err(format!("the child `{child}` keeps state outside its own words"));
        }
        let at = inner
            .fields
            .iter()
            .map(|f| {
                let path = format!("{param}.{f}");
                machine
                    .fields
                    .iter()
                    .position(|g| *g == path)
                    .ok_or_else(|| format!("missing parent field {path}"))
            })
            .collect::<Result<Vec<_>, _>>()?;
        let Some(Cell::Behind(field, _)) = at.first().map(|i| placed[*i]) else {
            return Err(format!("the child `{child}` has no word behind `{param}`"));
        };
        let n = inner.fields.len();
        for u in &inner.updates {
            let mut after: Vec<Term> = (0..d).map(Term::Arg).collect();
            for (i, value) in u.after.iter().enumerate() {
                after[at[i]] = value.bind(&mut |x| {
                    Ok::<_, String>(Term::Arg(if *x < n { at[*x] } else { d + *x - n }))
                })?;
            }
            extended.updates.push(Update {
                method: format!("{param}.{}", u.method),
                parameters: u.parameters,
                after,
            });
            lifts.push(Some(Lift {
                child: child.clone(),
                method: u.method.clone(),
                field,
                at: at.clone(),
                cells: own.clone(),
            }));
        }
    }
    Ok((extended, lifts))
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
    cells: &[Cell],
    lifts: &[Option<Lift>],
) -> Result<(), String> {
    let name = &model.entities.loci[l].name;
    // The reader, the register the receiver arrives in, the stack
    // pointer's number and the registers the arguments arrive in. The
    // Wasm receiver and signed arguments are numbered locals, and
    // index 128 cannot be a local in the accepted method profile.
    let locals = (1..=32).collect::<Vec<u32>>();
    let (decode, receiver, stack, registers): (Option<&str>, u32, u32, &[u32]) =
        match reader(target) {
            Some((decode, receiver, stack, registers)) => {
                (Some(decode), receiver, stack, registers)
            }
            None if target.arch == TargetArch::Wasm32 => (None, 0, 128, &locals),
            None => {
                return Err(format!(
                    "no linked record reader for `{name}` on this target"
                ))
            }
        };
    let (width, pointer_bytes) = if decode.is_some() {
        (".eight", 8)
    } else {
        (".four", 4)
    };
    prelude(text);
    let native = if let Some(decode) = decode {
        let (panic, mut targets) = routines(target, bytes)?;
        let calls = lean_list(&targets.values().copied().collect::<Vec<_>>());
        targets.insert(PANIC.to_owned(), panic);
        Some((decode, panic, calls, targets))
    } else {
        let reader = include_str!("../../../../../../../../lean/Verification/WasmTrace.lean");
        if !text.contains(reader) {
            text.push_str(reader);
        }
        let record = include_str!("../../../../../../../../lean/Verification/WasmRecord.lean");
        if !text.contains(record) {
            text.push_str(record);
            text.push_str(include_str!(
                "../../../../../../../../lean/Verification/WasmOwned.lean"
            ));
        }
        None
    };
    let scope = cells.iter().map(|c| c.lean()).collect::<Vec<_>>();
    let places = cells.iter().map(|c| c.json()).collect::<Vec<_>>();
    writeln!(
        text,
        "
/-- The words of `{name}`'s state, in field order. -/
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
        if let Some(lift) = &lifts[i] {
            // A child's method, read with the child as its receiver
            // and held to its update of the parent's words. `cells`
            // places a child's words on native targets only.
            let Some((decode, panic, calls, targets)) = &native else {
                return Err(format!(
                    "`{name}` holds a child locus, which has a linked proof on native targets only"
                ));
            };
            let symbol = format!("{}.{}", lift.child, lift.method);
            let method_name = format!("{}::{}", lift.child, lift.method);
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
            let own = lean_list(&lift.cells.iter().map(|c| c.lean()).collect::<Vec<_>>());
            let at = lean_list(&lift.at);
            let field = lift.field;
            writeln!(
                text,
                "
def method_{k} : List Nat := {}
def tree_{k} : HaleTrace.Tree := HaleTrace.{decode} {} [{panic}] {calls} method_{k}
/-- `{symbol}` read with the child as its receiver, then put in the
    positions of `{name}`'s state words. -/
def code_{k} : Option (List HaleTrace.Pos) :=
  HaleTrace.under {d} {at} (HaleTrace.program .eight {receiver} {calls} {own} {regs} tree_{k})

/-- The projected update of `{name}`'s state by `{symbol}`: the child's
    words change and the rest stay. -/
def transition_{k} (all : List W) : List W :=
  match all with
  | {list} => {expected}
  | _ => []

theorem update_{k} ({vars} : W) : HaleTrace.run {d} code_{k} {list} = some {expected} := by
  conv => lhs; arg 2; cbv
  simp [HaleTrace.run, HaleTrace.Pos.eval, HaleTrace.Rel.holds, List.getD, BitVec.slt, BitVec.sle] <;>
    (repeat' split) <;> (try simp_all) <;> first | (apply BitVec.eq_of_toInt_eq; omega) | grind

/-- The linked method of the child realizes that update of the parent.
    The child it is run on is the one `{name}` points to at {field}.
    Under the parent's separation, and with calls that keep the
    parent's state, every run returns and leaves the parent's state
    words as the transition gives them. -/
theorem commit_{k} :
    HaleTrace.RealizesUnder .eight {field} scope_l{l} {receiver} {stack} {regs} tree_{k}
      transition_{k} :=
  HaleTrace.realizes_under_of_program {stack} (HaleTrace.scalar_of_direct (by decide))
    (by decide) (by decide) fun _ _ _ => update_{k} {holes}",
                lean_list(w.bytes),
                w.address,
            )
            .unwrap();
            entries.push(json!({"function":id,"abi":"hale-record-receiver",
                "evidence":"instruction-semantics","locus":l,"symbol":symbol,"arity":arity,
                "fields":s.fields,"cells":places,"pointer_bytes":8,"registers":&registers[..arity],
                "under":{"child":lift.child,"field":field,"positions":lift.at,
                    "cells":lift.cells.iter().map(|c| c.json()).collect::<Vec<_>>()},
                "transition":format!("transition_{k}"),"update":format!("update_{k}"),
                "execution":format!("commit_{k}"),
                "address":w.address,"offset":w.offset,"window":w.bytes.len(),
                "runtime":{"targets":targets},
                "requires":"the parent's state words and its pointers share no byte, and the called routines leave them unchanged"}));
            continue;
        }
        let symbol = format!("{name}.{}", u.method);
        let method_name = format!("{name}::{}", u.method);
        let id = model
            .entities
            .functions
            .iter()
            .position(|f| f.name == method_name)
            .ok_or_else(|| format!("missing model method `{method_name}`"))?;
        let k = heap::key(l, i);
        let args = arguments(d + arity);
        let vars = args.join(" ");
        let list = lean_list(&args);
        let expected = heap::words(&u.after);
        let regs = lean_list(&registers[..arity]);
        let holes = vec!["_"; d + arity].join(" ");
        let (ownership, derive) = if native.is_some() {
            (
                format!("HaleTrace.Owned .eight {receiver} {stack}"),
                "HaleTrace.Realizes.owned",
            )
        } else {
            ("HaleWasm.Trace.Owned".to_string(), "HaleWasm.Trace.owned")
        };
        let (calls, source) = if let Some((decode, panic, calls, targets)) = &native {
            let w = window_size(target, bytes, &symbol, false, 512)?;
            writeln!(
                text,
                "
def method_{k} : List Nat := {}
def tree_{k} : HaleTrace.Tree := HaleTrace.{decode} {} [{panic}] {calls} method_{k}",
                lean_list(w.bytes),
                w.address
            )
            .unwrap();
            (
                calls.clone(),
                json!({"address":w.address,"offset":w.offset,"window":w.bytes.len(),
                "runtime":{"targets":targets}}),
            )
        } else {
            writeln!(
                text,
                "
def method_{k} := HaleWasm.Trace.record artifactBytes {} {arity}
def tree_{k} : HaleTrace.Tree := method_{k}.1",
                lean_list(symbol.as_bytes())
            )
            .unwrap();
            (
                format!("method_{k}.2"),
                json!({
                    "runtime":{"roles":CALLS},
                    "module_requires":"validated single-memory Wasm32, defined accesses and normal returns from the named arena calls"
                }),
            )
        };
        writeln!(
            text,
            "def code_{k} : Option (List HaleTrace.Pos) :=
  HaleTrace.program {width} {receiver} {calls} scope_l{l} {regs} tree_{k}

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
    HaleTrace.Realizes {width} {receiver} {stack} scope_l{l} {regs} tree_{k} transition_{k} :=
  HaleTrace.realizes_of_program {stack} fun _ _ => update_{k} {holes}

/-- The same transition given the allocation map and a bound on the
    bytes that may change during each call. -/
theorem owned_{k} :
    {ownership} scope_l{l} {regs} tree_{k} transition_{k} :=
  {derive} commit_{k} (by decide)",
        )
        .unwrap();
        let mut info = json!({"function":id,"abi":"hale-record-receiver",
            "evidence":"instruction-semantics","locus":l,"symbol":symbol,"arity":arity,
            "fields":s.fields,"cells":places,"pointer_bytes":pointer_bytes,"registers":&registers[..arity],
            "transition":format!("transition_{k}"),"update":format!("update_{k}"),
            "execution":format!("commit_{k}"),
            "ownership":format!("owned_{k}"),
            "ownership_requires":"live receiver, allocation map covering each pointer and record byte, and called routines confined to other allocations",
            "requires":"the record words and the receiver's pointers to them share no byte, and the called routines leave them unchanged"});
        info.as_object_mut()
            .unwrap()
            .extend(source.as_object().unwrap().clone());
        entries.push(info);
    }
    Ok(())
}
