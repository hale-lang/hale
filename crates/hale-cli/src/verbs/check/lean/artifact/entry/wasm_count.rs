//! Apply checked quantity operations to Wasm entries. Physical domains
//! come from the source theorem, even for two identical i64 signatures.
use super::*;
use hale_model::{proof::Measured, FunctionId};
use hale_types::proof::{evaluate, Evidence};

pub(super) struct Law {
    ordinal: u32,
    member: usize,
    count: usize,
    id: FunctionId,
    proof: Operation,
}

enum Operation {
    Additive(Formula),
    Round {
        reference: FunctionId,
        denominator: u64,
    },
}

pub(super) fn select(
    model: &ApplicationModel,
    table: &ClaimIrTable,
    theorems: &[Theorem],
) -> Vec<Law> {
    let facts = &model.analyses.proof_bodies;
    let mut out = Vec::new();
    if facts.measured.is_empty() {
        return out;
    }
    for t in theorems {
        let Some(row) = table.rows.iter().find(|r| r.ordinal == t.ordinal) else {
            continue;
        };
        let ClaimIr::Proof(q) = &row.law else {
            continue;
        };
        let Some(members) = crate::shared::wasm_quantity::members(model, q) else {
            continue;
        };
        let Ok(rows) = evaluate(table, model, q) else {
            continue;
        };
        let count = members.len();
        for (member, &id) in members.iter().enumerate() {
            let proof = match (&q.predicate, rows.as_slice()) {
                (
                    Predicate::Refines(_),
                    [Evidence::Conversion {
                        reference,
                        implementations,
                        d,
                        ..
                    }],
                ) if *implementations == members => Operation::Round {
                    reference: *reference,
                    denominator: *d,
                },
                (Predicate::Contract(spec), _)
                    if rows.len() == count
                        && rows.iter().all(|r| matches!(r, Evidence::Measured { .. })) =>
                {
                    Operation::Additive(spec.clone())
                }
                _ => continue,
            };
            out.push(Law {
                ordinal: t.ordinal,
                member,
                count,
                id,
                proof,
            });
        }
    }
    out
}

pub(super) fn emit(
    laws: &[Law],
    target: TargetSpec,
    model: &ApplicationModel,
    text: &mut String,
    entries: &mut Vec<serde_json::Value>,
    bindings: &mut Vec<serde_json::Value>,
) -> Result<(), String> {
    if laws.is_empty() {
        return Ok(());
    }
    let facts = &model.analyses.proof_bodies;
    command::machine(text, target);
    if !text.contains(command::WASM) {
        text.push_str(command::WASM);
    }
    text.push_str(include_str!(
        "../../../../../../../../lean/Verification/WasmCount.lean"
    ));
    text.push_str(include_str!(
        "../../../../../../../../lean/Verification/WasmCountProof.lean"
    ));
    text.push_str("\nsection\nopen HaleWasm HaleWasm.Count\n");
    for law in laws {
        let n = law.ordinal;
        let i = law.member;
        let f = law.id.index();
        let name = &model.entities.functions[f].name;
        let b = &facts.functions[name];
        let arity = b.inputs.len();
        let label = if law.count == 1 {
            format!("c_{n}")
        } else {
            format!("c_{n}_f{f}")
        };
        let code = format!("count_{n}_{f}");
        let symbol = lean_list(name.as_bytes());
        let reader = if b.export { "linked" } else { "ordinary" };
        writeln!(
            text,
            "\ndef {code} := Count.{reader} artifactBytes {symbol} {arity}"
        )
        .unwrap();
        let mut meta = json!({"function":f,"symbol":name,"arity":arity,
            "evidence":"instruction-semantics","refinement":format!("{label}_count")});
        let mut binding = json!({"ordinal":n,"function":f,"symbol":name,
            "theorem":format!("{label}_bytes"),"observation":"quantity"});
        if b.export {
            meta["abi"] = json!("wasm-export");
            meta["export"] = json!(name);
            binding["export"] = json!(name);
            meta["requires"] = json!("validated module and successful constructors. If the entry loads an arena, a fresh _hale_start with host environment, stable startup slots, defined memory, successful noninterfering arena and queue operations");
        } else {
            meta["abi"] = json!("hale-arena");
            meta["requires"] = json!("validated module, live caller arena in local zero, successful noninterfering arena operations");
        }
        match &law.proof {
            Operation::Round {
                reference,
                denominator: d,
            } => {
                let base = format!("measure_{n}_0");
                let procedure = format!("{base}_f{f}");
                let expected = format!("{base}_f{}", reference.index());
                let member = format!("c_{n}.2{}.1", ".2".repeat(i));
                meta["conversion"] = json!({"denominator":d,"rounding":"half_even","reference":reference.index(),
                    "source":format!("{base}_in"),"target":format!("{base}_out")});
                writeln!(
                    text,
                    "
set_option cbv.maxSteps 900000 in
theorem {label}_count (x : W) : Count.execute {code} [x] = some ({procedure} x) := by
  unfold {procedure}
  conv => lhs; arg 1; cbv
  simp [Count.execute,evaluate,Binding.eval,guard,Expr.eval,Cmp.select,List.getD,Count.absWord,
    BitVec.and_assoc, -BitVec.toInt_sub]
  apply Count.corrected
  · decide
  · simp only [HaleIR.Quantity.divisor, BitVec.ofNat_eq_ofNat]
    grind

theorem {label}_bytes (x : W) :
    Count.execute {code} [x] = some ({expected} x) ∧
    HaleIR.Quantity.Defined {d} x ∧
    ∀ y, Count.execute {code} [x] = some y ↔
      HaleIR.Quantity.Accepts {base}_in {base}_out x y := by
  have eq := ({label}_count x).trans (congrArg some ({member} x))
  refine ⟨eq, c_{n}.1.defined x, fun y => ?_⟩
  rw [eq, Option.some.injEq]
  exact c_{n}.1.characterizes x y"
                )
                .unwrap();
            }
            Operation::Additive(spec) => {
                let Some(Measured::Additive(term)) =
                    facts.measured[&law.id].checked(&facts.meanings, law.id)
                else {
                    return Err("missing measured expression".into());
                };
                let unit = format!("measure_{n}_{i}");
                let member = format!(
                    "c_{n}{}{}",
                    ".2".repeat(i),
                    if i + 1 < law.count { ".1" } else { "" }
                );
                let mut names = b.inputs.clone();
                names.extend_from_slice(&spec.binders);
                let r = names.len();
                let args = arguments(arity);
                let vars = args.join(" ");
                let list = args.join(", ");
                let all = arguments(r).join(" ");
                let goal = spec.body.bind(&mut |v| match v {
                    Reference::Result => Ok(Term::Arg(r)),
                    Reference::Current(x) | Reference::Old(x) => names
                        .iter()
                        .position(|s| s == x)
                        .map(Term::Arg)
                        .ok_or("missing quantity input"),
                    _ => Err("unsupported measured observation"),
                })?;
                let condition = replay::condition(&goal, None);
                let source = replay::expr(term, None);
                meta["quantity"] = json!(unit);
                writeln!(
                    text,
                    "
set_option cbv.maxSteps 900000 in
theorem {label}_count ({vars} : W) : Count.execute {code} [{list}] = some {source} := by
  conv => lhs; arg 1; cbv
  simp [Count.execute,evaluate,guard,Expr.eval,List.getD] <;> grind

theorem {label}_bytes : HaleIR.Quantity.ExactArithmetic {unit} ∧
    ∀ {all} : W, ∃ x{r} : W, Count.execute {code} [{list}] = some x{r} ∧ {condition} :=
  ⟨{member}.1, fun {all} => ⟨_, {label}_count {vars}, {member}.2 {all}⟩⟩"
                )
                .unwrap();
            }
        }
        entries.push(meta);
        bindings.push(binding);
    }
    text.push_str("end\n");
    Ok(())
}
