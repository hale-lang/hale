//! Composition through main. A closed command has no inputs and one
//! signed-word or string output. Keep its computation, layouts and method commits
//! independent of the linked instruction stream.
mod native;
pub(super) mod program;
use super::*;
use hale_model::proof::{Command, Print};
pub(super) use native::literal_addresses;
const CORE: &str = include_str!("../../../../../../../../lean/Verification/Command.lean");
pub(super) const WASM: &str = include_str!("../../../../../../../../lean/Verification/WasmCommand.lean");

fn runtime_symbols() -> BTreeMap<String, String> {
    let mut map = BTreeMap::new();
    for (s, role) in [
        ("lotus_env_init", "env"),
        ("lotus_arena_create_labeled", "create"),
        ("lotus_arena_create_subregion", "subregion"),
        ("lotus_arena_destroy", "destroy"),
        ("lotus_bus_queue_create", "makeQueue"),
        ("lotus_bus_set_queue", "setQueue"),
        ("lotus_bus_queue_destroy", "closeQueue"),
        ("lotus_set_caller_arena", "setter"),
        ("lotus_bus_wait_abort_all", "quiet"),
        ("lotus_bus_router_destroy", "quiet"),
        ("lotus_bus_quarantine_self", "quarantine"),
        ("lotus_test_failed", "test"),
        ("memset", "zero"),
    ] {
        map.insert(s.to_owned(), role.to_owned());
    }
    map
}

fn symbols(c: &Command) -> BTreeMap<String, String> {
    let mut map = runtime_symbols();
    if let Print::Text { ops, .. } = &c.output {
        for op in ops {
            map.insert(
                format!("lotus_str_{}", op.name()),
                format!("transform .{}", op.name()),
            );
        }
        map.insert("lotus_str_clone".to_owned(), "clone".to_owned());
    }
    map.insert(
        format!("__release_storage_{}_EagerTeardown", c.root),
        "releaseEntry".to_owned(),
    );
    for name in &c.owners {
        let indices = c
            .owners
            .iter()
            .enumerate()
            .filter_map(|(i, x)| (x == name).then_some(i))
            .collect::<Vec<_>>();
        map.insert(
            format!("__release_storage_{name}_DeferredEntry"),
            format!("release {}", json!(indices)),
        );
    }
    map
}

pub(super) fn machine(text: &mut String, target: TargetSpec) {
    if !text.contains(CORE) {
        text.push_str(text::TEXT);
        text.push_str(CORE);
    }
    if target.arch != TargetArch::Wasm32 {
        native::machine(text, target);
    }
}

pub(super) fn wasm_heap(text: &mut String) -> String {
    for lib in [
        text::TEXT,
        CORE,
        WASM,
        include_str!("../../../../../../../../lean/Verification/WasmHeap.lean"),
        include_str!("../../../../../../../../lean/Verification/WasmStorage.lean"),
        include_str!("../../../../../../../../lean/Verification/WasmTests.lean"),
    ] {
        if !text.contains(lib) {
            text.push_str(lib);
        }
    }
    let names = runtime_symbols()
        .into_iter()
        .map(|(s, r)| format!("({},.{r})", lean_list(s.as_bytes())))
        .collect::<Vec<_>>();
    lean_list(&names)
}

pub(super) fn emit(
    model: &ApplicationModel,
    target: TargetSpec,
    bytes: &[u8],
    text: &mut String,
    checked: &mut BTreeMap<usize, String>,
    subjects: &BTreeSet<usize>,
    has_machine: bool,
) -> Result<Option<serde_json::Value>, String> {
    let Some(c) = model.analyses.proof_bodies.command.as_ref() else {
        return Ok(None);
    };
    let Some(index) = model
        .entities
        .functions
        .iter()
        .position(|f| f.kind == FunctionKind::Free && f.name == "main")
    else {
        return Ok(None);
    };
    if !model
        .relations
        .calls
        .iter()
        .any(|e| e.from.index() == index && subjects.contains(&e.to.index()))
    {
        return Ok(None);
    }
    if !has_machine {
        machine(text, target);
    }
    let offsets = c
        .owners
        .iter()
        .map(|name| heap::offsets(model, name, target))
        .collect::<Result<Vec<_>, _>>()?;
    let mut fields = Vec::new();
    let mut rows = Vec::new();
    let mut storage = Vec::new();
    let bits = if target.arch == TargetArch::Wasm32 {
        32
    } else {
        64
    };
    for ((name, slots), words) in c.owners.iter().zip(&c.receivers).zip(&offsets) {
        let machine = model.analyses.proof_bodies.states[name]
            .as_ref()
            .map_err(|s| s.to_string())?;
        let mut values = slots
            .iter()
            .map(|f| format!("x{f}.toNat"))
            .collect::<Vec<_>>();
        let mut positions = words.iter().map(|o| (*o, 8)).collect::<Vec<_>>();
        for (field, &(n, default)) in &machine.framed {
            let offset = heap::field_offset(model, name, bits, field, n * 8)?;
            positions.push((offset, n));
            values.push(default.to_string());
        }
        fields.push(lean_list(&values));
        rows.push(lean_list(
            &positions
                .iter()
                .map(|(off, n)| format!("({off},{n})"))
                .collect::<Vec<_>>(),
        ));
        storage.push(positions);
    }
    let layout = lean_list(&rows);
    let code = if target.arch == TargetArch::Wasm32 {
        if !text.contains(WASM) {
            text.push_str(WASM);
        }
        let names = symbols(c)
            .into_iter()
            .map(|(s, r)| format!("({},.{r})", lean_list(s.as_bytes())))
            .collect::<Vec<_>>();
        format!(
            "HaleWasm.command artifactBytes {} {}",
            layout,
            lean_list(&names)
        )
    } else {
        let formats = match &c.output {
            Print::Signed(_) => literal_addresses(bytes, b"%lld\n\0")?,
            Print::Text { input, .. } => {
                literal_addresses(bytes, format!("{input}\0").as_bytes())?
            }
        };
        native::encode(symbols(c), &formats, &layout, 4096, target, bytes, text)?
    };
    let (answer, arg, observation) = match &c.output {
        Print::Signed(slot) => (
            format!(".signed x{slot}.toNat"),
            "none".to_string(),
            "signed print, private receiver fields, method commits and exit code",
        ),
        Print::Text { input, ops } => {
            let literal = lean_list(input.as_bytes());
            let ops = lean_list(
                &ops.iter()
                    .map(|op| format!(".{}", op.name()))
                    .collect::<Vec<_>>(),
            );
            writeln!(text, "\ndef commandInput : HaleText.Text := {literal}\ndef commandOps : List HaleText.Op := {ops}").unwrap();
            (
                ".line commandInput commandOps (HaleText.applyAll commandOps commandInput)"
                    .to_owned(),
                "(some commandInput)".to_owned(),
                "input bytes, inlined string operations, printed bytes and exit code",
            )
        }
    };
    writeln!(
        text,
        "\nset_option linter.unusedVariables false in\ndef sourceCommand : HaleCommand.Result :="
    )
    .unwrap();
    let mut slots = String::new();
    let mut fold = "";
    for (i, t) in c.slots.iter().enumerate() {
        let x = replay::expr(t, None);
        if x.contains("HaleControl.repeatAdd") {
            fold = "\n  simp only [HaleControl.repeatAdd_eq]";
        }
        writeln!(slots, "  let x{i} : BitVec 64 := {x}").unwrap();
    }
    text.push_str(&slots);
    writeln!(
        text,
        "  ⟨{answer},{}, {},0⟩

def targetCommand : Option HaleCommand.Result := {code} {arg}

theorem command_checked : HaleCommand.agrees sourceCommand targetCommand := by
  unfold HaleCommand.agrees sourceCommand{fold}
  first
    | decide +kernel
    | fail \"the linked command does not print the source's line in the source's steps\"
",
        lean_list(&fields),
        c.commits
    )
    .unwrap();
    checked.insert(index, "command_checked".into());
    let mut command = json!({"function": index,"symbol":"main","theorem":"command_checked",
        "evidence":"instruction-semantics","observation":observation,
        "requires":"quiescent runtime, valid stack, successful runtime contracts and host calls",
        "receivers":c.owners, "offsets":offsets,"storage":storage,"commits":c.commits});
    if let (TargetArch::Wasm32, Print::Signed(slot)) = (target.arch, &c.output) {
        text.push_str(include_str!(
            "../../../../../../../../lean/Verification/WasmPrint.lean"
        ));
        writeln!(
            text,
            "
set_option linter.unusedVariables false in
def sourcePrinted : BitVec 64 :=
{slots}  x{slot}

theorem command_prints :
    HaleIR.PrintsWord HaleWasm.stdout HaleWasm.status (fun _ : Unit => True)
      (fun _ => targetCommand) (fun _ => sourcePrinted) :=
  HaleWasm.prints sourcePrinted command_checked rfl rfl
"
        )
        .unwrap();
        command["prints"] = json!("command_prints");
        command["host"] = json!(
            "successful signed decimal formatting with one trailing newline and no other output"
        );
    }
    Ok(Some(command))
}
