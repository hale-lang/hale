//! GH #1107, rows in GH #1417 (R1, R4): the description of a served
//! surface, the model's first wire form (spec/model.md § "The
//! description", spec/api.md § The description).
//!
//! The fixture program under `fixtures/api_description/` describes itself
//! in the same bytes every time, as the program-wide inventory, as one
//! exposure's description for a caller, and in the OpenAPI 3.1 and MCP
//! forms derived from a surface's rows; the committed files beside it are
//! the baseline. Regenerate deliberately:
//!
//!     HALE_REGEN_API_DESCRIPTION=1 cargo test -p hale-cli --test tooling_services api_description::
//!
//! What this file held for the structural binding (the `--dump-api`
//! document, a running socket's served description, `hale mcp --app`,
//! `hale admin`, `hale call`) is gone with the binding; the generic
//! clients, over a running program's served descriptions, are held in
//! `api_clients.rs` (R4 C).

use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::Value;

fn hale() -> Command {
    Command::new(env!("CARGO_BIN_EXE_hale"))
}

fn fixture_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/api_description")
}

/// `hale check --api <flags> main.hl`: stdout, which is the document alone.
fn describe(flags: &[&str]) -> String {
    let out = hale()
        .arg("check")
        .arg("--api")
        .args(flags)
        .arg(fixture_dir().join("main.hl"))
        .output()
        .expect("hale check --api");
    assert!(
        out.status.success(),
        "hale check --api {:?} failed: {}",
        flags,
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).expect("utf8")
}

fn check_baseline(name: &str, flags: &[&str]) {
    let got = describe(flags);
    let path = fixture_dir().join(name);
    if std::env::var("HALE_REGEN_API_DESCRIPTION").is_ok() {
        std::fs::write(&path, &got).expect("write baseline");
        return;
    }
    let want = std::fs::read_to_string(&path).expect("baseline present");
    assert!(
        got == want,
        "{} moved from its committed baseline. If that is intended, regenerate with \
         HALE_REGEN_API_DESCRIPTION=1 cargo test -p hale-cli --test tooling_services api_description::\n--- got\n{}",
        name,
        got
    );
    // Byte-reproducible: a second run is the same bytes.
    assert_eq!(describe(flags), got, "{} is not reproducible", name);
}

#[test]
fn the_inventory_matches_its_baseline() {
    check_baseline("inventory.json", &[]);
    let d: Value = serde_json::from_str(&describe(&[])).expect("json");
    assert_eq!(d["app"], "Shop");
    let members: Vec<&str> = d["surfaces"][0]["members"].as_array().unwrap().iter().map(|m| m["name"].as_str().unwrap()).collect();
    assert_eq!(members, ["Billing::on_audit", "Billing::on_count", "Billing::on_refund", "Billing::read_ledger"]);
    // A scalar reply is inlined, never a $ref to a schema that does not exist.
    assert_eq!(d["surfaces"][0]["members"][1]["response"], serde_json::json!({ "type": "integer" }));
    assert_eq!(d["surfaces"][0]["members"][0]["response"], Value::Null);
    assert_eq!(d["surfaces"][0]["members"][0]["requires"], serde_json::json!(["auditor"]));
}

#[test]
fn an_exposures_description_matches_its_baseline_for_a_caller() {
    check_baseline("exposure.json", &["--exposure", "books", "--caller", "uid:1000", "--holds", "auditor"]);
    let d: Value = serde_json::from_str(&describe(&["--exposure", "books", "--caller", "uid:1000", "--holds", "auditor"])).expect("json");
    assert_eq!(d["caller"]["roles"], serde_json::json!(["auditor"]));
    assert_eq!(d["members"].as_array().unwrap().len(), 4, "a holder sees every row");
    // The same program for a caller who holds nothing: the gated rows are not listed.
    let d: Value = serde_json::from_str(&describe(&["--exposure", "books", "--caller", "uid:1001"])).expect("json");
    let names: Vec<&str> = d["members"].as_array().unwrap().iter().map(|m| m["name"].as_str().unwrap()).collect();
    assert_eq!(names, ["Billing::on_count", "Billing::on_refund"]);
}

#[test]
fn the_openapi_form_matches_its_baseline_and_validates() {
    check_baseline("openapi.json", &["--surface", "Books", "--openapi"]);
    let d: Value = serde_json::from_str(&describe(&["--surface", "Books", "--openapi"])).expect("json");
    assert_eq!(d["openapi"], "3.1.0");
    // one server, the relative `/`: a linter refuses a document with none
    // (redocly's `no-empty-servers`, downstream handoff), and where the
    // exposure listens is not the document's to say
    let servers = d["servers"].as_array().unwrap();
    assert_eq!(servers.len(), 1);
    assert_eq!(servers[0]["url"], "/");
    assert!(servers[0]["description"].as_str().unwrap().contains("deployment fact"));
    // written right after `info`, before the paths
    let text = describe(&["--surface", "Books", "--openapi"]);
    let at = |key: &str| text.find(&format!("\"{key}\":")).unwrap_or_else(|| panic!("no {key}"));
    assert!(at("info") < at("servers") && at("servers") < at("paths"), "{text}");
    let paths = d["paths"].as_object().unwrap();
    assert_eq!(paths.len(), 4);
    // A scalar reply is inlined, never a $ref to a component that does not exist.
    assert_eq!(
        paths["/call/Billing::on_count"]["post"]["responses"]["200"]["content"]["application/json"]["schema"],
        serde_json::json!({ "type": "integer" })
    );
    for m in ["on_audit", "on_count", "on_refund", "read_ledger"] {
        let op = &paths[&format!("/call/Billing::{}", m)]["post"];
        assert_eq!(op["operationId"], format!("Billing::{}", m));
        assert!(op["requestBody"]["content"]["application/json"]["schema"]["$ref"].is_string());
        assert!(op["responses"]["200"].is_object() && op["responses"]["400"].is_object() && op["responses"]["403"].is_object());
    }
    // Every $ref resolves under components.schemas.
    let schemas = d["components"]["schemas"].as_object().unwrap();
    fn refs(v: &Value, out: &mut Vec<String>) {
        match v {
            Value::Object(m) => {
                if let Some(s) = m.get("$ref").and_then(Value::as_str) {
                    out.push(s.to_string());
                }
                m.values().for_each(|x| refs(x, out));
            }
            Value::Array(a) => a.iter().for_each(|x| refs(x, out)),
            _ => {}
        }
    }
    let mut all = Vec::new();
    refs(&d, &mut all);
    assert!(!all.is_empty());
    for r in all {
        let name = r.strip_prefix("#/components/schemas/").expect(&r);
        assert!(schemas.contains_key(name), "unresolved {}", r);
    }
    assert!(schemas.contains_key("hale.Refusal"));
    assert!(d["info"]["description"].as_str().unwrap().contains("boundary check"));
}

#[test]
fn the_mcp_form_matches_its_baseline() {
    check_baseline("mcp.json", &["--surface", "Books", "--mcp"]);
    let d: Value = serde_json::from_str(&describe(&["--surface", "Books", "--mcp"])).expect("json");
    let tools: Vec<&str> = d["tools"].as_array().unwrap().iter().map(|t| t["name"].as_str().unwrap()).collect();
    assert_eq!(tools, ["Billing__on_audit", "Billing__on_count", "Billing__on_refund", "Billing__read_ledger"]);
    // A tool's input schema is self-contained: the nested type rides in $defs.
    let refund = &d["tools"][2]["inputSchema"];
    assert_eq!(refund["properties"]["money"]["$ref"], "#/$defs/Money");
    assert!(refund["$defs"]["Money"].is_object());
    assert_eq!(d["tools"][0]["x-hale-requires"], serde_json::json!(["auditor"]));
}

#[test]
fn a_program_that_serves_nothing_describes_an_empty_inventory() {
    let dir = std::env::temp_dir().join(format!("hale_api_desc_none_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let f = dir.join("plain.hl");
    std::fs::write(&f, "fn main() { println(\"hi\"); }\n").unwrap();
    let out = hale().arg("check").arg("--api").arg(&f).output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let d: Value = serde_json::from_slice(&out.stdout).expect("json");
    assert_eq!(d["surfaces"], serde_json::json!([]));
    assert_eq!(d["exposures"], serde_json::json!([]));
    let _ = std::fs::remove_dir_all(&dir);
}

/// No description names an imported declaration by its cross-seed merged
/// name (`__lib_…`), which embeds where the library lives: a stream's topic
/// and subject, a source's type and a receiver's type are each the name the
/// library declares; a source written in place is `literal` (downstream
/// handoff).
#[test]
fn an_imported_declaration_is_named_as_declared() {
    let dir = std::env::temp_dir().join(format!("hale_api_imported_names_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    for (name, text) in [
        (
            "lib/lib.hl",
            "type Tick { n: Int; }\ntopic Ticks { payload: Tick; }\n\
             locus Tokens {\n    fn principal(token: String) -> std::api::Principal { return std::api::Principal { mode: \"bearer\", name: token }; }\n\
                 fn refused() -> String { return \"no\"; }\n}\n\
             locus Grants { fn holds(p: std::api::Principal, r: String) -> Bool { return true; } }\n\
             locus Echo { fn say(t: Tick) -> Tick { return t; } }\n\
             api Svc { rpc Echo::say; }\n",
        ),
        (
            "app/main.hl",
            "import \"../lib\" as lib;\n\
             locus Maker { bus { publish lib::Ticks; } fn make(n: Int) { lib::Ticks <- lib::Tick { n: n }; } }\n\
             main locus Desk {\n    params {\n        grants: lib::Grants = lib::Grants { };\n        echo: lib::Echo = lib::Echo { };\n\
                     hub: ws::Hub = ws::Hub { bind: \"127.0.0.1:0\", principals: lib::Tokens { }, roles: self.grants, as: \"ticks\" };\n\
                     svc: api::Exposure = api::serve(lib::Svc, self.hub, as: \"svc\", receivers: { lib::Echo: self.echo }, bound: 4, on_full: refuse);\n\
                     maker: Maker = Maker { };\n    }\n\
                 bindings { lib::Ticks: self.hub requires: [], bound: 4, on_full: drop_old; }\n    run() { self.maker.make(1); }\n}\n\
             fn main() { Desk { }; }\n",
        ),
    ] {
        let path = dir.join(name);
        std::fs::create_dir_all(path.parent().unwrap()).expect("mkdir");
        std::fs::write(path, text).expect("write");
    }
    let out = hale().arg("check").arg("--api").arg(dir.join("app")).output().expect("hale check --api");
    let text = String::from_utf8(out.stdout).expect("utf8");
    assert!(out.status.success(), "{text}{}", String::from_utf8_lossy(&out.stderr));
    let _ = std::fs::remove_dir_all(&dir);
    assert!(!text.contains("__lib_"), "{text}");
    let doc: Value = serde_json::from_str(&text).expect("json");
    let hub = &doc["hubs"][0];
    assert_eq!(hub["streams"][0]["topic"], "Ticks", "{hub}");
    assert_eq!(hub["streams"][0]["subject"], "Ticks", "{hub}");
    assert_eq!(hub["principals"], serde_json::json!({"source": "literal", "type": "Tokens"}), "{hub}");
    assert_eq!(hub["roles"], serde_json::json!({"source": "self.grants", "type": "Grants"}), "{hub}");
    assert_eq!(doc["exposures"][0]["receivers"][0]["type"], "Echo", "{doc}");
}

/// A hub's topics are named over all its rows, however many `bindings`
/// blocks hold them, so the inventory names and digests the hub the program
/// runs (#2518 review: a block at a time, each `Ticks` was alone in its
/// block and all three were named `Ticks`).
#[test]
fn a_hubs_topics_are_named_across_its_bindings_blocks() {
    let dir = std::env::temp_dir().join(format!("hale_api_split_bindings_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let app = |bindings: &str| {
        format!(
            "import \"../a\" as a;\nimport \"../b\" as b;\n\
             type Tick {{ n: Int; }}\ntopic Ticks {{ payload: Tick; }}\n\
             locus Tokens {{\n    fn principal(token: String) -> std::api::Principal {{ return std::api::Principal {{ mode: \"bearer\", name: token }}; }}\n\
                 fn refused() -> String {{ return \"no\"; }}\n}}\n\
             locus Maker {{\n    bus {{ publish Ticks; publish a::Ticks; publish b::Ticks; }}\n\
                 fn make(n: Int) {{ Ticks <- Tick {{ n: n }}; a::Ticks <- a::Tick {{ n: n }}; b::Ticks <- b::Tick {{ n: n }}; }}\n}}\n\
             main locus Desk {{\n    params {{\n        bearer: Tokens = Tokens {{ }};\n\
                     hub: ws::Hub = ws::Hub {{ bind: \"127.0.0.1:0\", principals: self.bearer, as: \"ticks\" }};\n\
                     maker: Maker = Maker {{ }};\n    }}\n{bindings}\n    run() {{ self.maker.make(1); }}\n}}\n\
             fn main() {{ Desk {{ }}; }}\n"
        )
    };
    let row = |topic: &str| format!("{topic}: self.hub requires: [], bound: 4, on_full: drop_old;");
    let rows = [row("Ticks"), row("a::Ticks"), row("b::Ticks")];
    let lib = "type Tick { n: Int; }\ntopic Ticks { payload: Tick; }\n";
    let split: String = rows.iter().map(|r| format!("    bindings {{ {r} }}\n")).collect();
    for (name, text) in [
        ("a/a.hl", lib.to_string()),
        ("b/b.hl", lib.to_string()),
        ("one/main.hl", app(&format!("    bindings {{ {} }}", rows.join(" ")))),
        ("split/main.hl", app(&split)),
    ] {
        let path = dir.join(name);
        std::fs::create_dir_all(path.parent().unwrap()).expect("mkdir");
        std::fs::write(path, text).expect("write");
    }
    let hub = |entry: &str| -> Value {
        let out = hale().arg("check").arg("--api").arg(dir.join(entry)).output().expect("hale check --api");
        assert!(out.status.success(), "{entry}: {}", String::from_utf8_lossy(&out.stderr));
        let doc: Value = serde_json::from_slice(&out.stdout).expect("json");
        doc["hubs"][0].clone()
    };
    let (one, split) = (hub("one"), hub("split"));
    let names = |h: &Value| -> Vec<String> {
        let mut v: Vec<String> = h["streams"].as_array().unwrap().iter().map(|s| s["topic"].as_str().unwrap().to_string()).collect();
        v.sort();
        v
    };
    assert_eq!(names(&split), ["Ticks", "a.Ticks", "b.Ticks"], "{split}");
    assert_eq!(names(&one), names(&split));
    assert_eq!(one["digest"], split["digest"]);
    let _ = std::fs::remove_dir_all(&dir);
}
