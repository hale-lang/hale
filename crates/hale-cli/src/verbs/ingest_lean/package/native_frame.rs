//! Check the straight-line native callers of recursive claims
//! (`HaleNative.Frame`). Each row's theorems are held to the imported
//! declarations. Its source body is rendered here again, from the row's
//! data, both as a `Frame.Val` and as a term of the claim's equations,
//! and Lean confirms that the package's body is that term and that the
//! source function is it. With the linked file, the code, the read-only
//! data and every address the evaluation was given are found again in
//! the file.
use super::{native_window, BTreeMap, Decl, Value};
use crate::verbs::lean_evidence::lean_list;
use std::fmt::Write;

const OBSERVATION: &str =
    "the source term the linked caller computes, over its callees, for every value of its arguments";
const REQUIRES: &str = "the hale arena ABI (the caller's arena first, then the source parameters in order, the result returned), arena services that succeed as contracted";
/// The most code a caller may have.
const CODE: u64 = 16 * 1024;
const ROLES: [(&str, &str); 4] = [
    ("lotus_arena_create_subregion", "create"),
    ("lotus_set_caller_arena", "caller"),
    ("lotus_arena_destroy", "release"),
    ("lotus_arena_alloc", "alloc"),
];

fn field<'a>(v: &'a Value, k: &str) -> Result<&'a Value, String> {
    v.get(k).ok_or_else(|| format!("missing caller {k}"))
}

fn nat(v: &Value, k: &str) -> Result<u64, String> {
    field(v, k)?
        .as_u64()
        .ok_or_else(|| format!("invalid caller {k}"))
}

/// A row's term as a `Frame.Val`, and as a term of the equations.
fn render(v: &Value) -> Result<(String, String), String> {
    let many = |xs: &Value| -> Result<(Vec<String>, String), String> {
        let mut vals = Vec::new();
        let mut args = String::new();
        for x in xs.as_array().ok_or("invalid caller term")? {
            let (a, b) = render(x)?;
            vals.push(a);
            write!(args, " {b}").unwrap();
        }
        Ok((vals, args))
    };
    if let Some(i) = v.get("param").and_then(Value::as_u64) {
        return Ok((format!("(.param {i})"), format!("x{i}")));
    }
    if let Some(n) = v.get("word").and_then(Value::as_u64) {
        return Ok((format!("(.word {n})"), format!("({n}#64)")));
    }
    if let Some([f, xs]) = v.get("app").and_then(Value::as_array).map(Vec::as_slice) {
        let f = f.as_u64().ok_or("invalid caller term")?;
        let (vals, args) = many(xs)?;
        return Ok((
            format!("(.app {f} {})", lean_list(&vals)),
            format!("(f{f}{args})"),
        ));
    }
    if let Some([k, t, xs]) = v.get("ctor").and_then(Value::as_array).map(Vec::as_slice) {
        let (k, t) = (
            k.as_u64().ok_or("invalid caller term")?,
            t.as_u64().ok_or("invalid caller term")?,
        );
        let (vals, args) = many(xs)?;
        return Ok((
            format!("(.ctor {k} {t} {})", lean_list(&vals)),
            format!("(D{k}.c{t}{args})"),
        ));
    }
    Err("invalid caller term".into())
}

/// One of the equations' own types, as a row writes it.
fn sort(t: &Value) -> Result<&str, String> {
    let t = t.as_str().ok_or("invalid caller type")?;
    if t != "BitVec 64" && !(t.starts_with('D') && t[1..].parse::<u64>().is_ok()) {
        return Err("invalid caller type".into());
    }
    Ok(t)
}

/// Binders over typed parameters, and their names as arguments.
fn params(inputs: &Value) -> Result<(String, String), String> {
    let mut binders = String::new();
    let mut args = String::new();
    for (i, t) in inputs
        .as_array()
        .ok_or("invalid caller inputs")?
        .iter()
        .enumerate()
    {
        write!(binders, " (x{i} : {})", sort(t)?).unwrap();
        write!(args, " x{i}").unwrap();
    }
    Ok((binders, args))
}

/// That `f` is `body` in the claim's equations, applied to every one of
/// its parameters: the application is ascribed the function's result
/// type, which is no function type, so a shorter list does not elaborate,
/// and the imported theorem's statement is compared without unfolding.
#[allow(clippy::too_many_arguments)]
fn source(
    out: &mut String,
    n: u64,
    f: u64,
    inputs: &Value,
    result: &Value,
    body: &str,
    theorem: &str,
    role: &str,
) -> Result<(), String> {
    let (binders, args) = params(inputs)?;
    let forall = if binders.is_empty() {
        String::new()
    } else {
        format!(" ∀{binders},")
    };
    let res = sort(result)?;
    writeln!(
        out,
        "open HaleIR.Equations{n} in
example :{forall} (f{f}{args} : {res}) = f{f}{args} := by intros; rfl
open HaleIR.Equations{n} in
private def _expected_{theorem} : Prop :={forall} f{f}{args} = {body}
run_cmd Lean.Elab.Command.liftTermElabM do
  sameCallerTheorem ``{theorem} ``_expected_{theorem} \"{role}\""
    )
    .unwrap();
    Ok(())
}

/// That a linked routine's function takes exactly `arity` words after the
/// arena: applied to that many, it is a value of its result type.
fn arity(out: &mut String, n: u64, r: &Value) -> Result<(), String> {
    let f = nat(r, "function")?;
    let inputs = field(r, "inputs")?;
    if inputs.as_array().map(Vec::len) != Some(nat(r, "arity")? as usize) {
        return Err("native caller routine arity mismatch".into());
    }
    let (binders, args) = params(inputs)?;
    let forall = if binders.is_empty() {
        String::new()
    } else {
        format!(" ∀{binders},")
    };
    writeln!(
        out,
        "open HaleIR.Equations{n} in\nexample :{forall} (f{f}{args} : {}) = f{f}{args} := by intros; rfl",
        sort(field(r, "result")?)?
    )
    .unwrap();
    Ok(())
}

/// The `Frame.Linked` and quiet targets of a row's linked names.
fn linked(row: &Value, arm: bool) -> Result<(String, String), String> {
    let list = |k: &str| {
        row[k]
            .as_array()
            .cloned()
            .ok_or(format!("missing caller {k}"))
    };
    let order = if arm {
        "[0,1,2,3,4,5,6,7,500,501,502,503,504,505,506,507]"
    } else {
        "[7,6,2,1,8,9,500,501,502,503,504,505,506,507]"
    };
    let mut services = Vec::new();
    for s in list("services")? {
        let role = s["role"].as_str().ok_or("invalid caller service")?;
        if !ROLES
            .iter()
            .any(|(sym, r)| *r == role && s["symbol"] == *sym)
        {
            return Err("invalid caller service".into());
        }
        services.push(format!("({},.{role})", nat(&s, "address")?));
    }
    let mut routines = Vec::new();
    for r in list("routines")? {
        routines.push(format!(
            "({},⟨{},{}⟩)",
            nat(&r, "address")?,
            nat(&r, "function")?,
            nat(&r, "arity")?
        ));
    }
    let mut copies = Vec::new();
    for c in list("copies")? {
        if !c["symbol"]
            .as_str()
            .is_some_and(|s| s.starts_with("__hale_deep_copy."))
        {
            return Err("invalid caller copier".into());
        }
        copies.push(nat(&c, "address")?.to_string());
    }
    let mut quiet = Vec::new();
    let mut seen = std::collections::BTreeSet::new();
    for k in ["services", "routines", "copies"] {
        for x in list(k)? {
            let a = nat(&x, "address")?;
            // Each linked name is its own target: no two share an address.
            if !seen.insert(a) {
                return Err("native caller linked addresses collide".into());
            }
            quiet.push(a.to_string());
        }
    }
    // Each copier's families (each a listed copier, a folded address's
    // families of one declared layout), each linked function's result
    // family, and each copied family's declared fields; the fields are held
    // to the claim's equations by `checkFamilyFields`.
    let mut families = Vec::new();
    let mut declared: BTreeMap<u64, Value> = BTreeMap::new();
    for f in row["fields"].as_array().cloned().unwrap_or_default() {
        declared.insert(nat(&f, "family")?, field(&f, "fields")?.clone());
    }
    let mut folded: BTreeMap<u64, Vec<u64>> = BTreeMap::new();
    for c in row["copy_families"].as_array().cloned().unwrap_or_default() {
        let (address, k) = (nat(&c, "address")?, nat(&c, "family")?);
        if !copies.contains(&address.to_string())
            || !c["symbol"]
                .as_str()
                .is_some_and(|s| s.starts_with("__hale_deep_copy.") && s.ends_with(".shared"))
            || !declared.contains_key(&k)
        {
            return Err("invalid caller copier family".into());
        }
        folded.entry(address).or_default().push(k);
        families.push(format!("({address},{k})"));
    }
    if folded
        .values()
        .any(|ks| ks.windows(2).any(|w| declared[&w[0]] != declared[&w[1]]))
    {
        return Err("a folded copier serves families of different layouts".into());
    }
    // The family each linked routine returns is the result sort its row
    // gives it, which `arity` holds to the claim's equations: exactly those
    // with a data result, in the routines' order, and no other.
    let expected = list("routines")?
        .iter()
        .filter_map(|r| {
            let f = r["function"].as_u64()?;
            let k = r["result"]
                .as_str()?
                .strip_prefix('D')?
                .parse::<u64>()
                .ok()?;
            Some((f, k))
        })
        .collect::<Vec<_>>();
    let mut stated = Vec::new();
    let mut results = Vec::new();
    for x in row["results"].as_array().cloned().unwrap_or_default() {
        let (f, k) = (nat(&x, "function")?, nat(&x, "family")?);
        stated.push((f, k));
        results.push(format!("({f},{k})"));
    }
    if stated != expected {
        return Err("native caller result families do not match its routines' sorts".into());
    }
    let fields = declared
        .iter()
        .map(|(k, f)| format!("({k},{})", fields_lean(f)))
        .collect::<Vec<_>>();
    Ok((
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
    ))
}

/// A family's declared fields as Lean: for each tag, each field's family
/// (`some k`) or a word (`none`).
fn fields_lean(v: &Value) -> String {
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

fn arm(m: &Value) -> Result<bool, String> {
    let t = m["artifact"]["target"]
        .as_str()
        .ok_or("missing artifact target")?;
    match hale_types::target::TargetSpec::parse(t).map(|s| s.arch) {
        Ok(hale_types::target::TargetArch::Aarch64) => Ok(true),
        Ok(hale_types::target::TargetArch::X86_64) => Ok(false),
        _ => Err("a native caller on a non-native target".into()),
    }
}

/// The functions a body still applies once the definitions unfold, from
/// the row's own (checked) body and definitions.
fn open_set(
    v: &Value,
    defs: &BTreeMap<u64, Value>,
    depth: usize,
    out: &mut std::collections::BTreeSet<u64>,
) -> Result<(), String> {
    if depth > 64 {
        return Err("caller definitions too deep".into());
    }
    if let Some([f, xs]) = v.get("app").and_then(Value::as_array).map(Vec::as_slice) {
        let f = f.as_u64().ok_or("invalid caller term")?;
        for x in xs.as_array().ok_or("invalid caller term")? {
            open_set(x, defs, depth + 1, out)?;
        }
        match defs.get(&f) {
            Some(body) => open_set(body, defs, depth + 1, out)?,
            None => {
                out.insert(f);
            }
        }
    } else if let Some([_, _, xs]) = v.get("ctor").and_then(Value::as_array).map(Vec::as_slice) {
        for x in xs.as_array().ok_or("invalid caller term")? {
            open_set(x, defs, depth + 1, out)?;
        }
    }
    Ok(())
}

/// A caller that enters a worker proved by a native
/// `initialized-recursive-image` binding: the binding is in the package
/// for this member and worker, the call passes exactly the binding's
/// words (rebuilt as its audit does), and the decided theorem says so of
/// the linked caller and the binding's own entry address.
#[allow(clippy::too_many_arguments)]
/// The linked table a member's theorems read: the claim's, with the
/// member's parameters as its row's sorts declare them (which its source
/// theorem holds to the claim's equations): each data parameter with its
/// family, each scalar one a word, every position 0..arity in exactly one
/// list and no other. Any other sort is refused.
fn member_linked(n: u64, i: u64, row: &Value) -> Result<(String, String), String> {
    let mut params = Vec::new();
    let mut words = Vec::new();
    for (j, x) in field(row, "inputs")?
        .as_array()
        .ok_or("invalid caller inputs")?
        .iter()
        .enumerate()
    {
        match x.as_str() {
            Some("BitVec 64") => words.push(j.to_string()),
            Some(s) => {
                let k = s
                    .strip_prefix('D')
                    .and_then(|k| k.parse::<u64>().ok())
                    .ok_or("invalid caller parameter sort")?;
                params.push(format!("({j},{k})"));
            }
            None => return Err("invalid caller parameter sort".into()),
        }
    }
    Ok((
        format!("frame_{n}_{i}_linked"),
        format!(
            "private def _expected_frame_{n}_{i}_linked : HaleNative.Frame.Linked := {{frame_{n}_linked with params := {}, words := {}}}
run_cmd Lean.Elab.Command.liftTermElabM do
  sameCallerDefinition ``frame_{n}_{i}_linked ``_expected_frame_{n}_{i}_linked \"native caller parameter sorts\"",
            lean_list(&params),
            lean_list(&words)
        ),
    ))
}

fn worker(
    out: &mut String,
    m: &Value,
    ds: &BTreeMap<String, Decl>,
    row: &Value,
    defs: &BTreeMap<u64, Value>,
    n: u64,
    i: u64,
    routine: &str,
) -> Result<(), String> {
    let w = &row["worker"];
    let theorem = format!("frame_{n}_{i}_worker");
    let (lk, _) = member_linked(n, i, row)?;
    if w.get("frame").is_some() {
        return piped(out, m, ds, row, defs, n, i, routine);
    }
    let wf = nat(w, "function")?;
    let b = m["artifact"]["bindings"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|b| {
            b["observation"] == "initialized-recursive-image"
                && b["ordinal"] == n
                && b["structural_member"] == i
                && b["structural_worker"] == wf
        })
        .ok_or_else(|| format!("native caller {theorem} enters no bound worker"))?;
    let f = nat(b, "function")?;
    let ns = format!("NativeMap{n}_{f}");
    let entry = format!("{ns}.entry");
    let mut expected = vec![serde_json::json!({"param": 0})];
    expected.extend(words(b, &theorem)?);
    let body = field(row, "body")?;
    if w["theorem"] != theorem
        || w["entry"] != entry
        || w["map"] != format!("{ns}.c_{n}_f{f}_map")
        || *body != serde_json::json!({"app": [wf, expected]})
    {
        return Err(format!("native caller worker mismatch for {theorem}"));
    }
    let d = ds
        .get(&theorem)
        .filter(|d| d.module == "Artifact" && d.body_present == Some(true) && d.theorem())
        .ok_or_else(|| format!("missing caller declaration `{theorem}`"))?;
    if ![
        "HaleNative.Frame.evaluate",
        &format!("frame_{n}_linked"),
        routine,
        entry.as_str(),
    ]
    .iter()
    .all(|x| d.type_uses.contains(*x))
    {
        return Err(format!("native caller worker mismatch for {theorem}"));
    }
    let arity = row["linked"]["routines"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|r| r["function"] == wf)
        .and_then(|r| r["arity"].as_u64())
        .ok_or_else(|| format!("native caller {theorem} does not link its worker"))?;
    let (val, _) = render(body)?;
    writeln!(
        out,
        "private def _expected_{theorem} : Prop :=
  (HaleNative.Frame.evaluate {lk} ({routine}.read 0 {routine}.start)
      == some {val}) = true ∧
  frame_{n}_linked.routines.lookup ((({entry}.worker : Nat)) : Int) = some ⟨{wf}, {arity}⟩ ∧
  (frame_{n}_linked.routines.filter (·.2.fn == {wf})).length = 1
run_cmd Lean.Elab.Command.liftTermElabM do
  sameCallerTheorem ``{theorem} ``_expected_{theorem} \"native caller worker\""
    )
    .unwrap();
    Ok(())
}

/// A binding's words, as its own audit rebuilds them: x1..x{forwarded}
/// with the initial literals at `initial_offset` (at the end when absent).
fn words(b: &Value, theorem: &str) -> Result<Vec<Value>, String> {
    let forwarded = b
        .get("forwarded_words")
        .map_or(Ok(0), |x| x.as_u64().ok_or("invalid forwarded words"))?;
    let control = b.get("initial_offset").map_or(Ok(forwarded), |x| {
        x.as_u64().ok_or("invalid initial offset")
    })?;
    let mut words: Vec<Value> = (1..=forwarded)
        .map(|j| serde_json::json!({"param": j}))
        .collect();
    if control as usize > words.len() {
        return Err(format!("invalid initial offset for {theorem}"));
    }
    words.splice(
        control as usize..control as usize,
        literals(&b["initial_words"])?,
    );
    Ok(words)
}

fn literals(v: &Value) -> Result<Vec<Value>, String> {
    v.as_array()
        .ok_or("missing initial words")?
        .iter()
        .map(|x| {
            x.as_i64()
                .map(|v| serde_json::json!({"word": v as u64}))
                .ok_or_else(|| "invalid initial word".to_owned())
        })
        .collect()
}

/// `HaleNative.Frame.Val.subst` over a row's terms.
fn subst(v: &Value, args: &[Value]) -> Result<Value, String> {
    if let Some(i) = v.get("param").and_then(Value::as_u64) {
        return Ok(args.get(i as usize).cloned().unwrap_or_else(|| v.clone()));
    }
    if let Some([f, xs]) = v.get("app").and_then(Value::as_array).map(Vec::as_slice) {
        let xs = xs.as_array().ok_or("invalid caller term")?;
        let ys = xs
            .iter()
            .map(|x| subst(x, args))
            .collect::<Result<Vec<_>, _>>()?;
        return Ok(serde_json::json!({"app": [f, ys]}));
    }
    if let Some([k, t, xs]) = v.get("ctor").and_then(Value::as_array).map(Vec::as_slice) {
        let xs = xs.as_array().ok_or("invalid caller term")?;
        let ys = xs
            .iter()
            .map(|x| subst(x, args))
            .collect::<Result<Vec<_>, _>>()?;
        return Ok(serde_json::json!({"ctor": [k, t, ys]}));
    }
    if v.get("word").is_some() {
        return Ok(v.clone());
    }
    Err("invalid caller term".into())
}

/// `HaleNative.Frame.Val.unfold`, with the same fuel, over the row's own
/// (checked) body and definitions.
fn unfold(v: &Value, defs: &BTreeMap<u64, Value>, fuel: usize) -> Result<Value, String> {
    if fuel == 0 {
        return Ok(v.clone());
    }
    if let Some([f, xs]) = v.get("app").and_then(Value::as_array).map(Vec::as_slice) {
        let ys = xs
            .as_array()
            .ok_or("invalid caller term")?
            .iter()
            .map(|x| unfold(x, defs, fuel - 1))
            .collect::<Result<Vec<_>, _>>()?;
        let g = f.as_u64().ok_or("invalid caller term")?;
        return match defs.get(&g) {
            Some(body) => unfold(&subst(body, &ys)?, defs, fuel - 1),
            None => Ok(serde_json::json!({"app": [f, ys]})),
        };
    }
    if let Some([k, t, xs]) = v.get("ctor").and_then(Value::as_array).map(Vec::as_slice) {
        let ys = xs
            .as_array()
            .ok_or("invalid caller term")?
            .iter()
            .map(|x| unfold(x, defs, fuel - 1))
            .collect::<Result<Vec<_>, _>>()?;
        return Ok(serde_json::json!({"ctor": [k, t, ys]}));
    }
    Ok(v.clone())
}

/// The one frame call under a reader's input: constructors over words
/// around exactly one application, of the member's own input and words.
fn frame_call<'a>(v: &'a Value, found: &mut Option<&'a Value>) -> bool {
    if v.get("word").is_some() {
        return true;
    }
    if let Some([_, _, xs]) = v.get("ctor").and_then(Value::as_array).map(Vec::as_slice) {
        return xs
            .as_array()
            .is_some_and(|xs| xs.iter().all(|x| frame_call(x, found)));
    }
    if v.get("app").is_some() && found.is_none() {
        *found = Some(v);
        return true;
    }
    false
}

/// A Lean constant a manifest names: dotted identifiers only.
fn constant(v: &Value) -> Option<&str> {
    let s = v.as_str()?;
    s.split('.')
        .all(|part| {
            part.chars().next().is_some_and(|c| c.is_ascii_alphabetic())
                && part.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
        })
        .then_some(s)
}

/// A caller that enters a reader worker on what it builds over one call
/// of a frame worker, both proved by a native `composed-recursive-image`
/// binding: the binding is in the package for this member, reader and
/// frame; once the row's checked definitions unfold, its checked body is
/// the reader applied to constructors over the frame call, each with
/// exactly the binding's words; and the decided theorem says so of the
/// linked caller and the binding's own two entry addresses. The theorem
/// is restated with the linked caller's evaluated term equal to that
/// term as it stands, with no definition unfolded on the linked side: the
/// caller's own code builds the header and calls the frame worker, never
/// a definition's routine, whose code no theorem here reads.
#[allow(clippy::too_many_arguments)]
fn piped(
    out: &mut String,
    m: &Value,
    ds: &BTreeMap<String, Decl>,
    row: &Value,
    defs: &BTreeMap<u64, Value>,
    n: u64,
    i: u64,
    routine: &str,
) -> Result<(), String> {
    let w = &row["worker"];
    let theorem = format!("frame_{n}_{i}_worker");
    let (lk, _) = member_linked(n, i, row)?;
    let mismatch = || format!("native caller worker mismatch for {theorem}");
    let (wf, ff) = (nat(w, "function")?, nat(field(w, "frame")?, "function")?);
    let b = m["artifact"]["bindings"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|b| {
            b["observation"] == "composed-recursive-image"
                && b["ordinal"] == n
                && b["structural_member"] == i
                && b["structural_worker"] == wf
                && b["prior"]["frame"]["worker"] == ff
        })
        .ok_or_else(|| format!("native caller {theorem} enters no bound worker"))?;
    let f = nat(b, "function")?;
    let ns = format!("NativeMap{n}_{f}");
    let entry = format!("{ns}.entry");
    let frame_entry = constant(&b["prior"]["frame"]["entry"])
        .ok_or_else(|| format!("invalid native frame entry for {theorem}"))?;
    // What the checked body is once its checked definitions unfold, and
    // what the binding says it must be: its reader with its words, on
    // constructors over its frame worker with the frame's words.
    let term = unfold(field(row, "body")?, defs, 64)?;
    let Some([reader, args]) = term.get("app").and_then(Value::as_array).map(Vec::as_slice) else {
        return Err(mismatch());
    };
    let args = args.as_array().ok_or("invalid caller term")?;
    let mut call = None;
    if *reader != wf || args.is_empty() || !frame_call(&args[0], &mut call) {
        return Err(mismatch());
    }
    let mut frame = vec![serde_json::json!({"param": 0})];
    frame.extend(literals(&b["prior"]["frame"]["initial_words"])?);
    if call != Some(&serde_json::json!({"app": [ff, frame]}))
        || args[1..] != words(b, &theorem)?[..]
        || w["theorem"] != theorem
        || w["entry"] != entry
        || w["map"] != format!("{ns}.c_{n}_f{f}_map")
        || w["frame"]["entry"] != frame_entry
        || w["term"] != term
    {
        return Err(mismatch());
    }
    let d = ds
        .get(&theorem)
        .filter(|d| d.module == "Artifact" && d.body_present == Some(true) && d.theorem())
        .ok_or_else(|| format!("missing caller declaration `{theorem}`"))?;
    if ![
        "HaleNative.Frame.evaluate",
        &format!("frame_{n}_linked"),
        routine,
        entry.as_str(),
        frame_entry,
    ]
    .iter()
    .all(|x| d.type_uses.contains(*x))
    {
        return Err(mismatch());
    }
    let arity = |g: u64| {
        row["linked"]["routines"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|r| r["function"] == g)
            .and_then(|r| r["arity"].as_u64())
            .ok_or_else(|| format!("native caller {theorem} does not link its workers"))
    };
    let (ra, fa) = (arity(wf)?, arity(ff)?);
    let (val, _) = render(&term)?;
    writeln!(
        out,
        "private def _expected_{theorem} : Prop :=
  (HaleNative.Frame.evaluate {lk} ({routine}.read 0 {routine}.start)
      == some {val}) = true ∧
  frame_{n}_linked.routines.lookup ((({entry}.worker : Nat)) : Int) = some ⟨{wf}, {ra}⟩ ∧
  (frame_{n}_linked.routines.filter (·.2.fn == {wf})).length = 1 ∧
  frame_{n}_linked.routines.lookup ((({frame_entry}.worker : Nat)) : Int) = some ⟨{ff}, {fa}⟩ ∧
  (frame_{n}_linked.routines.filter (·.2.fn == {ff})).length = 1
run_cmd Lean.Elab.Command.liftTermElabM do
  sameCallerTheorem ``{theorem} ``_expected_{theorem} \"native caller worker\""
    )
    .unwrap();
    Ok(())
}

pub(super) fn checks(m: &Value, ds: &BTreeMap<String, Decl>) -> Result<String, String> {
    let rows = m["artifact"]["callers"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    // A native composed binding links its claim only with its member's
    // caller row and that row's composed worker theorem: the loop below
    // holds the row to the binding, and `input` its window to the file.
    // A Wasm32 composed binding reads its member in its own proof.
    let native = !m["artifact"]["target"]
        .as_str()
        .is_some_and(|t| t.starts_with("wasm32"));
    for b in m["artifact"]["bindings"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|b| native && b["observation"] == "composed-recursive-image")
    {
        let (n, i) = (nat(b, "ordinal")?, nat(b, "structural_member")?);
        let Some(member) = rows.iter().find(|r| {
            r["ordinal"] == n && r["function"] == i && r["worker"].get("frame").is_some()
        }) else {
            return Err(format!(
                "native composed binding for claim {n} has no caller worker"
            ));
        };
        // Its member's copies are images only by each copier's own checked
        // reading of its family: one left open links nothing.
        if member["copier_facts"]
            .as_array()
            .is_none_or(|fs| fs.iter().any(|f| f["fact"].is_null()))
        {
            return Err(format!(
                "native composed binding for claim {n} rests on a copier with no checked reading"
            ));
        }
    }
    if rows.is_empty() {
        return Ok(String::new());
    }
    let arm = arm(m)?;
    let reader = if arm { "readArm" } else { "readSys" };
    let mut out = String::new();
    let mut claims = BTreeMap::new();
    for row in &rows {
        let (n, i) = (nat(row, "ordinal")?, nat(row, "function")?);
        let theorem = format!("frame_{n}_{i}");
        // A caller row is about a member of the claim's group: one of the
        // `returns_i` the imported claim theorem `c_n` rests on, never its
        // reference or a helper of the projection.
        let members = ds
            .get(&format!("c_{n}"))
            .ok_or_else(|| format!("missing claim theorem for native caller {theorem}"))?
            .proof_uses
            .iter()
            .filter_map(|dep| {
                dep.strip_prefix(&format!("HaleIR.Equations{n}.returns_"))?
                    .parse::<u64>()
                    .ok()
            })
            .collect::<std::collections::BTreeSet<_>>();
        if !members.contains(&i) {
            return Err(format!(
                "native caller {theorem} is not a member of claim {n}'s group"
            ));
        }
        // Each of the row's copier families, with the package's reading of
        // that copier on every image of the family when it names one: a
        // theorem `Runs` of an entry whose copier is at that address, over
        // the claim's family. One it does not name stays open.
        let listed = field(row, "linked")?["copy_families"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        let facts = field(row, "copier_facts")?
            .as_array()
            .cloned()
            .ok_or("invalid caller copier facts")?;
        if facts.len() != listed.len()
            || facts
                .iter()
                .zip(&listed)
                .any(|(f, c)| f["address"] != c["address"] || f["family"] != c["family"])
        {
            return Err(format!(
                "native caller {theorem} copier facts do not match its copiers"
            ));
        }
        for (f, listed) in facts.iter().zip(&listed) {
            let Some(fact) = f["fact"].as_str() else {
                continue;
            };
            let (address, k) = (nat(f, "address")?, nat(f, "family")?);
            let symbol = &listed["symbol"];
            // The reading is a bound entry's own: an entry of one of the
            // claim's bindings that `native_spine::checks` restates, its
            // copier (or its prior's) exactly this family's symbol at this
            // address, and the fact that entry's refinement (or its
            // prior's). A name another row mentions is not enough.
            let bad = || {
                format!("native caller {theorem} copier fact {fact} is not that copier's reading")
            };
            let bound = m["artifact"]["bindings"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|b| {
                    b["ordinal"] == n
                        && [
                            "recursive-image",
                            "initialized-recursive-image",
                            "composed-recursive-image",
                        ]
                        .iter()
                        .any(|o| b["observation"] == *o)
                })
                .find_map(|b| {
                    let g = b["function"].as_u64()?;
                    let e = m["artifact"]["entries"]
                        .as_array()?
                        .iter()
                        .find(|e| e["invocation"] == format!("c_{n}_f{g}_map"))?;
                    let ns = format!("NativeMap{n}_{g}");
                    let own = fact == format!("c_{n}_f{g}_copy")
                        && e["refinement"] == fact
                        && e["copier"]["address"] == address
                        && e["copier"]["symbol"] == *symbol;
                    let prior = fact == format!("c_{n}_f{g}_prior_copy")
                        && b["observation"] == "composed-recursive-image"
                        && e["prior"]["copier"]["address"] == address
                        && e["prior"]["copier"]["symbol"] == *symbol;
                    if own {
                        Some(ns)
                    } else if prior {
                        Some(format!("{ns}.Prior"))
                    } else {
                        None
                    }
                });
            let d = ds
                .get(fact)
                .filter(|d| d.module == "Artifact" && d.body_present == Some(true) && d.theorem());
            let Some(ns) = bound.filter(|_| d.is_some()) else {
                return Err(bad());
            };
            // Restated: the reading is `Runs` of that entry's copy over the
            // claim's own family, the entry's copier at that address. The
            // entry's image is the one `native_spine::checks` holds to its
            // layout.
            writeln!(
                out,
                "example : ({ns}.entry.copier : Nat) = {address} := rfl
example : ∀ x : HaleIR.Equations{n}.D{k}, HaleNative.Spine.Runs {ns}.entry .copy ({ns}.Output.image x) ({ns}.Output.image x) := @{fact}"
            )
            .unwrap();
        }
        let source_name = format!("frame_{n}_source_{i}");
        let address = nat(field(row, "routine")?, "address")?;
        let routine = format!("frame_{n}_routine_{address}");
        let code = format!("frame_code_{address}");
        let decl = |name: &str| {
            ds.get(name)
                .filter(|d| d.module == "Artifact" && d.body_present == Some(true))
                .ok_or_else(|| format!("missing caller declaration `{name}`"))
        };
        let holds = |d: &Decl, names: &[&str]| names.iter().all(|x| d.type_uses.contains(*x));
        if row["theorem"] != theorem
            || row["source"] != source_name
            || row["evidence"] != "instruction-semantics"
            || row["status"] != "reduced"
            || row["observation"] != OBSERVATION
            || row["requires"] != REQUIRES
            || row["routine"]["symbol"] != row["symbol"]
            || !decl(&theorem)?.theorem()
            || !holds(
                decl(&theorem)?,
                &[
                    "HaleNative.Frame.agrees",
                    // The member's own table, which its restatement holds
                    // to the claim's with the member's declared parameters.
                    &format!("frame_{n}_{i}_linked"),
                    &format!("frame_{n}_defs"),
                    &format!("frame_{n}_body_{i}"),
                    &routine,
                ],
            )
            || !decl(&source_name)?.theorem()
            || !holds(decl(&source_name)?, &[&format!("HaleIR.Equations{n}.f{i}")])
            || !decl(&routine)?
                .proof_uses
                .contains(&format!("HaleProgram.{reader}"))
            || !decl(&routine)?.proof_uses.contains(&code)
        {
            return Err(format!("native caller evidence mismatch for {theorem}"));
        }
        // The caller is the function the claim's projection names at its
        // index, and the callees it leaves open are exactly the functions
        // its checked body still applies once its checked definitions
        // unfold, each under its projected name.
        let projected = m["structural_projections"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|p| p["ordinal"] == n)
            .and_then(|p| p["functions"].as_array())
            .ok_or_else(|| format!("missing projection for native caller {theorem}"))?;
        let name_of = |f: u64| {
            projected
                .iter()
                .find(|x| x["index"] == f)
                .and_then(|x| x["name"].as_str())
                .ok_or_else(|| {
                    format!("native caller {theorem} names a function outside its projection")
                })
        };
        if row["name"] != row["symbol"] || row["name"] != name_of(i)? {
            return Err(format!("native caller identity mismatch for {theorem}"));
        }
        let mut def_bodies = BTreeMap::new();
        for d in field(row, "defs")?
            .as_array()
            .ok_or("invalid caller defs")?
        {
            def_bodies.insert(nat(d, "function")?, field(d, "body")?.clone());
        }
        let mut open = std::collections::BTreeSet::new();
        open_set(field(row, "body")?, &def_bodies, 0, &mut open)?;
        let names = open
            .iter()
            .map(|f| name_of(*f))
            .collect::<Result<Vec<_>, _>>()?;
        if *field(row, "open")? != serde_json::json!(names) {
            return Err(format!("native caller open callees mismatch for {theorem}"));
        }
        for r in field(row, "linked")?["routines"]
            .as_array()
            .ok_or("missing caller names")?
        {
            if r["symbol"] != name_of(nat(r, "function")?)? {
                return Err(format!("native caller routine name mismatch for {theorem}"));
            }
        }
        if !row["worker"].is_null() {
            worker(&mut out, m, ds, row, &def_bodies, n, i, &routine)?;
        }
        let (val, typed) = render(field(row, "body")?)?;
        writeln!(
            out,
            "private def _expected_frame_{n}_body_{i} : HaleNative.Frame.Val := {val}
run_cmd Lean.Elab.Command.liftTermElabM do
  sameCallerDefinition ``frame_{n}_body_{i} ``_expected_frame_{n}_body_{i} \"native caller body\""
        )
        .unwrap();
        source(
            &mut out,
            n,
            i,
            field(row, "inputs")?,
            field(row, "result")?,
            &typed,
            &source_name,
            "native caller source",
        )?;
        // The member's own table: its data parameters' families, restated.
        let (lk, lk_def) = member_linked(n, i, row)?;
        writeln!(out, "{lk_def}").unwrap();
        writeln!(
            out,
            "private def _expected_{routine}_{i} : HaleProgram.Routine := HaleProgram.{reader} frame_{n}_quiet {code}
private def _expected_{theorem} : Prop :=
  HaleNative.Frame.agrees {lk} frame_{n}_defs
    ({routine}.read 0 {routine}.start) frame_{n}_body_{i} = true
run_cmd Lean.Elab.Command.liftTermElabM do
  sameCallerDefinition ``{routine} ``_expected_{routine}_{i} \"native caller routine\"
  sameCallerTheorem ``{theorem} ``_expected_{theorem} \"native caller agreement\""
        )
        .unwrap();
        // The claim's definitions and linked names, once per claim and
        // the same in every row.
        let defs = field(row, "defs")?;
        let names = field(row, "linked")?;
        if let Some((d, l)) = claims.get(&n) {
            if d != defs || l != names {
                return Err(format!("inconsistent native callers for claim {n}"));
            }
            continue;
        }
        claims.insert(n, (defs.clone(), names.clone()));
        let mut pairs = Vec::new();
        for d in defs.as_array().ok_or("invalid caller defs")? {
            let f = nat(d, "function")?;
            let name = format!("frame_{n}_def_{f}");
            if d["theorem"] != name
                || !decl(&name)?.theorem()
                || !holds(decl(&name)?, &[&format!("HaleIR.Equations{n}.f{f}")])
            {
                return Err(format!("native caller definition mismatch for {name}"));
            }
            let (val, typed) = render(field(d, "body")?)?;
            pairs.push(format!("({f},{val})"));
            source(
                &mut out,
                n,
                f,
                field(d, "inputs")?,
                field(d, "result")?,
                &typed,
                &name,
                "native caller definition",
            )?;
        }
        for r in names["routines"].as_array().ok_or("missing caller names")? {
            arity(&mut out, n, r)?;
        }
        let (l, quiet) = linked(names, arm)?;
        writeln!(
            out,
            "private def _expected_frame_{n}_defs : List (Nat × HaleNative.Frame.Val) := {}
private def _expected_frame_{n}_linked : HaleNative.Frame.Linked := {l}
private def _expected_frame_{n}_quiet : List Int := {quiet}
run_cmd Lean.Elab.Command.liftTermElabM do
  sameCallerDefinition ``frame_{n}_defs ``_expected_frame_{n}_defs \"native caller definitions\"
  sameCallerDefinition ``frame_{n}_linked ``_expected_frame_{n}_linked \"native caller linked table\"
  sameCallerDefinition ``frame_{n}_quiet ``_expected_frame_{n}_quiet \"native caller quiet targets\"",
            lean_list(&pairs)
        )
        .unwrap();
        // Each copied family is, constructor by constructor, the claim's own
        // family as the row declares it.
        for f in names["fields"].as_array().cloned().unwrap_or_default() {
            writeln!(
                out,
                "run_cmd Lean.Elab.Command.liftTermElabM do
  checkFamilyFields ``HaleIR.Equations{n}.D{} {} \"native caller copier family\"",
                nat(&f, "family")?,
                fields_lean(field(&f, "fields")?)
            )
            .unwrap();
        }
    }
    Ok(out)
}

/// Read-only bytes of the file at a virtual address: in one loadable,
/// non-writable segment backed by the file.
fn readonly(file: &object::File<'_>, address: u64, size: u64) -> Result<Vec<u8>, String> {
    use object::{Object, ObjectSegment, SegmentFlags};
    for segment in file.segments() {
        let writable = match segment.flags() {
            SegmentFlags::Elf { p_flags } => p_flags & 2 != 0,
            SegmentFlags::MachO { initprot, .. } => initprot & 2 != 0,
            _ => true,
        };
        if writable {
            continue;
        }
        let data = segment.data().map_err(|e| e.to_string())?;
        let Some(start) = address.checked_sub(segment.address()) else {
            continue;
        };
        let Some(end) = start.checked_add(size) else {
            continue;
        };
        if end <= data.len() as u64 {
            return Ok(data[start as usize..end as usize].to_vec());
        }
    }
    Err("caller data outside the file's read-only segments".into())
}

fn number(bytes: &[u8]) -> String {
    let mut s = String::from("0x0");
    for b in bytes.iter().rev() {
        write!(s, "{b:02x}").unwrap();
    }
    s
}

/// The code, read-only data and addresses of each caller, found again in
/// the supplied linked file, as equalities against the imported package.
pub(super) fn input(m: &Value, bytes: &[u8]) -> Result<Option<String>, String> {
    let rows = m["artifact"]["callers"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    if rows.is_empty() {
        return Ok(None);
    }
    let t = m["artifact"]["target"]
        .as_str()
        .ok_or("missing artifact target")?;
    let spec = hale_types::target::TargetSpec::parse(t).map_err(|_| "invalid caller target")?;
    let file = object::File::parse(bytes).map_err(|e| e.to_string())?;
    let mut check = String::from("import Main\n");
    let mut seen = std::collections::BTreeSet::new();
    for row in &rows {
        let r = field(row, "routine")?;
        let symbol = r["symbol"].as_str().ok_or("missing caller symbol")?;
        let w = native_window::window_size(spec, bytes, symbol, false, CODE)?;
        if r["address"] != w.address || r["offset"] != w.offset || r["size"] != w.bytes.len() {
            return Err("linked caller window does not match the manifest".into());
        }
        if seen.insert(w.address) {
            let mut data = Vec::new();
            for d in r["data"].as_array().ok_or("invalid caller data")? {
                let [a, n] = d
                    .as_array()
                    .map(Vec::as_slice)
                    .ok_or("invalid caller data")?
                else {
                    return Err("invalid caller data".into());
                };
                let (a, n) = (
                    a.as_u64().ok_or("invalid caller data")?,
                    n.as_u64().ok_or("invalid caller data")?,
                );
                data.push(format!("({a},{n},{})", number(&readonly(&file, a, n)?)));
            }
            writeln!(
                check,
                "example : frame_code_{} = ⟨{},{},{},{}⟩ := rfl",
                w.address,
                w.address,
                w.bytes.len(),
                number(w.bytes),
                lean_list(&data)
            )
            .unwrap();
        }
        // Every linked name at its address in the file.
        let names = field(row, "linked")?;
        for (k, public) in [
            ("services", true),
            ("routines", false),
            ("copies", false),
            ("copy_families", false),
        ] {
            for x in names[k].as_array().ok_or("missing caller names")? {
                let s = x["symbol"].as_str().ok_or("missing caller symbol")?;
                let a = native_window::window_size(spec, bytes, s, public, CODE)?.address;
                if x["address"] != a {
                    return Err(format!("linked `{s}` is not at the caller row's address"));
                }
            }
        }
    }
    Ok(Some(check))
}

#[cfg(test)]
mod results_tests {
    use super::*;
    use serde_json::json;

    /// A linked table with one routine returning `D1` (`stored.hl`'s
    /// `scan` shape) and the result families stated for it.
    fn row(results: Value) -> Value {
        json!({"services": [], "copies": [], "copy_families": [], "fields": [],
            "routines": [{"symbol": "scan", "address": 4294971688u64, "function": 7, "arity": 2,
                "inputs": ["D0", "BitVec 64"], "result": "D1"},
                {"symbol": "sum", "address": 4294971700u64, "function": 8, "arity": 1,
                "inputs": ["BitVec 64"], "result": "BitVec 64"}],
            "results": results})
    }

    #[test]
    fn result_families_are_the_routines_checked_sorts() {
        assert!(linked(&row(json!([{"function": 7, "family": 1}])), true).is_ok());
    }

    #[test]
    fn a_result_family_other_than_the_routines_sort_is_refused() {
        let err = linked(&row(json!([{"function": 7, "family": 0}])), true).unwrap_err();
        assert!(err.contains("result families do not match"), "{err}");
    }

    #[test]
    fn a_missing_or_extra_result_family_is_refused() {
        for r in [
            json!([]),
            json!([{"function": 7, "family": 1}, {"function": 8, "family": 1}]),
        ] {
            let err = linked(&row(r), true).unwrap_err();
            assert!(err.contains("result families do not match"), "{err}");
        }
    }
}

#[cfg(test)]
mod member_linked_tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_members_parameters_are_declared_by_sort() {
        let (name, def) =
            member_linked(0, 5, &json!({"inputs": ["D0", "BitVec 64", "D3"]})).unwrap();
        assert_eq!(name, "frame_0_5_linked");
        assert!(
            def.contains("{frame_0_linked with params := [(0,0), (2,3)], words := [1]}"),
            "{def}"
        );
        assert!(
            def.contains("sameCallerDefinition ``frame_0_5_linked ``_expected_frame_0_5_linked"),
            "{def}"
        );
    }

    #[test]
    fn an_all_word_member_declares_every_word() {
        let (name, def) =
            member_linked(0, 3, &json!({"inputs": ["BitVec 64", "BitVec 64"]})).unwrap();
        assert_eq!(name, "frame_0_3_linked");
        assert!(def.contains("with params := [], words := [0, 1]}"), "{def}");
    }

    #[test]
    fn a_parameter_of_no_known_sort_is_refused() {
        for bad in [json!(["D0", "W"]), json!(["Dx"]), json!([7])] {
            let err = member_linked(0, 5, &json!({"inputs": bad})).unwrap_err();
            assert!(err.contains("invalid caller parameter sort"), "{err}");
        }
    }
}
