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
        ("create", "assumed"),
        ("put", "assumed"),
        ("remove", "assumed"),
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
                assert!(!proofs.contains(&format!("def method_{id} ")));
            }
        }
    }
    assert_eq!(
        row(&m, "Slot::add")["counterexample"]["arguments"],
        serde_json::json!([1])
    );
    assert!(proofs.contains("some x2"), "the old amount is returned");
    // A forged status changes only the manifest. A successful Lake
    // build of the unmodified definitions must not validate it.
    let mut forged = m.clone();
    forged["idempotency"][0]["status"] = Value::from("proved");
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
