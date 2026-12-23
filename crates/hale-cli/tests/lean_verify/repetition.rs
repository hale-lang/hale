use super::{lake, repo, run, scratch};
use serde_json::Value;
use std::{fs, path::Path};

fn emit(dir: &Path) -> Value {
    let (code, out, err) = run(&["verify", "main.hl", "--lean", "pkg"], dir);
    assert_eq!(code, 0, "{out} {err}");
    assert!(out.contains("@idempotent methods"), "{out}");
    if lake().is_some() {
        let (code, out, err) = run(&["verify", "main.hl", "--check-lean", "pkg"], dir);
        assert_eq!(code, 0, "{out} {err}");
        assert!(out.contains("@idempotent methods"), "{out}");
    }
    serde_json::from_slice(&fs::read(dir.join("pkg/MANIFEST.json")).unwrap()).unwrap()
}

fn row<'a>(report: &'a Value, name: &str) -> &'a Value {
    report["idempotency"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["method"] == name)
        .unwrap_or_else(|| panic!("{name} missing from {report}"))
}

#[test]
fn immediate_repetition_compares_every_field_and_allows_different_replies() {
    let dir = scratch("repo-repetition");
    let fixture = repo().join("tests/lean/regressions/repetition.hl");
    fs::copy(&fixture, dir.join("main.hl")).unwrap();
    let (code, out, err) = run(&["run", "main.hl"], &dir);
    assert_eq!(code, 0, "{out} {err}");
    let m = emit(&dir);
    let proofs = fs::read_to_string(dir.join("pkg/Proofs.lean")).unwrap();
    assert!(m["theorems"].as_array().unwrap().is_empty());
    assert_eq!(m["idempotency"].as_array().unwrap().len(), 10);
    for (name, status) in [
        ("replace", "proved"),
        ("raise_to", "proved"),
        ("reset", "proved"),
        ("add", "refuted"),
        ("shift", "refuted"),
        ("rare", "unresolved"),
        ("create", "proved"),
        ("put", "proved"),
        ("remove", "proved"),
        ("fail_after_write", "assumed"),
    ] {
        let r = row(&m, &format!("Slot::{name}"));
        assert_eq!(r["status"], status, "{r}");
        assert_eq!(r["owner"], 0);
        let id = r["function"].as_u64().unwrap();
        match status {
            "proved" | "refuted" => {
                let sign = if status == "proved" { "" } else { "not_" };
                let root = format!("{sign}idempotent_{id}");
                assert_eq!(r["theorem"], root);
                assert!(proofs.contains(&format!("theorem {root} : ")), "{proofs}");
                assert!(proofs.contains(&format!("HaleRetry.idempotent method_{id}")));
                assert_eq!(
                    r["fields"],
                    serde_json::json!(["occupied", "key", "amount"])
                );
            }
            _ => {
                assert!(r["theorem"].is_null() && r["reason"].is_string());
                if status == "assumed" {
                    assert!(!proofs.contains(&format!("def method_{id} ")));
                } else {
                    assert_eq!(r["projection_theorem"], format!("method_projection_{id}"));
                }
            }
        }
    }
    assert_eq!(
        row(&m, "Slot::add")["counterexample"]["arguments"],
        serde_json::json!([1])
    );
    assert!(proofs.contains("some x2"), "the old amount is returned");
    // Returning the new rather than the old amount leaves the same
    // post-state and still satisfies repetition. Only the independent
    // typed execution of the saved local detects the changed reply.
    if let Some(lake) = lake() {
        let package = dir.join("pkg");
        let forged = proofs.replacen("some x2)", "some x3)", 1);
        assert_ne!(forged, proofs);
        fs::write(dir.join("WrongReply.lean"), forged).unwrap();
        let result = std::process::Command::new(lake)
            .args(["env", "lean", "../WrongReply.lean"])
            .current_dir(package)
            .output()
            .unwrap();
        assert!(!result.status.success(), "a stale reply was accepted");
        let log = String::from_utf8_lossy(&result.stdout);
        let id = row(&m, "Slot::replace")["function"].as_u64().unwrap();
        let proof = format!("theorem writes_checked_{id} :");
        let line = proofs.lines().position(|l| l.starts_with(&proof)).unwrap() + 1;
        assert!(
            log.lines().any(|l| l.contains("error:")
                && (line..=line + 2).any(|n| l.contains(&format!("WrongReply.lean:{n}:")))),
            "{log}"
        );
    }
    // A forged status changes only the manifest. A successful Lake
    // build of the unmodified definitions must not validate it.
    let mut forged = m.clone();
    forged["idempotency"][0]["status"] = Value::from("assumed");
    let path = dir.join("pkg/MANIFEST.json");
    let original = fs::read(&path).unwrap();
    fs::write(&path, serde_json::to_vec(&forged).unwrap()).unwrap();
    let (code, _, err) = run(&["verify", "main.hl", "--check-lean", "pkg"], &dir);
    assert_eq!(code, 1, "{err}");
    assert!(err.contains("stale proof inputs"), "{err}");
    fs::write(path, original).unwrap();
    let changed = fs::read_to_string(fixture).unwrap().replace(
        "self.amount = x;\n        return old;",
        "self.amount = self.amount + x;\n        return old;",
    );
    fs::write(dir.join("main.hl"), changed).unwrap();
    let (code, _, _) = run(&["verify", "main.hl", "--lean-check", "pkg"], &dir);
    assert_ne!(code, 0, "old proof after a method body changed");
    let (code, _, err) = run(&["verify", "main.hl", "--check-lean", "pkg"], &dir);
    assert_eq!(code, 1, "{err}");
    assert!(err.contains("stale proof inputs"), "{err}");
}

#[test]
fn guarded_methods_keep_failure_evidence_even_when_repetition_fails() {
    let dir = scratch("guarded-retry");
    let fixture = repo().join("tests/lean/regressions/guarded_repetition.hl");
    fs::copy(fixture, dir.join("main.hl")).unwrap();
    let (code, out, err) = run(&["run", "main.hl"], &dir);
    assert_eq!(code, 0, "{out} {err}");
    let m = emit(&dir);
    let r = row(&m, "Shelf::revise");
    assert_eq!(r["status"], "proved");
    assert_eq!(
        r["rejections"],
        serde_json::json!(["Fault::Missing", "Fault::Taken"])
    );
    assert_eq!(r["arguments"], serde_json::json!(["pair.id", "pair.value"]));
    assert_eq!(r["reply_fields"], serde_json::json!(["id", "value"]));
    // The update alone increments the amount. A second successful
    // call would change state, but the admission check forbids it.
    let gate = row(&m, "Shelf::close_once");
    assert_eq!(gate["status"], "proved", "{gate}");
    let bad = row(&m, "Shelf::drift");
    assert_eq!(bad["status"], "refuted");
    assert!(bad["failure_theorem"].is_string());
    assert_ne!(bad["counterexample"]["arguments"], serde_json::json!([0]));
    let late = row(&m, "Shelf::late");
    assert_eq!(late["status"], "assumed");
    assert!(late["failure_theorem"].is_null());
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
        let graph: Value =
            serde_json::from_slice(&fs::read(dir.join("graph/coverage.json")).unwrap()).unwrap();
        let roots = graph["roots"].as_array().unwrap();
        assert!(roots.contains(&bad["theorem"]));
        assert!(roots.contains(&bad["failure_theorem"]));
        assert!(roots.contains(&bad["projection_theorem"]));
        assert!(roots.contains(&r["projection_theorem"]));
    }
}

#[test]
fn proof_selection_uses_each_resolved_receiver_and_checks_discarded_calls() {
    let dir = scratch("repo-methods");
    let fixture = fs::read_to_string(repo().join("tests/lean/regressions/repetition.hl")).unwrap();
    let start = fixture.find("@repo(Item)").unwrap();
    let end = fixture.find("fn main()").unwrap();
    let other = fixture[start..end]
        .replace("Slot", "Archive")
        .replace(
            "let old = self.amount;",
            "let skipped = external(x); let old = self.amount;",
        )
        .replace("@idempotent\n    fn add(", "@not_idempotent\n    fn add(");
    let other = other.replace(
        "fn reset(x: Int) {",
        r#"fn swap() {
            let k = self.key;
            self.key = self.amount;
            self.amount = k;
        }
        @effects(is: { mutates(Item) }) @idempotent
        fn set_pair(k: Int, amount: Int) -> Int {
            let old = self.key;
            self.amount = k * amount - self.key + self.key;
            self.key = k;
            return old;
        }
        @effects(is: { mutates(Item) }) @idempotent
        fn wide(k: Int) {
            self.key = k + 9223372036854775807;
            self.amount = self.key * k;
        }
        @effects(is: { mutates(Item) }) @idempotent
        fn cancel() {
            self.amount = self.amount + 9223372036854775807 - (9223372036854775806 + 1);
        }
        @effects(is: { mutates(Item) }) @idempotent
        fn reset(x: Int) {"#,
    );
    let source = format!("{fixture}\nfn external(x: Int) -> Int {{ return x; }}\n{other}");
    fs::write(dir.join("main.hl"), source).unwrap();
    let m = emit(&dir);
    let a = row(&m, "Archive::replace");
    let b = row(&m, "Slot::replace");
    assert_ne!(a["function"], b["function"]);
    assert_ne!(a["owner"], b["owner"]);
    assert_eq!(a["status"], "assumed");
    assert_eq!(b["status"], "proved");
    assert_eq!(row(&m, "Archive::set_pair")["status"], "proved");
    assert_eq!(row(&m, "Archive::wide")["status"], "proved");
    // The original offsets cancel. A counterexample for independent
    // abstract values must never refute the concrete operation.
    assert_eq!(row(&m, "Archive::cancel")["status"], "unresolved");
    assert_eq!(row(&m, "Archive::swap")["status"], "refuted");
    assert_eq!(
        row(&m, "Archive::swap")["counterexample"]["arguments"],
        serde_json::json!([])
    );
    assert!(!m["idempotency"]
        .as_array()
        .unwrap()
        .iter()
        .any(|r| r["method"] == "Archive::add"));
}

#[test]
fn lifecycle_segments_follow_typed_calls_and_keep_the_private_write() {
    let dir = scratch("lifecycle-pairs");
    let source = fs::read_to_string(repo().join("tests/lean/verification/settings.hl")).unwrap();
    let project = |source: &str, derive: bool| {
        fs::write(dir.join("main.hl"), source).unwrap();
        let mut args = vec!["verify", "main.hl", "--lean", "pkg"];
        if derive {
            args.push("--lean-derive");
        }
        let (code, out, err) = run(&args, &dir);
        assert_eq!(code, 0, "{out} {err}");
        serde_json::from_slice::<Value>(&fs::read(dir.join("pkg/MANIFEST.json")).unwrap()).unwrap()
    };
    let base = project(&source, false);
    assert!(base.get("lifecycle_pairs").is_none());
    let m = project(&source, true);
    let pairs = m["lifecycle_pairs"].as_array().unwrap();
    assert_eq!(pairs.len(), 2);
    let handler = &row(&m, "Panel::apply")["function"];
    for (pair, site, request, ordinal) in [(&pairs[0], 0, 18, 0), (&pairs[1], 9, 27, 5)] {
        assert_eq!(pair["function"], *handler);
        assert_eq!(pair["first_site"], site);
        assert_eq!(pair["second_site"], site + 1);
        assert_eq!(pair["ordinal"], ordinal);
        assert_eq!(pair["request"], request);
        assert_eq!(pair["receiver"], serde_json::json!(["panel"]));
        assert!(pair["second_reply"].is_u64());
    }
    assert!(pairs[0]["first_reply"].is_u64());
    assert!(pairs[0]["increment"].is_null());
    assert!(pairs[1]["first_reply"].is_null());
    assert_eq!(
        pairs[1]["increment"],
        serde_json::json!({"path":["journal_cursor"],"by":1})
    );
    assert_ne!(pairs[0]["slot"], pairs[1]["slot"]);
    if let Some(lake) = lake() {
        let (code, out, err) = run(
            &["verify", "main.hl", "--lean-derive", "--check-lean", "pkg"],
            &dir,
        );
        assert_eq!(code, 0, "{out} {err}");
        // Keep the method and its two call edges intact. Only the
        // projection of the reached caller segment changes.
        let pkg = dir.join("pkg");
        let proofs = fs::read_to_string(pkg.join("Proofs.lean")).unwrap();
        let name = pairs[1]["theorem"].as_str().unwrap();
        let trace = format!("lifecycleTrace_{}", pairs[1]["hook"]);
        let (_, rest) = proofs.split_once(&format!("def {trace} :")).unwrap();
        let (definition, _) = rest
            .split_once("\nopen HaleCore.Retry.Lifecycle in")
            .unwrap();
        let (_, rest) = proofs.split_once(&format!("theorem {name} :")).unwrap();
        let theorem = rest.lines().take(5).collect::<Vec<_>>().join("\n");
        let mut bad = String::from("import Proofs\nopen HaleCore HaleCore.Retry.Lifecycle\n");
        let mut lines = vec![];
        for (i, (before, after)) in [
            ("(27 : BitVec 64)", "(18 : BitVec 64)"),
            ("[\"journal_cursor\"]", "[\"panel\"]"),
            (".discard, none", "(.bind 1), none"),
            ("⟨10, ", "⟨11, "),
        ]
        .iter()
        .enumerate()
        {
            let altered = definition.replacen(before, after, 1);
            assert_ne!(definition, altered);
            let changed = format!("altered{i}");
            bad.push_str(&format!("def {changed} :{altered}\n"));
            lines.push(bad.lines().count() + 4);
            bad.push_str(&format!("example :{}\n", theorem.replace(&trace, &changed)));
        }
        fs::write(dir.join("Forged.lean"), bad).unwrap();
        let result = std::process::Command::new(lake)
            .args(["env", "lean", "../Forged.lean"])
            .current_dir(pkg)
            .output()
            .unwrap();
        assert!(!result.status.success());
        let log = String::from_utf8_lossy(&result.stdout);
        for line in lines {
            assert!(
                log.lines()
                    .any(|l| l.contains("error:") && l.contains(&format!("Forged.lean:{line}:"))),
                "{log}"
            );
        }
    }
    for changed in [
        source.replace(
            "receipt = self.panel.apply(update)",
            "receipt = self.panel.apply(request)",
        ),
        source.replace(
            "self.journal_cursor = self.journal_cursor + 1;",
            "std::test::assert(true, \"barrier\");",
        ),
        source.replace(
            "self.journal_cursor = self.journal_cursor + 1;",
            "self.panel.store.level = 0;",
        ),
    ] {
        assert_ne!(source, changed);
        let altered = project(&changed, true);
        assert_eq!(altered["lifecycle_pairs"].as_array().unwrap().len(), 1);
        assert_eq!(altered["lifecycle_pairs"][0]["request"], 18);
        assert_eq!(altered["term_proofs"], m["term_proofs"]);
    }
    fs::remove_dir_all(dir).unwrap();
}

fn audit_calls(dir: &Path, output: &str) -> (i32, String, String) {
    run(
        &[
            "ingest-lean",
            "--fold-imports",
            "--package",
            "pkg",
            "-o",
            output,
        ],
        dir,
    )
}

#[test]
fn reported_calls_must_describe_the_imported_segment() {
    if lake().is_none() {
        return;
    }
    let dir = scratch("reported-segment");
    fs::copy(
        repo().join("tests/lean/verification/settings.hl"),
        dir.join("main.hl"),
    )
    .unwrap();
    let (code, out, err) = run(
        &["verify", "main.hl", "--lean", "pkg", "--lean-derive"],
        &dir,
    );
    assert_eq!(code, 0, "{out} {err}");
    let manifest = dir.join("pkg/MANIFEST.json");
    let m: Value = serde_json::from_slice(&fs::read(&manifest).unwrap()).unwrap();
    let (code, out, err) = audit_calls(&dir, "good");
    assert_eq!(code, 0, "{out} {err}");
    let report: Value =
        serde_json::from_slice(&fs::read(dir.join("good/coverage.json")).unwrap()).unwrap();
    assert_eq!(report["package"]["lifecycle_pairs"], m["lifecycle_pairs"]);

    // The two real calls and all import roots stay intact. Each change
    // in isolation passes the structural inventory.
    use serde_json::json;
    for (i, (key, value)) in [
        ("/request", json!(28)),
        ("/ordinal", json!(0)),
        ("/first_reply", json!(900)),
        ("/receiver", json!(["other"])),
        ("/increment/by", json!(-1)),
        ("/increment/path", json!(["not_the_cursor"])),
    ]
    .into_iter()
    .enumerate()
    {
        let mut edited = m.clone();
        let old = edited["lifecycle_pairs"][1].pointer_mut(key).unwrap();
        assert_ne!(*old, value);
        *old = value;
        fs::write(&manifest, serde_json::to_vec(&edited).unwrap()).unwrap();
        let output = format!("bad{i}");
        let (code, out, err) = audit_calls(&dir, &output);
        assert_ne!(code, 0, "{key}: {out} {err}");
        assert!(
            err.contains("lifecycle rows do not match the imported calls"),
            "{key}: {err}"
        );
        assert!(!dir.join(output).join("coverage.json").exists());
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn lifecycle_uses_a_restricted_scalar_callers_own_repetition_proof() {
    let dir = scratch("lifecycle-scalar");
    let holder = fs::read_to_string(repo().join("tests/lean/verification/holder.hl")).unwrap();
    let (holder, _) = holder.split_once("fn main()").unwrap();
    let (definitions, claims) = holder.split_once("claims {").unwrap();
    let original = format!(
        r#"{definitions}
main locus Reader {{
    claims {{{claims}
    params {{ cell: Holder = Holder {{ }}; }}
    run() {{
        let arg = -7;
        let a = self.cell.read(arg);
        let b = self.cell.read(arg);
        std::test::assert(a == 4096 && b == 4096, "substitutions");
    }}
}}
fn main() {{ Reader {{ }}; }}
"#
    );
    let restricted = original
        .replace("self.take(q) or 2", "self.take(q - q) or 4096")
        .replace("choose(q == 0, 2, old(number) + q)", "4096")
        .replace("number == old(number) + q", "number == old(number)");
    for (src, proven) in [(original, false), (restricted, true)] {
        fs::write(dir.join("main.hl"), src).unwrap();
        let (code, out, err) = run(
            &["verify", "main.hl", "--lean", "pkg", "--lean-derive"],
            &dir,
        );
        assert_eq!(code, 0, "{out} {err}");
        let m: Value =
            serde_json::from_slice(&fs::read(dir.join("pkg/MANIFEST.json")).unwrap()).unwrap();
        assert_eq!(m.get("lifecycle_pairs").is_some(), proven, "{m}");
        if proven {
            assert_eq!(m["lifecycle_pairs"][0]["request"], -7);
            assert_eq!(
                m["lifecycle_pairs"][0]["receiver"],
                serde_json::json!(["cell"])
            );
            let (code, out, err) = run(&["run", "main.hl"], &dir);
            assert_eq!(code, 0, "{out} {err}");
            if lake().is_some() {
                let (code, out, err) = run(
                    &["verify", "main.hl", "--lean-derive", "--check-lean", "pkg"],
                    &dir,
                );
                assert_eq!(code, 0, "{out} {err}");
                let (code, out, err) = audit_calls(&dir, "scalar");
                assert_eq!(code, 0, "{out} {err}");
            }
        }
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn handler_repetition_follows_the_derived_edges_and_needs_the_leaf_proof() {
    let dir = scratch("forwarded-request");
    let source = fs::read_to_string(repo().join("tests/lean/verification/settings.hl")).unwrap();
    fs::write(dir.join("main.hl"), &source).unwrap();
    let (code, out, err) = run(
        &["verify", "main.hl", "--lean", "pkg", "--lean-derive"],
        &dir,
    );
    assert_eq!(code, 0, "{out} {err}");
    let m: Value =
        serde_json::from_slice(&fs::read(dir.join("pkg/MANIFEST.json")).unwrap()).unwrap();
    let apply = row(&m, "Panel::apply");
    let commit = row(&m, "Panel::commit");
    let install = row(&m, "Register::install");
    assert_eq!(apply["callee"], commit["function"]);
    assert_eq!(commit["callee"], install["function"]);
    assert_eq!(apply["arguments"], serde_json::json!(["change.level"]));
    assert_eq!(apply["reply_field"], "previous");
    assert_eq!(commit["child"], "store");
    let transfers = m["saturation"]["states"]
        .as_array()
        .unwrap()
        .iter()
        .find(|state| state["locus"] == "Panel")
        .unwrap()["induction"]["transfers"]
        .as_array()
        .unwrap();
    assert_eq!(transfers.len(), 2);
    for caller in [apply, commit] {
        let hop = transfers
            .iter()
            .find(|hop| hop["function"] == caller["function"])
            .unwrap();
        assert!(hop.get("rejections").is_none());
        let session = &hop["retry"]["session"];
        assert_eq!(session["operation"], install["function"]);
        assert_eq!(session["status"], "conditional");
        assert_eq!(session["provider"], caller["storage"]["history"]["reports"]);
        assert_eq!(caller["status"], "proved", "{caller}");
        assert_eq!(
            caller["fields"],
            serde_json::json!(["store.present", "store.key", "store.level"])
        );
        assert_eq!(caller["edge_source"], "full");
        assert_eq!(caller["storage"]["status"], "conditional");
        assert_eq!(caller["storage"]["operation"], install["function"]);
        let evidence = &caller["storage"]["history"];
        assert_eq!(evidence["status"], "conditional");
        assert_eq!(
            evidence["reports"],
            format!("reports_{}", caller["function"])
        );
        assert_eq!(
            evidence["theorem"],
            format!("history_{}", caller["function"])
        );
        assert_eq!(
            caller["storage"]["theorem"],
            format!("after_commit_{}", caller["function"])
        );
    }
    if let Some(lake) = lake() {
        let (code, out, err) = run(
            &["verify", "main.hl", "--lean-derive", "--check-lean", "pkg"],
            &dir,
        );
        assert_eq!(code, 0, "{out} {err}");
        let package = dir.join("pkg");
        // Change only the manifest. The leaf is an earlier proof and
        // reachable from the caller, but it is not its direct dependency.
        let path = package.join("MANIFEST.json");
        let original = fs::read(&path).unwrap();
        let mut swapped = m.clone();
        let operation = swapped["idempotency"]
            .as_array_mut()
            .unwrap()
            .iter_mut()
            .find(|r| r["function"] == apply["function"])
            .unwrap();
        operation["storage"]["operation"] = row(&m, "Register::remove")["function"].clone();
        fs::write(&path, serde_json::to_vec(&swapped).unwrap()).unwrap();
        let (code, out, err) = run(
            &[
                "ingest-lean",
                "--fold-imports",
                "--package",
                "pkg",
                "-o",
                "wrong-store",
            ],
            &dir,
        );
        assert_eq!(code, 1, "{out} {err}");
        assert!(err.contains("invalid storage evidence"), "{err}");
        assert!(!dir.join("wrong-store/coverage.json").exists());

        // A store's state-only evidence cannot stand in for a proof
        // accounting for replies and effects through the whole call path.
        let mut incomplete = m.clone();
        let operation = incomplete["idempotency"]
            .as_array_mut()
            .unwrap()
            .iter_mut()
            .find(|r| r["function"] == apply["function"])
            .unwrap();
        operation["storage"]["history"]["theorem"] = apply["storage"]["theorem"].clone();
        fs::write(&path, serde_json::to_vec(&incomplete).unwrap()).unwrap();
        let (code, out, err) = run(
            &[
                "ingest-lean",
                "--fold-imports",
                "--package",
                "pkg",
                "-o",
                "no-reply",
            ],
            &dir,
        );
        assert_eq!(code, 1, "{out} {err}");
        assert!(err.contains("invalid history evidence"), "{err}");

        let mut bypass = m.clone();
        let rows = bypass["idempotency"].as_array_mut().unwrap();
        let caller = rows
            .iter_mut()
            .find(|r| r["function"] == apply["function"])
            .unwrap();
        caller["callee"] = install["function"].clone();
        fs::write(&path, serde_json::to_vec(&bypass).unwrap()).unwrap();
        let (code, out, err) = run(
            &[
                "ingest-lean",
                "--fold-imports",
                "--package",
                "pkg",
                "-o",
                "audit",
            ],
            &dir,
        );
        assert_eq!(code, 1, "{out} {err}");
        assert!(err.contains("direct callee mismatch"), "{err}");
        assert!(!dir.join("audit/coverage.json").exists());
        fs::write(path, original).unwrap();
        let proofs = fs::read_to_string(package.join("Proofs.lean")).unwrap();
        let id = &apply["function"];
        let observation = m["method_projections"]
            .as_array()
            .unwrap()
            .iter()
            .find(|v| v["function"] == *id)
            .unwrap();
        let view = &observation["retry"];
        let expected = format!("lost_retry_{id}");
        assert_eq!(view["lost_retry"], expected);
        let private = &view["history"]["internal"];
        assert_eq!(private["status"], "conditional");
        assert_eq!(private["theorem"], format!("private_history_{id}"));
        assert!(observation["fields"]
            .as_array()
            .unwrap()
            .iter()
            .all(|f| f != "journal_cursor"));
        // A lost acknowledgement does not license the old receipt on
        // the retry. Change only the visible answer in the model witness.
        let retry = format!("(Functional.method_{id} (Functional.method_{id} s x).1 x).2");
        let stale = format!("(Functional.method_{id} s x).2");
        let altered = proofs.replacen(&retry, &stale, 1);
        assert_ne!(proofs, altered);
        fs::write(package.join("StaleReceipt.lean"), &altered).unwrap();
        let check = std::process::Command::new(&lake)
            .args(["env", "lean", "StaleReceipt.lean"])
            .current_dir(&package)
            .output()
            .unwrap();
        assert!(
            !check.status.success(),
            "the prior answer was accepted on retry"
        );
        let message = String::from_utf8_lossy(&check.stdout);
        let line = proofs.lines().position(|l| l.contains(&retry)).unwrap() + 2;
        assert!(
            message.contains(&format!("StaleReceipt.lean:{line}:")),
            "{message}"
        );

        // Move the refusal trace to the completed branch of only the
        // private-history theorem. The same frame proof still has to
        // preserve each ordered event.
        let start = proofs
            .find(&format!("theorem private_history_{id} "))
            .unwrap();
        let (before, body) = proofs.split_at(start);
        let altered = body.replacen(
            &format!("(emit ∘ pack_{id})"),
            &format!("(stopped ∘ pack_{id})"),
            1,
        );
        assert_ne!(body, altered);
        fs::write(
            package.join("ChangedEvents.lean"),
            format!("{before}{altered}"),
        )
        .unwrap();
        let check = std::process::Command::new(&lake)
            .args(["env", "lean", "ChangedEvents.lean"])
            .current_dir(&package)
            .output()
            .unwrap();
        assert!(!check.status.success(), "a wrong event route was accepted");
        let message = String::from_utf8_lossy(&check.stdout);
        let line = before.lines().count()
            + body
                .lines()
                .position(|l| l.contains("exact h.reindex"))
                .unwrap()
            + 1;
        assert!(
            message.contains(&format!("ChangedEvents.lean:{line}:")),
            "{message}"
        );
        let edge = format!(
            "⟨.calls, {}, {}, none⟩",
            apply["function"], commit["function"]
        );
        let forged = proofs.replace(
            &edge,
            &format!(
                "⟨.calls, {}, {}, none⟩",
                apply["function"], install["function"]
            ),
        );
        assert_ne!(forged, proofs);
        fs::write(package.join("Forged.lean"), forged).unwrap();
        let result = std::process::Command::new(lake)
            .args(["env", "lean", "Forged.lean"])
            .current_dir(&package)
            .output()
            .unwrap();
        assert!(
            !result.status.success(),
            "a fabricated direct call bypassed the seam"
        );
        assert!(
            String::from_utf8_lossy(&result.stdout).contains("decide"),
            "{result:?}"
        );
    }
    // A wrong receipt in ordinary Hale violates only its own contract.
    // The request and actual writes still repeat and the effect claims hold.
    let changed_reply = source.replace("previous: prior }", "previous: prior + 1 }");
    fs::write(dir.join("main.hl"), changed_reply).unwrap();
    let (code, out, err) = run(
        &["verify", "main.hl", "--lean-derive", "--lean", "bad-reply"],
        &dir,
    );
    assert_ne!(code, 0, "{out} {err}");
    let receipt: Value =
        serde_json::from_slice(&fs::read(dir.join("bad-reply/MANIFEST.json")).unwrap()).unwrap();
    assert_eq!(receipt["theorems"].as_array().unwrap().len(), 5);
    assert_eq!(receipt["not_emitted"][0]["ordinal"], 3);
    assert_eq!(receipt["not_emitted"][0]["verdict"], "violated");
    assert_eq!(receipt["term_proofs"], serde_json::json!([2, 4, 5]));
    for name in ["Register::install", "Panel::commit", "Panel::apply"] {
        assert_eq!(row(&receipt, name)["status"], "proved");
    }

    // Recompute on the same request with a changing key. The old
    // theorem, the annotation, and the two graph claims cannot rescue it.
    let broken = source.replace("self.key = 7;", "self.key = self.key + 1;");
    fs::write(dir.join("main.hl"), broken).unwrap();
    let (code, _, _) = run(
        &["verify", "main.hl", "--lean-derive", "--lean-check", "pkg"],
        &dir,
    );
    assert_ne!(code, 0);
    let (code, out, err) = run(&["verify", "main.hl", "--lean", "changed"], &dir);
    assert_ne!(code, 0, "{out} {err}");
    let m: Value =
        serde_json::from_slice(&fs::read(dir.join("changed/MANIFEST.json")).unwrap()).unwrap();
    assert_eq!(row(&m, "Register::install")["status"], "refuted");
    assert_eq!(m["theorems"].as_array().unwrap().len(), 5);
    assert_eq!(m["not_emitted"][0]["ordinal"], 4);
    assert_eq!(m["not_emitted"][0]["verdict"], "violated");
    assert_eq!(m["term_proofs"], serde_json::json!([2, 3, 5]));
    assert_eq!(m["method_projections"].as_array().unwrap().len(), 3);
    assert!(m["method_projections"]
        .as_array()
        .unwrap()
        .iter()
        .all(|r| r["retry"].is_null()));
    for name in ["Panel::commit", "Panel::apply"] {
        assert_eq!(row(&m, name)["status"], "unresolved");
        assert!(row(&m, name)["theorem"].is_null());
    }
}

#[test]
fn rejected_call_selects_the_captured_fallback_before_resuming_the_handler() {
    let dir = scratch("guarded-handler");
    let source = fs::read_to_string(repo().join("tests/lean/verification/lease.hl")).unwrap();
    fs::write(dir.join("main.hl"), &source).unwrap();
    let (code, out, err) = run(&["run", "main.hl"], &dir);
    assert_eq!(code, 0, "{out} {err}");
    let m = emit(&dir);
    assert_eq!(m["term_proofs"], serde_json::json!([0, 1, 2, 3, 4, 5]));
    let state = m["saturation"]["states"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["locus"] == "Kiosk")
        .unwrap();
    assert_eq!(state["writes"], 8);
    assert_eq!(state["commits"], 3);
    assert!(state["inferred"]
        .as_array()
        .unwrap()
        .iter()
        .any(|p| p == "(store.present <= capacity)"));
    assert_eq!(m["saturation"]["strengthened"][0]["ordinal"], 5);
    let leaf = row(&m, "Vault::reserve");
    let mapped = row(&m, "Kiosk::open");
    let id = &mapped["function"];
    assert_eq!(
        leaf["rejections"],
        serde_json::json!(["Failure::Full", "Failure::Missing"])
    );
    assert_eq!(mapped["rejection_handler"], format!("adapt_{id}"));
    for method in ["Kiosk::open", "Kiosk::forward", "Kiosk::submit"] {
        let r = row(&m, method);
        assert_eq!(r["storage"]["operation"], leaf["function"]);
        assert_eq!(r["storage"]["history"]["status"], "conditional");
        assert_eq!(r["status"], "proved");
    }
    let checked = m["method_projections"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["function"] == *id)
        .unwrap();
    assert_eq!(checked["rejection_handler"], mapped["rejection_handler"]);
    assert_eq!(checked["retry"]["agreement"], format!("retry_view_{id}"));
    assert_eq!(
        checked["retry"]["theorem"],
        format!("functional_retry_{id}")
    );
    if let Some(lake) = lake() {
        let package = dir.join("pkg");
        let proofs = fs::read_to_string(package.join("Proofs.lean")).unwrap();
        let undo = format!("def unpack_{id} ");
        let original = proofs.lines().find(|l| l.starts_with(&undo)).unwrap();
        // Duplicate the first parent field in place of the first child
        // field. The operation and every application claim are unchanged.
        let altered = original.replacen("s.1.1, s.2.1,", "s.1.1, s.1.1,", 1);
        assert_ne!(original, altered);
        let wrong = proofs.replacen(original, &altered, 1);
        fs::write(dir.join("WrongView.lean"), wrong).unwrap();
        let result = std::process::Command::new(lake)
            .args(["env", "lean", "../WrongView.lean"])
            .current_dir(package)
            .output()
            .unwrap();
        let log = String::from_utf8_lossy(&result.stdout);
        assert!(!result.status.success(), "lost field was accepted");
        let root = format!("theorem retry_view_{id} ");
        let line = proofs.lines().position(|l| l.starts_with(&root)).unwrap() + 1;
        assert!(
            log.lines().any(|l| l.contains("error:")
                && (line..=line + 3).any(|n| l.contains(&format!("WrongView.lean:{n}:")))),
            "{log}"
        );
    }

    let changed = |from: &str, to: &str| {
        let src = source.replace(from, to);
        assert_ne!(src, source);
        fs::write(dir.join("main.hl"), src).unwrap();
        let (code, out, err) = run(&["verify", "main.hl", "--lean", "alt"], &dir);
        assert_ne!(code, 0, "{out} {err}");
        serde_json::from_slice::<Value>(&fs::read(dir.join("alt/MANIFEST.json")).unwrap()).unwrap()
    };
    let mismatched = changed("value + 10", "value + 11");
    assert_eq!(
        mismatched["term_proofs"],
        serde_json::json!([1, 2, 3, 4, 5])
    );
    assert_eq!(mismatched["not_emitted"][0]["verdict"], "violated");
    assert_eq!(row(&mismatched, "Kiosk::submit")["status"], "proved");
    // The final reservation is unchanged. A repaired intermediate
    // write or an independently callable removal can break induction.
    for (from, to, verdict) in [
        (
            "self.present = 1;\n        self.key = 7;",
            "self.present = 9; self.present = 1; self.key = 7;",
            "uncertified",
        ),
        ("self.present = 0;", "self.present = 10;", "uncertified"),
        (
            "let p = Kiosk { };",
            "let p = Kiosk { capacity: -1 };",
            "violated",
        ),
    ] {
        let bad = changed(from, to);
        assert_eq!(bad["term_proofs"], serde_json::json!([0, 1, 2, 3, 4]));
        assert_eq!(bad["not_emitted"][0]["ordinal"], 5);
        assert_eq!(bad["not_emitted"][0]["verdict"], verdict);
        assert_eq!(row(&bad, "Kiosk::submit")["status"], "proved");
    }
    let late = changed(
        "self.quantity = quantity;",
        "self.quantity = quantity; if quantity == 1 { fail Failure::Full; }",
    );
    assert_eq!(row(&late, "Vault::reserve")["status"], "assumed");
    assert_eq!(row(&late, "Kiosk::submit")["status"], "unresolved");
    assert!(row(&late, "Kiosk::submit")["storage"].is_null());
    assert_eq!(row(&late, "Vault::create")["status"], "proved");
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn discover_service_repetition_without_a_repository_or_marker() {
    let dir = scratch("ordinary-retry");
    let source = fs::read_to_string(repo().join("tests/lean/verification/thermostat.hl")).unwrap();
    let verify = |src: &str, expected| {
        fs::write(dir.join("main.hl"), src).unwrap();
        let (code, out, err) = run(
            &["verify", "main.hl", "--lean", "pkg", "--lean-derive"],
            &dir,
        );
        assert_eq!(code, expected, "{out} {err}");
        assert!(!out.contains("@idempotent methods"), "{out}");
        serde_json::from_slice::<Value>(&fs::read(dir.join("pkg/MANIFEST.json")).unwrap()).unwrap()
    };
    let m = verify(&source, 0);
    let (code, out, err) = run(&["run", "main.hl"], &dir);
    assert_eq!(code, 0, "{out} {err}");
    assert!(m["idempotency"].is_null());
    assert_eq!(m["term_proofs"], serde_json::json!([0, 1, 2, 3]));
    let rows = &m["inferred_repetition"];
    assert_eq!(rows[0]["method"], "Dial::raise_to");
    assert_eq!(rows[0]["status"], "proved");
    assert_eq!(rows[1]["method"], "Console::adjust");
    assert_eq!(rows[1]["status"], "proved");
    assert_eq!(rows[1]["storage"]["operation"], rows[0]["function"]);
    let history = &rows[1]["storage"]["history"];
    assert_eq!(history["status"], "conditional");
    assert_eq!(history["events"]["refused"], "stopped");
    assert_eq!(
        history["uncommitted_rejection"],
        format!("admission_{}", rows[0]["function"])
    );
    if lake().is_some() {
        let (code, out, err) = run(
            &["verify", "main.hl", "--lean-derive", "--check-lean", "pkg"],
            &dir,
        );
        assert_eq!(code, 0, "{out} {err}");
        let (code, out, err) = run(
            &[
                "ingest-lean",
                "--fold-imports",
                "--package",
                "pkg",
                "-o",
                "audit",
            ],
            &dir,
        );
        assert_eq!(code, 0, "{out} {err}");
        let graph: Value =
            serde_json::from_slice(&fs::read(dir.join("audit/coverage.json")).unwrap()).unwrap();
        let roots = graph["roots"].as_array().unwrap();
        assert!(roots.contains(&history["theorem"]));
        let retry = &m["method_projections"][1]["retry"];
        assert!(roots.contains(&retry["theorem"]));
        assert!(roots.contains(&retry["history"]["theorem"]));
        assert!(roots.contains(&retry["invocations"]));
        let leaf = &m["method_projections"][0]["retry"];
        assert!(roots.contains(&leaf["invocations"]));
        assert_eq!(retry["history"]["status"], "conditional");
        assert_eq!(retry["history"]["provider"], history["reports"]);

        // A simulation of ordered effects cannot substitute the completed
        // trace for the refused trace, even if the receiver never changed.
        let pkg = dir.join("pkg");
        let code = fs::read_to_string(pkg.join("Proofs.lean")).unwrap();
        let id = &rows[1]["function"];
        let altered = code.replacen(
            &format!("(stopped ∘ pack_{id})"),
            &format!("(emit ∘ pack_{id})"),
            1,
        );
        assert_ne!(code, altered);
        fs::write(pkg.join("WrongTrace.lean"), altered).unwrap();
        let check = std::process::Command::new(lake().unwrap())
            .args(["env", "lean", "WrongTrace.lean"])
            .current_dir(&pkg)
            .output()
            .unwrap();
        assert!(
            !check.status.success(),
            "an arbitrary refusal trace was accepted"
        );
        let failure = String::from_utf8_lossy(&check.stdout);
        let proof = format!("exact h.reindex retry_view_{id}.repack");
        let line = code.lines().position(|l| l.contains(&proof)).unwrap() + 1;
        assert!(
            failure.contains(&format!("WrongTrace.lean:{line}:")),
            "{failure}"
        );

        // Replacing the initial reply with that of a second invocation
        // preserves the post-state. It must fail the exact history check.
        let actual =
            format!("HaleCore.Retry.Invocations Functional.invoke_{id} Functional.method_{id}");
        let second = format!(
            "HaleCore.Retry.Invocations Functional.invoke_{id} (fun s x => Functional.method_{id} (Functional.method_{id} s x).1 x)"
        );
        let altered = code.replacen(&actual, &second, 1);
        assert_ne!(code, altered);
        fs::write(pkg.join("WrongFirst.lean"), altered).unwrap();
        let check = std::process::Command::new(lake().unwrap())
            .args(["env", "lean", "WrongFirst.lean"])
            .current_dir(&pkg)
            .output()
            .unwrap();
        assert!(
            !check.status.success(),
            "another initial reply was accepted"
        );
        let failure = String::from_utf8_lossy(&check.stdout);
        let line = code.lines().position(|l| l.contains(&actual)).unwrap() + 2;
        assert!(
            failure.contains(&format!("WrongFirst.lean:{line}:")),
            "{failure}"
        );

        let mut wrong = m.clone();
        wrong["method_projections"][1]["retry"]["history"]["provider"] =
            rows[0]["storage"]["history"]["reports"].clone();
        fs::write(
            pkg.join("MANIFEST.json"),
            serde_json::to_vec(&wrong).unwrap(),
        )
        .unwrap();
        let (code, out, err) = run(
            &["ingest-lean", "--package", "pkg", "-o", "wrong-provider"],
            &dir,
        );
        assert_eq!(code, 1, "{out} {err}");
        assert!(err.contains("invalid functional history"), "{err}");
    }

    let altered = source.replace("or change.fallback;", "or change.goal;");
    let bad = verify(&altered, 1);
    assert_eq!(bad["term_proofs"], serde_json::json!([1, 2, 3]));
    assert_eq!(bad["inferred_repetition"][1]["status"], "proved");
    let drift = source.replace(
        "if self.peak < v { self.peak = v; }",
        "self.peak = self.peak + 1;",
    );
    let bad = verify(&drift, 1);
    assert_eq!(bad["inferred_repetition"][0]["status"], "refuted");
    assert!(bad["inferred_repetition"][0]["failure_theorem"].is_string());
    assert_eq!(bad["inferred_repetition"][1]["status"], "unresolved");
    assert_eq!(bad["term_proofs"], serde_json::json!([0, 2]));
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn an_admission_test_selects_both_the_count_and_the_observed_sample() {
    let dir = scratch("shared-decision");
    let source =
        fs::read_to_string(repo().join("tests/lean/verification/reservations.hl")).unwrap();
    let verify = |src: &str, expected| {
        fs::write(dir.join("main.hl"), src).unwrap();
        let (code, out, err) = run(
            &["verify", "main.hl", "--lean", "pkg", "--lean-derive"],
            &dir,
        );
        assert_eq!(code, expected, "{out} {err}");
        serde_json::from_slice::<Value>(&fs::read(dir.join("pkg/MANIFEST.json")).unwrap()).unwrap()
    };
    let m = verify(&source, 0);
    let (code, out, err) = run(&["run", "main.hl"], &dir);
    assert_eq!(code, 0, "{out} {err}");
    assert_eq!(m["term_proofs"], serde_json::json!([0, 1, 2, 3, 4, 5]));
    assert!(m["idempotency"].is_null());
    let rows = m["inferred_repetition"].as_array().unwrap();
    assert_eq!(rows.len(), 4);
    assert_eq!(rows[0]["method"], "Slot::fill");
    assert_eq!(rows[3]["method"], "Desk::reserve");
    for (i, method) in rows.iter().enumerate() {
        assert_eq!(method["status"], "proved");
        assert_eq!(method["storage"]["operation"], rows[0]["function"]);
        assert_eq!(method["storage"]["history"]["status"], "conditional");
        if i > 0 {
            assert_eq!(method["callee"], rows[i - 1]["function"]);
        }
    }
    if lake().is_some() {
        let (code, out, err) = run(
            &["verify", "main.hl", "--lean-derive", "--check-lean", "pkg"],
            &dir,
        );
        assert_eq!(code, 0, "{out} {err}");
    }

    for (from, to, dropped) in [
        ("self.samples.push(x + 1)", "self.samples.push(x + 2)", 2),
        (
            "choose(enabled <= 0, fallback",
            "choose(enabled < 0, fallback",
            5,
        ),
        ("return charge + 7;", "return charge + 8;", 0),
    ] {
        let altered = source.replace(from, to);
        assert_ne!(altered, source);
        let bad = verify(&altered, 1);
        let kept: Vec<_> = (0..6).filter(|&i| i != dropped).collect();
        assert_eq!(bad["term_proofs"], serde_json::json!(kept));
        assert_eq!(bad["not_emitted"][0]["ordinal"], dropped);
        assert_eq!(bad["not_emitted"][0]["verdict"], "violated");
        assert_eq!(bad["inferred_repetition"][3]["status"], "proved");
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn unit_and_returning_methods_share_the_resolved_parent_state() {
    let dir = scratch("mixed-service");
    let source = fs::read_to_string(repo().join("tests/lean/verification/station.hl")).unwrap();
    let (defs, rest) = source.split_once("group changes").unwrap();
    let (_, main) = rest.split_once("fn main()").unwrap();
    let defs = defs
        .replace(
            "fn exchange(",
            "fn clear(v: Int) { self.saved = v; } fn exchange(",
        )
        .replace(
            "fn adjust(",
            "fn reset(v: Int) { self.slot.clear(v); } fn adjust(",
        );
    let claims = "group resets = { Station::reset };
claims {
    saved: require ensures(all resets, slot.saved == v);
    tag: require ensures(all resets, slot.tag == old(slot.tag));
}";
    let program = format!("{defs}{claims}\nfn main(){main}");
    for (code, source) in [
        (0, program.clone()),
        (1, program.replace("self.saved = v;", "self.saved = v + 1;")),
    ] {
        fs::write(dir.join("main.hl"), source).unwrap();
        let (status, out, err) = run(
            &["verify", "main.hl", "--lean", "pkg", "--lean-derive"],
            &dir,
        );
        assert_eq!(status, code, "{out} {err}");
        let m: Value =
            serde_json::from_slice(&fs::read(dir.join("pkg/MANIFEST.json")).unwrap()).unwrap();
        if code == 0 {
            assert_eq!(m["term_proofs"], serde_json::json!([0, 1]));
        } else {
            assert_eq!(m["term_proofs"], serde_json::json!([1]));
            assert_eq!(m["not_emitted"][0]["verdict"], "violated");
        }
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_restricted_request_can_repeat_even_when_the_operation_cannot() {
    let dir = scratch("restricted-request");
    let source = fs::read_to_string(repo().join("tests/lean/verification/holder.hl")).unwrap();
    let restricted = source
        .replace("self.take(q) or 2", "self.take(q - q) or 4096")
        .replace("choose(q == 0, 2, old(number) + q)", "4096")
        .replace("number == old(number) + q", "number == old(number)")
        .replace(
            "z == 2 && x == 7 && h.number == 7",
            "z == 4096 && x == 4096 && h.number == 4",
        );
    for (src, expected) in [(source, "refuted"), (restricted, "proved")] {
        let dir = dir.join(expected);
        fs::create_dir(&dir).unwrap();
        fs::write(dir.join("main.hl"), src).unwrap();
        let (code, out, err) = run(&["run", "main.hl"], &dir);
        assert_eq!(code, 0, "{out} {err}");
        let (code, out, err) = run(
            &["verify", "main.hl", "--lean", "pkg", "--lean-derive"],
            &dir,
        );
        assert_eq!(code, 0, "{out} {err}");
        assert!(out.contains("Direct caller checks"), "{out}");
        let pkg = dir.join("pkg");
        let m: Value =
            serde_json::from_slice(&fs::read(pkg.join("MANIFEST.json")).unwrap()).unwrap();
        assert_eq!(m["term_proofs"], serde_json::json!([0, 1]));
        assert_eq!(m["inferred_repetition"][0]["status"], "refuted");
        let caller = &m["inferred_repetition"][1];
        assert_eq!(caller["status"], "unresolved");
        assert!(caller["storage"].is_null());
        let method = &m["method_projections"][1];
        assert!(method["retry"].is_null());
        let direct = &method["direct_repetition"];
        assert_eq!(direct["status"], expected);
        if expected == "proved" {
            assert_eq!(
                direct["lost_retry"],
                format!("lost_retry_{}", method["function"])
            );
        } else {
            assert!(direct.get("lost_retry").is_none());
        }
        if let Some(lake) = lake() {
            let (code, out, err) = run(
                &["verify", "main.hl", "--lean-derive", "--check-lean", "pkg"],
                &dir,
            );
            assert_eq!(code, 0, "{out} {err}");
            let (code, out, err) = run(
                &[
                    "ingest-lean",
                    "--fold-imports",
                    "--package",
                    "pkg",
                    "-o",
                    expected,
                ],
                &dir,
            );
            assert_eq!(code, 0, "{out} {err}");
            let graph: Value = serde_json::from_slice(
                &fs::read(dir.join(expected).join("coverage.json")).unwrap(),
            )
            .unwrap();
            assert!(graph["roots"]
                .as_array()
                .unwrap()
                .contains(&direct["theorem"]));
            if expected == "proved" {
                assert!(graph["roots"]
                    .as_array()
                    .unwrap()
                    .contains(&direct["lost_retry"]));
            } else {
                // Calling take(0) fails before the write. The invocation
                // theorem must reject this substituted witness.
                let proof = fs::read_to_string(pkg.join("Proofs.lean")).unwrap();
                let name = direct["theorem"].as_str().unwrap();
                let start = proof.find(&format!("theorem {name} :")).unwrap();
                let (before, body) = proof.split_at(start);
                let q = direct["counterexample"]["arguments"][0].as_i64().unwrap();
                assert_ne!(q, 0);
                let false_body = body.replacen(
                    &format!("(({q} : BitVec 64), ())"),
                    "((0 : BitVec 64), ())",
                    2,
                );
                assert_ne!(body, false_body);
                fs::write(
                    pkg.join("FalseWitness.lean"),
                    format!("{before}{false_body}"),
                )
                .unwrap();
                let check = std::process::Command::new(&lake)
                    .args(["env", "lean", "FalseWitness.lean"])
                    .current_dir(&pkg)
                    .output()
                    .unwrap();
                assert!(!check.status.success(), "zero changed the receiver");
                let log = String::from_utf8_lossy(&check.stdout);
                let line = before.lines().count() + 2;
                assert!(log.contains(&format!("FalseWitness.lean:{line}:")), "{log}");
            }
        }
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn fallback_on_the_same_receiver_needs_no_marker_and_does_not_certify_a_bare_failure() {
    let dir = scratch("handled-self");
    let source = fs::read_to_string(repo().join("tests/lean/verification/holder.hl")).unwrap();
    fs::write(dir.join("main.hl"), &source).unwrap();
    let (code, out, err) = run(&["run", "main.hl"], &dir);
    assert_eq!(code, 0, "{out} {err}");
    let (code, out, err) = run(&["verify", "main.hl", "--lean", "pkg"], &dir);
    assert_eq!(code, 0, "{out} {err}");
    if lake().is_some() {
        let (code, out, err) = run(&["verify", "main.hl", "--check-lean", "pkg"], &dir);
        assert_eq!(code, 0, "{out} {err}");
    }
    fs::write(
        dir.join("main.hl"),
        source.replace(
            "claims {",
            "claims { direct: require ensures(all bare, result == old(number) + q);",
        ),
    )
    .unwrap();
    let (code, out, err) = run(&["verify", "main.hl", "--lean", "alt"], &dir);
    assert_ne!(code, 0, "{out} {err}");
    let m: Value =
        serde_json::from_slice(&fs::read(dir.join("alt/MANIFEST.json")).unwrap()).unwrap();
    assert_eq!(m["term_proofs"], serde_json::json!([1, 2]));
    assert_eq!(m["not_emitted"][0]["verdict"], "uncertified");
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn retry_with_an_owned_record_and_a_bounded_list_tracks_the_whole_receiver() {
    let dir = scratch("collection-retry");
    let source = fs::read_to_string(repo().join("tests/lean/verification/catalog.hl")).unwrap();
    fs::write(dir.join("main.hl"), &source).unwrap();
    let (code, out, err) = run(&["run", "main.hl"], &dir);
    assert_eq!(code, 0, "{out} {err}");
    let m = emit(&dir);
    assert_eq!(m["term_proofs"], serde_json::json!([0, 1, 2, 3, 4, 5, 6]));
    let state = m["saturation"]["states"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["locus"] == "Gauge")
        .unwrap();
    assert_eq!(state["writes"], 12);
    assert!(state["inferred"]
        .as_array()
        .unwrap()
        .iter()
        .any(|p| p == "(source.samples.count() <= limit)"));
    assert_eq!(m["saturation"]["strengthened"][0]["ordinal"], 6);
    let leaf = row(&m, "Sensor::replace");
    let service = row(&m, "Gauge::apply");
    assert_eq!(leaf["status"], "proved");
    assert_eq!(service["status"], "proved");
    assert_eq!(service["storage"]["operation"], leaf["function"]);
    assert_eq!(service["storage"]["history"]["status"], "conditional");
    assert_eq!(leaf["lists"][0]["count_slot"], 3);
    // The retry pair packs the parent first. The functional state
    // inserts the child between the two parent fields.
    assert_eq!(service["lists"][0]["count_slot"], 5);
    let functional = m["method_projections"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["function"] == service["function"])
        .unwrap();
    assert_eq!(functional["lists"][0]["count_slot"], 4);
    assert_eq!(service["lists"][0]["path"], "source.samples");
    assert_eq!(service["lists"][0]["capacity"], 2);
    assert_eq!(
        service["preserved_fields"],
        serde_json::json!(["bias", "limit"])
    );

    let changed = |from: &str, to: &str| {
        let src = source.replace(from, to);
        assert_ne!(src, source);
        fs::write(dir.join("main.hl"), src).unwrap();
        let (code, out, err) = run(&["verify", "main.hl", "--lean", "alt"], &dir);
        assert_ne!(code, 0, "{out} {err}");
        serde_json::from_slice::<Value>(&fs::read(dir.join("alt/MANIFEST.json")).unwrap()).unwrap()
    };
    // The returned value, two sample positions and record field are
    // independent observations. Repetition need not detect a wrong value.
    for (from, to, ordinal) in [
        ("self.samples.push(v + 1)", "self.samples.push(v + 2)", 2),
        (
            "self.metadata.current = v;",
            "self.metadata.current = v + 1;",
            3,
        ),
        ("self.samples.at(0) or 0", "self.samples.at(1) or 0", 4),
    ] {
        let bad = changed(from, to);
        assert_eq!(bad["not_emitted"].as_array().unwrap().len(), 1);
        assert_eq!(bad["not_emitted"][0]["ordinal"], ordinal);
        assert_eq!(bad["not_emitted"][0]["verdict"], "violated");
        assert_eq!(row(&bad, "Gauge::apply")["status"], "proved");
    }
    // Append instead of replacing. A second success changes the count
    // even though the metadata stabilizes immediately.
    let bad = changed(
        "self.samples.clear();\n        self.samples.push(v) or discard;",
        "",
    );
    assert_eq!(row(&bad, "Sensor::replace")["status"], "refuted");
    assert_eq!(row(&bad, "Gauge::apply")["status"], "unresolved");
    assert_eq!(bad["term_proofs"], serde_json::json!([3, 4, 5, 6]));
    let bad = changed("limit: Int = 2", "limit: Int = 1");
    assert_eq!(bad["not_emitted"][0]["ordinal"], 6);
    assert_eq!(bad["term_proofs"], serde_json::json!([0, 1, 2, 3, 4, 5]));
    let bad = changed(
        "let change = Change",
        "g.source.samples.push(0) or discard;\n    let change = Change",
    );
    assert_eq!(row(&bad, "Sensor::replace")["status"], "assumed");
    assert!(row(&bad, "Gauge::apply")["storage"].is_null());
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn adapters_preserve_the_frame_and_reject_extra_writes_calls_and_changed_inputs() {
    let dir = scratch("framed-request");
    let base = fs::read_to_string(repo().join("tests/lean/regressions/repetition.hl")).unwrap();
    let (declarations, _) = base.split_once("fn main()").unwrap();
    let example = r#"type Draft { base: Int; offset: Int; }
type Stamp { prior: Int; }

locus Editor {
    params { multiplier: Int = 3; data: Slot = Slot { }; }

    fn scaled(x: Int) -> Int {
        let v = x * self.multiplier;
        let old = self.data.replace(v);
        return old + x;
    }

    fn submit(d: Draft) -> Stamp {
        let old = self.scaled(d.base + d.offset);
        return Stamp { prior: old - d.offset };
    }

    fn counted(x: Int) -> Int {
        self.multiplier = self.multiplier + 1;
        return self.data.replace(x);
    }

    fn changing(x: Int) -> Int {
        return self.data.replace(x + self.data.amount);
    }

    fn twice(x: Int) -> Int {
        let discarded = self.data.add(x);
        return self.data.replace(x);
    }

    fn unproved(x: Int) -> Int {
        return self.data.add(x);
    }
}

fn main() {
    let edit = Editor { };
    let request = Draft { offset: 4, base: 2 };
    let first = edit.submit(request);
    let retry = edit.submit(request);
    std::test::assert(first.prior == 2 && retry.prior == 20, "reply transform");
    std::test::assert(edit.data.amount == 18 && edit.multiplier == 3, "receiver frame");
    let bad = edit.changing(1);
    let again = edit.changing(1);
    std::test::assert(bad == 18 && again == 19 && edit.data.amount == 20, "unstable input");
}
"#;
    fs::write(dir.join("main.hl"), format!("{declarations}{example}")).unwrap();
    let (code, out, err) = run(&["run", "main.hl"], &dir);
    assert_eq!(code, 0, "{out} {err}");
    let m = emit(&dir);
    for name in ["scaled", "submit"] {
        let r = row(&m, &format!("Editor::{name}"));
        assert_eq!(r["status"], "proved", "{r}");
        assert_eq!(r["edge_source"], "slice");
        assert_eq!(
            r["fields"],
            serde_json::json!(["multiplier", "data.occupied", "data.key", "data.amount"])
        );
        assert_eq!(r["preserved_fields"], serde_json::json!(["multiplier"]));
    }
    for name in ["counted", "changing", "twice", "unproved"] {
        let r = row(&m, &format!("Editor::{name}"));
        assert_eq!(r["status"], "unresolved", "{r}");
        assert!(r["theorem"].is_null() && r["reason"].is_string());
    }
    assert_eq!(row(&m, "Slot::add")["status"], "refuted");
}
