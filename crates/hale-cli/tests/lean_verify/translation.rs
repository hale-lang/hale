//! End-to-end tests use declarations from the project's pinned Lean library.
use super::{lake, repo, run, scratch};
use serde_json::Value;
use std::{
    fs,
    path::{Path, PathBuf},
};

fn project(tag: &str) -> PathBuf {
    let dir = scratch(tag);
    fs::copy(
        repo().join("lean/HaleCore/lean-toolchain"),
        dir.join("lean-toolchain"),
    )
    .unwrap();
    fs::write(
        dir.join("lakefile.toml"),
        "name = \"translation\"\n[[lean_lib]]\nname = \"Overrides\"\n",
    )
    .unwrap();
    dir
}

fn read(dir: &Path, path: &str) -> String {
    fs::read_to_string(dir.join(path)).unwrap()
}

fn report(dir: &Path) -> Value {
    serde_json::from_str(&read(dir, "app/coverage.json")).unwrap()
}

fn row<'a>(report: &'a Value, name: &str) -> &'a Value {
    report["declarations"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["name"] == name)
        .unwrap()
}

#[test]
fn translate_real_declarations_replay_execute_and_reject_changes() {
    if lake().is_none() {
        return;
    }
    let dir = project("translate-words");
    let roots = [
        "Int64.add",
        "Int64.mul",
        "Int64.le_trans",
        "Int64.sub_add_cancel",
        "Nat.add_comm",
    ];
    let mut args = vec!["ingest-lean", "--translate", "--module", "Init"];
    args.extend(roots);
    args.extend(["-o", "app"]);
    let (code, out, err) = run(&args, &dir);
    assert_eq!(code, 0, "{out} {err}");
    let report = report(&dir);
    assert_eq!(report["translated_roots"], 4);
    assert_eq!(report["unsupported_roots"], 1);
    let unsupported = row(&report, "Nat.add_comm");
    assert_eq!(unsupported["status"], "unsupported");
    assert_eq!(unsupported["failure_stage"], "lowering");
    assert!(unsupported.get("independent_proof").is_none());
    assert!(unsupported["reason"].is_string() && unsupported.get("symbol").is_none());
    let trans = row(&report, "Int64.le_trans");
    assert_eq!(trans["binders"].as_array().unwrap().len(), 3);
    assert_eq!(trans["independent_proof"]["verdict"], "holds");
    let add = row(&report, "Int64.add")["symbol"].as_str().unwrap();
    assert_eq!(add, "lean_d_496e7436342e616464");
    let src = read(&dir, "app/main.hl");
    assert!(src.contains("adopt ProofLaw;"));
    assert!(src.contains("theories_are_sealed: require sealed(all theory_loci);"));
    for d in report["declarations"].as_array().unwrap() {
        if d["status"] == "unsupported" {
            assert!(d.get("locus").is_none() && d.get("method").is_none());
            continue;
        }
        let owner = d["locus"].as_str().unwrap();
        let method = d["method"].as_str().unwrap();
        let members: Vec<_> = report["loci"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|l| l["declarations"].as_array().unwrap().contains(&d["symbol"]))
            .collect();
        assert_eq!(members.len(), 1);
        assert_eq!(members[0]["symbol"], owner);
        assert_eq!(members[0]["layer"], d["layer"]);
        assert!(src.contains(&format!("@sealed locus {owner}")));
        assert!(src.contains(&format!("fn {method}(")));
        if d["kind"] == "theorem" {
            let law = d["constitution"].as_str().unwrap();
            assert!(src.contains(&format!("adopt {law};")));
        }
    }
    assert!(src.contains("let tower = LeanTranslation"));
    assert!(src.contains("forall(p0,") && src.contains("implies("));
    for line in read(&dir, "app/expressions.jsonl").lines() {
        let d: Value = serde_json::from_str(line).unwrap();
        assert!(d["nodes"].as_array().unwrap().len() > d["type"].as_u64().unwrap() as usize);
        if d["kind"] == "theorem" {
            assert!(d["value"].is_null());
        }
        if d["kind"] == "def" {
            assert!(d["value"].is_number());
        }
    }
    let mut check = vec![
        "ingest-lean",
        "--check-translation",
        "app",
        "--module",
        "Init",
    ];
    check.extend(roots.iter().rev().copied());
    let (code, out, err) = run(&check, &dir);
    assert_eq!(code, 0, "{out} {err}");
    let (code, out, err) = run(
        &[
            "verify",
            "app/main.hl",
            "--lean",
            "pkg",
            "--lean-derive",
            "--check-lean",
            "pkg",
        ],
        &dir,
    );
    assert_eq!(code, 0, "{out} {err}");
    let manifest: Value = serde_json::from_str(&read(&dir, "pkg/MANIFEST.json")).unwrap();
    let laws = manifest["theorems"].as_array().unwrap();
    assert!(laws.iter().any(|t| t["name"] == "theories_are_sealed"));
    assert!(manifest["not_emitted"].as_array().unwrap().is_empty());
    assert_eq!(manifest["term_proofs"].as_array().unwrap().len(), 2);
    for name in ["Int64.le_trans", "Int64.sub_add_cancel"] {
        assert!(laws
            .iter()
            .any(|t| t["name"] == row(&report, name)["symbol"]));
    }
    // Execute the actual generated body at the signed overflow boundary.
    let (prefix, _) = src.split_once("fn main()").unwrap();
    let plus = row(&report, "Int64.add");
    let owner = plus["locus"].as_str().unwrap();
    let method = plus["method"].as_str().unwrap();
    let laws_owner = trans["locus"].as_str().unwrap();
    let predicate = trans["method"].as_str().unwrap();
    fs::write(
        dir.join("run.hl"),
        format!(
            "{prefix}fn main() {{
        LeanTranslation {{ }};
        let ops = {owner} {{ }};
        let predicates = {laws_owner} {{ }};
        println({add}(9223372036854775807, 1));
        println(ops.{method}(9223372036854775807, 1));
        println(predicates.{predicate}(-3, 0, 5));
    }}\n"
        ),
    )
    .unwrap();
    let (code, out, err) = run(&["run", "run.hl"], &dir);
    assert_eq!(code, 0, "{out} {err}");
    assert_eq!(out.trim(), format!("{0}\n{0}\ntrue", i64::MIN));
    let edited = src.replacen("p0 + p1", "p0 - p1", 1);
    assert_ne!(src, edited);
    fs::write(dir.join("app/main.hl"), edited).unwrap();
    let (code, out, err) = run(&check, &dir);
    assert_ne!(code, 0, "{out} {err}");
    assert!(err.contains("main.hl"), "{err}");
}

#[test]
fn translate_keeps_overloaded_operations_out_of_the_target() {
    let Some(lake) = lake() else {
        return;
    };
    let dir = project("translate-overrides");
    let lake_ok = |args: &[&str]| {
        assert!(std::process::Command::new(&lake)
            .args(args)
            .current_dir(&dir)
            .status()
            .unwrap()
            .success());
    };
    let translate = |out_dir: &str| {
        let (code, out, err) = run(
            &[
                "ingest-lean",
                "--translate",
                "--module",
                "Overrides",
                "swapped",
                "importedAdd",
                "Int64.add",
                "-o",
                out_dir,
            ],
            &dir,
        );
        assert_eq!(code, 0, "{out} {err}");
    };
    // Leave a compiled, older target on Lake's workspace search path.
    // Its stable symbol returns subtraction, so it would mask the error.
    fs::write(
        dir.join("Overrides.lean"),
        "def swapped (a b : BitVec 64) := a - b\ndef importedAdd (a b : Int64) := Int64.add a b\n",
    )
    .unwrap();
    lake_ok(&["build", "Overrides"]);
    translate("old");
    assert!(read(&dir, "old/main.hl").contains("p0 - p1"));
    lake_ok(&[
        "env",
        "lean",
        "-R",
        "old",
        "-o",
        ".lake/build/lib/lean/HaleTranslationWords.olean",
        "old/HaleTranslationWords.lean",
    ]);

    // The new target adds. The source still subtracts via its instance.
    fs::write(dir.join("Overrides.lean"),
        "instance (priority := high) : Add (BitVec 64) := ⟨BitVec.sub⟩\ndef swapped (a b : BitVec 64) := a + b\ndef importedAdd (a b : Int64) := Int64.add a b\n"
    ).unwrap();
    lake_ok(&["build", "Overrides"]);
    translate("app");
    let report = report(&dir);
    assert_eq!(row(&report, "swapped")["status"], "unsupported");
    assert_eq!(row(&report, "Int64.add")["status"], "translated");
    let caller = row(&report, "importedAdd");
    let callee = row(&report, "Int64.add");
    assert_eq!(caller["status"], "translated");
    assert!(caller["layer"].as_u64().unwrap() > callee["layer"].as_u64().unwrap());
    let locus = report["loci"]
        .as_array()
        .unwrap()
        .iter()
        .find(|l| l["symbol"] == caller["locus"])
        .unwrap();
    assert!(locus["callees"]
        .as_array()
        .unwrap()
        .contains(&callee["locus"]));
    let src = read(&dir, "app/main.hl");
    assert!(!src.contains("lean_d_73776170706564"));
    assert!(src.contains("layer_0_no_upward"));
    let (code, out, err) = run(&["verify", "app/main.hl"], &dir);
    assert_eq!(code, 0, "{out} {err}");
}

#[test]
fn translate_rejects_missing_and_duplicate_declarations() {
    if lake().is_none() {
        return;
    }
    let dir = project("translate-selection");
    for (name, out) in [
        ("Int64.add", "duplicate"),
        ("TranslationMissing", "missing"),
    ] {
        let (code, _, err) = run(
            &[
                "ingest-lean",
                "--translate",
                "--module",
                "Init",
                "Int64.add",
                name,
                "-o",
                out,
            ],
            &dir,
        );
        assert_ne!(code, 0, "{err}");
        assert!(!dir.join(out).join("coverage.json").exists());
    }
}

#[test]
fn translate_preserves_assumptions_and_separates_proof_discovery() {
    if lake().is_none() {
        return;
    }
    let dir = project("translate-quantifiers");
    let (code, out, err) = run(
        &[
            "ingest-lean",
            "--translate",
            "--module",
            "Init",
            "Int64.sub_le",
            "Int64.add_eq_left",
            "Bool.eq_false_or_eq_true",
            "UInt64.add",
            "UInt64.le_trans",
            "Int64.minValue",
            "-o",
            "app",
        ],
        &dir,
    );
    assert_eq!(code, 0, "{out} {err}");
    let r = report(&dir);
    for name in [
        "Int64.sub_le",
        "Int64.add_eq_left",
        "Bool.eq_false_or_eq_true",
        "UInt64.add",
        "Int64.minValue",
    ] {
        assert_eq!(
            row(&r, name)["status"],
            "translated",
            "{name}: {}",
            row(&r, name)
        );
    }
    assert_eq!(row(&r, "UInt64.le_trans")["status"], "unsupported");
    assert_eq!(
        row(&r, "Bool.eq_false_or_eq_true")["binders"][0]["representation"],
        "equals_one"
    );
    let src = read(&dir, "app/main.hl");
    let sub = row(&r, "Int64.sub_le")["symbol"].as_str().unwrap();
    let clause = src.split_once(sub).unwrap().1.split_once(';').unwrap().0;
    assert_eq!(clause.matches("implies(").count(), 2);
    assert_eq!(clause.matches("forall(").count(), 2);
    assert!(clause.contains("0 <= p1") && clause.contains("p1 <= p0"));
    assert!(clause.contains("p0 - p1"));
    let original = read(&dir, "app/Correspondence.lean");
    assert!(original.contains("type_of% @_root_.«Int64».«sub_le»"));
    assert!(original.contains("HaleTranslationWords.boolInputs"));
    // Same ordinal and machine-readable diagnostic as ordinary verification.
    // The proof engine can improve without changing the translation.
    let (code, out, err) = run(&["verify", "app/main.hl", "--lean", "pkg"], &dir);
    assert!(matches!(code, 0 | 1), "{out} {err}");
    let manifest: Value = serde_json::from_str(&read(&dir, "pkg/MANIFEST.json")).unwrap();
    let proof = &row(&r, "Int64.sub_le")["independent_proof"];
    let held = manifest["theorems"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["name"] == sub);
    if let Some(law) = held {
        assert_eq!(proof["verdict"], "holds");
        assert_eq!(proof["ordinal"], law["ordinal"]);
    } else {
        let open = manifest["not_emitted"]
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["name"] == sub)
            .unwrap();
        assert_eq!(proof["ordinal"], open["ordinal"]);
        assert_eq!(proof["verdict"], open["verdict"]);
        assert_eq!(proof["diagnostic"], open["proof"]);
    }
}

#[test]
fn translate_all_unsupported_keeps_inventory_without_fictitious_theories() {
    if lake().is_none() {
        return;
    }
    let dir = project("translate-empty");
    let (code, out, err) = run(
        &[
            "ingest-lean",
            "--translate",
            "--module",
            "Init",
            "Nat.add_comm",
            "-o",
            "app",
        ],
        &dir,
    );
    assert_eq!(code, 0, "{out} {err}");
    let r = report(&dir);
    assert_eq!(row(&r, "Nat.add_comm")["status"], "unsupported");
    assert!(r["loci"].as_array().unwrap().is_empty());
    assert!(!read(&dir, "app/main.hl").contains("adopt ProofLaw"));
    let (code, out, err) = run(&["verify", "app/main.hl"], &dir);
    assert_eq!(code, 0, "{out} {err}");
}

#[test]
fn kernel_preserves_scoped_terms_and_rejects_tampering() {
    if lake().is_none() {
        return;
    }
    let dir = project("kernel-graph");
    let roots = ["Int64.sub_le", "List.rotateLeft", "Nat.rec", "Fin.ext"];
    let mut args = vec!["ingest-lean", "--kernel", "--module", "Init"];
    args.extend(roots);
    args.extend(["-o", "app"]);
    let (code, out, err) = run(&args, &dir);
    assert_eq!(code, 0, "{out} {err}");

    let r = report(&dir);
    assert_eq!(r["mode"], "kernel");
    assert_eq!(r["schema"], 1);
    assert_eq!(r["proof_reconstructed"], false);
    assert_eq!(r["structural_roundtrip"], true);
    assert_eq!(r["typed_roots"], roots.len());
    assert_eq!(r["declarations"].as_array().unwrap().len(), roots.len());
    let src = read(&dir, "app/main.hl");
    assert!(src.contains("type ExprId = distinct Int;"));
    assert!(src.contains("ref_type_occurrence: UseId("));
    assert!(src.contains("type KernelContext {"));
    let dump = read(&dir, "app/expressions.jsonl");
    let graphs: Vec<Value> = dump
        .lines()
        .map(|s| serde_json::from_str(s).unwrap())
        .collect();
    assert_eq!(graphs.len(), roots.len());
    for name in roots {
        let d = row(&r, name);
        assert_eq!(d["status"], "typed", "{d}");
        assert!(d["kernel_error"].is_null() && d["layer"].is_u64());
        let owner = d["locus"].as_str().unwrap();
        let method = d["method"].as_str().unwrap();
        assert!(src.contains(&format!("@sealed locus {owner}")));
        let record = d["record"].as_str().unwrap();
        assert!(src.contains(&format!("fn {method}() -> {record}")));

        let g = graphs.iter().find(|g| g["name"] == name).unwrap();
        let uses = g["occurrences"].as_array().unwrap();
        let nodes = g["nodes"].as_array().unwrap();
        let root = &uses[g["type_occurrence"].as_u64().unwrap() as usize];
        assert_eq!(root["expr"], g["type"]);
        assert_eq!(root["context"], 0);
        assert!(!g["contexts"].as_array().unwrap().is_empty());
        match name {
            "Nat.rec" => {
                assert_eq!(g["num_params"], 0);
                assert_eq!(g["num_indices"], 0);
                assert_eq!(g["num_motives"], 1);
                assert_eq!(g["num_minors"], 2);
                assert_eq!(g["k"], false);
                for field in ["recursor_rules", "rule_roots", "rule_occurrences"] {
                    assert_eq!(g[field].as_array().unwrap().len(), 2);
                }
                for (i, ctor) in ["Nat.zero", "Nat.succ"].into_iter().enumerate() {
                    let rule = &g["recursor_rules"][i];
                    assert_eq!(rule["constructor"]["name"], ctor);
                    assert_eq!(rule["fields"], i);
                    let rhs = g["rule_roots"][i].as_u64().unwrap() as usize;
                    let id = g["rule_occurrences"][i].as_u64().unwrap() as usize;
                    assert_eq!(nodes[rhs]["op"], "lam");
                    assert_eq!(uses[id]["expr"], rhs);
                    assert_eq!(uses[id]["context"], 0);
                }
            }
            "List.rotateLeft" => {
                assert!(g["value_occurrence"].is_u64());
                // One shared de Bruijn index has different types in different scopes.
                assert!(uses.iter().any(|a| {
                    let id = a["expr"].as_u64().unwrap() as usize;
                    nodes[id]["op"] == "bvar"
                        && uses.iter().any(|b| {
                            a["expr"] == b["expr"]
                                && a["context"] != b["context"]
                                && a["type"] != b["type"]
                        })
                }));
            }
            _ => {
                assert_eq!(g["kind"], "theorem");
                assert!(g["value"].is_null() && g["value_occurrence"].is_null());
                let proofs = uses.iter().filter(|u| u["proof_binder"] == true).count();
                assert_eq!(proofs, if name == "Fin.ext" { 1 } else { 2 });
            }
        }
    }

    let mut check = vec!["ingest-lean", "--check-kernel", "app", "--module", "Init"];
    check.extend(roots.iter().rev().copied());
    let (code, out, err) = run(&check, &dir);
    assert_eq!(code, 0, "{out} {err}");
    for (file, original, before, after) in [
        ("main.hl", &src, "proof_binder: true", "proof_binder: false"),
        ("expressions.jsonl", &dump, "\"context\":0", "\"context\":1"),
    ] {
        let edited = original.replacen(before, after, 1);
        assert_ne!(original, &edited);
        let path = dir.join("app").join(file);
        fs::write(&path, edited).unwrap();
        let (code, out, err) = run(&check, &dir);
        assert_ne!(code, 0, "{out} {err}");
        assert!(err.contains(file), "{err}");
        fs::write(path, original).unwrap();
    }
}

// Exercise both selection and replay. Each invocation starts a fresh Lean
// compiler and the second must not execute the first directory's sources.
fn recover_indices(project: &Path, module: &str, roots: &[&str], expected: &[&str]) -> PathBuf {
    let dir = scratch(&format!("index-recovery-{module}"));
    let output = dir.join("app");
    let mut args = vec!["ingest-lean", "--kernel", "--prove", "--module", module];
    args.extend(roots);
    args.extend(["-o", output.to_str().unwrap()]);
    let (code, out, err) = run(&args, project);
    assert_eq!(code, 0, "{out} {err}");
    let coverage = report(&dir);
    assert_eq!(coverage["typed_roots"], roots.len());
    assert_eq!(coverage["index_proofs"]["proved"], expected.len());
    assert_eq!(coverage["proof_reconstructed"], false);
    let proof = read(&dir, "app/HaleKernelProofs.lean");
    assert!(proof.starts_with("import Lean\nnamespace HaleKernelProofs\n"));
    for &name in expected {
        let r = row(&coverage, name);
        assert_eq!(r["correspondence"]["corresponds"], true, "{r}");
        assert_eq!(r["independent_proof"]["verdict"], "holds");
        assert_eq!(
            r["correspondence"]["candidate"],
            r["independent_proof"]["theorem"]
        );
        assert!(!proof.contains(name));
    }
    let mut check = vec![
        "ingest-lean",
        "--check-kernel",
        output.to_str().unwrap(),
        "--prove",
        "--module",
        module,
    ];
    check.extend(roots.iter().rev().copied());
    let (code, out, err) = run(&check, project);
    assert_eq!(code, 0, "{out} {err}");
    dir
}

#[test]
fn exact_index_proofs_do_not_consume_word_projections_or_input_proofs() {
    if lake().is_none() {
        return;
    }
    let p = project("index-module");
    let names = [
        "Nat.add_assoc",
        "Nat.le_refl",
        "Nat.mul_add",
        "Fin.val_lt_of_le",
    ];
    let dir = recover_indices(&p, "Init", &names, &[names[0], names[1], names[3]]);
    let report = report(&dir);
    assert_eq!(row(&report, names[2])["failure_stage"], "projection");
    assert!(row(&report, names[2]).get("independent_proof").is_none());
    let output = dir.join("app");
    let survey = [
        "ingest-lean",
        "--survey-kernel",
        "app/expressions.jsonl",
        "-o",
        "survey.jsonl",
    ];
    let (code, out, err) = run(&survey, &dir);
    assert_eq!(code, 0, "{out} {err}");
    let rows: Vec<Value> = read(&dir, "survey.jsonl")
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(rows.len(), 4);
    for r in rows {
        assert_eq!(r["correspondence"], "unchecked");
        assert!(r.get("independent_proof").is_none());
        assert_eq!(r["representation"], "typed");
        if r["name"] == names[2] {
            assert_eq!(r["failure_stage"], "projection");
            // Both factors of n * (m + k) are supported. The refusal
            // belongs to multiplication itself, including after the sum.
            assert_eq!(r["reason"], "unsupported term: HMul.hMul");
            assert_eq!(r["reason"], row(&report, names[2])["reason"]);
        } else {
            assert_eq!(r["candidate"], true);
        }
    }
    assert_ne!(run(&survey, &dir).0, 0);
    // A valid proof at the wrong ordinal must not count for the source.
    let compile = std::process::Command::new(lake().unwrap())
        .current_dir(&p)
        .args(["env", "lean", "-R"])
        .arg(&output)
        .arg("-o")
        .arg(output.join("HaleKernelProofs.olean"))
        .arg(output.join("HaleKernelProofs.lean"))
        .status()
        .unwrap();
    assert!(compile.success());
    let rotated = output.join("rotated.json");
    let comparison = std::process::Command::new(lake().unwrap())
        .current_dir(&p)
        .args(["env", "lean", "--run"])
        .arg(output.join("KernelReplay.lean"))
        .arg(&output)
        .arg(&rotated)
        .args(["Init", "Nat.add_assoc", "Nat.le_refl", "Fin.val_lt_of_le"])
        .status()
        .unwrap();
    assert!(comparison.success());
    let rows: Vec<Value> = serde_json::from_str(&fs::read_to_string(rotated).unwrap()).unwrap();
    assert_eq!(rows.len(), 3);
    assert!(rows.iter().all(|r| r["corresponds"] == false));
    // Replaying the bundle regenerates candidates before comparing files.
    fs::write(output.join("HaleKernelProofs.lean"), "").unwrap();
    let mut check = vec![
        "ingest-lean",
        "--check-kernel",
        output.to_str().unwrap(),
        "--prove",
        "--module",
        "Init",
    ];
    check.extend(names);
    let (code, out, err) = run(&check, &p);
    assert_ne!(code, 0, "{out}");
    assert!(err.contains("HaleKernelProofs.lean"), "{err}");
}

#[test]
#[ignore = "requires HALE_RIEMANN_PROJECT pointing at the pinned, built Lake project"]
fn recover_real_finite_index_statements() {
    let project =
        PathBuf::from(std::env::var_os("HALE_RIEMANN_PROJECT").expect("trusted project checkout"));
    let revision = std::process::Command::new("git")
        .current_dir(&project)
        .args(["rev-parse", "HEAD"])
        .output()
        .unwrap();
    assert!(revision.status.success());
    assert_eq!(
        String::from_utf8(revision.stdout).unwrap().trim(),
        "cd181234705059a5719c24808d66945e79a23cab"
    );
    let roots = [
        "New.eq_of_eq_rev",
        "New.odd_of_eq_rev",
        "New.Seesaw.ne_rev_of_not_odd",
        // Meta-level unification declines a domain that the kernel
        // accepts here. Its statement is outside the index fragment.
        "New.Data.nonempty_unitarySignFrameY",
    ];
    let dir = recover_indices(&project, "Main", &roots, &roots[..3]);
    let coverage = report(&dir);
    let other = row(&coverage, roots[3]);
    assert_eq!(other["status"], "typed");
    assert_eq!(other["failure_stage"], "projection");
    let source = read(&dir, "app/HaleKernelProofs.lean");
    assert!(!source.contains("import Main") && !source.contains("BitVec"));
    assert_eq!(source.matches("theorem proof_").count(), 3);
}

#[test]
fn structural_plans_check_polymorphic_types_and_reject_changed_terms() {
    let Some(lake) = lake() else { return };
    let dir = project("structural-plans");
    let (code, out, err) = run(
        &[
            "ingest-lean",
            "--kernel",
            "--module",
            "Init",
            // Each conversion fits its own budget. Together these used
            // to exhaust a thread's allowance before the reflexive cases.
            "Int8.mul_neg",
            "Int8.neg_mul",
            "Int16.mul_neg",
            "Int16.neg_mul",
            "Int32.mul_neg",
            "Int32.neg_mul",
            "Int64.mul_neg",
            "Int64.neg_mul",
            "List.nil_append",
            "List.append_nil",
            "Nat.add_zero",
            "Nat.zero_add",
            "Nat.le_refl",
            "-o",
            "app",
        ],
        &dir,
    );
    assert_eq!(code, 0, "{out} {err}");
    let (code, out, err) = run(
        &[
            "ingest-lean",
            "--plan-structural",
            "app/expressions.jsonl",
            "-o",
            "plans.jsonl",
        ],
        &dir,
    );
    assert_eq!(code, 0, "{out} {err}");
    let replay = |file: &str| {
        std::process::Command::new(&lake)
            .current_dir(&dir)
            .args(["env", "lean", "--run"])
            .arg(repo().join("lean/Verification/StructuralReplay.lean"))
            .args(["Init", file, "results.jsonl"])
            .output()
            .unwrap()
    };
    let res = replay("plans.jsonl");
    assert!(res.status.success(), "{res:?}");
    let rows = |file: &str| {
        read(&dir, file)
            .lines()
            .map(|l| serde_json::from_str::<Value>(l).unwrap())
            .collect::<Vec<_>>()
    };
    let checked = rows("results.jsonl");
    assert_eq!(checked.len(), 13);
    let reversed = read(&dir, "plans.jsonl")
        .lines()
        .rev()
        .collect::<Vec<_>>()
        .join("\n");
    fs::write(dir.join("reversed.jsonl"), reversed).unwrap();
    let res = replay("reversed.jsonl");
    assert!(res.status.success(), "{res:?}");
    let mut backwards = rows("results.jsonl");
    backwards.reverse();
    assert_eq!(checked, backwards, "a verdict depended on request order");
    for r in &checked {
        assert_eq!(r["correspondence"], true);
        let name = r["name"].as_str().unwrap();
        assert_ne!(r["recovery"]["status"], "exhausted heartbeats", "{name}");
        let holds = matches!(name, "List.nil_append" | "Nat.add_zero");
        assert_eq!(r["recovery"]["status"] == "holds", holds, "{r}");
    }
    let plans = rows("plans.jsonl");
    let original = plans
        .iter()
        .find(|r| r["name"] == "List.nil_append")
        .unwrap();
    assert!(!original["level_params"].as_array().unwrap().is_empty());
    let mut bad = original.clone();
    bad["plan"]["attempts"] = serde_json::json!([{"op":"constant","name":"List.nil_append"}]);
    fs::write(dir.join("wrong.jsonl"), bad.to_string()).unwrap();
    assert!(!replay("wrong.jsonl").status.success());
    let mut changed = original.clone();
    let root = changed["type"].as_u64().unwrap() as usize;
    changed["nodes"][root]["name"] = serde_json::json!("different");
    changed["nodes"][root]["components"] = serde_json::json!(["different"]);
    fs::write(dir.join("wrong.jsonl"), changed.to_string()).unwrap();
    assert!(!replay("wrong.jsonl").status.success());
    let mut forged = plans
        .iter()
        .find(|r| r["name"] == "Nat.le_refl")
        .unwrap()
        .clone();
    forged.as_object_mut().unwrap().remove("plan");
    forged["refusal"] = serde_json::json!("holds");
    fs::write(dir.join("wrong.jsonl"), forged.to_string()).unwrap();
    assert!(!replay("wrong.jsonl").status.success());
}

#[test]
fn structural_local_proofs_compose_scoped_slots_and_reject_wrong_paths() {
    let Some(lake) = lake() else { return };
    let dir = project("structural-local");
    let cases = [
        ("imp_self", "iff"),
        ("ge_iff_le", "iff"),
        ("List.lt_toArray", "iff"),
        ("imp_false", "iff"),
        ("Eq.symm", "chain"),
        ("Eq.trans", "chain"),
        ("congrArg", "congr"),
        ("And.comm", "iff"),
        ("Or.intro_left", "or"),
    ];
    let mut args = vec!["ingest-lean", "--kernel", "--module", "Init"];
    args.extend(cases.iter().map(|(name, _)| *name));
    args.extend(["Nat.le_iff_lt_or_eq", "-o", "app"]);
    let (code, out, err) = run(&args, &dir);
    assert_eq!(code, 0, "{out} {err}");
    let (code, out, err) = run(
        &[
            "ingest-lean",
            "--plan-structural",
            "app/expressions.jsonl",
            "-o",
            "requests",
        ],
        &dir,
    );
    assert_eq!(code, 0, "{out} {err}");
    let replay = || {
        std::process::Command::new(&lake)
            .current_dir(&dir)
            .args(["env", "lean", "--run"])
            .arg(repo().join("lean/Verification/StructuralReplay.lean"))
            .args(["Init", "requests", "answers"])
            .output()
            .unwrap()
    };
    let first = replay();
    assert!(first.status.success(), "{first:?}");
    let rows = |file: &str| {
        read(&dir, file)
            .lines()
            .map(|l| serde_json::from_str::<Value>(l).unwrap())
            .collect::<Vec<_>>()
    };
    let checked = rows("answers");
    let miss = checked
        .iter()
        .find(|r| r["name"] == "Nat.le_iff_lt_or_eq")
        .unwrap();
    assert_ne!(miss["recovery"]["status"], "holds", "{miss}");
    assert!(miss["recovery"]["proof"].is_null());
    assert!(rows("requests")
        .iter()
        .any(|r| r["name"] == "Nat.le_iff_lt_or_eq" && r["plan"]["attempts"][0]["op"] == "iff"));
    for (n, op) in cases {
        let r = checked.iter().find(|r| r["name"] == n).unwrap();
        assert_eq!(r["recovery"]["status"], "holds", "{r}");
        assert_eq!(r["recovery"]["proof"]["op"], op, "{r}");
        if n == "imp_self" {
            assert_eq!(r["recovery"]["proof"]["b"]["proof"]["op"], "hyp");
        }
        assert_eq!(
            r["recovery"]["statement_theorems_in_term"],
            serde_json::json!([]),
            "{r}"
        );
    }
    let mut wrong = rows("requests")
        .into_iter()
        .find(|r| r["name"] == "Eq.trans")
        .unwrap();
    wrong["plan"]["attempts"] = serde_json::json!([{"op":"chain","path":[[4,false],[5,true]]}]);
    fs::write(dir.join("requests"), wrong.to_string()).unwrap();
    assert!(!replay().status.success());
    let valid = serde_json::json!({"op":"chain","path":[[4,false],[5,false]]});
    wrong["plan"]["attempts"] = serde_json::json!([valid, valid, valid]);
    fs::write(dir.join("requests"), wrong.to_string()).unwrap();
    assert!(String::from_utf8_lossy(&replay().stderr).contains("too many attempts"));
    wrong["plan"]["attempts"] = serde_json::json!([valid]);
    wrong["plan"]["telescope"][4] = serde_json::json!("arg");
    fs::write(dir.join("requests"), wrong.to_string()).unwrap();
    assert!(String::from_utf8_lossy(&replay().stderr).contains("invalid equality slot"));
    wrong["plan"]["telescope"][4] = serde_json::json!("hyp");
    let mut deep = serde_json::json!({"op":"truth"});
    for _ in 0..32 {
        deep = serde_json::json!({"op":"intro","proof":deep});
    }
    wrong["plan"]["attempts"] = serde_json::json!([deep]);
    fs::write(dir.join("requests"), wrong.to_string()).unwrap();
    assert!(String::from_utf8_lossy(&replay().stderr).contains("instruction depth"));
}
