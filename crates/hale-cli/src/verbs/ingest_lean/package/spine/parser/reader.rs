//! Conditional executions on an arbitrary length spine. Reconstruct the
//! projected argument list and the retained register order independently.
//! A named worker predicate never substitutes for a whole frame premise.
use super::*;

pub(super) fn check(
    row: &Value,
    frame: &str,
    ds: &BTreeMap<String, Decl>,
    tests: &mut String,
) -> Result<(), String> {
    let root = theorem(row, "parser_execution")?;
    let fail = || format!("invalid recursive reader for {root}");
    let n = ordinal(row)?;
    let i = row["function"].as_u64().ok_or_else(fail)?;
    let k = row["input"].as_u64().ok_or_else(fail)?;
    let c = row["cell"].as_u64().filter(|v| *v <= 1).ok_or_else(fail)?;
    let ns = format!("Parser{n}_{i}");
    let eq = format!("HaleIR.Equations{n}");
    let prefix = rows(row, "prefixes")?
        .iter()
        .find(|p| p.get("fold").is_some())
        .ok_or_else(fail)?;
    let count = prefix["fold"]["start"]
        .as_u64()
        .filter(|v| (2..16).contains(v))
        .ok_or_else(fail)?;
    let seed = prefix["fold"]["seed"].as_i64().ok_or_else(fail)? as u64;
    let (last, guards) = rows(prefix, "guards")?.split_last().ok_or_else(fail)?;
    let selected = last["value"].as_i64().ok_or_else(fail)? as u64;
    if last["equal"] != true || last["word"] != 0 {
        return Err(fail());
    }
    let paths = &row["reader"];
    let unit = &paths["unit"];
    let targets = rows(row, "targets")?;
    let target = |x: &Value| -> Result<(u64, u64), String> {
        let t = x["target"].as_u64().filter(|&t| t != 0).ok_or_else(fail)?;
        let f = targets
            .get(usize::try_from(t).map_err(|_| fail())?)
            .and_then(|y| y["function"].as_u64())
            .ok_or_else(fail)?;
        Ok((t, f))
    };
    let (r, reader_fn) = target(paths)?;
    let (u, unit_fn) = target(unit)?;
    let args = rows(paths, "arguments")?;
    let erased = match paths.get("erased") {
        Some(Value::Null) => None,
        Some(v) => Some(
            v.as_u64()
                .filter(|&i| i < args.len() as u64)
                .ok_or_else(fail)?,
        ),
        None => return Err(fail()),
    };
    let initial = unit["initial"].as_i64().ok_or_else(fail)?;
    let mut positions = BTreeMap::new();
    let mut source = vec![];
    let mut regs = vec![];
    for (index, arg) in args.iter().enumerate() {
        let value = if let Some(x) = arg.as_i64() {
            format!("({}#64)", x as u64)
        } else {
            let key = arg.as_str().ok_or_else(fail)?;
            if !matches!(key, "count" | "accumulator" | "flag")
                || positions.insert(key, regs.len()).is_some()
                || erased == Some(index as u64)
            {
                return Err(fail());
            }
            key.to_string()
        };
        if erased != Some(index as u64) {
            regs.push(value.clone());
        }
        source.push(value);
    }
    if r == u || positions.len() != 3 || regs.len() > 30 {
        return Err(fail());
    }
    let reader = format!("{root}_reader");
    let block = format!("{root}_unit");
    let last_block = format!("{root}_final");
    let mut expected = json!({"scope":"worker","parser_execution":reader,"target":r,"arguments":args,
        "erased":erased,"unit":{"scope":"worker","parser_execution":block,"target":u,"initial":initial,
        "final":{"scope":"worker","parser_execution":last_block}}});
    if paths.get("tokens").is_some() {
        expected["tokens"] = json!({"scope":"worker","parser_execution":format!("{root}_tokens_reader"),"target":r,
            "unit":{"scope":"worker","parser_execution":format!("{root}_tokens_unit"),"target":u,"initial":initial,
            "final":{"scope":"worker","parser_execution":format!("{root}_tokens_final")}}});
    }
    if paths != &expected {
        return Err(fail());
    }
    for (name, f, exec, deps) in [
        (
            &reader,
            reader_fn,
            "Executes",
            vec![format!("{ns}.dispatch"), format!("{ns}.suffixRun")],
        ),
        (&block, unit_fn, "Executes", vec![reader.clone()]),
        (&last_block, i, "Runs", vec![block.clone(), root.to_owned()]),
    ] {
        let decl = ds.get(name).ok_or_else(fail)?;
        if !decl
            .type_uses
            .contains(&format!("HaleWasm.Heap.Spine.ParserResult.{exec}"))
            || !decl.type_uses.contains(&format!("{eq}.f{f}"))
            || !decl.type_uses.contains(&format!("{ns}.Accepts"))
            || !decl
                .proof_uses
                .contains("HaleWasm.Heap.Spine.ParserResult.executeOutput")
            || deps.iter().any(|d| !decl.proof_uses.contains(d))
        {
            return Err(fail());
        }
    }
    let flags = (0..count)
        .map(|n| format!("w{n}"))
        .collect::<Vec<_>>()
        .join(" ");
    let mut bind = format!("({flags} : BitVec 64) (t : {eq}.D{k})");
    let mut tape = "t".to_owned();
    for n in (0..count).rev() {
        tape = format!("({eq}.D{k}.c{c} w{n} {tape})");
    }
    for g in guards {
        let w = g["word"]
            .as_u64()
            .filter(|&x| x > 0 && x < count)
            .ok_or_else(fail)?;
        let op = if g["equal"].as_bool().ok_or_else(fail)? {
            "="
        } else {
            "≠"
        };
        let val = g["value"].as_i64().ok_or_else(fail)? as u64;
        write!(bind, " (_ : w{w} {op} {val}#64)").unwrap();
    }
    let suffix = r + 1;
    if suffix + 1 != targets.len() as u64 {
        return Err(fail());
    }
    let end = 1 - c;
    let follow = format!(
        "{r} {suffix} {} {} {}",
        positions["count"], positions["accumulator"], positions["flag"]
    );
    let mut operands = vec!["head".into(), "0".into()];
    operands.extend(regs.iter().cloned());
    let operands = lean_list(&operands);
    let domain = format!("{ns}.Accepts t ({}#64) ({seed}#64) w0", initial as u64);
    let input = format!("{frame}.Pair.Output.image");
    let output = format!("{frame}.Input.image");
    // Keep the checked register order visible. Unifying unequal applications
    // of eval can unfold the entire Wasm reader before reporting the mismatch.
    writeln!(
        tests,
        "
private def _expected_{ns}_dispatch : Prop := ∀ (head count accumulator flag : BitVec 64),
    HaleWasm.Heap.Spine.ParserResult.eval {operands}
      (HaleWasm.Heap.Spine.ParserResult.read artifactBytes {ns}.group {r} (some ({c},true)) none)
      = {ns}.transition head count accumulator flag
run_cmd Lean.Elab.Command.liftTermElabM do
  sameCallerTheorem ``{ns}.dispatch ``_expected_{ns}_dispatch \"parser reader dispatch\"
example (count accumulator flag : BitVec 64) :
    {ns}.Accepts {eq}.D{k}.c{end} count accumulator flag = true := rfl
example (head count accumulator flag : BitVec 64) (t : {eq}.D{k}) :
    {ns}.Accepts ({eq}.D{k}.c{c} head t) count accumulator flag =
      HaleWasm.Heap.Spine.ParserResult.follows {follow} ({ns}.Accepts t)
        ({ns}.transition head count accumulator flag) := rfl
example : ∀ (xs : {eq}.D{k}) (count accumulator flag : BitVec 64),
    {ns}.Accepts xs count accumulator flag →
    HaleWasm.Heap.Spine.ParserResult.Executes artifactBytes {ns}.group {r} [{input} xs] {}
      ({output} ({eq}.f{reader_fn} xs {})) := @{reader}
example : ∀ {bind}, {domain} →
    HaleWasm.Heap.Spine.ParserResult.Executes artifactBytes {ns}.group {u} [{input} {tape}] []
      ({output} ({eq}.f{unit_fn} {tape})) := @{block}
example : ∀ (fuel : {eq}.D{k}) {bind}, w0 = {selected}#64 → {domain} →
    HaleWasm.Heap.Spine.ParserResult.Runs artifactBytes {ns}.group ({input} fuel) ({input} {tape})
      ({output} ({eq}.f{i} fuel {tape})) := @{last_block}",
        lean_list(&regs),
        source.join(" ")
    )
    .unwrap();
    if paths.get("tokens").is_some() {
        let tokens = format!("{ns}.Tokens");
        let read = format!("{root}_tokens_reader");
        let one = format!("{root}_tokens_unit");
        let last = format!("{root}_tokens_final");
        for (name, deps) in [
            (read.clone(), vec![format!("{tokens}.worker")]),
            (one.clone(), vec![read.clone()]),
            (last.clone(), vec![one.clone(), root.to_owned()]),
            (
                format!("{tokens}.worker"),
                vec![
                    format!("{tokens}.appendRun"),
                    format!("{ns}.suffixRun"),
                    "HaleWasm.Heap.Spine.ParserResult.Executes.cell".into(),
                ],
            ),
            (
                format!("{tokens}.appendRun"),
                vec!["HaleWasm.Heap.Spine.ParserResult.Executes.append".into()],
            ),
        ] {
            let decl = ds.get(&name).ok_or_else(fail)?;
            if deps.iter().any(|dep| !decl.proof_uses.contains(dep)) {
                return Err(fail());
            }
        }
        let domain = format!("{tokens}.Accepts t ({}#64) ({seed}#64) w0", initial as u64);
        writeln!(
            tests,
            "
example (xs : {eq}.D{k}) (count accumulator flag : BitVec 64) :
    {tokens}.Accepts xs count accumulator flag =
      (count == ({}#64) && accumulator == ({seed}#64)) := rfl
example : ∀ (xs : {eq}.D{k}) (flag : BitVec 64),
    {tokens}.Accepts xs ({}#64) ({seed}#64) flag = true := @{tokens}.all
example : ∀ (xs : {eq}.D{k}) (count accumulator flag : BitVec 64),
    {tokens}.Accepts xs count accumulator flag →
    HaleWasm.Heap.Spine.ParserResult.Executes artifactBytes {ns}.group {r} [{input} xs] {}
      ({output} ({eq}.f{reader_fn} xs {})) := @{read}
example : ∀ {bind}, {domain} →
    HaleWasm.Heap.Spine.ParserResult.Executes artifactBytes {ns}.group {u} [{input} {tape}] []
      ({output} ({eq}.f{unit_fn} {tape})) := @{one}
example : ∀ (fuel : {eq}.D{k}) {bind}, w0 = {selected}#64 → {domain} →
    HaleWasm.Heap.Spine.ParserResult.Runs artifactBytes {ns}.group ({input} fuel) ({input} {tape})
      ({output} ({eq}.f{i} fuel {tape})) := @{last}",
            initial as u64,
            initial as u64,
            lean_list(&regs),
            source.join(" ")
        )
        .unwrap();
    }
    Ok(())
}
