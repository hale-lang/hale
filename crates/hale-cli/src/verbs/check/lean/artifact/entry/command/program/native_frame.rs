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
/// only. A call of `f` from its own body that passes the parameter on
/// unchanged says nothing of its value, so it is not counted: a
/// recursive function whose every other call passes one literal may be
/// specialized for it. A call from a `main` that is no source command is
/// not known here; a function specialized for one fails its check in
/// Lean instead.
fn specialized(p: &Program, f: usize) -> bool {
    // Each call's arguments, and whether the call is in `f`'s own body.
    let mut found: Vec<(&[Value], bool)> = Vec::new();
    for g in 0..p.functions.len() {
        let mut here = Vec::new();
        bodies(p, g)
            .into_iter()
            .for_each(|v| sites(v, f, &mut here));
        found.extend(here.into_iter().map(|args| (args, g == f)));
    }
    if let Some(c) = &p.command {
        let mut here = Vec::new();
        for (a, b) in &c.equalities {
            sites(a, f, &mut here);
            sites(b, f, &mut here);
        }
        sites(&c.printed, f, &mut here);
        found.extend(here.into_iter().map(|args| (args, false)));
    }
    (0..p.functions[f].inputs.len()).any(|j| {
        let mut literals = found
            .iter()
            .filter(|(args, own)| !(*own && args.get(j) == Some(&Value::Slot(j))))
            .map(|(args, _)| match args.get(j) {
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
    // Each copier with the family it copies, each linked function with the
    // family it returns, and each copied family's constructors as the
    // source declares them: a copy is the image it copies only of a value of
    // the copier's family.
    let families = list("copy_families")
        .iter()
        .map(|c| format!("({},{})", c["address"], c["family"]))
        .collect::<Vec<_>>();
    let results = list("results")
        .iter()
        .map(|r| format!("({},{})", r["function"], r["family"]))
        .collect::<Vec<_>>();
    let fields = list("fields")
        .iter()
        .map(|f| format!("({},{})", f["family"], fields_lean(&f["fields"])))
        .collect::<Vec<_>>();
    (
        format!(
            "{{order := {order}, services := {}, routines := {}, copies := {}, copyFamilies := {}, results := {}, fields := {}}}",
            lean_list(&services),
            lean_list(&routines),
            lean_list(&copies),
            lean_list(&families),
            lean_list(&results),
            lean_list(&fields)
        ),
        lean_list(&quiet),
    )
}

/// A family's declared fields as Lean: for each tag, each field's family
/// (`some k`) or a word (`none`).
pub(crate) fn fields_lean(v: &serde_json::Value) -> String {
    let tags = v
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .map(|t| {
            let fs = t
                .as_array()
                .cloned()
                .unwrap_or_default()
                .iter()
                .map(|x| match x.as_u64() {
                    Some(k) => format!("some {k}"),
                    None => "none".to_owned(),
                })
                .collect::<Vec<_>>();
            lean_list(&fs)
        })
        .collect::<Vec<_>>();
    lean_list(&tags)
}

/// The copiers among a claim's linked routines.
fn copier_routines(routines: &[Routine<'_>]) -> Vec<serde_json::Value> {
    routines
        .iter()
        .filter(|r| r.symbol.starts_with("__hale_deep_copy."))
        .map(|r| json!({"symbol": r.symbol, "address": r.window.address}))
        .collect()
}

/// Each copier's family with the package's own reading of that copier on
/// every image of the family, when one of the claim's entries has it: the
/// entry's `refinement` for its copier, its prior's `_prior_copy` for the
/// prior's, each the copier of exactly that family's symbol at that
/// address (so a folded address names it for its own family only). What
/// makes a copy the image it copies; a copier with none is listed open.
fn copier_facts(
    n: u32,
    copy_families: &[serde_json::Value],
    entries: &[serde_json::Value],
) -> Vec<serde_json::Value> {
    copy_families
        .iter()
        .map(|c| {
            let (address, symbol) = (&c["address"], &c["symbol"]);
            let fact = entries.iter().find_map(|e| {
                let refinement = e["refinement"].as_str()?;
                let stem = refinement.strip_suffix("_copy")?;
                if !stem.starts_with(&format!("c_{n}_f")) {
                    return None;
                }
                if e["copier"]["address"] == *address && e["copier"]["symbol"] == *symbol {
                    return Some(refinement.to_owned());
                }
                let prior = e.get("prior")?;
                (prior["copier"]["address"] == *address && prior["copier"]["symbol"] == *symbol)
                    .then(|| format!("{stem}_prior_copy"))
            });
            json!({"address": address, "family": c["family"], "fact": fact})
        })
        .collect()
}

/// The copiers claim `n`'s caller rows list: every deep copier among the
/// claim's linked routines, with its family, as `emit` writes them.
pub(in super::super::super) fn claim_copiers(
    proof: &Proof<'_>,
    target: TargetSpec,
    bytes: &[u8],
) -> Result<Vec<serde_json::Value>, String> {
    let arm = target.arch == TargetArch::Aarch64;
    let file = object::File::parse(bytes).map_err(|e| e.to_string())?;
    let main = window_size(target, bytes, "main", true, WINDOW)?;
    let routines = routines(proof, target, bytes, &file, &main, arm)?;
    let copies = copier_routines(&routines);
    Ok(copier_families(proof.program, target, bytes, &copies).0)
}

/// Whether a composed binding of claim `n` may be written, with these
/// entries: only where every copier its member's caller row lists has a
/// checked reading among them, the gate the audit puts on that row.
/// Every listed copier, not only those the member's own code calls: the
/// conservative scope, so that no copier the row names is left open.
pub(in super::super::super) fn composes(
    n: u32,
    copy_families: &[serde_json::Value],
    entries: &[serde_json::Value],
) -> bool {
    copier_facts(n, copy_families, entries)
        .iter()
        .all(|f| !f["fact"].is_null())
}

/// The families a claim's copiers copy, from the program: a copier is the
/// family whose own copier symbol (`__hale_deep_copy.{record}.shared`) is
/// at its address; a folded address serves each family at it, only where
/// their declared constructors are one. With each copied family's
/// constructors, and those of every family their fields hold.
fn copier_families(
    program: &Program,
    target: TargetSpec,
    bytes: &[u8],
    copies: &[serde_json::Value],
) -> (Vec<serde_json::Value>, Vec<serde_json::Value>) {
    let declared = |k: usize| -> Vec<Vec<Option<usize>>> {
        program.families[k]
            .variants
            .iter()
            .map(|(_, fs)| {
                fs.iter()
                    .map(|s| match s {
                        Sort::Data(d) => Some(*d),
                        Sort::Word => None,
                    })
                    .collect()
            })
            .collect()
    };
    let mut out = Vec::new();
    let mut copied = BTreeSet::new();
    for c in copies {
        let address = c["address"].as_u64().unwrap_or_default();
        let mut at = Vec::new();
        for (k, fam) in program.families.iter().enumerate() {
            let symbol = format!("__hale_deep_copy.{}.shared", fam.record);
            let here = native_window::defined(target, bytes, &symbol, false)
                .ok()
                .filter(|d| *d)
                .and_then(|_| window_size(target, bytes, &symbol, false, WINDOW).ok())
                .is_some_and(|w| w.address == address);
            if here {
                at.push((k, symbol));
            }
        }
        if at.windows(2).all(|w| declared(w[0].0) == declared(w[1].0)) {
            for (k, symbol) in at {
                copied.insert(k);
                out.push(json!({"address": address, "family": k, "symbol": symbol}));
            }
        }
    }
    // The constructors of every copied family, and of the families their
    // fields hold, transitively.
    let mut open = copied.into_iter().collect::<Vec<_>>();
    let mut seen = BTreeSet::new();
    let mut fields = Vec::new();
    while let Some(k) = open.pop() {
        if !seen.insert(k) {
            continue;
        }
        let d = declared(k);
        open.extend(d.iter().flatten().flatten().copied());
        fields.push(json!({"family": k, "fields": d}));
    }
    fields.sort_by_key(|f| f["family"].as_u64());
    (out, fields)
}

/// A binding's words, as its audit rebuilds them: the member's forwarded
/// parameters x1..x{forwarded}, with the initial literals spliced in at
/// `initial_offset` (at the end when absent). A call has to pass exactly
/// those, in order.
fn words(b: &serde_json::Value) -> Option<Vec<Value>> {
    let forwarded = b.get("forwarded_words").map_or(Some(0), |x| x.as_u64())? as usize;
    let control = b
        .get("initial_offset")
        .map_or(Some(forwarded as u64), |x| x.as_u64())? as usize;
    let mut words = (1..=forwarded).map(Value::Slot).collect::<Vec<_>>();
    if control > words.len() {
        return None;
    }
    words.splice(control..control, literals(&b["initial_words"])?);
    Some(words)
}

fn literals(v: &serde_json::Value) -> Option<Vec<Value>> {
    v.as_array()?
        .iter()
        .map(|x| x.as_i64().map(Value::Lit))
        .collect()
}

/// `HaleNative.Frame.Val.subst`: a body with a call's arguments put for
/// its parameters.
fn subst(v: &Value, args: &[Value]) -> Option<Value> {
    Some(match v {
        Value::Slot(i) => args.get(*i).cloned().unwrap_or(Value::Slot(*i)),
        Value::Lit(n) => Value::Lit(*n),
        Value::Apply(f, xs) => Value::Apply(*f, substs(xs, args)?),
        Value::Construct(k, t, xs) => Value::Construct(*k, *t, substs(xs, args)?),
        Value::Binary(..) | Value::Branch(..) => return None,
    })
}

fn substs(xs: &[Value], args: &[Value]) -> Option<Vec<Value>> {
    xs.iter().map(|x| subst(x, args)).collect()
}

/// `HaleNative.Frame.Val.unfold`, with the same fuel: every call of a
/// one-term definition replaced by its body, inside out.
fn unfold(p: &Program, defs: &BTreeSet<usize>, fuel: usize, v: &Value) -> Option<Value> {
    if fuel == 0 {
        return Some(v.clone());
    }
    Some(match v {
        Value::Apply(f, xs) => {
            let ys = xs
                .iter()
                .map(|x| unfold(p, defs, fuel - 1, x))
                .collect::<Option<Vec<_>>>()?;
            if defs.contains(f) {
                unfold(p, defs, fuel - 1, &subst(body(p, *f)?, &ys)?)?
            } else {
                Value::Apply(*f, ys)
            }
        }
        Value::Construct(k, t, xs) => Value::Construct(
            *k,
            *t,
            xs.iter()
                .map(|x| unfold(p, defs, fuel - 1, x))
                .collect::<Option<Vec<_>>>()?,
        ),
        _ => v.clone(),
    })
}

/// A Lean constant's name as a manifest gives it: dotted identifiers.
fn constant(v: &serde_json::Value) -> Option<String> {
    let s = v.as_str()?;
    s.split('.')
        .all(|part| {
            part.chars().next().is_some_and(|c| c.is_ascii_alphabetic())
                && part.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
        })
        .then(|| s.to_owned())
}

/// The one call of `blocks`-like frame worker under a reader's input:
/// constructors over words around exactly one application, whose input
/// is the member's own and whose other arguments are words.
fn frame_call(v: &Value, found: &mut Option<(usize, Vec<Value>)>) -> bool {
    match v {
        Value::Lit(_) => true,
        Value::Construct(_, _, xs) => xs.iter().all(|x| frame_call(x, found)),
        Value::Apply(f, xs) => {
            found.is_none()
                && xs.first() == Some(&Value::Slot(0))
                && xs[1..].iter().all(|x| matches!(x, Value::Lit(_)))
                && found.replace((*f, xs[1..].to_vec())).is_none()
        }
        _ => false,
    }
}

/// What a member enters when, once its one-term definitions unfold, it is
/// a reader worker applied to constructors over one call of a frame
/// worker: both are proved by a native `composed-recursive-image`
/// binding of its claim, from their initial words. Only the calls are
/// this file's to decide; what the workers compute is the binding's.
struct Piped {
    reader: usize,
    frame: usize,
    ns: String,
    map: String,
    frame_entry: String,
    term: Value,
}

#[allow(clippy::too_many_arguments)]
fn piped(
    p: &Program,
    n: u32,
    i: usize,
    v: &Value,
    defs: &BTreeSet<usize>,
    bindings: &[serde_json::Value],
    entries: &[serde_json::Value],
) -> Option<Piped> {
    let Shape {
        reader,
        reader_words,
        frame,
        frame_words,
        term,
    } = shape(p, defs, i, v)?;
    let b = bindings.iter().find(|b| {
        b["observation"] == "composed-recursive-image"
            && b["ordinal"] == n
            && b["structural_member"] == i
            && b["structural_worker"] == reader
            && b["prior"]["frame"]["worker"] == frame
    })?;
    if reader_words != words(b)? || frame_words != literals(&b["prior"]["frame"]["initial_words"])?
    {
        return None;
    }
    let frame_entry = constant(&b["prior"]["frame"]["entry"])?;
    let f = b["function"].as_u64()?;
    let map = format!("c_{n}_f{f}_map");
    entries.iter().find(|e| e["invocation"] == map)?;
    let ns = format!("NativeMap{n}_{f}");
    Some(Piped {
        reader,
        frame,
        map: format!("{ns}.{map}"),
        ns,
        frame_entry,
        term,
    })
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
    if args[1..] != words(b)?[..] {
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

/// The members of a claim this file writes caller rows for, each with
/// its linked routine and source body: a function of the claim's
/// equations that the file links, whose body calls only the equations'
/// functions and is a term this file can write, every callee it keeps
/// once the definitions unfold is recursive, and the compiler had no
/// constant to specialize it, or any callee it keeps, for: a callee
/// specialized for a word the member passes takes fewer words than the
/// source call.
fn followed<'p, 'r, 'a>(
    proof: &Proof<'p>,
    routines: &'r [Routine<'a>],
    equations: &BTreeSet<usize>,
    defs: &BTreeSet<usize>,
) -> Vec<(usize, &'r Routine<'a>, &'p Value)> {
    let program = proof.program;
    let cycles = recursive(program);
    proof
        .entries
        .iter()
        .filter(|(_, i, _)| equations.contains(i))
        .filter_map(|(_, i, _)| {
            let r = routines.iter().find(|r| r.function == Some(*i))?;
            Some((*i, r, body(program, *i)?))
        })
        .filter(|(i, _, v)| {
            let mut open = BTreeSet::new();
            remaining(program, defs, v, &mut open);
            within(v, equations)
                && term(v).is_some()
                && open.is_subset(&cycles)
                && !specialized(program, *i)
                && open.iter().all(|g| !specialized(program, *g))
        })
        .collect()
}

/// A member's call of a reader on constructors over one call of a frame
/// worker, once its one-term definitions unfold: the term, the reader and
/// its words, and the frame worker and its words. No binding is needed
/// to see it.
fn shape(p: &Program, defs: &BTreeSet<usize>, i: usize, v: &Value) -> Option<Shape> {
    if p.functions[i].inputs.is_empty() {
        return None;
    }
    let term = unfold(p, defs, 64, v)?;
    let Value::Apply(reader, args) = &term else {
        return None;
    };
    let mut found = None;
    if args.is_empty() || !frame_call(&args[0], &mut found) {
        return None;
    }
    let (frame, frame_words) = found?;
    Some(Shape {
        reader: *reader,
        reader_words: args[1..].to_vec(),
        frame,
        frame_words,
        term: term.clone(),
    })
}

struct Shape {
    reader: usize,
    reader_words: Vec<Value>,
    frame: usize,
    frame_words: Vec<Value>,
    term: Value,
}

/// Whether a member's own code calls a one-term source definition out of
/// line. A composed row's theorem is about the member's own code: it must
/// build the header and call the frame worker itself, since nothing here
/// proves what a definition's routine computes.
fn calls_out_of_line(
    r: &Routine<'_>,
    routines: &[Routine<'_>],
    defs: &BTreeSet<usize>,
    arm: bool,
) -> bool {
    let called = targets(&r.window, arm);
    routines.iter().any(|g| {
        g.function.is_some_and(|f| defs.contains(&f)) && called.contains(&g.window.address)
    })
}

/// What a member that this file writes a caller row for passes, when it
/// reads what it builds over one call of a frame worker: the reader and
/// its words, the frame worker and its words, every word a literal.
#[derive(Debug, PartialEq, Eq)]
pub(in super::super::super) struct Piping {
    pub reader: usize,
    pub reader_words: Vec<i64>,
    pub frame: usize,
    pub frame_words: Vec<i64>,
}

/// The members, by claim ordinal and function, whose caller rows
/// `emit` writes with a composed worker theorem once a
/// `composed-recursive-image` binding names these workers and words. A
/// composed binding links its claim only through that row: a member not
/// in this map leaves its claim model-only.
pub(in super::super::super) fn pipings(
    checks: &hale_types::proof::Evaluation<'_, '_>,
    table: &ClaimIrTable,
    theorems: &[Theorem],
    target: TargetSpec,
    bytes: &[u8],
) -> Result<BTreeMap<(u32, usize), Piping>, String> {
    let mut out = BTreeMap::new();
    if target.arch == TargetArch::Wasm32 {
        return Ok(out);
    }
    let arm = target.arch == TargetArch::Aarch64;
    let file = object::File::parse(bytes).map_err(|e| e.to_string())?;
    let main = window_size(target, bytes, "main", true, WINDOW)?;
    let literal = |xs: &[Value]| {
        xs.iter()
            .map(|x| match x {
                Value::Lit(n) => Some(*n),
                _ => None,
            })
            .collect::<Option<Vec<_>>>()
    };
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
        let equations = proof.order.iter().copied().collect::<BTreeSet<_>>();
        let defs = unfolding(program, &equations);
        for (i, r, v) in followed(proof, &routines, &equations, &defs) {
            if calls_out_of_line(r, &routines, &defs, arm) {
                continue;
            }
            let Some(s) = shape(program, &defs, i, v) else {
                continue;
            };
            let (Some(reader_words), Some(frame_words)) =
                (literal(&s.reader_words), literal(&s.frame_words))
            else {
                continue;
            };
            out.insert(
                (n, i),
                Piping {
                    reader: s.reader,
                    reader_words,
                    frame: s.frame,
                    frame_words,
                },
            );
        }
    }
    Ok(out)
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
        // The functions the claim's equations define.
        let equations = proof.order.iter().copied().collect::<BTreeSet<_>>();
        let defs = unfolding(program, &equations);
        let members = followed(proof, &routines, &equations, &defs);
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
        let copies = copier_routines(&routines);
        let (copy_families, fields) = copier_families(program, target, bytes, &copies);
        let results = callees
            .iter()
            .filter_map(|c| {
                let f = c["function"].as_u64()? as usize;
                let Sort::Data(k) = program.functions.get(f)?.result else {
                    return None;
                };
                Some(json!({"function": f, "family": k}))
            })
            .collect::<Vec<_>>();
        let copier_facts = copier_facts(n, &copy_families, entries);
        let linked_row = json!({"services": services, "routines": callees, "copies": copies,
            "copy_families": copy_families, "results": results, "fields": fields});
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
            // The member's parameters as its source sorts declare them: each
            // data one with its family (what a copy of one is the image of),
            // each scalar one a word, and no other index a value.
            let mut params = Vec::new();
            let mut words = Vec::new();
            for (j, s) in program.functions[i].inputs.iter().enumerate() {
                match s {
                    Sort::Data(k) => params.push(format!("({j},{k})")),
                    Sort::Word => words.push(j.to_string()),
                }
            }
            writeln!(
                text,
                "\n/-- The linked names `{name}` reads, its parameters as it declares them: each data\n    parameter of its family, each other one a word, and no other. -/\ndef frame_{n}_{i}_linked : HaleNative.Frame.Linked := {{frame_{n}_linked with params := {}, words := {}}}",
                lean_list(&params),
                lean_list(&words)
            )
            .unwrap();
            let lk = format!("frame_{n}_{i}_linked");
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
theorem {theorem} : HaleNative.Frame.agrees {lk} frame_{n}_defs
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
    (HaleNative.Frame.evaluate {lk} ({routine}.read 0 {routine}.start)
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
            let worker = worker.or_else(|| {
                if calls_out_of_line(r, &routines, &defs, arm) {
                    return None;
                }
                let c = piped(program, n, i, v, &defs, bindings, entries)?;
                let callee = format!("frame_{n}_{i}_worker");
                let (r, f) = (c.reader, c.frame);
                let (ns, fe) = (&c.ns, &c.frame_entry);
                writeln!(
                    text,
                    "
/-- The linked `{name}` enters `{}` on what it builds over one call of
    `{}`, at the addresses `{ns}` reads, with exactly the words of its
    source calls, and no other address is either function. -/
theorem {callee} :
    (HaleNative.Frame.evaluate {lk} ({routine}.read 0 {routine}.start)
        == some {}) = true ∧
    frame_{n}_linked.routines.lookup ((({ns}.entry.worker : Nat)) : Int) = some ⟨{r}, {}⟩ ∧
    (frame_{n}_linked.routines.filter (·.2.fn == {r})).length = 1 ∧
    frame_{n}_linked.routines.lookup ((({fe}.worker : Nat)) : Int) = some ⟨{f}, {}⟩ ∧
    (frame_{n}_linked.routines.filter (·.2.fn == {f})).length = 1 := by
  first
    | decide +kernel
    | fail \"the linked `{name}` does not enter its workers with its source words\"",
                    program.functions[r].name,
                    program.functions[f].name,
                    term(&c.term)?,
                    program.functions[r].inputs.len(),
                    program.functions[f].inputs.len(),
                )
                .unwrap();
                Some(json!({"theorem": callee, "function": r,
                    "entry": format!("{ns}.entry"), "map": c.map,
                    "frame": {"function": f, "entry": fe},
                    "term": as_data(&c.term)}))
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
                "copier_facts": copier_facts,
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
    // A composed binding links its claim only through its member's caller
    // row with a composed worker theorem: one without it is an error, not
    // a linked claim.
    for b in bindings
        .iter()
        .filter(|b| b["observation"] == "composed-recursive-image")
    {
        if !rows.iter().any(|r| {
            r["ordinal"] == b["ordinal"]
                && r["function"] == b["structural_member"]
                && r["worker"].get("frame").is_some()
        }) {
            return Err(format!(
                "native composed binding for claim {} has no caller worker",
                b["ordinal"]
            ));
        }
    }
    Ok(rows)
}

#[cfg(test)]
mod copier_facts_tests {
    use super::*;

    fn family(address: u64, family: u64, symbol: &str) -> serde_json::Value {
        json!({"address": address, "family": family, "symbol": symbol})
    }

    /// An entry of claim 0 reading `Output`'s copier, its prior `Octets`'.
    fn entries() -> Vec<serde_json::Value> {
        vec![json!({"refinement": "c_0_f9_copy",
            "copier": {"address": 100, "symbol": "__hale_deep_copy.Output.shared"},
            "prior": {"copier": {"address": 200, "symbol": "__hale_deep_copy.Octets.shared"}}})]
    }

    #[test]
    fn each_copier_reads_by_its_own_entry_or_prior() {
        let facts = copier_facts(
            0,
            &[
                family(100, 1, "__hale_deep_copy.Output.shared"),
                family(200, 0, "__hale_deep_copy.Octets.shared"),
            ],
            &entries(),
        );
        assert_eq!(facts[0]["fact"], "c_0_f9_copy");
        assert_eq!(facts[1]["fact"], "c_0_f9_prior_copy");
    }

    /// The emission decision for a composed binding, on the entry shape
    /// `native_spine` writes for one (its own copier and its prior's): it
    /// binds with both read, and the claim stays model-only when either
    /// reading is missing or the row lists a copier no entry reads.
    #[test]
    fn a_composition_binds_only_with_every_listed_copier_read() {
        let listed = [
            family(100, 1, "__hale_deep_copy.Output.shared"),
            family(200, 0, "__hale_deep_copy.Octets.shared"),
        ];
        assert!(composes(0, &listed, &entries()));
        // The prior's copier unread: the entry without its prior.
        let mut own_only = entries();
        own_only[0].as_object_mut().unwrap().remove("prior");
        assert!(!composes(0, &listed, &own_only));
        // An input family's copier the row lists, read by no entry.
        let mut more = listed.to_vec();
        more.push(family(300, 2, "__hale_deep_copy.Input.shared"));
        assert!(!composes(0, &more, &entries()));
        // Read only by another claim's entry.
        assert!(!composes(1, &listed, &entries()));
        // No entry at all.
        assert!(!composes(0, &listed, &[]));
    }

    #[test]
    fn a_folded_sibling_another_claim_or_another_address_stays_open() {
        let facts = copier_facts(
            0,
            &[
                // Folded at the read copier's address, under its own symbol.
                family(100, 2, "__hale_deep_copy.Sibling.shared"),
                // The read symbol, at another address.
                family(300, 1, "__hale_deep_copy.Output.shared"),
            ],
            &entries(),
        );
        assert!(facts.iter().all(|f| f["fact"].is_null()), "{facts:?}");
        // Another claim's entry reads nothing for claim 1.
        let facts = copier_facts(
            1,
            &[family(100, 1, "__hale_deep_copy.Output.shared")],
            &entries(),
        );
        assert!(facts[0]["fact"].is_null());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hale_model::proof::structural::{Function, Op, Sort};

    fn function(name: &str, inputs: Vec<Sort>, body: Value) -> Function {
        Function {
            name: name.to_owned(),
            inputs,
            result: Sort::Data(0),
            equations: Ok(Equations::Return(body)),
        }
    }

    /// `walk(xs, f, k)` passes `f` on unchanged and `k` changed; a member
    /// calls it with `f` given as `first`.
    fn program(first: Value, swapped: bool) -> Program {
        let (f, k) = if swapped {
            (Value::Slot(2), Value::Slot(1))
        } else {
            (
                Value::Slot(1),
                Value::Binary(Op::Add, Box::new(Value::Slot(2)), Box::new(Value::Lit(1))),
            )
        };
        let walk = function(
            "walk",
            vec![Sort::Data(0), Sort::Word, Sort::Word],
            Value::Apply(0, vec![Value::Slot(0), f, k]),
        );
        let member = function(
            "member",
            vec![Sort::Data(0), Sort::Word],
            Value::Apply(0, vec![Value::Slot(0), first, Value::Lit(0)]),
        );
        Program {
            functions: vec![walk, member],
            ..Default::default()
        }
    }

    /// A recursive function whose own calls pass a parameter on unchanged
    /// may be specialized for the one literal every other call passes.
    #[test]
    fn a_parameter_passed_on_unchanged_counts_only_its_other_calls() {
        assert!(specialized(&program(Value::Lit(5), false), 0));
        // The member passes its own parameter: nothing to specialize for.
        assert!(!specialized(&program(Value::Slot(1), false), 0));
        // A self-call that moves a parameter to another position is a
        // call like any other.
        assert!(!specialized(&program(Value::Lit(5), true), 0));
    }
}
