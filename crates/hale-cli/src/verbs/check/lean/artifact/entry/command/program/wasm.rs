//! A free command over constructor values. Read the resolved source
//! calls and their arguments independently of the command interpreter.
//! A successful observation does not discharge an all-input binding.
pub(super) mod returned;
use super::*;
use hale_model::proof::structural::{Program, Sort, Value};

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
          refine .node (field_of_read wr) (field_of_read tag) ?_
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
                "            exact .ref (field_of_read h{i}) (ih sub{i})"
            ),
            Sort::Word => writeln!(
                text,
                "            apply Stored.word
            rw [value_of_read h{i}]
            exact field_of_read h{i}"
            ),
        }
        .unwrap();
    }
    writeln!(text, "          simp at hy").unwrap();
}

fn field_image(family: usize, i: usize, field: &Sort) -> String {
    match field {
        Sort::Word => format!(".word x{i}"),
        Sort::Data(k) if *k != family => format!(".ref (Family{k}.image x{i})"),
        Sort::Data(_) => format!(".ref (image x{i})"),
    }
}

pub(super) fn family_image(text: &mut String, program: &Program, family: usize) {
    writeln!(
        text,
        "\nopen HaleWasm.Heap\ndef image : D{family} → Heap.Image"
    )
    .unwrap();
    for (tag, (_, fields)) in program.families[family].variants.iter().enumerate() {
        let args = (0..fields.len())
            .map(|i| format!(" x{i}"))
            .collect::<String>();
        let images = fields
            .iter()
            .enumerate()
            .map(|(i, field)| field_image(family, i, field))
            .collect::<Vec<_>>();
        writeln!(
            text,
            "  | .c{tag}{args} => .node {tag} {}",
            lean_list(&images)
        )
        .unwrap();
    }
}

/// Prove a decoder lemma by induction on the source family. The same
/// index and field order used by the source equations determine both
/// the memory relation and the induction hypotheses for pointer slots.
fn input_frame(text: &mut String, program: &Program, family: usize, ordinal: u32) {
    let variants = &program.families[family].variants;
    family_image(text, program, family);
    let mut cases = String::new();
    let mut invert = String::new();
    for (tag, (_, fields)) in variants.iter().enumerate() {
        represent_case(&mut invert, fields);
        let mut args = String::new();
        let mut hypotheses = String::new();
        let mut slots = String::new();
        let mut reads = String::from("decode, wrapper.2.2, label.2.2");
        for (i, field) in fields.iter().enumerate() {
            write!(args, " x{i}").unwrap();
            let offset = 4 + 8 * i;
            let value = field_image(family, i, field);
            writeln!(slots, "      have slot{i} : Stored heap lo hi n ({value}) (q+{offset}) := slots {i} _ rfl").unwrap();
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
            cases,
            "  | c{tag}{args}{hypotheses} =>
    simp only [image] at h
    cases h with
    | @node n _ q _ _ wrapper label slots =>"
        )
        .unwrap();
        cases.push_str(&slots);
        writeln!(cases, "      simp [{reads}]").unwrap();
    }
    writeln!(
        text,
        "
theorem readback {{lo hi fuel p : Nat}} {{heap : Trace.Storage}} {{x : D{family}}}
    (h : Stored heap lo hi fuel (image x) p) : decode fuel heap p = some x := by
  induction x generalizing p fuel with
{cases}
theorem represent {{heap : Trace.Storage}} {{n p : Nat}} {{x : D{family}}}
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
theorem command_input {{fuel p : Nat}} {{c : WordCall}} {{x : D{family}}} (args : c.args = [p]) :
    actual (decode fuel) (.call c) = some (.call c.target x c.result) ↔
    Stored c.before 0 c.before.next fuel (image x) p := by
  constructor
  · intro h
    apply represent
    cases d : decode fuel c.before p <;> simp [actual,args,d] at h ⊢
    exact h
  · intro h
    simp [actual,args,readback h]

namespace WasmCommand
open HaleWasm HaleIR.Equations{ordinal}"
    )
    .unwrap();
}

pub(super) struct Script {
    assertions: Vec<(Call, Call)>,
    last: Call,
}

/// Only closed, first-order calls to a member or its reference. Reject
/// mixed families instead of guessing the layout of a nested argument.
pub(super) fn script(p: &Proof<'_>) -> Option<Script> {
    let program = p.program;
    let source = program.command.as_ref()?;
    let family = p.family;
    if !program.families[family].variants.iter().all(|(_, fields)| {
        fields
            .iter()
            .all(|f| *f == Sort::Word || *f == Sort::Data(family))
    }) {
        return None;
    }
    let member = |index| p.entries.iter().any(|(_, i, _)| *i == index);
    let read = |x| Call::read(program, &source.order, family, x);
    let last = read(&source.printed).filter(|c| member(c.index))?;
    let admissible = |c: &Call| member(c.index) || c.index == p.spec.1;
    let assertions = source
        .equalities
        .iter()
        .map(|(x, y)| {
            let left = read(x).filter(admissible)?;
            let right = read(y).filter(admissible)?;
            (left.input == right.input).then_some((left, right))
        })
        .collect::<Option<Vec<_>>>()?;
    Some(Script { assertions, last })
}

pub(super) fn libraries(text: &mut String, command: bool) -> String {
    session::events(text);
    let trace = include_str!("../../../../../../../../../../lean/Verification/WasmTrace.lean");
    if !text.contains(trace) {
        text.push_str(trace);
    }
    let names = wasm_heap(text);
    for lib in [
        include_str!("../../../../../../../../../../lean/Verification/WasmProgram.lean"),
        PRINT,
        if command { CALLS } else { "" },
        include_str!("../../../../../../../../../../lean/Verification/WasmLedger.lean"),
        include_str!("../../../../../../../../../../lean/Verification/WasmImage.lean"),
    ] {
        if !text.contains(lib) {
            text.push_str(lib);
        }
    }
    names
}

pub(super) fn emit(
    source: &Source<'_>,
    main: usize,
    calls: &str,
    outcome: Option<&(String, usize)>,
    text: &mut String,
    checked: &mut BTreeMap<usize, String>,
) -> Result<serde_json::Value, String> {
    let n = source.ordinal;
    let p = &source.proof;
    let program = p.program;
    let reference = p.spec.1;
    let k = p.family;
    let order = &program
        .command
        .as_ref()
        .ok_or("missing Wasm command")?
        .order;
    let names = libraries(text, true);
    text.push_str(calls);
    let Some(Script { assertions, last }) = script(p) else {
        if let Some((word, 0)) = outcome.filter(|_| returned::supports(p)) {
            return returned::emit(source, main, word, &names, text, checked);
        }
        return Err("unsupported Wasm command".into());
    };
    writeln!(
        text,
        "\nnamespace WasmCommand\nopen HaleWasm HaleIR.Equations{n}"
    )
    .unwrap();
    decoder(text, program, k);
    input_frame(text, program, k, n);
    let pairs = assertions
        .iter()
        .map(|(x, y)| format!("({}, {})", x.event(), y.event()))
        .collect::<Vec<_>>();
    // Relate the ordered outer calls to the source's own trace. Each
    // call expands to the request and the nested calls in its equation.
    // These nested calls are replayed on the target, not counted as
    // separate direct calls by main.
    writeln!(
        text,
        "
def expand (c : Application D{k}) : Option (List (Σ A : Type, Request A)) :="
    )
    .unwrap();
    let mut seen = BTreeSet::new();
    for c in assertions.iter().flat_map(|(a, b)| [a, b]).chain([&last]) {
        let i = c.index;
        if seen.insert(i) {
            writeln!(
                text,
                "  if c.name == {} && c.value == f{i} c.input then
    some (⟨_,Request.r{i} c.input⟩ :: calls{i} c.input) else",
                c.label
            )
            .unwrap();
        }
    }
    text.push_str("  none\n");
    let input = &last.input;
    let printed = last.index;
    writeln!(
        text,
        "
def script : Script D{k} := ⟨{}, {}⟩
def report := HaleWasm.program artifactBytes {names}
end WasmCommand

open WasmCommand HaleWasm HaleIR.Equations{n} in
theorem command_checked :
    Observed artifactBytes (decode 64) script report ∧
    script.requests expand = some commandCalls ∧
    HaleIR.Structural.Command.Traced source HaleIR.Equations{n}.command
      script.finalCall.value commandCalls ∧ some script.finalCall.value = specifiedResult := by
  have traced : HaleIR.Structural.Command.Traced source HaleIR.Equations{n}.command
      script.finalCall.value commandCalls := command_calls
  exact ⟨observed _ _ _ _ (by decide +kernel), rfl, traced, (c_{n}_outcome _).mp traced.executes⟩

open WasmCommand HaleWasm HaleIR.Equations{n} in
theorem command_prints :
    HaleIR.PrintsWord stdout status (fun _ : Unit => True)
      (fun _ => report.map Report.output) (fun _ => f{reference} {input}) :=
  c_{n}_print_{printed}_as_{reference} (fun _ => {input})
    (word := fun _ => f{printed} {input})
    (fun _ _ => run_{printed} {input}) command_checked.1.print
",
        lean_list(&pairs),
        last.event()
    )
    .unwrap();
    checked.insert(main, "command_checked".into());
    Ok(json!({
        "function": main, "symbol": "main", "ordinal": n,
        "theorem": "command_checked", "input_frame": "command_input",
        "prints": "command_prints", "calls": "command_calls",
        "evidence": "instruction-semantics", "reference_outcome": format!("c_{n}_outcome"),
        "assertions": pairs.len(), "dependencies": order,
        "reference": reference, "printed": printed,
        "observation": "closed main(0,0), ordered direct calls with decoded inputs and results, passing assertions, signed output and zero export result",
        "requires": "validated Wasm32, fresh instance and clear test flag, reserved runtime symbols with their declared contracts, separate stack and runtime storage, sufficient memory, successful arena calls with aligned monotone fresh addresses as in Trace.reserve, correct handle slots and no extra effects",
        "host": "printf renders the checked signed argument in decimal with one newline and no other output"
    }))
}
