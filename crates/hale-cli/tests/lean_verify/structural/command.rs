//! The source entry and the universal refinement are separate evidence.
use super::{check, fs, lake, repo, run, scratch, Path};
use hale_frontend::{
    frontend::LoadMode,
    snapshot::{Config, Snapshot},
    source::Disk,
};
use hale_model::proof::structural::{Op, Program, Value};
use std::process::Command;

#[path = "command/coverage.rs"]
mod coverage;

fn project(dir: &Path, text: &str) -> Program {
    let file = dir.join("main.hl");
    fs::write(&file, text).unwrap();
    let (code, out, err) = run(&["check", "main.hl"], dir);
    assert_eq!(code, 0, "{out} {err}");
    let snap = Snapshot::load(
        &file,
        LoadMode::WholeSeed,
        &Disk,
        Config::check(true, false),
    )
    .ok()
    .unwrap();
    snap.demand_model()
        .unwrap()
        .analyses
        .proof_bodies
        .structural
        .clone()
}

#[test]
fn closed_entry_keeps_each_operand_and_its_resolved_constructor_and_function() {
    use Value::*;
    let source = fs::read_to_string(repo().join("tests/lean/verification/expression.hl")).unwrap();
    let dir = scratch("closed-entry");
    let p = project(&dir, &source);
    let c = p.command.as_ref().unwrap();
    let i = p.symbols["compiled"];
    let r = p.symbols["interpret"];
    let f = p.families.iter().position(|t| t.record == "Expr").unwrap();
    let tag = |name| {
        p.families[f]
            .variants
            .iter()
            .position(|(n, _)| n == name)
            .unwrap()
    };
    let num = |n| Construct(f, tag("Num"), vec![Lit(n)]);
    let tree = Construct(
        f,
        tag("Minus"),
        vec![
            Construct(f, tag("Times"), vec![num(9), num(3)]),
            Construct(f, tag("Plus"), vec![num(6), num(4)]),
        ],
    );
    let printed = Apply(i, vec![tree.clone()]);
    assert_eq!(c.printed, printed);
    assert_eq!(c.equalities, [(printed.clone(), Apply(r, vec![tree]))]);
    assert!(c.order.contains(&r));
    let position = |name: &str| {
        c.order
            .iter()
            .position(|&j| p.functions[j].name == name)
            .unwrap()
    };
    assert!(position("execute") < position("compiled"));
    assert!(position("lower") < position("compiled"));
    let double = source.replace("println(compiled(t));",
        "let answer = compiled(t); std::test::assert_eq_int(answer, 18, \"changed\"); println(-answer);");
    let extra = project(&dir, &double).command.unwrap();
    assert_eq!(
        extra.equalities,
        [c.equalities[0].clone(), (printed.clone(), Lit(18))]
    );
    assert_eq!(
        extra.printed,
        Binary(Op::Sub, Lit(0).into(), printed.into())
    );
    fs::remove_dir_all(dir).unwrap();
}

fn replay(dir: &Path, text: &str, expected: &str) -> String {
    let proof = check(dir, text);
    let manifest: serde_json::Value =
        serde_json::from_slice(&fs::read(dir.join("pkg/MANIFEST.json")).unwrap()).unwrap();
    assert_eq!(
        manifest["structural_projections"][0]["command"],
        "c_0_command"
    );
    assert!(proof.contains("theorem c_0_command : Command.Projects source command commandResult"));
    assert_eq!(
        manifest["structural_projections"][0]["outcome"],
        "c_0_outcome"
    );
    assert!(proof.contains("theorem c_0_outcome : Command.Projects source command specifiedResult"));
    if let Some(lake) = lake() {
        fs::write(
            dir.join("Result.lean"),
            format!(
            "import Proofs\n#eval HaleIR.Equations0.commandResult.map BitVec.toInt == {expected}\n#eval HaleIR.Equations0.specifiedResult.map BitVec.toInt == {expected}\n"
        ),
        )
        .unwrap();
        let done = Command::new(lake)
            .args(["env", "lean", "../Result.lean"])
            .current_dir(dir.join("pkg"))
            .output()
            .unwrap();
        let log = String::from_utf8_lossy(&done.stdout);
        assert!(
            done.status.success() && log.lines().collect::<Vec<_>>() == ["true", "true"],
            "{log}"
        );
    }
    proof
}

#[test]
fn a_failed_check_prevents_printing_even_when_refinement_holds() {
    let dir = scratch("structural-command");
    let source = fs::read_to_string(repo().join("tests/lean/verification/expression.hl")).unwrap();
    let plain = replay(&dir, &source, "some 17");
    let observed = plain
        .lines()
        .find(|s| s.starts_with("def specifiedResult :"))
        .unwrap();
    assert!(
        observed.starts_with("def specifiedResult : Option (BitVec 64) := (some (f"),
        "{observed}"
    );
    assert!(!observed.contains("if "));
    let checked = source.replace("println(compiled(t));",
        "let answer = compiled(t); std::test::assert_eq_int(answer, 17, \"checked\"); println(-answer);");
    let good = replay(&dir, &checked, "some (-17)");
    assert_eq!(good.matches("Command.step (a :=").count(), 2);
    for bad in [
        checked.replace("== interpret(t)", "== interpret(t) + 1"),
        checked.replace("answer, 17", "answer, 18"),
    ] {
        assert_ne!(bad, checked);
        let proof = replay(&dir, &bad, "none");
        assert!(proof.contains("theorem c_0_print_"));
    }
    if let Some(lake) = lake() {
        // The result equation cannot advertise a print if a check failed.
        let proof = fs::read_to_string(dir.join("pkg/Proofs.lean")).unwrap();
        for name in ["commandResult", "specifiedResult"] {
            let result = proof
                .lines()
                .find(|s| s.starts_with(&format!("def {name} :")))
                .unwrap();
            let bad = proof.replace(
                result,
                &format!("def {name} : Option (BitVec 64) := some (0#64)"),
            );
            fs::write(dir.join("Wrong.lean"), bad).unwrap();
            let done = Command::new(&lake)
                .args(["env", "lean", "../Wrong.lean"])
                .current_dir(dir.join("pkg"))
                .output()
                .unwrap();
            let log = String::from_utf8_lossy(&done.stdout);
            assert!(!done.status.success(), "{name}: {log}");
            assert!(
                log.contains("error:") && (name != "commandResult" || log.contains("Command.")),
                "{log}"
            );
        }
    }
    let unsupported = checked.replace("println(-answer);", "println(-answer); println(1);");
    let proof = check(&dir, &unsupported);
    assert!(!proof.contains("theorem c_0_command"));
    assert!(!proof.contains("theorem c_0_outcome"));
    assert!(proof.contains("theorem c_0_projection"));
    assert!(proof.contains("theorem c_0_print_"));
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_recursive_reference_in_its_own_group_preserves_the_actual_print() {
    let dir = scratch("structural-reflexive");
    let source = fs::read_to_string(repo().join("tests/lean/verification/expression.hl"))
        .unwrap()
        .replace("{ compiled };", "{ compiled, interpret };\ngroup self_check = { interpret };")
        .replace("translation: require refines(all machines, interpret);",
            "translation: require refines(all machines, interpret);\n    identical: require refines(all self_check, interpret);")
        .replace("println(compiled(t));", "println(interpret(t));");
    let program = project(&dir, &source);
    let member = program.symbols["compiled"];
    let reference = program.symbols["interpret"];
    let entry = program.command.unwrap();
    assert_eq!(entry.printed, entry.equalities[0].1);
    assert!(matches!(entry.printed, Value::Apply(i, _) if i == reference));

    let proof = replay(&dir, &source, "some 17");
    assert_eq!(super::comparisons_generalizing(&proof, "x1 x2"), 1);
    for i in [member, reference] {
        assert!(proof.contains(&format!("theorem c_0_print_{i}_as_{reference} ")));
    }
    // Both calls return 17. The signed request must retain the callee
    // selected at the actual print, independently of that equality.
    let command = proof
        .lines()
        .find(|line| line.starts_with("def command :"))
        .unwrap();
    let (_, signed) = command.rsplit_once("(.signed ").unwrap();
    assert!(signed.contains(&format!("(.call (.r{reference} ")));
    assert!(!signed.contains(&format!("(.call (.r{member} ")));
    if let Some(lake) = lake() {
        // Redirect only the final request in the proposed code. Reusing
        // the genuine proof must fail at that call even with equal results.
        let body = command.split_once(" := ").unwrap().1;
        let target = signed.replace(&format!("(.r{reference} "), &format!("(.r{member} "));
        let altered = body.replace(signed, &target);
        assert_ne!(altered, body);
        let step = proof
            .lines()
            .find(|line| line.starts_with("  exact (Command.step "))
            .unwrap();
        fs::write(dir.join("Redirected.lean"), format!(
            "import Proofs\nopen HaleIR.Equations0 HaleIR.Structural\nset_option maxRecDepth 4096\nexample : Command.Projects source {altered} commandResult := by\n  unfold commandResult\n{step}\n"
        )).unwrap();
        let result = Command::new(lake)
            .args(["env", "lean", "../Redirected.lean"])
            .current_dir(dir.join("pkg"))
            .output()
            .unwrap();
        let log = String::from_utf8_lossy(&result.stdout);
        assert!(
            !result.status.success()
                && log.contains("Runs source")
                && log.contains(&format!("Request.r{reference} "))
                && log.contains(&format!("Request.r{member} ")),
            "{log}"
        );
    }

    // A reflexive sibling cannot certify a changed machine. The
    // separate reference-only claim remains available.
    let bad = source.replace("peek(pop(s)) - peek(s)", "peek(s) - peek(pop(s))");
    assert_ne!(source, bad);
    let log = super::refuse(&dir, &bad, "violated", &[1]);
    assert!(log.contains("Num(") && log.contains("returns"), "{log}");
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn product_reference_in_its_own_group_survives_dependency_audit() {
    let dir = scratch("product-reflexive");
    let source =
        fs::read_to_string(repo().join("tests/lean/verification/product_command.hl")).unwrap();
    let proof = replay(&dir, &source, "some 8");
    assert!(proof.contains("def entry"));
    if lake().is_some() {
        let (code, out, err) = run(
            &[
                "ingest-lean",
                "--fold-imports",
                "--package",
                "pkg",
                "-o",
                "graph",
            ],
            &dir,
        );
        assert_eq!(code, 0, "{out} {err}");
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_model_outcome_cannot_claim_a_linked_scalar_entry() {
    use serde_json::{json, Value};
    if Command::new("wasm-ld").arg("--version").output().is_err() {
        return;
    }
    let dir = scratch("mixed-command-ownership");
    let fixtures = repo().join("tests/lean/verification");
    let scalar = fs::read_to_string(fixtures.join("positional_bits.hl")).unwrap();
    let structural = fs::read_to_string(fixtures.join("expression.hl")).unwrap();
    let (functions, claims) = scalar.split_once("claims {").unwrap();
    let (laws, _) = claims.split_once('}').unwrap();
    let src = structural.replacen("claims {", &format!("claims {{{laws}"), 1);
    fs::write(dir.join("main.hl"), format!("{functions}{src}")).unwrap();
    let (code, out, err) = run(
        &["build", "main.hl", "--target", "wasm32", "-o", "app.wasm"],
        &dir,
    );
    assert_eq!(code, 0, "{out} {err}");
    let (code, out, err) = run(
        &[
            "verify",
            "main.hl",
            "--target",
            "wasm32",
            "--lean",
            "pkg",
            "--lean-derive",
            "--lean-artifact",
            "app.wasm",
        ],
        &dir,
    );
    assert_eq!(code, 0, "{out} {err}");
    let path = dir.join("pkg/MANIFEST.json");
    let m: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    assert_eq!(m["structural_projections"][0]["outcome"], "c_2_outcome");
    let audit = |target| {
        run(
            &[
                "ingest-lean",
                "--fold-imports",
                "--package",
                "pkg",
                "--artifact",
                "app.wasm",
                "-o",
                target,
            ],
            &dir,
        )
    };
    if lake().is_some() {
        let (code, out, err) = audit("valid");
        assert_eq!(code, 0, "{out} {err}");
        let graph: Value =
            serde_json::from_slice(&fs::read(dir.join("valid/coverage.json")).unwrap()).unwrap();
        assert_eq!(graph["package"]["linked_claims"], 2);
        assert_eq!(graph["package"]["model_only_ordinals"], json!([2]));
        // This valid theorem is already a selected root and has no
        // reserved structural name. Its module is Derivation.
        assert_eq!(m["derivation"]["theorem"], "derivation_checked");
        let mut wrong = m.clone();
        wrong["artifact"]["command"] = json!({"theorem":"derivation_checked",
            "evidence":"instruction-semantics"});
        fs::write(&path, serde_json::to_vec(&wrong).unwrap()).unwrap();
        let (code, out, err) = audit("other-module");
        assert_eq!(code, 1, "{out} {err}");
        assert!(
            err.contains("derivation_checked belongs to module Derivation, expected Artifact"),
            "{err}"
        );
        assert!(!dir.join("other-module/coverage.json").exists());
    }
    // Keep every checked file and the Wasm image byte for byte. Only
    // reassign the manifest's optional proof to a different role.
    for role in ["binding", "command"] {
        let mut altered = m.clone();
        let root = altered["structural_projections"][0]
            .as_object_mut()
            .unwrap()
            .remove("outcome")
            .unwrap();
        if role == "binding" {
            altered["artifact"]["bindings"]
                .as_array_mut()
                .unwrap()
                .push(json!({"ordinal":2,"theorem":root}));
        } else {
            altered["artifact"]["command"] =
                json!({"theorem":root,"evidence":"instruction-semantics"});
        }
        fs::write(&path, serde_json::to_vec(&altered).unwrap()).unwrap();
        let (code, out, err) = audit(role);
        assert_eq!(code, 1, "{out} {err}");
        assert!(err.contains("model proof c_2_outcome"), "{err}");
        assert!(!dir.join(role).join("coverage.json").exists());
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn signed_self_comparisons_replay_inside_the_induction() {
    let dir = scratch("self-guard");
    let source = fs::read_to_string(repo().join("tests/lean/verification/expression.hl")).unwrap();
    let arm = "ExprNode::Num(n) -> ";
    let guarded = source.replacen(
        &format!("{arm}n,"),
        &format!("{arm}if n < n {{ 0 }} else {{ n }},"),
        1,
    );
    assert_ne!(source, guarded);
    let proof = replay(&dir, &guarded, "some 17");
    assert!(proof.contains("Int.lt_irrefl"));
    let bad = guarded.replace("n < n", "n <= n");
    super::refuse(&dir, &bad, "violated", &[]);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn only_equations_covering_the_entry_can_replay_a_distinct_fold() {
    let dir = scratch("structural-fold-command");
    let source =
        fs::read_to_string(repo().join("crates/hale-cli/tests/fixtures/folds/main.hl")).unwrap();
    let last = source
        .lines()
        .find(|line| line.contains("std::test::assert"))
        .unwrap();
    let text = source.replace(last, "    println(collected(row));");
    let proof = replay(&dir, &text, "some 11");
    assert!(proof.contains("theorem c_1_projection"));
    assert!(!proof.contains("theorem c_1_command"));
    assert!(!proof.contains("theorem c_1_outcome"));
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn unsupported_statements_cannot_be_discarded_from_the_entry() {
    let source = fs::read_to_string(repo().join("tests/lean/verification/expression.hl")).unwrap();
    let dir = scratch("closed-entry-refusals");
    let mut expanded = String::from("let x0 = compiled(t);");
    for k in 0..14 {
        expanded.push_str(&format!("let x{} = x{k} + x{k};", k + 1));
    }
    expanded.push_str("println(x14);");
    for altered in [
        source.replace("println(compiled(t));", &expanded),
        source.replace("println(compiled(t));", "println(compiled(t)); println(1);"),
        source.replace(
            "println(compiled(t));",
            "println(compiled(t)); std::test::assert(true, \"after\");",
        ),
        source.replace(
            "println(compiled(t));",
            "let mut n = compiled(t); n = n + 1; println(n);",
        ),
        source.replace("compiled(t) == interpret(t)", "compiled(t) != interpret(t)"),
        source.replace(
            "println(compiled(t));",
            "let unused = noisy(t); println(compiled(t));",
        ) + "\nfn noisy(t: Expr) -> Int { println(1); return compiled(t); }\n",
        source.replace("\"compiler correctness\"", "message()")
            + "\nfn message() -> String { println(1); return \"check\"; }\n",
    ] {
        assert_ne!(altered, source);
        let p = project(&dir, &altered);
        assert!(p.command.is_none(), "{altered}");
        assert!(p.functions[p.symbols["compiled"]].equations.is_ok());
    }
    fs::remove_dir_all(dir).unwrap();
}
