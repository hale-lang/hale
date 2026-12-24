//! A source command may summarize the *data* that a function returns.
//! Compare every linked call of a source function on the incoming and
//! outgoing heaps. Keep the closed observation distinct from the law.
use super::*;
use hale_model::proof::structural::Value;
use hale_types::proof::structural::families;

pub(in super::super) fn supports(p: &Proof<'_>) -> bool {
    let Some(c) = p.program.command.as_ref() else {
        return false;
    };
    matches!(p.program.functions[p.spec.1].result, Sort::Data(_)) && c.equalities.is_empty()
}

fn image(sort: &Sort, x: &str) -> String {
    match sort {
        Sort::Word => format!(".word {x}"),
        Sort::Data(k) => format!("Family{k}.image {x}"),
    }
}

// If every producer disappeared, a call of the outer observer can
// witness the entire returned value instead. It must take that one
// value directly from a member of this claim. Lean also checks that
// there is exactly one such request in the source trace.
fn consumer(p: &Proof<'_>) -> Option<usize> {
    let Value::Apply(i, args) = &p.program.command.as_ref()?.printed else {
        return None;
    };
    let [Value::Apply(producer, _)] = args.as_slice() else {
        return None;
    };
    let f = &p.program.functions[*i];
    (matches!(f.inputs.as_slice(), [Sort::Data(_)])
        && f.result == Sort::Word
        && p.entries.iter().any(|(_, j, _)| j == producer))
    .then_some(*i)
}

pub(super) fn emit(
    source: &Source<'_>,
    main: usize,
    reference: &str,
    names: &str,
    text: &mut String,
    checked: &mut BTreeMap<usize, String>,
) -> Result<serde_json::Value, String> {
    let n = source.ordinal;
    let p = &source.proof;
    let program = p.program;
    let order = &program.command.as_ref().ok_or("missing command")?.order;
    let lib = include_str!("../../../../../../../../../../../lean/Verification/WasmReturned.lean");
    text.push_str(lib);
    writeln!(
        text,
        "\nnamespace WasmCommand\nopen HaleWasm HaleIR.Equations{n}"
    )
    .unwrap();
    // Use the same transitive family order as the source equations.
    // A type can occur only in a constructor of another type.
    for k in families(program, order) {
        writeln!(text, "namespace Family{k}").unwrap();
        super::family_image(text, program, k);
        writeln!(text, "end Family{k}").unwrap();
    }
    let mut labels = vec![];
    let mut data = vec![];
    for &i in order {
        let f = &program.functions[i];
        // One byte list per symbol. Flattening every mangled library
        // name into one expression can exceed Lean's recursion budget.
        let label = format!("WasmCommand.sourceName{i}");
        writeln!(
            text,
            "def sourceName{i} : List Nat := {}",
            lean_list(f.name.as_bytes())
        )
        .unwrap();
        if matches!(f.result, Sort::Data(_)) {
            data.push(label.clone());
        }
        labels.push(label);
        fixed_words(text, f, i);
    }
    writeln!(
        text,
        "
def answers (c : Trace.Invocation) : (Σ A : Type, Request A) → Bool"
    )
    .unwrap();
    for &i in order {
        let f = &program.functions[i];
        let xs = (0..f.inputs.len())
            .map(|j| format!(" x{j}"))
            .collect::<String>();
        let slots = f
            .inputs
            .iter()
            .enumerate()
            .map(|(j, s)| {
                let fixed = if *s == Sort::Word {
                    format!("fixed{i}_{j}")
                } else {
                    "false".into()
                };
                format!("({fixed},{})", image(s, &format!("x{j}")))
            })
            .collect::<Vec<_>>();
        let out = image(&f.result, &format!("(f{i}{xs})"));
        writeln!(
            text,
            "  | ⟨_,.r{i}{xs}⟩ => HaleWasm.privateIndex artifactBytes WasmCommand.sourceName{i} == some c.index &&
    Heap.answers c {} ({out})",
            lean_list(&slots)
        )
        .unwrap();
    }
    let mut row = json!({
        "function": main, "symbol":"main", "ordinal": n,
        "theorem":"command_checked", "input_frame":"command_input",
        "prints":"command_prints", "calls":"command_calls", "returned_values":true,
        "evidence":"instruction-semantics","reference_outcome":format!("c_{n}_outcome"),
        "assertions":0, "dependencies":order,
        "observation":"closed main(0,0), typed arguments and returns of named linked calls, signed output and zero export result",
        "requires":"validated Wasm32, fresh instance, faithful names and runtime contracts, separate stack and runtime storage, sufficient memory, successful arena calls with aligned monotone fresh addresses as in Trace.reserve, correct handle slots and no extra effects",
        "host":"printf renders the checked signed argument in decimal with one newline and no other output"
    });
    let mut boundary = format!("HaleWasm.Heap.indices artifactBytes {}", lean_list(&data));
    if let Some(i) = consumer(p) {
        row["consumer_if_inlined"] = json!(i);
        boundary = format!(
            "let producers := {boundary}
  if producers.isEmpty && (commandCalls.countP fun | ⟨_,.r{i} _⟩ => true | _ => false) == 1 then
    HaleWasm.Heap.indices artifactBytes [WasmCommand.sourceName{i}]
  else producers"
        );
    }
    let label = crate::verbs::lean_evidence::label("wasm_return", &row);
    writeln!(
        text,
        "
  | _ => false

def fromSource (c : Trace.Invocation) : Bool :=
  !(Heap.indices artifactBytes {}).contains c.index || commandCalls.any (answers c)

def report := inspectedProgram artifactBytes {names} (some fromSource)
end WasmCommand

open HaleWasm HaleIR.Equations{n} in
def sourceCommand : HaleCommand.Result := ⟨.signed sourcePrinted.toNat,[],0,0⟩
open HaleIR.Equations{n} in
def {label} :=
  {boundary}
def targetCommand := HaleWasm.Heap.returned {label} WasmCommand.report

theorem command_input {{s : HaleWasm.Trace.Storage}} {{fuel p}} {{x : HaleWasm.Heap.Image}}
    (ok : HaleWasm.Heap.located s fuel x p) :
    HaleWasm.Heap.Stored s 0 s.next fuel x p := HaleWasm.Heap.located_stored ok

theorem command_checked : HaleCommand.agrees sourceCommand targetCommand := by
  unfold HaleCommand.agrees sourceCommand
  first
    | decide +kernel
    | fail \"linked calls, data or printed result disagree with the source command\"

open HaleIR.Equations{n} in
def referencePrinted : BitVec 64 := {reference}

open HaleIR.Equations{n} in
theorem command_reference : sourcePrinted = referencePrinted := by
  have same := (c_{n}_outcome _).mp command_calls.executes
  unfold specifiedResult at same
  exact Option.some.inj same

theorem command_prints :
    HaleIR.PrintsWord HaleWasm.stdout HaleWasm.status (fun _ : Unit => True)
      (fun _ => targetCommand) (fun _ => referencePrinted) :=
  (HaleWasm.prints HaleIR.Equations{n}.sourcePrinted command_checked rfl rfl).transfer
    (fun _ _ => command_reference)
",
        lean_list(&labels)
    )
    .unwrap();
    checked.insert(main, "command_checked".into());
    Ok(row)
}
