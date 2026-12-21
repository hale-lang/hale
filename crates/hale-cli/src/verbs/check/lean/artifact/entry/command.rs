//! Composition through main. A closed command has no inputs and one
//! signed-word output. Keep its computation, layouts and method commits
//! independent of the linked instruction stream.
mod native;
use super::*;
use hale_model::proof::Command;
const CORE: &str = include_str!("../../../../../../../../lean/Verification/Command.lean");
const WASM: &str = include_str!("../../../../../../../../lean/Verification/WasmCommand.lean");

fn symbols(c: &Command) -> BTreeMap<String, String> {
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

pub(super) fn emit(
    model: &ApplicationModel,
    target: TargetSpec,
    bytes: &[u8],
    text: &mut String,
    checked: &mut BTreeMap<usize, String>,
    subjects: &BTreeSet<usize>,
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
    text.push_str(CORE);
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
        text.push_str(WASM);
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
        native::encode(c, &layout, target, bytes, text)?
    };
    writeln!(
        text,
        "\nset_option linter.unusedVariables false in\ndef sourceCommand : HaleCommand.Result :="
    )
    .unwrap();
    let mut fold = "";
    for (i, t) in c.slots.iter().enumerate() {
        let x = replay::expr(t, None);
        if x.contains("HaleControl.repeatAdd") {
            fold = "\n  simp only [HaleControl.repeatAdd_eq]";
        }
        writeln!(text, "  let x{i} : BitVec 64 := {x}").unwrap();
    }
    writeln!(
        text,
        "  ⟨x{}.toNat,{}, {},0⟩

def targetCommand : Option HaleCommand.Result := {code}

theorem command_checked : HaleCommand.agrees sourceCommand targetCommand := by
  unfold HaleCommand.agrees sourceCommand{fold}
  decide +kernel
",
        c.output,
        lean_list(&fields),
        c.commits
    )
    .unwrap();
    checked.insert(index, "command_checked".into());
    Ok(Some(
        json!({"function": index,"symbol":"main","theorem":"command_checked",
        "observation":"signed print, private receiver fields, method commits and exit code",
        "requires":"quiescent runtime, valid stack, successful runtime contracts and host calls",
        "receivers":c.owners, "offsets":offsets,"storage":storage,"commits":c.commits}),
    ))
}
