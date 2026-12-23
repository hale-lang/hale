//! Request identities share Int's storage while retaining their domains.
use super::*;
use hale_model::{
    proof::{meaning::Meaning, Predicate},
    ClaimIr, KeyDomain, KeyValue,
};
use hale_types::proof::{evaluate, Evidence, Refusal};
use std::process::Command;

fn verify(dir: &Path) -> String {
    let (code, out, err) = run(
        &["verify", "main.hl", "--lean", "pkg", "--lean-derive"],
        dir,
    );
    assert_eq!(code, 0, "{out} {err}");
    let m = manifest(dir);
    assert_eq!(m["theorems"].as_array().unwrap().len(), 3);
    if lake().is_some() {
        let (code, out, err) = run(
            &["verify", "main.hl", "--check-lean", "pkg", "--lean-derive"],
            dir,
        );
        assert_eq!(code, 0, "{out} {err}");
    }
    fs::read_to_string(dir.join("pkg/Proofs.lean")).unwrap()
}

#[test]
fn the_full_receipt_depends_on_the_first_message_and_not_only_its_id() {
    let dir = fixture("identity_session.hl", "typed-receipts");
    let src = dir.join("main.hl");
    let source = fs::read_to_string(&src).unwrap();
    let visible = source.replace(
        "println(Int(stamp.serial))",
        "println(Int(stamp.destination))",
    );
    assert_ne!(source, visible);
    fs::write(&src, visible).unwrap();
    let proof = verify(&dir);
    assert!(
        proof.contains("theorem records_0 : HaleHistory.Keyed.Records.Projects record_handler_0")
    );
    assert!(proof.contains("HaleHistory.Keyed.identified _ records_0.keys"));
    assert!(proof.contains(r#"("destination", (.field "lane"))"#));
    let (code, out, err) = run(&["build", "main.hl", "-o", "app"], &dir);
    assert_eq!(code, 0, "{out} {err}");
    // lane 9 on the repeated request must never replace lane 2.
    for (other, want) in [("0", "2\n"), ("8", "2\n3\n")] {
        let observed = Command::new(dir.join("app"))
            .args(["0", other])
            .output()
            .unwrap();
        assert!(observed.status.success());
        assert_eq!(String::from_utf8(observed.stdout).unwrap(), want);
    }
    let Some(lake) = lake() else { return };
    let pkg = dir.join("pkg");
    // Keep the key theorem and all field types intact. An independently
    // altered correlation selector must invalidate its proof dependency.
    let changed = proof.replace(
        r#"(.field "serial"), [("destination""#,
        r#"(.field "alternate"), [("destination""#,
    );
    assert_ne!(changed, proof);
    fs::write(pkg.join("Proofs.lean"), changed).unwrap();
    let checked = Command::new(lake)
        .args(["env", "lean", "Proofs.lean"])
        .current_dir(&pkg)
        .output()
        .unwrap();
    let msg = format!(
        "{}{}",
        String::from_utf8_lossy(&checked.stdout),
        String::from_utf8_lossy(&checked.stderr)
    );
    assert!(
        !checked.status.success()
            && msg.contains("record_handler_0.correlation.read")
            && msg.contains("record_handler_0.key"),
        "{msg}"
    );
}

#[test]
fn nominal_map_proof_and_negative_witness_use_the_declared_domain() {
    let dir = fixture("identity_session.hl", "typed-map");
    let proof = verify(&dir);
    assert!(proof.contains("theorem c_0 : HaleHistory.Keyed.Identified \"RequestId\""));
    let (code, out, err) = run(&["build", "main.hl", "-o", "app"], &dir);
    assert_eq!(code, 0, "{out} {err}");
    for (a, b, want) in [
        ("0", "0", "0\n"),
        ("1", "4294967297", "1\n4294967297\n"),
        ("-1", "9223372036854775807", "-1\n9223372036854775807\n"),
    ] {
        let observed = Command::new(dir.join("app")).args([a, b]).output().unwrap();
        assert!(observed.status.success());
        assert_eq!(String::from_utf8(observed.stdout).unwrap(), want);
    }
    let src = dir.join("main.hl");
    let original = fs::read_to_string(&src).unwrap();
    fs::write(&src, original.replace("serial, session", "serial")).unwrap();
    let (code, out, err) = run(&["verify", "main.hl", "--lean", "pkg"], &dir);
    assert_ne!(code, 0, "{out} {err}");
    assert_eq!(manifest(&dir)["not_emitted"][0]["verdict"], "violated");
    let proof = fs::read_to_string(dir.join("pkg/Proofs.lean")).unwrap();
    assert!(proof.contains("theorem counterexample_0") && !proof.contains("theorem c_0 "));
    assert!(proof.contains("∀ k : Keyed.Identity \"RequestId\""));
    if let Some(lake) = lake() {
        let replay = Command::new(lake)
            .arg("build")
            .current_dir(dir.join("pkg"))
            .output()
            .unwrap();
        assert!(replay.status.success(), "{replay:?}");
    }
}

#[test]
fn typed_set_keeps_high_bits_across_the_host_boundary() {
    let dir = fixture("identity_wasm.hl", "typed-set");
    let proof = verify(&dir);
    assert!(proof.contains("theorem c_2 : HaleHistory.Keyed.Identified \"RequestId\""));
    if Command::new("wasm-ld").arg("--version").output().is_err() {
        return;
    }
    let (code, out, err) = run(
        &["build", "main.hl", "--target", "wasm32", "-o", "app.wasm"],
        &dir,
    );
    assert_eq!(code, 0, "{out} {err}");
    if Command::new("node").arg("--version").output().is_err() {
        return;
    }
    // Suppress the loader's standalone invocation so every run has input.
    let js = r#"
const node = globalThis.process;
globalThis.process = undefined;
const {run} = await import("./app.mjs");
globalThis.process = node;
for (const pair of [[1n,4294967297n],[-9223372036854775808n,9223372036854775807n],[0n,0n]]) {
    const input = pair.flatMap(k => [Number(k >> 32n), Number(k & 4294967295n)]);
    await run(() => ({next_piece: () => input.shift()}));
    if (input.length) throw Error("unused host input");
}
"#;
    let observed = Command::new("node")
        .args(["--input-type=module", "-e", js])
        .current_dir(&dir)
        .output()
        .unwrap();
    assert!(observed.status.success(), "{observed:?}");
    assert_eq!(
        String::from_utf8(observed.stdout).unwrap(),
        "1\n4294967297\n-9223372036854775808\n9223372036854775807\n0\n"
    );
}

#[test]
fn unsupported_handlers_keep_independent_laws() {
    let dir = fixture("identity_session.hl", "typed-adversaries");
    let src = dir.join("main.hl");
    let original = fs::read_to_string(&src).unwrap();
    let check = |text: String, why: &str, verdict: &str| {
        assert_ne!(text, original);
        fs::write(&src, text).unwrap();
        let (code, out, err) = run(&["verify", "main.hl", "--lean", "pkg"], &dir);
        assert_ne!(code, 0, "{out} {err}");
        assert!(err.contains(why), "{err}");
        let m = manifest(&dir);
        assert_eq!(m["theorems"].as_array().unwrap().len(), 2);
        assert_eq!(m["not_emitted"][0]["ordinal"], 0);
        assert_eq!(m["not_emitted"][0]["verdict"], verdict);
    };
    for (from, to) in [
        ("has(ticket)", "has(item.alternate)"),
        (
            "serial: ticket, destination",
            "serial: item.alternate, destination",
        ),
        ("serial: ticket }", "serial: item.alternate }"),
    ] {
        check(
            original.replace(from, to),
            "preserve the incoming serial",
            "uncertified",
        );
    }
    check(
        original.replace(
            "serial: ticket, destination",
            "serial: RequestId(Int(item.lane)), destination",
        ),
        "private per-key",
        "uncertified",
    );
    check(
        original
            .replace(
                "type Stamp { serial: RequestId",
                "type Stamp { serial: Lane",
            )
            .replace(
                "serial: ticket, destination",
                "serial: item.lane, destination",
            ),
        "correlation keys have different types",
        "invalid",
    );
    for (from, to) in [
        ("has(ticket)", "has(item.lane)"),
        ("has(ticket)", "has(Int(ticket))"),
        (
            "serial: ticket, destination",
            "serial: item.lane, destination",
        ),
        ("serial: ticket }", "serial: item.lane }"),
    ] {
        fs::write(&src, original.replace(from, to)).unwrap();
        let (code, out, err) = run(&["check", "main.hl"], &dir);
        assert_ne!(code, 0, "{out} {err}");
        assert!(
            err.contains("identity") || err.contains("identities"),
            "{err}"
        );
    }
}

#[test]
fn both_session_and_restart_refuse_forged_publication_or_storage_domains() {
    use hale_frontend::snapshot::{Config, Snapshot};
    let src =
        fs::read_to_string(repo().join("tests/lean/verification/identity_session.hl")).unwrap();
    let program = hale_syntax::parse_source(&src).unwrap();
    let Ok(snap) = Snapshot::from_program(program, vec![], Config::check(true, false)) else {
        panic!("snapshot")
    };
    let model = snap.demand_model().expect("well typed");
    let table = hale_types::claim_lowering::lower_claims_over(
        &snap.bundle(),
        model,
        snap.demand_law_selection().unwrap(),
    );
    let ClaimIr::Proof(q) = &table.rows[0].law else {
        panic!("session")
    };
    let mut recovery = q.clone();
    recovery.predicate = Predicate::ExactlyOnce("serial".into());
    assert!(matches!(
        evaluate(&table, model, &recovery),
        Err(Refusal::KeyedRestart(_))
    ));
    let (handler, listener) = match &evaluate(&table, model, q).unwrap()[..] {
        [Evidence::KeyedSession {
            handler,
            listener,
            rule,
            ..
        }] => {
            assert_eq!(rule.identity.as_deref(), Some("RequestId"));
            assert_eq!(rule.cell, "Order");
            (*handler, listener.handler)
        }
        _ => panic!("expected keyed session evidence"),
    };
    let open = |m: &hale_model::ApplicationModel| {
        assert!(matches!(evaluate(&table, m, q), Err(Refusal::Missing(_))));
        assert!(matches!(
            evaluate(&table, m, &recovery),
            Err(Refusal::Missing(_))
        ));
    };
    // Test both subject directions, not only the handler's publication.
    for i in 0..model.relations.publishes.len() {
        for domain in [
            None,
            Some(KeyDomain::Unknown),
            Some(KeyDomain::AnyOfType("Int".into())),
            Some(KeyDomain::AnyOfType("Lane".into())),
            Some(KeyDomain::Exact(vec![KeyValue::Int(9)])),
            Some(KeyDomain::IntRange { min: 0, max: 7 }),
        ] {
            let mut m = model.clone();
            m.relations.publishes[i].key_domain = domain;
            open(&m);
        }
    }
    for f in [handler, listener] {
        let mut m = model.clone();
        m.analyses
            .proof_bodies
            .meanings
            .functions
            .get_mut(&f)
            .unwrap()
            .params[0]
            .ty = Meaning::Record("Unrelated".into());
        open(&m);
    }
    for edit in 0..5 {
        let mut m = model.clone();
        let facts = &mut m.analyses.proof_bodies;
        let ledger = facts.keyed_ledgers.get_mut("Warehouse::process").unwrap();
        match edit {
            0 => ledger.index = "lane".into(),
            1 => ledger.identity = Some("Lane".into()),
            2 => {
                facts
                    .meanings
                    .scalars
                    .get_mut("RequestId")
                    .unwrap()
                    .carrier
                    .bits = 32
            }
            3 => facts.meanings.scalars.get_mut("RequestId").unwrap().range = Some((1, 11)),
            _ => {
                facts
                    .meanings
                    .scalars
                    .get_mut("RequestId")
                    .unwrap()
                    .identity = None
            }
        }
        open(&m);
    }
}
