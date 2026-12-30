//! Check the enclosing law separately from its reader. Reconstruct the
//! actual argument lists and the final observation from that law's own
//! projection. No source caller can stand in for a linked entry.
use super::*;

const FRAME: &str = include_str!("../../../../../../../lean/Verification/CheckFrame.lean");

pub(super) fn check(
    tests: &mut String,
    ds: &BTreeMap<String, Decl>,
    m: &Value,
    row: &Value,
    site: &Value,
    frame: &Value,
) -> Result<(), String> {
    let index = |v: &Value| v.as_u64().ok_or("missing frame index");
    let n = ordinal(frame)?;
    let owner = ordinal(row)?;
    let f = index(&row["function"])?;
    let member = index(&row["structural_member"])?;
    let path = rows(site, "path")?;
    let caller = index(path.first().ok_or("empty frame path")?)?;
    let prepared = &site["prepared"];
    let producer = index(&prepared["producer"])?;
    let writer = &frame["writer"];
    let expand = index(&writer["function"])?;
    let join = index(&writer["consumer"])?;
    let symbol = theorem(writer, "symbol")?;
    let copier = writer["copier"]
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or("missing frame copier")?;
    let reference = index(&frame["reference"])?;
    let function = index(&frame["function"])?;
    let root = theorem(frame, "theorem")?;
    let prefix = format!("c_{owner}_f{f}");
    let ns = format!("Frame{n}_{owner}_{f}");
    let projected = rows(m, "structural_projections")?
        .iter()
        .find(|v| v["ordinal"] == n)
        .ok_or("missing frame projection")?;
    let functions = rows(projected, "functions")?;
    let src = format!("HaleIR.Equations{n}");
    let bound = format!("c_{n}_capacity_bytes");
    let dep = |a: &str, b: &str| ds.get(a).is_some_and(|d| d.proof_uses.contains(b));
    let fail = || format!("invalid linked frame for {root}");
    let run = format!("{ns}.Pair.run");
    let read = format!("{ns}.read");
    let copy = format!("{root}_expand_copy");
    if n == owner
        || row["observation"] != "stateful-recursive-image"
        || !functions
            .iter()
            .any(|v| v["index"] == expand && v["name"] == symbol)
        || ![caller, producer, join, reference, member]
            .iter()
            .all(|i| functions.iter().any(|v| v["index"] == *i))
        || !rows(m, "sequence_bounds")?
            .iter()
            .any(|b| b["ordinal"] == n && b["argument"] == 1 && b["word_fit"]["theorem"] == bound)
        || ![
            &run,
            &read,
            &bound,
            &format!("{src}.returns_{caller}"),
            &format!("{src}.run_{caller}"),
            "HaleIR.Structural.Output.Ready.write",
        ]
        .iter()
        .all(|d| dep(root, d))
        || !dep(&run, &copy)
        || !dep(&read, &format!("{prefix}_map"))
    {
        return Err(fail());
    }
    if !tests.contains(FRAME) {
        tests.push_str(FRAME);
    }
    let reader = format!("LinkedMap{owner}_{f}");
    let regs = |n: u64| -> Result<Vec<String>, String> {
        if !(1..=30).contains(&n) {
            return Err(fail());
        }
        Ok((1..=n).map(|i| format!("x{i}")).collect())
    };
    let mut words = regs(index(&row["forwarded_words"])?)?;
    let args = words.join(" ");
    words.extend(initial_words(rows(row, "initial_words")?)?);
    let empty = index(&row["state"]["empty"])?;
    let children = rows(&row["state"], "nested")?
        .iter()
        .map(|c| Ok(format!("`{ns}.Family{}.image", index(c)?)))
        .collect::<Result<Vec<_>, String>>()?;
    let remaining = path[1..]
        .iter()
        .map(|v| Ok(format!("`{src}.f{}", index(v)?)))
        .collect::<Result<Vec<_>, String>>()?;
    let pair = format!("{ns}.Pair");
    let invocation = if frame.get("parser_call").is_some() {
        let invoke = format!("{ns}.Invocation.run");
        if !dep(root, &invoke) || !dep(&invoke, "HaleWasm.Heap.Spine.ParserCall.reaches") {
            return Err(fail());
        }
        let symbol_of = |i: u64| -> Result<String, String> {
            let f = functions
                .iter()
                .find(|v| v["index"] == i)
                .ok_or_else(fail)?;
            Ok(lean_list(theorem(f, "name")?.as_bytes()))
        };
        let mut source_path = Vec::new();
        let mut linked_path = Vec::new();
        for step in rows(frame, "parser_call")? {
            let id = index(&step["function"])?;
            let words = rows(step, "words")?
                .iter()
                .map(|v| v.as_i64().map(|n| n as u64).ok_or_else(fail))
                .collect::<Result<Vec<_>, _>>()?;
            let args = lean_list(&words);
            source_path.push(format!("(`{src}.f{id}, {args})"));
            linked_path.push(format!("({}, {args})", symbol_of(id)?));
        }
        writeln!(
            tests,
            "
example : {ns}.Invocation.site = ⟨{}, {}, {}⟩ := rfl
example : HaleWasm.Heap.Spine.ParserCall.Reaches artifactBytes {pair}.entry
    {ns}.Invocation.site := {invoke}",
            symbol_of(caller)?,
            lean_list(&linked_path),
            symbol_of(join)?
        )
        .unwrap();
        format!("(some (`{invoke}, {}))", lean_list(&source_path))
    } else {
        "none".into()
    };
    let pass = if let Some(stage) = prepared.get("stage") {
        let i = index(&stage["worker"])?;
        let inspect = format!("{ns}.inspect");
        let regs = regs(index(&stage["forwarded_words"])?)?;
        let vars = regs.join(" ");
        if !dep(root, &inspect) || !dep(&inspect, &format!("{prefix}_after_{i}_map")) {
            return Err(fail());
        }
        writeln!(tests,"example : ∀ x {vars}, HaleWasm.Heap.Spine.Processes artifactBytes {reader}.After{i}.entry {}
    ({ns}.Output.image x) ({ns}.Output.image ({src}.f{i} x {vars})) := @{inspect}",lean_list(&regs)).unwrap();
        format!("(some (`{src}.f{i}, `{inspect}))")
    } else {
        "none".into()
    };
    let mut first = Vec::new();
    if let Some(step) = frame.get("initial_step") {
        let i = index(step)?;
        let [start, _] = rows(frame, "parser_call")? else {
            return Err(fail());
        };
        let initial = format!("{ns}.Initial");
        let proof = format!("{initial}.run");
        let words = initial_words(rows(start, "words")?)?;
        if start["function"] != i
            || words.len() != 2
            || frame.get("selector").is_none()
            || !dep(root, &proof)
        {
            return Err(fail());
        }
        let worker = functions
            .iter()
            .find(|f| f["index"] == i)
            .ok_or_else(fail)?;
        let name = theorem(worker, "name")?;
        writeln!(
            tests,
            "
example : {initial}.symbol = {} := rfl
example : ∀ x, HaleWasm.Heap.Spine.Preparation.First artifactBytes {ns}.Selector.entry
    {initial}.symbol {pair}.Input.image {ns}.Delivery.image {src}.source
    {src}.Request.r{i} {src}.f{i} {} x := @{proof}",
            lean_list(name.as_bytes()),
            words.join(" ")
        )
        .unwrap();
        first.push(format!("`{proof}"));
        if frame.get("terminal_return").is_some() {
            let run = format!("{initial}.onEnd");
            if frame["terminal_return"] != run || !dep(root, &run) {
                return Err(fail());
            }
            let args = words.join(" ");
            writeln!(
                tests,
                "
example : ∀ x, HaleWasm.Heap.Spine.Preparation.BeforeSecond ({pair}.Input.image x) →
    HaleWasm.Heap.Spine.Preparation.Returns artifactBytes {ns}.Selector.entry {initial}.symbol
      {args} ({pair}.Input.image x) ({ns}.Delivery.image ({src}.f{i} x {args})) := @{run}"
            )
            .unwrap();
            first.push(format!("`{run}"));
            if let Some(guard) = frame.get("guarded_return") {
                let j = index(&guard["deferred"])?;
                let checked = format!("{initial}.checked");
                let callee = functions
                    .iter()
                    .find(|f| f["index"] == j)
                    .ok_or_else(fail)?;
                if j == i
                    || guard["theorem"] != checked
                    || !dep(root, &checked)
                    || !dep(&checked, &format!("{initial}.secondWord"))
                {
                    return Err(fail());
                }
                let request = if let Some(link) = guard.get("request") {
                    let send = format!("{initial}.send");
                    if link != &send
                        || !dep(&checked, &send)
                        || !dep(&checked, &format!("{initial}.reply"))
                    {
                        return Err(fail());
                    }
                    let name = theorem(callee, "name")?;
                    writeln!(
                        tests,
                        "example : {initial}.callee = {} := rfl",
                        lean_list(name.as_bytes())
                    )
                    .unwrap();
                    format!(
                        "HaleWasm.Heap.Spine.Preparation.Launches artifactBytes {ns}.Selector.entry
      {initial}.symbol {initial}.callee {args} ({pair}.Input.image x) ({pair}.Input.image t) n ∧ "
                    )
                } else {
                    String::new()
                };
                writeln!(tests, "
example : ∀ x, HaleWasm.Heap.Spine.Preparation.Returns artifactBytes {ns}.Selector.entry {initial}.symbol
      {args} ({pair}.Input.image x) ({ns}.Delivery.image ({src}.f{i} x {args})) ∨
    ∃ t n, {request}HaleIR.Structural.Makes {src}.source (.call ({src}.Request.r{i} x {args}))
      ⟨_,{src}.Request.r{j} t n⟩ ∧ {src}.f{i} x {args} = {src}.f{j} t n := @{checked}").unwrap();
                first.push(format!("`{checked}"));
                if let Some(complete) = guard.get("complete") {
                    let done = format!("{initial}.complete");
                    let fold = format!("{initial}.PayloadProof.fold");
                    if guard.get("request").is_none()
                        || complete != &done
                        || !dep(root, &done)
                        || !dep(&done, &checked)
                        || !dep(&done, &fold)
                        || !dep(&done, "HaleWasm.Heap.Spine.Preparation.close")
                    {
                        return Err(fail());
                    }
                    writeln!(tests, "
example : ∀ x n, HaleWasm.Heap.Spine.Preparation.Folds artifactBytes {ns}.Selector.entry
      {initial}.callee n ({pair}.Input.image x) ({ns}.Delivery.image ({src}.f{j} x n)) :=
  fun x n => ({fold} x n).2
example : ∀ x, HaleWasm.Heap.Spine.Preparation.Returns artifactBytes {ns}.Selector.entry {initial}.symbol
      {args} ({pair}.Input.image x) ({ns}.Delivery.image ({src}.f{i} x {args})) := @{done}").unwrap();
                    first.push(format!("`{done}"));
                }
            }
        }
    }
    let first = lean_list(&first);
    let mut selection = "none".to_string();
    if frame.get("selector").is_some() && frame.get("delivery_worker").is_none() {
        return Err(fail());
    }
    let delivery = if let Some(worker) = frame.get("delivery_worker") {
        let i = index(&worker["function"])?;
        let symbol = theorem(worker, "symbol")?;
        let gate = format!("{ns}.Delivery");
        let run = format!("{gate}.run");
        let copy = format!("{gate}.copyResult");
        if !functions
            .iter()
            .any(|f| f["index"] == i && f["name"] == symbol)
            || !dep(root, &run)
            || !dep(&run, &copy)
            || !dep(&copy, &format!("{prefix}_copy"))
        {
            return Err(fail());
        }
        let nested = rows(worker, "nested")?
            .iter()
            .map(|c| Ok(format!("`{gate}.Family{}.image", index(c)?)))
            .collect::<Result<Vec<_>, String>>()?;
        if let Some(selector) = frame.get("selector") {
            let id = index(&selector["function"])?;
            let last = rows(frame, "parser_call")?.last().ok_or_else(fail)?;
            let select = format!("{ns}.Selector");
            let proof = format!("{select}.run");
            let copy = format!("{root}_select_copy");
            if last["function"] != id
                || !rows(last, "words")?.is_empty()
                || !dep(root, &proof)
                || !dep(&proof, &copy)
            {
                return Err(fail());
            }
            let source = functions
                .iter()
                .find(|v| v["index"] == id)
                .ok_or_else(fail)?;
            let name = theorem(source, "name")?;
            let copier = selector["copier"]
                .as_str()
                .filter(|s| !s.is_empty())
                .ok_or_else(fail)?;
            writeln!(
                tests,
                "
run_cmd Lean.Elab.Command.liftTermElabM do
  checkImage `{gate}.image `{select}.entry `HaleWasm.Heap.Spine.Entry.input {}
  checkImage `{pair}.Input.image `{select}.entry `HaleWasm.Heap.Spine.Entry.output
example : {select}.entry.name = {} := rfl
example : {select}.entry.copier = {} := rfl
example : {select}.entry.forwarded = 0 := rfl
example : ∀ x, HaleWasm.Heap.Spine.Runs artifactBytes {select}.entry .copy
    ({pair}.Input.image x) ({pair}.Input.image x) := @{copy}
example : ∀ h, HaleWasm.Heap.Spine.Selects artifactBytes {select}.entry
    ({gate}.image h) ({pair}.Input.image ({src}.f{id} h)) := @{proof}",
                lean_list(&nested),
                lean_list(name.as_bytes()),
                lean_list(copier.as_bytes())
            )
            .unwrap();
            selection = format!("(some (`{src}.f{id}, `{proof}))");
        }
        writeln!(
            tests,
            "
run_cmd Lean.Elab.Command.liftTermElabM do
  let children : List Lean.Name := {}
  for child in children do
    discard <| imageLayout child []
  discard <| imageLayout `{gate}.image children
example : {gate}.symbol = {} := rfl
example : ∀ h x, HaleWasm.Heap.Spine.Delivers artifactBytes {reader}.entry {gate}.symbol
    ({gate}.image h) ({ns}.Output.image x) ({ns}.Output.image ({src}.f{i} h x)) := @{run}",
            lean_list(&nested),
            lean_list(symbol.as_bytes())
        )
        .unwrap();
        format!("(some (`{src}.f{i}, `{run}))")
    } else {
        "none".into()
    };
    let mut execution = "none".to_string();
    let continuation = if let Some(link) = frame.get("continuation") {
        let run = format!("{ns}.Return.run");
        let resume = format!("{ns}.Return.resume");
        let copy = format!("{ns}.Return.copyInput");
        let site = format!("{ns}.Return.site");
        let copier = link["copier"]
            .as_str()
            .filter(|s| !s.is_empty())
            .ok_or_else(fail)?;
        if frame.get("delivery_worker").is_none()
            || link["theorem"] != run
            || !dep(root, &run)
            || !dep(&run, &resume)
            || !dep(&run, &format!("{ns}.Invocation.run"))
            || !dep(&run, &format!("{ns}.Pair.run"))
            || !dep(&run, &format!("{src}.returns_{caller}"))
            || !dep(&resume, &copy)
            || !dep(&resume, &read)
            || !dep(&resume, &format!("{ns}.Delivery.run"))
            || !dep(&resume, "HaleWasm.Heap.Spine.Continuation.resume")
        {
            return Err(fail());
        }
        if !rows(frame, "parser_call")?.is_empty()
            && (!dep(&run, &format!("{ns}.Initial.complete"))
                || !dep(&run, &format!("{ns}.Selector.run")))
        {
            return Err(fail());
        }
        let post = if let Some(step) = prepared.get("stage") {
            let i = index(&step["worker"])?;
            if !dep(&resume, &format!("{ns}.inspect")) {
                return Err(fail());
            }
            format!("(some {reader}.After{i}.entry)")
        } else {
            "none".to_string()
        };
        writeln!(
            tests,
            "
example : {site} = ⟨{pair}.entry, {ns}.Invocation.site, {}, {reader}.frame,
    {empty}, {post}, {ns}.Delivery.symbol⟩ := rfl
example : ∀ x, HaleWasm.Heap.Spine.Continuation.Copied artifactBytes {site}
    ({ns}.Input.image x) := @{copy}",
            lean_list(copier.as_bytes())
        )
        .unwrap();
        let found = m["artifact"]["parser_results"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|p| p["frame"] == root && p["ordinal"] == n && p["function"] == join);
        if found.is_some() != link.get("execution").is_some() {
            return Err(fail());
        }
        if let Some(parser) = found {
            let e = &link["execution"];
            let proof = theorem(e, "theorem")?;
            let worker = theorem(e, "worker")?;
            if parser["parser_execution"] != worker || parser["domain"] != e["domain"] {
                return Err(fail());
            }
            if !dep(proof, worker) || !dep(proof, &run) {
                return Err(fail());
            }
            let group = format!("Parser{n}_{join}");
            let domain = match parser["domain"].as_str() {
                Some("all") => "none".into(),
                Some("empty_first_or_short_second") => format!("(some `{group}.Domain)"),
                _ => return Err(fail()),
            };
            writeln!(
                tests,
                "
example : {ns}.Return.parser = fun b e x y z =>
    e = {group}.group.root.entry ∧
      HaleWasm.Heap.Spine.ParserResult.Runs b {group}.group x y z := rfl
example : {site}.parser = {group}.group.root.entry := rfl"
            )
            .unwrap();
            let mut prefixes = Vec::new();
            let mut links = e["prefixes"].as_array().into_iter().flatten();
            for path in parser["prefixes"].as_array().into_iter().flatten() {
                if path["closed"] != false || rows(path, "guards")?.is_empty() {
                    continue;
                }
                let link = links.next().ok_or_else(fail)?;
                let root = theorem(link, "theorem")?;
                let worker = theorem(path, "parser_execution")?;
                if link != &serde_json::json!({"theorem":root,"worker":worker})
                    || !dep(root, worker)
                    || !dep(root, &run)
                {
                    return Err(fail());
                }
                prefixes.push(format!("(`{root}, `{worker})"));
            }
            if links.next().is_some() {
                return Err(fail());
            }
            // These names carry conditional source corollaries only. A
            // missing candidate cannot upgrade the caller's domain.
            let mut bytes = Vec::new();
            let mut selected = e["source_bytes"]
                .as_array()
                .into_iter()
                .flatten()
                .peekable();
            for (i, path) in parser["prefixes"]
                .as_array()
                .into_iter()
                .flatten()
                .enumerate()
            {
                let (suffix, closed) = if path["closed"] == true {
                    ("excluded", true)
                } else {
                    ("bytes", false)
                };
                let prefix = format!("{proof}_prefix{i}");
                let name = format!("{prefix}_{suffix}");
                if !selected.peek().is_some_and(|v| **v == name) {
                    continue;
                }
                selected.next();
                let worker = theorem(path, "parser_execution")?;
                if !closed
                    && (!dep(&name, &prefix) || !dep(&name, &format!("{ns}.Return.selected")))
                {
                    return Err(fail());
                }
                bytes.push(format!("(`{name}, `{worker}, {closed})"));
                let literals = format!("{prefix}_literals");
                if selected.peek().is_some_and(|v| **v == literals) {
                    selected.next();
                    let fold = &path["fold"];
                    let unit = &parser["reader"]["unit"];
                    let k = parser["input"].as_u64().ok_or_else(fail)?;
                    let cell = parser["cell"].as_u64().ok_or_else(fail)?;
                    let count = unit["initial"].as_i64().ok_or_else(fail)? as u64;
                    let seed = fold["seed"].as_i64().ok_or_else(fail)? as u64;
                    let width = fold["start"]
                        .as_u64()
                        .filter(|w| (2..16).contains(w))
                        .ok_or_else(fail)?;
                    let mut bits = vec![None; width as usize];
                    for g in rows(path, "guards")? {
                        let i = g["word"].as_u64().filter(|&i| i < width).ok_or_else(fail)?;
                        let v = g["value"].as_u64().filter(|&v| v <= 1).ok_or_else(fail)?;
                        let bit = if g["equal"].as_bool().ok_or_else(fail)? {
                            v
                        } else {
                            1 - v
                        };
                        if bits[i as usize].replace(bit).is_some() {
                            return Err(fail());
                        }
                    }
                    let bits = bits
                        .into_iter()
                        .collect::<Option<Vec<_>>>()
                        .ok_or_else(fail)?;
                    let source = format!("{ns}.Return.selected");
                    let ls = format!("{ns}.Return.Literals");
                    if closed
                        || unit.get("final").is_none()
                        || !dep(&literals, &source)
                        || !dep(&literals, &format!("{ls}.expansion"))
                        || !dep(&literals, &format!("{ls}.sequence"))
                        || !dep(&format!("{ls}.sequence"), &format!("{ls}.single"))
                    {
                        return Err(fail());
                    }
                    writeln!(
                        tests,
                        "
run_cmd Lean.Elab.Command.liftTermElabM do
  checkLiterals `{literals} `{source} `{src}.f{expand} `{src}.D{k}.c{cell}
    `{group}.Accepts {} {count} {seed}",
                        lean_list(&bits)
                    )
                    .unwrap();
                    let tokens = format!("{prefix}_tokens");
                    if selected.peek().is_some_and(|v| **v == tokens) {
                        selected.next();
                        let ts = format!("{ns}.Return.Tokens");
                        let uses =
                            |a: &str, b: &str| dep(&format!("{ts}.{a}"), &format!("{ts}.{b}"));
                        if parser.get("blocks").is_none()
                            || parser["reader"].get("tokens").is_none()
                            || !dep(&tokens, &source)
                            || !dep(&tokens, &format!("{ls}.expansion"))
                            || !dep(&tokens, &format!("{ts}.blocks"))
                            || !dep(&format!("{ts}.blocks"), &format!("{group}.Tokens.all"))
                            || !uses("blocks", "nonfinal")
                            || !uses("nonfinal", "untouched")
                            || !uses("nonfinal", "blockPlan")
                            || !uses("blockPlan", "sequence")
                            || !uses("sequence", "single")
                            || !["literalStep", "lengthStep", "distanceStep", "littleValue"]
                                .iter()
                                .all(|s| uses("single", s))
                        {
                            return Err(fail());
                        }
                        writeln!(
                            tests,
                            "
run_cmd Lean.Elab.Command.liftTermElabM do
  checkTokens `{tokens} `{source} `{src}.f{expand} `{group}.Blocks"
                        )
                        .unwrap();
                    }
                }
            }
            if selected.next().is_some() {
                return Err(fail());
            }
            execution = format!(
                "(some (`{proof}, `{ns}.Return.parser, {domain}, [{}], `{ns}.Return.finish, [{}]))",
                prefixes.join(", "),
                bytes.join(", ")
            );
        }
        format!("(some (`{run}, `{site}, `{pair}.Input.image, `{pair}.Output.image, `{ns}.Input.image, `{ns}.Output.image))")
    } else {
        "none".to_string()
    };
    let reached = format!("{src}.Initialized_{caller}.reached");
    if frame["initialized"] != ds.contains_key(&reached) {
        return Err(fail());
    }
    let initialized = if frame["initialized"] == true {
        if !dep(root, &reached) {
            return Err(fail());
        }
        format!("(some `{reached})")
    } else {
        "none".into()
    };
    writeln!(tests,"
run_cmd Lean.Elab.Command.liftTermElabM do
  checkMap `c_{n} `{src}.entry{reference} [({function}, `{src}.entry{caller})]
  checkImage `{ns}.Input.image `{reader}.entry `HaleWasm.Heap.Spine.Entry.input {}
  checkImage `{ns}.Output.image `{reader}.entry `HaleWasm.Heap.Spine.Entry.output
  checkImage `{pair}.Input.image `{pair}.entry `HaleWasm.Heap.Spine.Entry.input
  checkImage `{pair}.Output.image `{pair}.entry `HaleWasm.Heap.Spine.Entry.output
example : {pair}.entry.name = {} := rfl
example : {pair}.entry.copier = {} := rfl
example : {pair}.entry.forwarded = 0 := rfl
example : ∀ x, HaleWasm.Heap.Spine.Runs artifactBytes {pair}.entry .copy
    ({pair}.Output.image x) ({pair}.Output.image x) := @{copy}
example : ∀ x, HaleWasm.Heap.Spine.Unrolls artifactBytes {pair}.entry
    ({pair}.Input.image x) ({pair}.Output.image ({src}.f{expand} x)) ∧
    {src}.f{producer} x = {src}.f{join} ({src}.f{expand} x) ({src}.f{expand} x) ∧
    Makes {src}.source (.call ({src}.Request.r{producer} x)) ⟨_, {src}.Request.r{join} ({src}.f{expand} x) ({src}.f{expand} x)⟩ := @{run}
example : ∀ x {args}, HaleWasm.Heap.Spine.Streams artifactBytes {reader}.frame
    ({ns}.Input.image x) (.node {empty} []) {} ({ns}.Output.image ({src}.f{member} x {args})) := @{read}
run_cmd Lean.Elab.Command.liftTermElabM do
  checkFrame `{root} `{src}.source `{src}.stream `{src}.f{caller} `{src}.Request.r{caller}
    `{src}.f{reference} `{src}.f{member} `{src}.Request.r{member} {} `{src}.f{producer}
    `{src}.f{expand} `{src}.f{join} `{run} `{read} {pass} {delivery} {first} {selection} {invocation} {initialized} {continuation} {execution}",
    lean_list(&children),lean_list(symbol.as_bytes()),lean_list(copier.as_bytes()),lean_list(&words),lean_list(&remaining)).unwrap();
    Ok(())
}
