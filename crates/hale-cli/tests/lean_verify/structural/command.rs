//! The source entry and the universal refinement are separate evidence.
use super::{fs, repo, run, scratch, Path};
use hale_frontend::{
    frontend::LoadMode,
    snapshot::{Config, Snapshot},
    source::Disk,
};
use hale_model::proof::structural::{Op, Program, Value};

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
