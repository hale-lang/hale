//! Link a state-machine law to the actual method transitions. The
//! decoder checks offsets independently of the projected value. A
//! successful refinement also proves that every field has a result.
use super::*;
use hale_model::proof::{StateMachine, Write as Update};
use hale_types::proof::{evaluate, Evidence};

pub(super) struct Law<'a> {
    ordinal: u32,
    locus: usize,
    machine: &'a StateMachine,
    invariant: Option<(usize, hale_model::proof::Condition<usize>, bool)>,
    linear: Option<&'a Term>,
    spec: Option<&'a Formula>,
}

pub(super) struct ReadField {
    ordinal: u32,
    locus: usize,
    field: String,
    source: String,
    width: u8,
    minimum: i64,
}

/// Independently reconstruct the physical prefix from scalar field
/// widths. LLVM derives the load from the full receiver struct.
pub(super) fn field_offset(
    model: &ApplicationModel,
    name: &str,
    bits: u32,
    field: &str,
    width: u32,
) -> Result<usize, String> {
    let layout = model
        .analyses
        .proof_bodies
        .layouts
        .get(name)
        .ok_or("missing receiver layout")?;
    let mut cursor = bits / 8;
    for (key, size) in layout {
        let n = size.ok_or_else(|| format!("unsupported storage before {name}.{field}"))?;
        cursor = cursor
            .checked_next_multiple_of(n)
            .ok_or("oversized receiver")?;
        if key == field {
            if n * 8 != width {
                return Err("inconsistent field width".into());
            }
            return Ok(cursor as usize);
        }
        cursor = cursor.checked_add(n).ok_or("oversized receiver")?;
    }
    Err(format!("missing receiver field {name}.{field}"))
}

pub(super) fn offsets(
    model: &ApplicationModel,
    name: &str,
    target: TargetSpec,
) -> Result<Vec<usize>, String> {
    let machine = model
        .analyses
        .proof_bodies
        .states
        .get(name)
        .and_then(|r| r.as_ref().ok())
        .ok_or("missing signed projection")?;
    if machine.composed {
        return Err("child receiver offsets require a linked storage proof".into());
    }
    let bits = if target.arch == TargetArch::Wasm32 {
        32
    } else {
        64
    };
    if !machine.bounded.is_empty() {
        return Err("needs linked inline list storage".into());
    }
    machine
        .fields
        .iter()
        .map(|field| field_offset(model, name, bits, field, 64))
        .collect()
}

pub(super) fn emit_reads(
    reads: &[ReadField],
    model: &ApplicationModel,
    target: TargetSpec,
    bytes: &[u8],
    text: &mut String,
    bindings: &mut Vec<serde_json::Value>,
) -> Result<(), String> {
    let wasm = target.arch == TargetArch::Wasm32;
    let bits = if wasm { 32u32 } else { 64 };
    for ReadField {
        ordinal,
        locus,
        field,
        source,
        width,
        minimum,
    } in reads
    {
        let name = &model.entities.loci[*locus].name;
        let off = field_offset(model, name, bits, field, u32::from(*width))?;
        let size = width / 8;
        let symbol = hale_types::proof::read_symbol(name, field);
        let label = format!("c_{ordinal}_l{locus}");
        let mut binding = json!({"ordinal":ordinal,"locus":locus,"field":field,"symbol":symbol,
            "bits":width,"byte_offset":off,"observation":"unsigned-field-load",
            "theorem":format!("{label}_bytes")});
        let code = if wasm {
            format!(
                "HaleWasm.unsignedField artifactBytes {}",
                lean_list(symbol.as_bytes())
            )
        } else {
            let w = window(target, bytes, &symbol, false)?;
            binding["offset"] = json!(w.offset);
            binding["window"] = json!(w.bytes.len());
            let decoder = if target.arch == TargetArch::Aarch64 {
                "armField"
            } else {
                "sysField"
            };
            format!("HaleMemory.{decoder} {}", lean_list(w.bytes))
        };
        writeln!(
            text,
            "
def {label}_load : Option HaleMemory.Span := {code}

theorem {label}_bytes : HaleMemory.range {bits} {off} {size} ({minimum}) {label}_load :=
  HaleMemory.checked (by decide +kernel) (by decide +kernel) {source}"
        )
        .unwrap();
        bindings.push(binding);
    }
    Ok(())
}

pub(super) fn select<'a>(
    model: &'a ApplicationModel,
    table: &'a ClaimIrTable,
    theorems: &[Theorem],
    target: TargetSpec,
) -> Result<(Vec<Law<'a>>, Vec<ReadField>), String> {
    let mut out = vec![];
    let mut reads = vec![];
    for t in theorems {
        let Some(row) = table.rows.iter().find(|r| r.ordinal == t.ordinal) else {
            continue;
        };
        let ClaimIr::Proof(q) = &row.law else {
            continue;
        };
        let spec = match &q.predicate {
            Predicate::State(_) | Predicate::Invariant(..) | Predicate::Linearizable(_) => None,
            Predicate::Preserves(s) => Some(s),
            _ => continue,
        };
        let group = q.groups[0].group.ok_or("unresolved state group")?;
        let evidence = evaluate(table, model, q).map_err(|_| "missing state evidence")?;
        let mut missing = Vec::new();
        let first = out.len() + reads.len();
        for (index, member) in model
            .relations
            .group_members
            .iter()
            .filter(|m| m.group == group)
            .enumerate()
        {
            let hale_model::EntityRef::LocusDecl(id) = member.member else {
                return Err("expected locus receiver".into());
            };
            let name = &model.entities.loci[id.index()].name;
            if let (Predicate::Invariant(field, _), Some(Evidence::Range { width, minimum })) =
                (&q.predicate, evidence.get(index))
            {
                let mut source = format!("c_{}{}", t.ordinal, ".2".repeat(index));
                if index + 1 < evidence.len() {
                    source.push_str(".1");
                }
                reads.push(ReadField {
                    ordinal: t.ordinal,
                    locus: id.index(),
                    field: field.clone(),
                    source,
                    width: *width,
                    minimum: *minimum,
                });
                continue;
            }
            let linear = if matches!(q.predicate, Predicate::Linearizable(_)) {
                let Some(Evidence::Linear { spec, .. }) = evidence.get(index) else {
                    return Err("missing linearization evidence".into());
                };
                Some(*spec)
            } else {
                None
            };
            let invariant = if spec.is_none() && linear.is_none() {
                let Some(Evidence::Inductive {
                    inputs,
                    property,
                    strengthened,
                    ..
                }) = evidence.get(index)
                else {
                    missing.push(name);
                    continue;
                };
                Some((*inputs, property.clone(), *strengthened))
            } else {
                None
            };
            let machine = model
                .analyses
                .proof_bodies
                .states
                .get(name)
                .and_then(|s| s.as_ref().ok())
                .ok_or("missing state transitions")?;
            // A child's methods are transitions of this state too, so
            // a locus with no method of its own can still have some.
            // That holds where a child's method can be read. Anywhere
            // else such a locus has nothing to bind, as before.
            let states = &model.analyses.proof_bodies.states;
            let inherited = record::followed(target)
                && machine.children.iter().any(|(_, child)| {
                    states
                        .get(child)
                        .and_then(|s| s.as_ref().ok())
                        .is_some_and(|s| !s.updates.is_empty())
                });
            if machine.updates.is_empty() && !inherited {
                missing.push(name);
                continue;
            }
            // The source theorem checks every write. LLVM may fuse or
            // reorder stores, so also prove the formula independently
            // on the committed, decoded post-state of each method.
            out.push(Law {
                ordinal: t.ordinal,
                locus: id.index(),
                machine,
                invariant,
                linear,
                spec,
            });
        }
        if first != out.len() + reads.len() && !missing.is_empty() {
            return Err(format!(
                "`{}` has no linked state transitions for {missing:?}",
                t.name
            ));
        }
    }
    Ok((out, reads))
}

pub(super) fn words(xs: &[Term]) -> String {
    lean_list(&xs.iter().map(|x| replay::expr(x, None)).collect::<Vec<_>>())
}

pub(super) fn key(l: usize, i: usize) -> String {
    format!("l{l}_m{i}")
}

fn method(text: &mut String, k: &str, bits: usize, fields: &[usize], u: &Update, decoder: &str) {
    let d = fields.len();
    let offs = lean_list(fields);
    let arity = u.parameters;
    let args = arguments(d + arity);
    let vars = args.join(" ");
    let list = lean_list(&args);
    let before = lean_list(&args[..d]);
    let params = lean_list(&args[d..]);
    let expected = words(&u.after);
    writeln!(
        text,
        "
def code_{k} : Update := {decoder}

theorem update_{k} ({vars} : W) : step code_{k} {list} = some {expected} := by
  conv => lhs; arg 1; cbv
  simp [step, List.mapM, List.mapM.loop, Expr.eval, Cmp.select, List.getD] <;>
    (repeat' split) <;> (try simp_all) <;> first | (apply BitVec.eq_of_toInt_eq; omega) | grind

theorem commit_{k} (s : Receiver) ({vars} : W)
    (ok : s.ready {bits} {offs}) (snapshot : s.words {offs} = {before}) :
    s.call {bits} {offs} {arity} code_{k} {params} = some (s.put {offs} {expected}) := by
  refine Receiver.commit ok rfl ?_ rfl
  rw [snapshot]
  exact update_{k} {vars}

theorem storage_{k} (s : Receiver) ({vars} : W)
    (ok : s.ready {bits} {offs}) (snapshot : s.words {offs} = {before}) :
    ∃ t, s.call {bits} {offs} {arity} code_{k} {params} = some t ∧
      s.preserves t {bits} {offs} {expected} :=
  ⟨_,commit_{k} s {vars} ok snapshot,Receiver.frame ok (by decide +kernel) rfl⟩

def invoke_{k} (s : Receiver) (args : List W) : Invocation :=
  ⟨s,{bits},{offs},{arity},code_{k},args⟩

theorem exchange_{k} (s : Receiver) (args : List W) (b : Invocation)
    (h : (invoke_{k} s args).independent b) (m : HaleMemory.Bytes) :
    ((invoke_{k} s args).run m).bind b.run = (b.run m).bind (invoke_{k} s args).run :=
  Invocation.exchange h m

theorem dispatch_{k} (s : Receiver) ({vars} : W)
    (ok : s.ready {bits} {offs}) (snapshot : s.words {offs} = {before})
    (old : Slots {bits}) (caller : BitVec {bits}) :
    ∃ off, arenaSlot = some off ∧ setup arenaSlot old caller s {offs} {arity} code_{k} {params} =
      some ((fun a => if a = off then caller else old a), s.put {offs} {expected}) :=
  setup_correct arenaSlot_checked (commit_{k} s {vars} ok snapshot) old caller"
    )
    .unwrap();
}

/// `run` applies a method's decoded code to the state words and the
/// arguments: `step` for a receiver's own words, the positional program
/// for record words.
fn claim(
    law: &Law<'_>,
    text: &mut String,
    bits: usize,
    offsets: &[usize],
    run: &str,
) -> Result<(), String> {
    let s = law.machine;
    let d = s.fields.len();
    let xs = arguments(d).join(" ");
    let post = (0..d)
        .map(|i| format!("(after.getD {i} 0)"))
        .collect::<Vec<_>>()
        .join(" ");
    let label = format!("c_{}_l{}_bytes", law.ordinal, law.locus);
    if let Some(spec) = law.linear {
        let [update] = s.updates.as_slice() else {
            return Err("expected one serialized update".into());
        };
        if d != 1 || update.parameters != 1 {
            return Err("expected a unary update on one field".into());
        }
        let k = key(law.locus, 0);
        let off = offsets[0];
        let value = replay::expr(&update.after[0], None);
        let reference = replay::expr(spec, None);
        writeln!(
            text,
            "
theorem {label} : ∃ change : W → W → W,
    (∀ x0 x1 : W, step code_{k} [x0, x1] = some [change x0 x1]) ∧
    HaleHistory.linearizable change (fun x0 x1 => {reference}) ∧
    HaleHistory.realizes {bits} {off} code_{k} (fun x0 x1 => {reference}) := by
  have law : HaleHistory.linearizable (fun x0 x1 => {value}) (fun x0 x1 => {reference}) :=
    HaleHistory.byCommit (by grind)
  exact ⟨_, update_{k}, law, HaleHistory.byStorage update_{k} law⟩"
        )
        .unwrap();
        return Ok(());
    }
    let mut cases = vec![];
    let mut proofs = vec![];
    if law.invariant.is_some() {
        for init in &s.initial {
            let vals = init
                .iter()
                .map(|x| replay::expr(x, None))
                .collect::<Vec<_>>()
                .join(" ");
            cases.push(format!("(inv {vals})"));
            proofs.push("by grind".to_string());
        }
    }
    for (i, u) in s.updates.iter().enumerate() {
        let k = key(law.locus, i);
        let args = arguments(d + u.parameters);
        let vars = args.join(" ");
        let list = lean_list(&args);
        if let Some(spec) = law.spec {
            let n = d + u.parameters + spec.binders.len();
            let names = arguments(n + d);
            let goal = spec.body.bind(&mut |v| {
                let field = |x: &String| s.fields.iter().position(|y| y == x);
                match v {
                    Reference::Old(x) => field(x),
                    Reference::Current(x) => field(x).map(|j| n + j).or_else(|| {
                        spec.binders
                            .iter()
                            .position(|b| b == x)
                            .map(|j| d + u.parameters + j)
                    }),
                    _ => None,
                }
                .map(Term::Arg)
                .ok_or("unbound field")
            })?;
            let all = names[..n].join(" ");
            let outputs = names[n..].join(" ");
            let prop = replay::condition(&goal, None);
            cases.push(format!("(∀ {all} : W, ∃ after : List W, {run} code_{k} {list} = some after ∧ (fun {outputs} : W => {prop}) {post})"));
            proofs.push(format!(
                "by intro {all}; refine ⟨_, update_{k} {vars}, ?_⟩; simp [List.getD] <;> grind"
            ));
        } else {
            cases.push(format!("(∀ {vars} : W, inv {xs} → ∀ after : List W, {run} code_{k} {list} = some after → inv {post})"));
            proofs.push(format!("by intro {vars} h after hstep; rw [update_{k}] at hstep; cases hstep; simp [List.getD] <;> grind"));
        }
    }
    let mut proof = proofs.pop().ok_or("empty state closure")?;
    for p in proofs.into_iter().rev() {
        proof = format!("And.intro ({p}) ({proof})");
    }
    let closure = cases.join(" ∧ ");
    if let Some((n, property, strengthened)) = &law.invariant {
        let vars = arguments(*n).join(" ");
        let ty = "W → ".repeat(d);
        let prop = replay::condition(property, None);
        let witness = replay::induction_witness(s, *strengthened, &xs, &prop, &proof);
        writeln!(
            text,
            "
theorem {label} : ∀ {vars} : W, HaleHistory.reachable
    (fun inv : {ty}Prop => {closure}) (fun inv => inv {xs}) → {prop} :=
  fun {vars} h => {witness}"
        )
        .unwrap();
    } else {
        writeln!(text, "\ntheorem {label} : {closure} :=\n  {proof}").unwrap();
    }
    Ok(())
}

pub(super) fn emit(
    laws: &[Law<'_>],
    model: &ApplicationModel,
    target: TargetSpec,
    bytes: &[u8],
    text: &mut String,
    entries: &mut Vec<serde_json::Value>,
    bindings: &mut Vec<serde_json::Value>,
) -> Result<(), String> {
    if laws.is_empty() {
        return Ok(());
    }
    let setter = "lotus_set_caller_arena";
    let mut runtime = json!({"symbol":setter,"theorem":"arenaSlot_checked","evidence":"instruction-semantics"});
    let mut execution = String::new();
    let decoder = if target.arch == TargetArch::Wasm32 {
        text.push_str(include_str!(
            "../../../../../../../../lean/Verification/WasmSetter.lean"
        ));
        let name = lean_list(setter.as_bytes());
        runtime["execution"] = json!("arenaSlot_runs");
        execution = format!(
            "
/-- The linked setter installs the supplied i32 in one aligned slot
    and preserves every byte outside that slot, on every byte heap. -/
theorem arenaSlot_runs : HaleWasm.Installs artifactBytes {name} :=
  HaleWasm.setSlot_runs arenaSlot_checked
"
        );
        format!("HaleWasm.setSlot artifactBytes {name}")
    } else {
        let w = window(target, bytes, setter, true)?;
        let tls = tls_slot(target, bytes, "lotus_current_caller_arena")?;
        runtime["offset"] = json!(w.offset);
        runtime["address"] = json!(w.address);
        runtime["window"] = json!(w.bytes.len());
        runtime["tls_operand"] = json!(tls);
        let dec = if target.arch == TargetArch::Aarch64 {
            format!("setSlotARM {}", w.address)
        } else {
            // System V has an execution theorem over every state.
            let bytes = lean_list(w.bytes);
            runtime["execution"] = json!("arenaSlot_runs");
            execution = format!(
                "
/-- Executing the linked setter on any registers and slots changes
    the one slot to RDI and keeps the caller's registers. -/
theorem arenaSlot_runs : ∃ code, HaleWord.Setter.Sys.decode 8 {bytes} = some code ∧
    arenaSlot = some {tls} ∧ ∀ s : HaleWord.Setter.State 64,
      (HaleWord.Setter.Sys.run code s).slots =
        (fun a => if a = {tls} then s.regs 7 else s.slots a) ∧
      ∀ r ∈ HaleWord.Setter.Sys.kept, (HaleWord.Setter.Sys.run code s).regs r = s.regs r :=
  HaleWord.setSlotSysV_runs (tls := {tls}) (bs := {bytes}) arenaSlot_checked
"
            );
            "setSlotSysV".into()
        };
        format!("HaleWord.{dec} {tls} {}", lean_list(w.bytes))
    };
    writeln!(
        text,
        "
def arenaSlot : Option Nat := {decoder}
theorem arenaSlot_checked : arenaSlot.isSome = true := by decide +kernel"
    )
    .unwrap();
    text.push_str(&execution);
    if laws.iter().any(|l| l.linear.is_some()) {
        text.push_str(include_str!(
            "../../../../../../../../lean/Verification/ReceiverHistory.lean"
        ));
    }
    let wasm = target.arch == TargetArch::Wasm32;
    let bits = if wasm { 32 } else { 64 };
    let mut emitted = BTreeSet::new();
    for law in laws {
        let l = law.locus;
        let name = &model.entities.loci[l].name;
        let s = law.machine;
        if record::applies(s) {
            // State in records behind the receiver's pointers: the
            // methods are read as trees and held to the transition on
            // every run.
            if law.linear.is_some() {
                return Err(format!(
                    "`{name}` keeps its state in records, and a linearizable law over them has no linked proof yet"
                ));
            }
            let width = if wasm { 4 } else { 8 };
            let cells = record::cells(model, name, s, width)?;
            // A child's methods are updates of this state too.
            let (extended, lifts) = record::lifted(model, s, &cells, width)?;
            if emitted.insert(l) {
                record::emit(model, target, bytes, text, entries, l, &extended, &cells, &lifts)?;
            }
            claim(
                &Law {
                    ordinal: law.ordinal,
                    locus: law.locus,
                    machine: &extended,
                    invariant: law.invariant.clone(),
                    linear: law.linear,
                    spec: law.spec,
                },
                text,
                bits,
                &[],
                &format!("HaleTrace.run {}", s.fields.len()),
            )?;
            bindings.push(json!({"ordinal":law.ordinal,"locus":l,"observation":"method-run","theorem":format!("c_{}_l{l}_bytes",law.ordinal)}));
            continue;
        }
        let locations = offsets(model, name, target)?;
        if emitted.insert(l) {
            for (i, u) in s.updates.iter().enumerate() {
                let symbol = format!("{name}.{}", u.method);
                let arity = u.parameters;
                let offsets = lean_list(&locations);
                let k = key(l, i);
                let method_name = format!("{name}::{}", u.method);
                let id = model
                    .entities
                    .functions
                    .iter()
                    .position(|f| f.name == method_name)
                    .ok_or_else(|| format!("missing model method `{method_name}`"))?;
                let mut info = json!({"function":id,"abi":"hale-receiver","evidence":"instruction-semantics","locus":l,"symbol":symbol,"arity":arity,"fields":s.fields,"offsets":locations,"storage":format!("storage_{k}"),"exchange":format!("exchange_{k}"),"update":format!("update_{k}"),"invocation":format!("commit_{k}"),"dispatch":format!("dispatch_{k}"),"runtime":runtime});
                let decoder = if wasm {
                    format!(
                        "HaleWasm.update artifactBytes {} {offsets} {arity}",
                        lean_list(symbol.as_bytes())
                    )
                } else {
                    let w = window(target, bytes, &symbol, false)?;
                    info["offset"] = json!(w.offset);
                    info["address"] = json!(w.address);
                    info["window"] = json!(w.bytes.len());
                    let dec = if target.arch == TargetArch::Aarch64 {
                        "updateARM"
                    } else {
                        "updateSysV"
                    };
                    format!("HaleWord.{dec} {offsets} {arity} {}", lean_list(w.bytes))
                };
                method(text, &k, bits, &locations, u, &decoder);
                entries.push(info);
            }
        }
        claim(law, text, bits, &locations, "step")?;
        bindings.push(json!({"ordinal":law.ordinal,"locus":l,"observation":"method-commit","theorem":format!("c_{}_l{l}_bytes",law.ordinal)}));
    }
    Ok(())
}
