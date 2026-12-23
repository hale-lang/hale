//! A free command over constructor values. Read the resolved source
//! calls and their arguments independently of the command interpreter.
//! A successful observation does not discharge an all-input binding.
use super::*;
use hale_model::proof::structural::{Program, Sort, Value};
use hale_types::proof::{evaluate, Evidence};

/// Only closed data made from one recursive family and literal words.
/// The model reader already resolved all sorts and field positions.
fn data(v: &Value, family: usize) -> Option<String> {
    match v {
        Value::Lit(x) => Some(format!("({}#64)", *x as u64)),
        Value::Construct(k, tag, xs) if *k == family => {
            let mut s = format!("(D{k}.c{tag}");
            for x in xs {
                write!(s, " {}", data(x, family)?).unwrap();
            }
            Some(s + ")")
        }
        _ => None,
    }
}

struct Call {
    index: usize,
    input: String,
    label: String,
}

impl Call {
    fn read(program: &Program, order: &[usize], family: usize, v: &Value) -> Option<Self> {
        let Value::Apply(index, args) = v else {
            return None;
        };
        let [x] = args.as_slice() else { return None };
        let f = program.functions.get(*index)?;
        if !order.contains(index) || f.inputs != [Sort::Data(family)] || f.result != Sort::Word {
            return None;
        }
        Some(Self {
            index: *index,
            input: data(x, family)?,
            label: lean_list(f.name.as_bytes()),
        })
    }

    fn event(&self) -> String {
        format!(
            "⟨{}, {}, f{} {}⟩",
            self.label, self.input, self.index, self.input
        )
    }
}

/// Replay closed arithmetic and its operands in the same evaluation
/// order as the checked command projection. In particular a literal
/// contributes a value, but no invented call or entry.
fn operand(
    program: &Program,
    order: &[usize],
    family: usize,
    v: &Value,
    calls: &mut Vec<String>,
) -> Option<String> {
    use hale_model::proof::structural::Op;
    match v {
        Value::Lit(x) => Some(format!("({}#64)", *x as u64)),
        Value::Apply(_, _) => {
            let c = Call::read(program, order, family, v)?;
            calls.push(c.event());
            Some(format!("(f{} {})", c.index, c.input))
        }
        Value::Binary(op, a, b) => {
            let op = match op {
                Op::Add => "+",
                Op::Sub => "-",
                _ => return None,
            };
            let x = operand(program, order, family, a, calls)?;
            let y = operand(program, order, family, b, calls)?;
            Some(format!("({x} {op} {y})"))
        }
        _ => None,
    }
}

fn checks(program: &Program, family: usize) -> Option<String> {
    let command = program.command.as_ref()?;
    let read = |x| {
        let mut events = Vec::new();
        let v = operand(program, &command.order, family, x, &mut events)?;
        Some(format!("⟨{}, {v}⟩", lean_list(&events)))
    };
    let pairs = command
        .equalities
        .iter()
        .map(|(x, y)| Some(format!("({}, {})", read(x)?, read(y)?)))
        .collect::<Option<Vec<_>>>()?;
    Some(format!(
        "⟨{}, {}⟩",
        lean_list(&pairs),
        read(&command.printed)?
    ))
}

/// A decoding failure provides no witness. Only follow the fields of
/// the selected constructor. A depth bound excludes cyclic inputs.
fn decoder(text: &mut String, program: &Program, family: usize) {
    writeln!(
        text,
        "
deriving instance DecidableEq for D{family}
def decode : Nat → HaleWasm.Trace.Storage → Nat → Option D{family}
  | 0,_,_ => none
  | fuel+1,heap,p => do
    let q ← getField heap p 4
    let t ← getField heap q 4
    match t with"
    )
    .unwrap();
    for (tag, (_, fields)) in program.families[family].variants.iter().enumerate() {
        writeln!(text, "    | {tag} =>").unwrap();
        let mut inputs = String::new();
        for (i, sort) in fields.iter().enumerate() {
            let off = 4 + 8 * i;
            match sort {
                Sort::Data(_) => writeln!(
                    text,
                    "      let x{i} ← decode fuel heap (← getField heap (q+{off}) 4)"
                ),
                Sort::Word => writeln!(
                    text,
                    "      let x{i} := BitVec.ofNat 64 (← getField heap (q+{off}) 8)"
                ),
            }
            .unwrap();
            write!(inputs, " x{i}").unwrap();
        }
        writeln!(text, "      return .c{tag}{inputs}").unwrap();
    }
    writeln!(text, "    | _ => none").unwrap();
}

/// Invert each successful monadic read in order. The field index in a
/// node is independent of both the payload tag and the byte address.
fn represent_case(text: &mut String, fields: &[Sort]) {
    if fields.is_empty() {
        writeln!(text, "        · subst x").unwrap();
    } else {
        write!(text, "        · obtain ⟨").unwrap();
        for (i, f) in fields.iter().enumerate() {
            write!(text, "v{i},h{i},").unwrap();
            if matches!(f, Sort::Data(_)) {
                write!(text, "z{i},sub{i},").unwrap();
            }
        }
        writeln!(text, "rfl⟩ := ok").unwrap();
    }
    text.push_str(
        "          simp only [image]
          refine .node (field_of_read bound wr) (field_of_read bound tag) ?_
          intro j y hy
",
    );
    for (i, f) in fields.iter().enumerate() {
        text.push_str(
            "          rcases j with _|j
          · simp at hy
            subst y
",
        );
        match f {
            Sort::Data(_) => writeln!(
                text,
                "            exact .ref (field_of_read bound h{i}) (ih sub{i})"
            ),
            Sort::Word => writeln!(
                text,
                "            apply Stored.word
            rw [value_of_read h{i}]
            exact field_of_read bound h{i}"
            ),
        }
        .unwrap();
    }
    writeln!(text, "          simp at hy").unwrap();
}

/// Prove a decoder lemma by induction on the source family. The same
/// index and field order used by the source equations determine both
/// the memory relation and the induction hypotheses for pointer slots.
fn input_frame(text: &mut String, program: &Program, family: usize, ordinal: u32, names: &str) {
    let variants = &program.families[family].variants;
    writeln!(
        text,
        "\nopen HaleWasm.Heap\ndef image : D{family} → Heap.Image"
    )
    .unwrap();
    let mut cases = String::new();
    let mut invert = String::new();
    for (tag, (_, fields)) in variants.iter().enumerate() {
        represent_case(&mut invert, fields);
        let mut args = String::new();
        let mut hypotheses = String::new();
        let mut slots = String::new();
        let mut reads = String::from("decode, wrapper.2.2, label.2.2");
        let mut images = Vec::new();
        for (i, field) in fields.iter().enumerate() {
            write!(args, " x{i}").unwrap();
            let offset = 4 + 8 * i;
            let value = match field {
                Sort::Word => format!(".word x{i}"),
                Sort::Data(_) => format!(".ref (image x{i})"),
            };
            writeln!(slots, "      have slot{i} : Stored heap lo hi n ({value}) (q+{offset}) := slots {i} _ rfl").unwrap();
            images.push(value);
            match field {
                Sort::Word => write!(reads, ", slot{i}.word_read").unwrap(),
                Sort::Data(_) => {
                    write!(hypotheses, " ih{i}").unwrap();
                    writeln!(
                        slots,
                        "      obtain ⟨child{i},ptr{i},sub{i}⟩ := slot{i}.pointer"
                    )
                    .unwrap();
                    write!(reads, ", ptr{i}, ih{i} sub{i}").unwrap();
                }
            }
        }
        writeln!(
            text,
            "  | .c{tag}{args} => .node {tag} {}",
            lean_list(&images)
        )
        .unwrap();
        writeln!(
            cases,
            "  | c{tag}{args}{hypotheses} =>
    simp only [image] at h
    cases h with
    | @node n _ q _ _ wrapper label slots =>
{slots}      simp [{reads}]"
        )
        .unwrap();
    }
    writeln!(
        text,
        "
theorem readback {{lo hi fuel p : Nat}} {{heap : Trace.Storage}} {{x : D{family}}}
    (h : Stored heap lo hi fuel (image x) p) : decode fuel heap p = some x := by
  induction x generalizing p fuel with
{cases}
theorem represent {{heap : Trace.Storage}} (bound : Bounded heap) {{n p : Nat}} {{x : D{family}}}
    (ok : decode n heap p = some x) : Stored heap 0 heap.next n (image x) p := by
  induction n generalizing p x with
  | zero => contradiction
  | succ n ih =>
    cases wr : getField heap p 4 with
    | none => simp [decode,wr] at ok
    | some q =>
      cases tag : getField heap q 4 with
      | none => simp [decode,wr,tag] at ok
      | some t =>
        simp [decode,wr,tag] at ok
        split at ok <;> simp [Option.bind_eq_some_iff] at ok
{invert}end WasmCommand

open WasmCommand HaleWasm HaleWasm.Heap HaleIR.Equations{ordinal} in
theorem command_frame {{fuel p : Nat}} {{heap : Trace.Storage}} {{x : D{family}}}
    (bound : Bounded heap) :
    (decode fuel heap p = some x ↔ Stored heap 0 heap.next fuel (image x) p) ∧
    (∀ lo hi, Stored heap lo hi fuel (image x) p →
      ∀ c : WordCall, c.args = [p] → Outside lo hi heap c.before →
        actual (decode fuel) (.call c) = some (.call c.target x c.result)) := by
  refine ⟨⟨represent bound,readback⟩,?_⟩
  intro lo hi h c args frame
  simp [actual, args, readback (h.keep frame.keeps)]

open WasmCommand HaleWasm HaleWasm.Heap HaleIR.Equations{ordinal} in
theorem command_input {{r : Completion}} (run : execution artifactBytes {names} = some r)
    {{c : WordCall}} (m : Mark.call c ∈ callsOf r) :
    16 < c.before.next ∧ c.before.next ≤ 2^32 ∧
    ∀ (p : Nat) (x : D{family}), c.args = [p] →
      (actual (decode 64) (.call c) = some (.call c.target x c.result) ↔
       Stored c.before 0 c.before.next 64 (image x) p) := by
  obtain ⟨lo,hi,bound⟩ := call_range run m
  refine ⟨lo,hi,fun p x args => ?_⟩
  rw [← (command_frame (p := p) (fuel := 64) (x := x) bound).1]
  cases h : decode 64 c.before p <;> simp [actual,args,h]

namespace WasmCommand
open HaleWasm HaleIR.Equations{ordinal}"
    )
    .unwrap();
}

pub(super) fn emit(
    model: &ApplicationModel,
    table: &ClaimIrTable,
    folds: &[wasm_fold::Fold],
    text: &mut String,
    checked: &mut BTreeMap<usize, String>,
) -> Option<serde_json::Value> {
    let program = &model.analyses.proof_bodies.structural;
    let source = program.command.as_ref()?;
    let main = model
        .entities
        .functions
        .iter()
        .position(|f| f.kind == FunctionKind::Free && f.name == "main")?;
    if source.equalities.is_empty() {
        return None;
    };
    for fold in folds {
        let n = fold.ordinal;
        let row = table.rows.iter().find(|r| r.ordinal == n)?;
        let ClaimIr::Proof(q) = &row.law else {
            continue;
        };
        let proofs = evaluate(table, model, q).ok()?;
        let [Evidence::Structural(p)] = proofs.as_slice() else {
            continue;
        };
        if super::super::super::structural_command(p).is_none() {
            continue;
        }
        let k = p.family;
        let reference = p.spec.1;
        let Some(actions) = checks(program, k) else {
            continue;
        };
        // Preserve the stronger separate reference and exact final
        // call observation when the last word is a member call.
        let member = |f: &usize| *f == reference || p.entries.iter().any(|(_, i, _)| i == f);
        let simple = matches!(&source.printed,Value::Apply(f,_) if p.entries.iter().any(|(_,i,_)| i==f))
            && source.equalities.iter().all(|(x, y)| {
                matches!((x, y), (Value::Apply(f,a), Value::Apply(g,b))
                    if member(f) && member(g) && a == b)
            });
        let names = command::wasm_heap(text);
        for lib in [
            include_str!("../../../../../../../../lean/Verification/WasmStorage.lean"),
            include_str!("../../../../../../../../lean/Verification/WasmTests.lean"),
            include_str!("../../../../../../../../lean/Verification/WasmProgram.lean"),
            include_str!("../../../../../../../../lean/Verification/WasmPrint.lean"),
            include_str!("../../../../../../../../lean/Verification/WasmLedger.lean"),
            include_str!("../../../../../../../../lean/Verification/WasmImage.lean"),
            include_str!("../../../../../../../../lean/Verification/WasmBounds.lean"),
        ] {
            text.push_str(lib);
        }
        if !simple {
            text.push_str(include_str!(
                "../../../../../../../../lean/Verification/WasmCases.lean"
            ));
        }
        writeln!(
            text,
            "
namespace WasmCommand
open HaleWasm HaleIR.Equations{n}"
        )
        .unwrap();
        decoder(text, program, k);
        input_frame(text, program, k, n, &names);
        // Keep the actual call ledger in terms of the original program.
        // Transport the optional word only after replaying its execution.
        let outcome = p.observation(source).map(|_| format!("c_{n}_outcome"));
        let (result, transfer) = if let Some(theorem) = &outcome {
            (
                "specifiedResult",
                format!("  have eq := ({theorem} commandResult).mp sourceRun\n  rw [← eq]\n"),
            )
        } else {
            ("commandResult", String::new())
        };
        if !simple {
            writeln!(
                text,
                "
def checks : Checks D{k} := {actions}
def result := HaleWasm.execution artifactBytes {}
end WasmCommand

open WasmCommand HaleWasm HaleIR.Equations{n} in
theorem command_checked :
    Accounts artifactBytes checks (decode 64) result {result} ∧
    HaleIR.Structural.Command.Executes source HaleIR.Equations{n}.command {result} ∧
    ({result} = none →
      ∃ r passed x y, result = some (.stopped r) ∧ r.status = 1 ∧ r.passes = passed ∧
        Plan.diagnostics passed x y r.diagnostics = true) ∧
    (∀ v, {result} = some v → ∃ r,
      result = some (.printed r) ∧ r.output = ⟨.signed v.toNat,[],0,0⟩) := by
  have h : Accounts artifactBytes checks (decode 64) result commandResult :=
    accounts _ _ _ _ _ (by decide +kernel)
  have sourceRun := (c_{n}_command commandResult).mpr rfl
{transfer}  refine ⟨h,sourceRun,?_,?_⟩
  · intro eq
    rw [eq] at h
    exact h.stopped
  · intro v eq
    rw [eq] at h
    exact h.printed
",
                names
            )
            .unwrap();
            checked.insert(main, "command_checked".into());
            return Some(
                json!({"function":main,"symbol":"main","theorem":"command_checked","input_frame":"command_input",
                "evidence":"instruction-semantics","ordinal":n,"reference_outcome":outcome,
                "assertions":source.equalities.len(),"dependencies":source.order,
                "observation":"closed execution through first failed equality with diagnostic arguments and export status one, or signed print and export status zero",
                "requires":"validated Wasm32, fresh test counters, separated stack and runtime storage, sufficient memory, successful arena calls with aligned monotone fresh addresses as in Trace.reserve, correct handle slots and test runtime, no extra effects",
                "host":"printf renders the checked formats and arguments in order. Diagnostic format and label come from linked data. The source model omits both. JavaScript process exit is outside the claim"}),
            );
        }
        let Value::Apply(printed, _) = &source.printed else {
            unreachable!()
        };
        let read = |x| Call::read(program, &source.order, k, x);
        let last = read(&source.printed)?;
        let pairs = source
            .equalities
            .iter()
            .map(|(x, y)| Some(format!("({}, {})", read(x)?.event(), read(y)?.event())))
            .collect::<Option<Vec<_>>>()?;
        let input = &last.input;
        let (conclusion, evidence) = if let Some(theorem) = &outcome {
            (
                " ∧ some script.finalCall.value = specifiedResult",
                format!(", ({theorem} _).mp sourceRun"),
            )
        } else {
            ("", String::new())
        };
        writeln!(
            text,
            "
def script : Script D{k} := ⟨{}, {}⟩
def report := HaleWasm.program artifactBytes {}
end WasmCommand

open WasmCommand HaleWasm HaleIR.Equations{n} in
theorem command_checked :
    Observed artifactBytes (decode 64) script report ∧
    HaleIR.Structural.Command.Executes source HaleIR.Equations{n}.command
      (some script.finalCall.value){conclusion} := by
  have sourceRun := (c_{n}_command (some script.finalCall.value)).mpr (by decide +kernel)
  exact ⟨observed _ _ _ _ (by decide +kernel), sourceRun{evidence}⟩

open WasmCommand HaleWasm HaleIR.Equations{n} in
theorem command_prints :
    HaleIR.PrintsWord stdout status (fun _ : Unit => True)
      (fun _ => report.map Report.output) (fun _ => f{reference} {input}) :=
  c_{n}_print_{printed}_as_{reference} (fun _ => {input})
    (word := fun _ => f{printed} {input})
    (fun _ _ => run_{printed} {input}) command_checked.1.print
",
            lean_list(&pairs),
            last.event(),
            names
        )
        .unwrap();
        checked.insert(main, "command_checked".into());
        return Some(
            json!({"function":main,"symbol":"main","theorem":"command_checked","input_frame":"command_input",
            "prints":"command_prints","evidence":"instruction-semantics","ordinal":n,"reference_outcome":outcome,
            "assertions":pairs.len(),"dependencies":source.order,"reference":reference,
            "observation":"closed invocation, ordered calls with decoded inputs and results, passing assertions, signed output and zero exit",
            "requires":"validated Wasm32, fresh invocation with clear test flag, separated stack and runtime storage, sufficient memory, successful arena calls with aligned monotone fresh addresses as in Trace.reserve, correct handle slots, no extra effects",
            "host":"successful decimal rendering of the signed argument with one newline and no other output"}),
        );
    }
    None
}
