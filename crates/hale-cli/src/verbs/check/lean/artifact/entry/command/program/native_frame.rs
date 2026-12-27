//! The straight-line native callers among a recursive claim's members:
//! functions that open a subregion, call source functions, build
//! constructors in place and copy the result into the caller's arena.
//! Each is read from the linked file with the shared native readers and
//! evaluated into a source term over its own parameters, for every value
//! of its arguments. The term agrees with the member's source body once
//! every source definition that is one term unfolds, on both sides, so
//! the check does not depend on what the compiler inlined.
//!
//! Nothing here runs a callee. A recursive function the member calls,
//! and the copier of its result, stay applications: what they compute is
//! their own theorem, and the row names them as open.
use super::*;
use hale_model::proof::structural::{Equations, Program, Value};

const FRAME: &str =
    include_str!("../../../../../../../../../../lean/Verification/NativeFrame.lean");

/// The arena services a caller may use, by their role in `Frame.Service`.
const FRAME_SERVICES: [(&str, &str); 4] = [
    ("lotus_arena_create_subregion", "create"),
    ("lotus_set_caller_arena", "caller"),
    ("lotus_arena_destroy", "release"),
    ("lotus_arena_alloc", "alloc"),
];

/// A source term as `Frame.Val`, when it has one: parameters, words,
/// constructors and calls. Arithmetic and branches have none.
fn term(v: &Value) -> Option<String> {
    Some(match v {
        Value::Slot(i) => format!("(.param {i})"),
        Value::Lit(n) => format!("(.word {})", *n as u64),
        Value::Construct(family, tag, args) => format!("(.ctor {family} {tag} {})", terms(args)?),
        Value::Apply(f, args) => format!("(.app {f} {})", terms(args)?),
        Value::Binary(..) | Value::Branch(..) => return None,
    })
}

/// The same term as data, for the row. The audit renders it again, as a
/// `Frame.Val` and as a term of the source equations.
fn as_data(v: &Value) -> serde_json::Value {
    match v {
        Value::Slot(i) => json!({"param": i}),
        Value::Lit(n) => json!({"word": *n as u64}),
        Value::Construct(family, tag, args) => {
            json!({"ctor": [family, tag, args.iter().map(as_data).collect::<Vec<_>>()]})
        }
        Value::Apply(f, args) => json!({"app": [f, args.iter().map(as_data).collect::<Vec<_>>()]}),
        Value::Binary(..) | Value::Branch(..) => serde_json::Value::Null,
    }
}

fn terms(vs: &[Value]) -> Option<String> {
    Some(lean_list(&vs.iter().map(term).collect::<Option<Vec<_>>>()?))
}

/// A function whose equations are one term.
fn body(p: &Program, f: usize) -> Option<&Value> {
    match &p.functions[f].equations {
        Ok(Equations::Return(v)) if term(v).is_some() => Some(v),
        _ => None,
    }
}

/// Every term of a function's equations.
fn bodies(p: &Program, f: usize) -> Vec<&Value> {
    match &p.functions[f].equations {
        Ok(Equations::Return(v)) => vec![v],
        Ok(Equations::Cases(arms)) => arms.iter().collect(),
        Err(_) => Vec::new(),
    }
}

/// The functions on a cycle of calls: the compiler cannot inline one of
/// them away. A function that is not on one may be inlined into a
/// caller, with its branches and arithmetic, which this reading refuses.
fn recursive(p: &Program) -> BTreeSet<usize> {
    let callees = (0..p.functions.len())
        .map(|f| {
            let mut out = BTreeSet::new();
            bodies(p, f).into_iter().for_each(|v| calls(v, &mut out));
            out
        })
        .collect::<Vec<_>>();
    (0..p.functions.len())
        .filter(|&f| {
            let mut seen = BTreeSet::new();
            let mut open = callees[f].iter().copied().collect::<Vec<_>>();
            while let Some(g) = open.pop() {
                if g == f {
                    return true;
                }
                if g < callees.len() && seen.insert(g) {
                    open.extend(callees[g].iter().copied());
                }
            }
            false
        })
        .collect()
}

/// The arguments of every call of `f` in `v`.
fn sites<'a>(v: &'a Value, f: usize, out: &mut Vec<&'a [Value]>) {
    match v {
        Value::Apply(g, args) => {
            if *g == f {
                out.push(args);
            }
            args.iter().for_each(|a| sites(a, f, out));
        }
        Value::Construct(_, _, args) => args.iter().for_each(|a| sites(a, f, out)),
        Value::Binary(_, a, b) => {
            sites(a, f, out);
            sites(b, f, out);
        }
        Value::Branch(_, test, a, b) => {
            test.iter().for_each(|t| sites(t, f, out));
            sites(a, f, out);
            sites(b, f, out);
        }
        _ => {}
    }
}

/// Whether the compiler may have specialized `f` for a constant: a
/// parameter that every known source call passes the same literal. Such
/// a linked function computes the source function for that constant
/// only. A call from a `main` that is no source command is not known
/// here; a function specialized for one fails its check in Lean instead.
fn specialized(p: &Program, f: usize) -> bool {
    let mut found = Vec::new();
    for g in 0..p.functions.len() {
        bodies(p, g)
            .into_iter()
            .for_each(|v| sites(v, f, &mut found));
    }
    if let Some(c) = &p.command {
        for (a, b) in &c.equalities {
            sites(a, f, &mut found);
            sites(b, f, &mut found);
        }
        sites(&c.printed, f, &mut found);
    }
    (0..p.functions[f].inputs.len()).any(|j| {
        let mut literals = found.iter().map(|args| match args.get(j) {
            Some(Value::Lit(n)) => Some(*n),
            _ => None,
        });
        match literals.next() {
            None => false,
            Some(None) => false,
            Some(Some(first)) => {
                let mut rest = literals;
                rest.all(|x| x == Some(first))
            }
        }
    })
}

/// Whether every function a term calls is one of `equations`.
fn within(v: &Value, equations: &BTreeSet<usize>) -> bool {
    let mut called = BTreeSet::new();
    calls(v, &mut called);
    called.is_subset(equations)
}

fn calls(v: &Value, out: &mut BTreeSet<usize>) {
    match v {
        Value::Apply(f, args) => {
            out.insert(*f);
            args.iter().for_each(|a| calls(a, out));
        }
        Value::Construct(_, _, args) => args.iter().for_each(|a| calls(a, out)),
        Value::Binary(_, a, b) => {
            calls(a, out);
            calls(b, out);
        }
        Value::Branch(_, test, a, b) => {
            test.iter().for_each(|t| calls(t, out));
            calls(a, out);
            calls(b, out);
        }
        _ => {}
    }
}

/// The functions that unfold: in the claim's equations, one term each
/// over functions of those equations, and no cycle among them.
fn unfolding(p: &Program, equations: &BTreeSet<usize>) -> BTreeSet<usize> {
    let mut defs = equations
        .iter()
        .copied()
        .filter(|&f| body(p, f).is_some_and(|v| within(v, equations)))
        .collect::<BTreeSet<_>>();
    // Drop a definition that reaches itself through the others.
    loop {
        let cyclic = defs.iter().copied().find(|&f| {
            let mut seen = BTreeSet::new();
            let mut open = vec![f];
            while let Some(g) = open.pop() {
                let mut next = BTreeSet::new();
                calls(body(p, g).unwrap(), &mut next);
                for h in next.into_iter().filter(|h| defs.contains(h)) {
                    if h == f {
                        return true;
                    }
                    if seen.insert(h) {
                        open.push(h);
                    }
                }
            }
            false
        });
        match cyclic {
            Some(f) => {
                defs.remove(&f);
            }
            None => return defs,
        }
    }
}

/// The `Frame.Linked` of a row's linked names, and the quiet targets: the
/// same addresses. The audit builds both again from the file.
pub(crate) fn linked_lean(row: &serde_json::Value, arm: bool) -> (String, String) {
    let list = |k: &str| row[k].as_array().cloned().unwrap_or_default();
    let order = if arm {
        "[0,1,2,3,4,5,6,7,500,501,502,503,504,505,506,507]"
    } else {
        "[7,6,2,1,8,9,500,501,502,503,504,505,506,507]"
    };
    let services = list("services")
        .iter()
        .map(|s| {
            format!(
                "({},.{})",
                s["address"],
                s["role"].as_str().unwrap_or_default()
            )
        })
        .collect::<Vec<_>>();
    let routines = list("routines")
        .iter()
        .map(|r| format!("({},⟨{},{}⟩)", r["address"], r["function"], r["arity"]))
        .collect::<Vec<_>>();
    let copies = list("copies")
        .iter()
        .map(|c| c["address"].to_string())
        .collect::<Vec<_>>();
    let quiet = list("services")
        .iter()
        .chain(list("routines").iter())
        .chain(list("copies").iter())
        .map(|x| x["address"].to_string())
        .collect::<Vec<_>>();
    (
        format!(
            "{{order := {order}, services := {}, routines := {}, copies := {}}}",
            lean_list(&services),
            lean_list(&routines),
            lean_list(&copies)
        ),
        lean_list(&quiet),
    )
}

/// The worker a member enters, when its body is one call of a function
/// that a native `initialized-recursive-image` binding proves from its
/// initial words: the worker's index, the binding's namespace and its
/// `_map` theorem. Only the call is this file's to decide; what the
/// worker computes from those words is the binding's theorem.
fn entered(
    p: &Program,
    n: u32,
    i: usize,
    v: &Value,
    bindings: &[serde_json::Value],
    entries: &[serde_json::Value],
) -> Option<(usize, String, String)> {
    let Value::Apply(w, args) = v else {
        return None;
    };
    if args.first() != Some(&Value::Slot(0))
        || !args[1..]
            .iter()
            .all(|a| matches!(a, Value::Lit(_) | Value::Slot(_)))
        || p.functions[i].inputs.is_empty()
    {
        return None;
    }
    let b = bindings.iter().find(|b| {
        b["observation"] == "initialized-recursive-image"
            && b["ordinal"] == n
            && b["structural_member"] == i
            && b["structural_worker"] == *w
    })?;
    // The binding's words, as its audit rebuilds them: the member's
    // forwarded parameters x1..x{forwarded}, with the initial literals
    // spliced in at `initial_offset` (at the end when absent). The call
    // has to pass exactly those, in order.
    let forwarded = b.get("forwarded_words").map_or(Some(0), |x| x.as_u64())? as usize;
    let control = b
        .get("initial_offset")
        .map_or(Some(forwarded as u64), |x| x.as_u64())? as usize;
    let initial = b["initial_words"]
        .as_array()?
        .iter()
        .map(|x| x.as_i64().map(Value::Lit))
        .collect::<Option<Vec<_>>>()?;
    let mut words = (1..=forwarded).map(Value::Slot).collect::<Vec<_>>();
    if control > words.len() {
        return None;
    }
    words.splice(control..control, initial);
    if args[1..] != words[..] {
        return None;
    }
    let f = b["function"].as_u64()?;
    let map = format!("c_{n}_f{f}_map");
    entries.iter().find(|e| e["invocation"] == map)?;
    let ns = format!("NativeMap{n}_{f}");
    Some((*w, ns.clone(), format!("{ns}.{map}")))
}

/// A function's parameter types, as the source equations write them.
/// A function's result type, as the source equations write it.
fn result(p: &Program, f: usize) -> String {
    match &p.functions[f].result {
        Sort::Word => "BitVec 64".to_owned(),
        Sort::Data(j) => format!("D{j}"),
    }
}

fn inputs(p: &Program, f: usize) -> Vec<String> {
    p.functions[f]
        .inputs
        .iter()
        .map(|s| match s {
            Sort::Word => "BitVec 64".to_owned(),
            Sort::Data(j) => format!("D{j}"),
        })
        .collect()
}

/// That a function is its one-term body, in the claim's equations.
fn source(text: &mut String, n: u32, p: &Program, f: usize, theorem: &str) {
    let binders = inputs(p, f)
        .iter()
        .enumerate()
        .map(|(i, t)| format!(" (x{i} : {t})"))
        .collect::<String>();
    let args = (0..p.functions[f].inputs.len())
        .map(|i| format!(" x{i}"))
        .collect::<String>();
    writeln!(
        text,
        "
open HaleIR.Equations{n} in
theorem {theorem} :{forall} f{f}{args} = {} := by
  intros; rfl",
        replay::structural_term(body(p, f).unwrap()),
        forall = if binders.is_empty() {
            String::new()
        } else {
            format!(" ∀{binders},")
        },
    )
    .unwrap();
}

/// The functions a member still applies once the definitions unfold.
fn remaining(p: &Program, defs: &BTreeSet<usize>, v: &Value, out: &mut BTreeSet<usize>) {
    match v {
        Value::Apply(f, args) => {
            args.iter().for_each(|a| remaining(p, defs, a, out));
            if defs.contains(f) {
                remaining(p, defs, body(p, *f).unwrap(), out);
            } else {
                out.insert(*f);
            }
        }
        Value::Construct(_, _, args) => args.iter().for_each(|a| remaining(p, defs, a, out)),
        _ => {}
    }
}

/// Every linked member of every recursive claim that is a straight-line
/// caller, checked against its source body. Rows for `artifact.callers`.
pub(in super::super::super) fn emit(
    checks: &hale_types::proof::Evaluation<'_, '_>,
    table: &ClaimIrTable,
    theorems: &[Theorem],
    target: TargetSpec,
    bytes: &[u8],
    text: &mut String,
    bindings: &[serde_json::Value],
    entries: &[serde_json::Value],
) -> Result<Vec<serde_json::Value>, String> {
    if target.arch == TargetArch::Wasm32 {
        return Ok(Vec::new());
    }
    let arm = target.arch == TargetArch::Aarch64;
    let file = object::File::parse(bytes).map_err(|e| e.to_string())?;
    let main = window_size(target, bytes, "main", true, WINDOW)?;
    let mut rows = Vec::new();
    let mut started = false;
    for t in theorems {
        let n = t.ordinal;
        let Some(ClaimIr::Proof(q)) = table.rows.iter().find(|r| r.ordinal == n).map(|r| &r.law)
        else {
            continue;
        };
        if !matches!(q.predicate, Predicate::Refines(_)) {
            continue;
        }
        let Ok(evidence) = checks.evaluate(q) else {
            continue;
        };
        let [Evidence::Structural(proof)] = evidence.as_slice() else {
            continue;
        };
        let program = proof.program;
        let routines = routines(proof, target, bytes, &file, &main, arm)?;
        let linked = |i: usize| routines.iter().find(|r| r.function == Some(i));
        // The functions the claim's equations define.
        let equations = proof.order.iter().copied().collect::<BTreeSet<_>>();
        let members = proof
            .entries
            .iter()
            .filter(|(_, i, _)| equations.contains(i))
            .filter_map(|(_, i, _)| Some((*i, linked(*i)?, body(program, *i)?)))
            .filter(|(_, _, v)| within(v, &equations))
            .collect::<Vec<_>>();
        // Only a member the reading can follow: every callee it keeps is
        // recursive, and the compiler had no constant to specialize it for.
        let cycles = recursive(program);
        let defs = unfolding(program, &equations);
        let members = members
            .into_iter()
            .filter(|(i, _, v)| {
                let mut open = BTreeSet::new();
                remaining(program, &defs, v, &mut open);
                open.is_subset(&cycles) && !specialized(program, *i)
            })
            .collect::<Vec<_>>();
        if members.is_empty() {
            continue;
        }
        if !started {
            command::machine(text, target);
            super::session::events(text);
            for theory in [ROUTINES, FRAME] {
                if !text.contains(theory) {
                    text.push_str(theory);
                }
            }
            started = true;
        }
        let mut services = Vec::new();
        for (symbol, role) in FRAME_SERVICES {
            if native_window::defined(target, bytes, symbol, true)? {
                let address = window_size(target, bytes, symbol, true, WINDOW)?.address;
                services.push(json!({"symbol": symbol, "address": address, "role": role}));
            }
        }
        let callees = routines
            .iter()
            .filter_map(|r| {
                // Only functions of the claim's equations: a body names no
                // other, and the audit holds each to the projection's name.
                let i = r.function.filter(|i| equations.contains(i))?;
                Some(
                    json!({"symbol": r.symbol, "address": r.window.address, "function": i,
                    "arity": program.functions[i].inputs.len(),
                    "inputs": inputs(program, i), "result": result(program, i)}),
                )
            })
            .collect::<Vec<_>>();
        let copies = routines
            .iter()
            .filter(|r| r.symbol.starts_with("__hale_deep_copy."))
            .map(|r| json!({"symbol": r.symbol, "address": r.window.address}))
            .collect::<Vec<_>>();
        let linked_row = json!({"services": services, "routines": callees, "copies": copies});
        let (linked_text, quiet) = linked_lean(&linked_row, arm);
        let def_terms = defs
            .iter()
            .map(|&f| format!("({f},{})", term(body(program, f).unwrap()).unwrap()))
            .collect::<Vec<_>>();
        writeln!(
            text,
            "
/-- What the linked file names for claim {n}'s callers. -/
def frame_{n}_linked : HaleNative.Frame.Linked :=
  {linked_text}

/-- The targets a caller of claim {n} may call: each leaves its frame. -/
def frame_{n}_quiet : List Int := {quiet}

/-- The source functions of claim {n} that are one term each. -/
def frame_{n}_defs : List (Nat × HaleNative.Frame.Val) :=
  {}",
            lean_list(&def_terms),
        )
        .unwrap();
        // Each definition that unfolds is the source function it names.
        for &f in &defs {
            source(text, n, program, f, &format!("frame_{n}_def_{f}"));
        }
        let reader = if arm { "readArm" } else { "readSys" };
        for (i, r, v) in members {
            let data = tables(&file, &r.window, arm)?;
            let code = format!("frame_code_{}", r.window.address);
            if !text.contains(&format!("def {code} ")) {
                writeln!(
                    text,
                    "\n-- `{}`\ndef {code} : HaleProgram.Code :=\n  ⟨{},{},{},{}⟩",
                    r.symbol,
                    r.window.address,
                    r.window.bytes.len(),
                    number(r.window.bytes),
                    lean_list(
                        &data
                            .iter()
                            .map(|(a, d)| format!("({a},{},{})", d.len(), number(d)))
                            .collect::<Vec<_>>()
                    )
                )
                .unwrap();
            }
            let routine = format!("frame_{n}_routine_{}", r.window.address);
            if !text.contains(&format!("def {routine} ")) {
                writeln!(
                    text,
                    "def {routine} : HaleProgram.Routine := HaleProgram.{reader} frame_{n}_quiet {code}"
                )
                .unwrap();
            }
            let name = &program.functions[i].name;
            let theorem = format!("frame_{n}_{i}");
            let member = term(v).unwrap();
            writeln!(
                text,
                "
/-- The source body of `{name}`. -/
def frame_{n}_body_{i} : HaleNative.Frame.Val := {member}"
            )
            .unwrap();
            source(text, n, program, i, &format!("frame_{n}_source_{i}"));
            writeln!(
                text,
                "
/-- The linked `{name}` computes its source body over its callees. -/
theorem {theorem} : HaleNative.Frame.agrees frame_{n}_linked frame_{n}_defs
    ({routine}.read 0 {routine}.start) frame_{n}_body_{i} = true := by
  first
    | decide +kernel
    | fail \"the linked `{name}` does not compute its source body over its callees\""
            )
            .unwrap();
            let mut open = BTreeSet::new();
            remaining(program, &defs, v, &mut open);
            let worker = entered(program, n, i, v, bindings, entries).map(|(w, ns, map)| {
                let callee = format!("frame_{n}_{i}_worker");
                let arity = program.functions[w].inputs.len();
                writeln!(
                    text,
                    "
/-- The linked `{name}` enters `{}` at the address `{ns}` reads, with
    exactly the words of its source call, and no other address is that
    function. -/
theorem {callee} :
    (HaleNative.Frame.evaluate frame_{n}_linked ({routine}.read 0 {routine}.start)
        == some {}) = true ∧
    frame_{n}_linked.routines.lookup ((({ns}.entry.worker : Nat)) : Int) = some ⟨{w}, {arity}⟩ ∧
    (frame_{n}_linked.routines.filter (·.2.fn == {w})).length = 1 := by
  first
    | decide +kernel
    | fail \"the linked `{name}` does not enter its worker with its source words\"",
                    program.functions[w].name,
                    term(v).unwrap(),
                )
                .unwrap();
                json!({"theorem": callee, "function": w,
                    "entry": format!("{ns}.entry"), "map": map})
            });
            rows.push(json!({
                "ordinal": n,
                "function": i,
                "name": name,
                "symbol": r.symbol,
                "theorem": theorem,
                "routine": {"symbol": r.symbol, "address": r.window.address,
                    "offset": r.window.offset,
                    "size": r.window.bytes.len(),
                    "data": data.iter().map(|(a, d)| json!([a, d.len()])).collect::<Vec<_>>()},
                "linked": linked_row,
                "source": format!("frame_{n}_source_{i}"),
                "body": as_data(v),
                "inputs": inputs(program, i),
                "result": result(program, i),
                "defs": defs.iter().map(|&f| json!({"function": f,
                    "body": as_data(body(program, f).unwrap()),
                    "inputs": inputs(program, f),
                    "result": result(program, f),
                    "theorem": format!("frame_{n}_def_{f}")})).collect::<Vec<_>>(),
                "evidence": "instruction-semantics",
                "observation": "the source term the linked caller computes, over its callees, for every value of its arguments",
                "status": "reduced",
                "requires": "the hale arena ABI (the caller's arena first, then the source parameters in order, the result returned), arena services that succeed as contracted",
                "open": open.iter().map(|f| &program.functions[*f].name).collect::<Vec<_>>(),
                "worker": worker,
            }));
        }
    }
    Ok(rows)
}
