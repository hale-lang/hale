//! Match a complete group of ordinary String -> String functions to
//! expanded reachability claims. A primitive's position in the source
//! expression and its vertex in the typed walk are independent inputs.
use super::super::super::Slice;
use super::*;

pub(super) const TEXT: &str = include_str!("../../../../../../../../lean/Verification/Text.lean");
const ARM: &str = include_str!("../../../../../../../../lean/Verification/ArmText.lean");
const SYS: &str = include_str!("../../../../../../../../lean/Verification/SysText.lean");
const WASM: &str = include_str!("../../../../../../../../lean/Verification/WasmText.lean");

pub(super) struct Route {
    ordinal: u32,
    function: usize,
    calls: Vec<(&'static str, usize)>,
}

pub(super) fn select(
    model: &ApplicationModel,
    p: &Projection,
    theorems: &[Theorem],
) -> Result<Vec<Route>, String> {
    let mut out = Vec::new();
    let facts = &model.analyses.proof_bodies.text;
    for t in theorems {
        let (Some(r), Slice::Expanded(g)) = (&t.runs, &t.slice) else {
            continue;
        };
        if r.via != (true, true) || !r.avoid.is_empty() || r.during.is_some() {
            continue;
        }
        let members = p.group_fns(r.s);
        if members.is_empty()
            || !p.group_loci(r.s).is_empty()
            || !members.iter().all(|&f| {
                let entry = &model.entities.functions[f];
                entry.kind == FunctionKind::Free && facts.contains_key(&entry.name)
            })
        {
            continue;
        }
        let mut edges = g.calls.clone();
        for &function in members {
            let mut calls = vec![];
            let name = &model.entities.functions[function].name;
            for op in &facts[name] {
                let role = op.name();
                let label = format!("std::str::{role}");
                let dest = edges
                    .iter()
                    .find(|&&(f, v)| f == function && p.vertex_display[v] == label)
                    .map(|&(_, v)| v)
                    .ok_or_else(|| format!("missing {label} in the expanded graph of {name}"))?;
                edges.remove(&(function, dest));
                calls.push((role, dest));
            }
            out.push(Route {
                ordinal: t.ordinal,
                function,
                calls,
            });
        }
        if !edges.is_empty() || !g.deliveries.is_empty() {
            return Err(format!(
                "extra calls or deliveries in the string group of `{}`",
                t.name
            ));
        }
    }
    Ok(out)
}

fn services(calls: &[(&str, usize)]) -> BTreeMap<String, String> {
    let mut names = BTreeMap::new();
    for (name, role) in [
        ("lotus_arena_create_subregion", "enter"),
        ("lotus_set_caller_arena", "set"),
        ("lotus_str_clone", "clone"),
        ("lotus_arena_destroy", "leave"),
    ] {
        names.insert(name.to_owned(), role.to_owned());
    }
    for (op, _) in calls {
        names.insert(format!("lotus_str_{op}"), format!("transform .{op}"));
    }
    names
}

pub(super) fn emit(
    routes: &[Route],
    model: &ApplicationModel,
    target: TargetSpec,
    bytes: &[u8],
    text: &mut String,
    entries: &mut Vec<serde_json::Value>,
    bindings: &mut Vec<serde_json::Value>,
) -> Result<(), String> {
    let decoder = match (target.arch, target.os) {
        (TargetArch::Wasm32, _) => {
            text.push_str(WASM);
            "wasm"
        }
        (TargetArch::Aarch64, TargetOs::MacOs) => {
            text.push_str(ARM);
            "arm"
        }
        (TargetArch::X86_64, TargetOs::Linux) => {
            text.push_str(SYS);
            "sys"
        }
        _ => return Err("unsupported string ABI".into()),
    };
    let mut seen = BTreeSet::new();
    for route in routes {
        let (n, f) = (route.ordinal, route.function);
        let name = &model.entities.functions[f].name;
        if seen.insert(f) {
            let mut entry = json!({"function":f,"symbol":name,"abi":"hale-string-v1","evidence":"instruction-semantics",
                "requires":"live caller arena and NUL-free input, successful subregion, ASCII byte operations, clone into caller and child cleanup",
                "operations":route.calls.iter().map(|x|x.0).collect::<Vec<_>>()});
            let names = services(&route.calls);
            write!(
                text,
                "\ndef linkedText_{f} : Option (List HaleText.Op) :=\n  "
            )
            .unwrap();
            if decoder == "wasm" {
                let pairs = names
                    .iter()
                    .map(|(s, r)| format!("({},.{r})", lean_list(s.as_bytes())))
                    .collect::<Vec<_>>();
                writeln!(
                    text,
                    "HaleWasm.textEntry artifactBytes {} {}",
                    lean_list(name.as_bytes()),
                    lean_list(&pairs)
                )
                .unwrap();
            } else {
                let w = window_size(target, bytes, name, false, 1024)?;
                let mut roles = BTreeMap::new();
                for (s, r) in names {
                    let pc = window(target, bytes, &s, true)?.address;
                    if pc == w.address || roles.insert(pc, r).is_some() {
                        return Err(format!("ambiguous runtime entry for {s}"));
                    }
                }
                entry["address"] = json!(w.address);
                entry["offset"] = json!(w.offset);
                entry["size"] = json!(w.bytes.len());
                entry["services"] = json!(roles);
                let pairs = roles
                    .iter()
                    .map(|(a, r)| format!("({a},.{r})"))
                    .collect::<Vec<_>>();
                write!(
                    text,
                    "HaleText.{decoder} {} {} 0x01",
                    w.address,
                    w.bytes.len()
                )
                .unwrap();
                for b in w.bytes.iter().rev() {
                    write!(text, "{b:02x}").unwrap();
                }
                writeln!(text, " {}", lean_list(&pairs)).unwrap();
            }
            entries.push(entry);
        }
        let steps = lean_list(
            &route
                .calls
                .iter()
                .map(|(op, v)| format!("(.{op},{v})"))
                .collect::<Vec<_>>(),
        );
        let args = format!("claim_{n} model_{n} {f} {steps} linkedText_{f}");
        let label = format!("c_{n}_f{f}_bytes");
        writeln!(
            text,
            "
theorem {label} : HaleText.refines {args} :=
  HaleText.transfer {args} c_{n} (by decide +kernel) (by decide +kernel)"
        )
        .unwrap();
        bindings.push(json!({"ordinal":n,"function":f,"symbol":name,
            "theorem":label,"observation":"string-result-and-reachability","route":route.calls}));
    }
    Ok(())
}
