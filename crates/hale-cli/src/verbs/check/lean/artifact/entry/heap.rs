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

pub(super) fn select<'a>(
    model: &'a ApplicationModel,
    table: &'a ClaimIrTable,
    theorems: &[Theorem],
) -> Result<Vec<Law<'a>>, String> {
    let mut out = vec![];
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
        let first = out.len();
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
            if machine.updates.is_empty() {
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
        if first != out.len() && !missing.is_empty() {
            return Err(format!(
                "`{}` has no linked state transitions for {missing:?}",
                t.name
            ));
        }
    }
    Ok(out)
}

fn words(xs: &[Term]) -> String {
    lean_list(&xs.iter().map(|x| replay::expr(x, None)).collect::<Vec<_>>())
}

fn key(l: usize, i: usize) -> String {
    format!("l{l}_m{i}")
}

fn method(text: &mut String, k: &str, bits: usize, d: usize, u: &Update, decoder: &str) {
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
    (ok : s.ready {bits} {d}) (snapshot : s.words = {before}) :
    s.call {bits} {d} {arity} code_{k} {params} = some {{s with words := {expected}}} := by
  apply Receiver.commit ok rfl
  rw [snapshot]
  exact update_{k} {vars}

theorem dispatch_{k} (s : Receiver) ({vars} : W)
    (ok : s.ready {bits} {d}) (snapshot : s.words = {before})
    (old : Slots {bits}) (caller : BitVec {bits}) :
    ∃ off, arenaSlot = some off ∧ setup arenaSlot old caller s {d} {arity} code_{k} {params} =
      some ((fun a => if a = off then caller else old a), {{s with words := {expected}}}) :=
  setup_correct arenaSlot_checked (commit_{k} s {vars} ok snapshot) old caller"
    )
    .unwrap();
}

fn claim(law: &Law<'_>, text: &mut String) -> Result<(), String> {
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
        let value = replay::expr(&update.after[0], None);
        let reference = replay::expr(spec, None);
        writeln!(
            text,
            "
theorem {label} : ∃ change : W → W → W,
    (∀ x0 x1 : W, step code_{k} [x0, x1] = some [change x0 x1]) ∧
    HaleHistory.linearizable change (fun x0 x1 => {reference}) :=
  ⟨(fun x0 x1 => {value}), update_{k}, HaleHistory.byCommit (by grind)⟩"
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
            cases.push(format!("(∀ {all} : W, ∃ after : List W, step code_{k} {list} = some after ∧ (fun {outputs} : W => {prop}) {post})"));
            proofs.push(format!(
                "by intro {all}; refine ⟨_, update_{k} {vars}, ?_⟩; simp [List.getD] <;> grind"
            ));
        } else {
            cases.push(format!("(∀ {vars} : W, inv {xs} → ∀ after : List W, step code_{k} {list} = some after → inv {post})"));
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
    let mut runtime = json!({"symbol":setter,"theorem":"arenaSlot_checked"});
    let decoder = if target.arch == TargetArch::Wasm32 {
        format!(
            "HaleWasm.setSlot artifactBytes {}",
            lean_list(setter.as_bytes())
        )
    } else {
        let w = window(target, bytes, setter, true)?;
        let tls = arena_slot(target, bytes)?;
        runtime["offset"] = json!(w.offset);
        runtime["address"] = json!(w.address);
        runtime["window"] = json!(w.bytes.len());
        runtime["tls_operand"] = json!(tls);
        let dec = if target.arch == TargetArch::Aarch64 {
            format!("setSlotARM {}", w.address)
        } else {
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
    let mut emitted = BTreeSet::new();
    for law in laws {
        let l = law.locus;
        let name = &model.entities.loci[l].name;
        let s = law.machine;
        if emitted.insert(l) {
            for (i, u) in s.updates.iter().enumerate() {
                let symbol = format!("{name}.{}", u.method);
                let arity = u.parameters;
                let offsets = lean_list(&s.offsets);
                let k = key(l, i);
                let method_name = format!("{name}::{}", u.method);
                let id = model
                    .entities
                    .functions
                    .iter()
                    .position(|f| f.name == method_name)
                    .ok_or_else(|| format!("missing model method `{method_name}`"))?;
                let mut info = json!({"function":id,"abi":"hale-receiver","locus":l,"symbol":symbol,"arity":arity,"fields":s.fields,"offsets":s.offsets,"update":format!("update_{k}"),"invocation":format!("commit_{k}"),"dispatch":format!("dispatch_{k}"),"runtime":runtime});
                let wasm = target.arch == TargetArch::Wasm32;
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
                method(
                    text,
                    &k,
                    if wasm { 32 } else { 64 },
                    s.fields.len(),
                    u,
                    &decoder,
                );
                entries.push(info);
            }
        }
        claim(law, text)?;
        bindings.push(json!({"ordinal":law.ordinal,"locus":l,"observation":"method-commit","theorem":format!("c_{}_l{l}_bytes",law.ordinal)}));
    }
    Ok(())
}
