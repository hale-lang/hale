//! Compiled-module translation has its own input and trust boundary.
//! A dependency dump (even a genuine one) cannot establish equivalence.
use super::{
    lake,
    lower::{Declaration, Item, Scalar, Translation},
    roundtrip, sha, USAGE,
};
use crate::verbs::check::lean::{claim_expression, word_expression};
pub(super) mod application;
use application::{constitution, Application, Body};
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, BTreeSet},
    fmt::Write,
    fs,
    path::Path,
    process::Command,
};

const EXTRACTOR: &str = include_str!("../../../../../lean/Verification/Expressions.lean");
const FILES: [&str; 6] = [
    "Expressions.lean",
    "expressions.jsonl",
    "HaleTranslationWords.lean",
    "Correspondence.lean",
    "main.hl",
    "coverage.json",
];
type Rows = BTreeMap<String, Declaration>;
type Items = BTreeMap<String, Item>;
type Rejected = BTreeMap<String, String>;
type Result<T> = std::result::Result<T, String>;

fn io(e: std::io::Error) -> String {
    e.to_string()
}

// Injective, independent of selection order, and outside the generated
// scaffolding vocabulary. Binder names are scoped by declaration + position.
pub(super) fn symbol(name: &str) -> String {
    let mut s = String::from("lean_d_");
    for byte in name.bytes() {
        write!(s, "{byte:02x}").unwrap();
    }
    s
}

fn lean_name(s: &str) -> Result<String> {
    // Never splice user-controlled syntax into a Lean module. Quoting a
    // component also prevents accidental keyword/notation resolution.
    s.split('.')
        .map(|part| {
            if part.is_empty()
                || part.bytes().all(|c| c.is_ascii_digit())
                || !part
                    .chars()
                    .all(|c| c.is_alphanumeric() || c == '_' || c == '\'')
            {
                return Err(format!("unsupported identifier {s:?}"));
            }
            Ok(format!("«{part}»"))
        })
        .collect::<Result<Vec<_>>>()
        .map(|parts| parts.join("."))
}

fn extract(module: &str, roots: &[String], dir: &Path, kernel: bool) -> Result<String> {
    let helper = dir.join("Expressions.lean");
    let output = dir.join("expressions.jsonl");
    fs::write(&helper, EXTRACTOR).map_err(io)?;
    let mut cmd = Command::new(lake().ok_or("lake not found")?);
    cmd.args(["env", "lean", "--run"]).arg(&helper);
    if kernel {
        cmd.arg("--kernel");
    }
    let ok = cmd
        .arg(module)
        .arg(&output)
        .args(roots)
        .status()
        .map_err(io)?;
    if !ok.success() {
        return Err("failed to extract compiled declarations".into());
    }
    fs::read_to_string(output).map_err(io)
}

fn word_rows(dump: &str, roots: &[String]) -> Result<Rows> {
    let mut rows = Rows::new();
    for (i, line) in dump.lines().enumerate() {
        let d: Declaration =
            serde_json::from_str(line).map_err(|e| format!("expression row {}: {e}", i + 1))?;
        if d.schema != 1 || rows.insert(d.name.clone(), d).is_some() {
            return Err(format!(
                "unexpected schema or duplicate expression row {}",
                i + 1
            ));
        }
    }
    let selected: BTreeSet<_> = rows.values().filter(|d| d.root).map(|d| &d.name).collect();
    if selected.len() != roots.len() || selected != roots.iter().collect() {
        return Err("compiled declaration selection mismatch".into());
    }
    Ok(rows)
}

// Compile the target *before* importing the user's module. A project can
// change instances of Add (BitVec 64), LE Int, or OfNat. Those must never
// change the meaning of Lane A's emitted expressions on the right.
fn targets(items: &Items) -> String {
    let mut out = String::from("import Lean\n\nnamespace HaleTranslationWords\n");
    if items
        .values()
        .any(|item| item.parameters.iter().any(|(_, t)| *t == Scalar::Bool))
    {
        out.push_str(
            "theorem boolInputs (p : Bool → Prop) :
    (∀ b, p b) ↔ (∀ x : BitVec 64, p (decide (x = 1))) := by
  constructor
  · exact fun h _ => h _
  · intro h b
    cases b
    · exact h 0
    · exact h 1\n",
        );
    }
    for (name, item) in items {
        let id = symbol(name);
        let mut inputs = String::new();
        for i in 0..item.parameters.len() {
            write!(inputs, " (x{i} : BitVec 64)").unwrap();
        }
        let (ty, body) = match &item.translation {
            Translation::Function(_, term) => ("BitVec 64", word_expression(term, None)),
            Translation::Claim(p) => ("Prop", claim_expression(p, None)),
        };
        writeln!(out, "def {id}{inputs} : {ty} := {body}").unwrap();
    }
    out.push_str("end HaleTranslationWords\n");
    out
}

// type_of% refers to the original kernel type. The source proof is
// never invoked to close a goal. These are representation changes only.
fn witness(name: &str, item: &Item) -> Result<String> {
    let target = symbol(name);
    let source = lean_name(name)?;
    let mut binders = String::new();
    let mut args = String::new();
    let mut rhs = format!("_root_.HaleTranslationWords.{target}");
    for (i, (_, ty)) in item.parameters.iter().enumerate() {
        let binder = if *ty == Scalar::Bool {
            "BitVec 64"
        } else {
            ty.lean()
        };
        write!(binders, " (a{i} : {binder})").unwrap();
        write!(args, " a{i}").unwrap();
        write!(rhs, " {}", ty.bits(&format!("a{i}"))).unwrap();
    }
    Ok(match &item.translation {
        Translation::Function(ty, _) => {
            let lhs = ty.bits(&format!("(@_root_.{source}{args})"));
            format!("theorem {target}{binders} : {lhs} = ({rhs}) := by rfl\n")
        }
        Translation::Claim(_) => {
            let bool_rules = if item.parameters.iter().any(|(_, t)| *t == Scalar::Bool) {
                "HaleTranslationWords.boolInputs, Bool.or_eq_true, Bool.and_eq_true, Bool.not_eq_true', ← Bool.not_eq_true, decide_eq_true_eq, "
            } else {
                ""
            };
            let quantifier = if binders.is_empty() {
                String::new()
            } else {
                format!("∀{binders}, ")
            };
            format!(
                "theorem {target} : (type_of% @_root_.{source}) ↔ ({quantifier}{rhs}) := by
  apply Iff.of_eq
  first | rfl | simp only [{bool_rules}_root_.HaleTranslationWords.{target}, iff_iff_implies_and_implies,
    ← Int64.toBitVec_inj, ← UInt64.toBitVec_inj, Int64.le_iff_toInt_le, Int64.lt_iff_toInt_lt,
    Int64.toBitVec_add, Int64.toBitVec_sub, Int64.toBitVec_neg, Int64.toBitVec_mul,
    UInt64.toBitVec_add, UInt64.toBitVec_sub, UInt64.toBitVec_neg, UInt64.toBitVec_mul,
    Int64.toBitVec_ofBitVec, UInt64.toBitVec_ofBitVec, Int64.toBitVec_toUInt64,
    UInt64.toBitVec_toInt64, Int64.toInt_toBitVec, Int64.toInt_inj, GT.gt, GE.ge, Ne] <;> rfl\n"
            )
        }
    })
}

fn check_lean(dir: &Path, file: &Path, words: &str) -> Result<std::process::Output> {
    let target = dir.join("HaleTranslationWords.lean");
    fs::write(&target, words).map_err(io)?;
    let build = dir.join(".replay");
    fs::create_dir(&build).map_err(io)?;
    let result = (|| {
        let lake = lake().ok_or("lake not found")?;
        let compiled = Command::new(&lake)
            .args(["env", "lean", "-R"])
            .arg(dir)
            .arg("-o")
            .arg(build.join("HaleTranslationWords.olean"))
            .arg(&target)
            .status()
            .map_err(io)?;
        if !compiled.success() {
            return Err("cannot compile Lane A replay expressions".into());
        }
        // Apply the search path after Lake installs its workspace roots.
        // The helper and the object are both fresh, including during replay.
        Command::new(lake)
            .args(["env", "lean", "--run"])
            .arg(dir.join("Expressions.lean"))
            .arg("--replay")
            .arg(&build)
            .arg(file)
            .output()
            .map_err(io)
    })();
    fs::remove_dir_all(build).map_err(io)?;
    result
}

// A rejected witness only excludes its declaration. Recheck the complete
// surviving file from scratch before emitting any Hale. Infrastructure and
// import errors must never turn into apparently successful empty results.
fn certify(module: &str, dir: &Path, items: &mut Items, rejected: &mut Rejected) -> Result<String> {
    let header = format!(
        "import HaleTranslationWords\nimport Lean\nimport {}\n\nnamespace HaleTranslation\nset_option linter.unusedSimpArgs false\n",
        lean_name(module)?
    );
    let file = dir.join("Correspondence.lean");
    loop {
        let mut text = header.clone();
        let mut line = text.lines().count() + 1;
        let mut owners = BTreeMap::new();
        for (name, item) in items.iter() {
            let proof = witness(name, item)?;
            for _ in proof.lines() {
                owners.insert(line, name.clone());
                line += 1;
            }
            text.push_str(&proof);
        }
        text.push_str("end HaleTranslation\n");
        fs::write(&file, &text).map_err(io)?;
        let result = check_lean(dir, &file, &targets(items))?;
        if result.status.success() {
            return Ok(text);
        }
        let diagnostic = String::from_utf8_lossy(&result.stdout);
        let mut failed = BTreeSet::new();
        for raw in diagnostic.lines() {
            let Ok(message) = serde_json::from_str::<Value>(raw) else {
                continue;
            };
            if message["severity"] != "error" {
                continue;
            }
            let owner = message["pos"]["line"]
                .as_u64()
                .and_then(|n| owners.get(&(n as usize)));
            let Some(name) = owner else {
                return Err(format!("Lean correspondence check failed: {raw}"));
            };
            failed.insert(name.clone());
        }
        if failed.is_empty() {
            return Err(format!(
                "cannot run Lean correspondence check: {diagnostic}{}",
                String::from_utf8_lossy(&result.stderr)
            ));
        }
        for name in failed {
            items.remove(&name);
            rejected.insert(
                name,
                "Lean could not establish translation correspondence".into(),
            );
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Mode {
    Words,
    Kernel,
    Prove,
}

fn translate(module: &str, roots: &[String], dir: &Path, mode: Mode) -> Result<()> {
    let dump = extract(module, roots, dir, mode != Mode::Words)?;
    if mode != Mode::Words {
        return super::kernel::project(module, roots, dir, &dump, mode == Mode::Prove);
    }
    let rows = word_rows(&dump, roots)?;
    let mut items = Items::new();
    let mut rejected = Rejected::new();
    for (name, d) in &rows {
        // A numeric Name component and a quoted digit string are distinct
        // kernel names even when a display path looks the same.
        if d.components != json!(name.split('.').collect::<Vec<_>>()) {
            rejected.insert(name.clone(), "unsupported structured Lean name".into());
            continue;
        }
        match lean_name(name).and_then(|_| d.lower(&rows)) {
            Ok(item) => {
                items.insert(name.clone(), item);
            }
            Err(reason) => {
                rejected.insert(name.clone(), reason);
            }
        }
    }
    let lowered: BTreeSet<_> = items.keys().cloned().collect();
    let checked = certify(module, dir, &mut items, &mut rejected)?;
    let app = Application::new(&rows, &items)?;
    let src = app.source()?;
    let proofs = roundtrip::check(&src, &app)?;
    let mut declarations = vec![];
    let mut translated = 0;
    for (name, d) in &rows {
        let mut row = json!({"name":name,"components":d.components,"module":d.module,"kind":d.kind,"root":d.root});
        if let Some(item) = items.get(name) {
            if d.root {
                translated += 1;
            }
            row["status"] = json!("translated");
            let id = symbol(name);
            let binding = &app.bindings[&id];
            let locus = &app.tower.loci[binding.owner];
            row["symbol"] = json!(id);
            row["locus"] = json!(locus.symbol);
            row["layer"] = json!(locus.layer);
            row["method"] = json!(binding.method);
            if matches!(binding.body, Body::Claim(_)) {
                row["constitution"] = json!(constitution(binding.owner));
                row["independent_proof"] = proofs
                    .get(&id)
                    .ok_or_else(|| format!("missing proof verdict for {name}"))?
                    .clone();
            }
            row["binders"]=json!(item.parameters.iter().enumerate().map(|(i,(original,ty))|
                json!({"position":i,"lean":original,"source_type":ty.lean(),"hale":format!("p{i}"),"target_type":"Int","representation":if *ty==Scalar::Bool {"equals_one"}else{"bits64"}})
            ).collect::<Vec<_>>());
            row["result"] = match item.translation {
                Translation::Function(t, _) => json!({"source_type":t.lean(),"target_type":"Int"}),
                Translation::Claim(_) => json!({"source_type":"Prop","target_type":"claim"}),
            };
        } else {
            row["status"] = json!("unsupported");
            row["reason"] = json!(rejected[name]);
            row["failure_stage"] = json!(if lowered.contains(name) {
                "correspondence"
            } else {
                "lowering"
            });
        }
        declarations.push(row);
    }
    let report = json!({"schema":1,"mode":"translation","module":module,"roots":roots.len(),
        "translated_roots":translated,"unsupported_roots":roots.len()-translated,
        "proof_reconstructed":false,"expressions_sha256":sha(dump.as_bytes()),"hale_sha256":sha(src.as_bytes()),
        "target_sha256":sha(targets(&items).as_bytes()), "correspondence_sha256":sha(checked.as_bytes()),"declarations":declarations,
        "loci":app.tower.coverage(&app.symbols)});
    fs::write(dir.join("main.hl"), src).map_err(io)?;
    fs::write(dir.join("coverage.json"), format!("{report:#}\n")).map_err(io)?;
    println!(
        "{translated}/{} selected Lean declarations translated, {} unsupported",
        roots.len(),
        roots.len() - translated
    );
    Ok(())
}

pub(super) fn run(args: &[String]) -> Result<()> {
    let (dir, module, roots, mode, check) = match args {
        [flag, opt, m, module, roots @ .., o, dir]
            if flag == "--kernel" && opt == "--prove" && m == "--module" && o == "-o" =>
        {
            (dir, module, roots, Mode::Prove, false)
        }
        [flag, dir, opt, m, module, roots @ ..]
            if flag == "--check-kernel" && opt == "--prove" && m == "--module" =>
        {
            (dir, module, roots, Mode::Prove, true)
        }
        [flag, m, module, roots @ .., o, dir]
            if matches!(flag.as_str(), "--translate" | "--kernel")
                && m == "--module"
                && o == "-o" =>
        {
            (
                dir,
                module,
                roots,
                if flag == "--kernel" {
                    Mode::Kernel
                } else {
                    Mode::Words
                },
                false,
            )
        }
        [flag, dir, m, module, roots @ ..]
            if matches!(flag.as_str(), "--check-translation" | "--check-kernel")
                && m == "--module" =>
        {
            (
                dir,
                module,
                roots,
                if flag == "--check-kernel" {
                    Mode::Kernel
                } else {
                    Mode::Words
                },
                true,
            )
        }
        _ => return Err(USAGE.into()),
    };
    lean_name(module)?;
    if roots.is_empty() {
        return Err(USAGE.into());
    }
    let dir = Path::new(dir);
    if !check {
        fs::create_dir(dir).map_err(io)?;
        return translate(module, roots, &dir.canonicalize().map_err(io)?, mode);
    }

    // Replay only fresh sources, never execute anything in the supplied directory.
    for entry in fs::read_dir(dir).map_err(io)? {
        let path = entry.map_err(io)?.path();
        if path.extension().is_some_and(|ext| ext == "hl")
            && path.file_name().is_some_and(|name| name != "main.hl")
        {
            return Err("unexpected Hale source in translation directory".into());
        }
    }
    let scratch = std::env::temp_dir().join(format!("hale-translation-{}", std::process::id()));
    fs::create_dir(&scratch).map_err(io)?;
    let result = translate(module, roots, &scratch, mode).and_then(|()| {
        let files: &[&str] = if mode != Mode::Words {
            &[
                "Expressions.lean",
                "expressions.jsonl",
                "main.hl",
                "coverage.json",
            ]
        } else {
            &FILES
        };
        let proof_files = if mode == Mode::Prove {
            super::kernel::prove::FILES
        } else {
            &[]
        };
        for file in files.iter().chain(proof_files) {
            if fs::read(dir.join(file)).map_err(io)? != fs::read(scratch.join(file)).map_err(io)? {
                return Err(format!("translation mismatch in {file}"));
            }
        }
        Ok(())
    });
    fs::remove_dir_all(&scratch).map_err(io)?;
    result
}
