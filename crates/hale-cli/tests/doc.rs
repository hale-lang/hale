//! `hale doc` — the API-reference generator over the `///`
//! doc-comment convention. Markdown by default, `--json` for
//! structured records; decorator lines between the docs and the
//! declaration are stepped over; `__`-prefixed and `main` names
//! are skipped as internal.

use std::process::Command;

const SRC: &str = r#"/// A chat message.
type Msg {
    room: String = "";
    text: String = "";
}

/// A chat room.
locus Room {
    params { name: String = "lobby"; }

    /// Handle one message.
    fn on_post(m: Msg) { println(self.name, m.text); }
}

/// Clamp v into [lo, hi].
@hot
fn clamp(v: Int, lo: Int, hi: Int) -> Int {
    if v < lo { return lo; }
    if v > hi { return hi; }
    return v;
}

fn __internal() -> Int { return 0; }
fn main() { Room { }; }
"#;

/// Per-TEST fixture directory. The pid alone is not a uniquifier —
/// every test in this file shares one process, so all three raced on
/// the same `app.hl` and one would intermittently read a
/// half-written file under a parallel run. Same hazard the binary
/// harness solved with `unique_bin`; source fixtures were never
/// covered.
fn write_fixture_for(tag: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "hale_doc_test_{}_{}",
        std::process::id(),
        tag
    ));
    std::fs::create_dir_all(&dir).expect("mkdir");
    let f = dir.join("app.hl");
    std::fs::write(&f, SRC).expect("write");
    f
}

#[test]
fn markdown_reference_with_docs_and_members() {
    let f = write_fixture_for("markdown");
    let out = Command::new(env!("CARGO_BIN_EXE_hale"))
        .arg("doc")
        .arg(&f)
        .output()
        .expect("run doc");
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let md = String::from_utf8_lossy(&out.stdout);

    assert!(md.contains("### Msg"), "{}", md);
    assert!(md.contains("A chat message."), "{}", md);
    // Doc above a decorator still attaches to the fn.
    assert!(
        md.contains("fn clamp(v: Int, lo: Int, hi: Int) -> Int"),
        "{}",
        md
    );
    assert!(md.contains("Clamp v into [lo, hi]."), "{}", md);
    // Locus methods render as members with their docs.
    assert!(md.contains("`fn on_post(m: Msg)` — Handle one message."), "{}", md);
    // Internal + entry-point names are skipped.
    assert!(!md.contains("__internal"), "{}", md);
    assert!(!md.contains("### main"), "{}", md);

    let _ = std::fs::remove_dir_all(f.parent().unwrap());
}

#[test]
fn json_records() {
    let f = write_fixture_for("json");
    let out = Command::new(env!("CARGO_BIN_EXE_hale"))
        .args(["doc", "--json"])
        .arg(&f)
        .output()
        .expect("run doc --json");
    assert!(out.status.success());
    let v: serde_json::Value =
        serde_json::from_slice(&out.stdout).expect("valid json");
    let items = v.as_array().expect("array");
    assert_eq!(items.len(), 3, "{:?}", items);
    let clamp = items
        .iter()
        .find(|i| i["name"] == "clamp")
        .expect("clamp entry");
    assert_eq!(clamp["kind"], "fn");
    assert_eq!(clamp["doc"], "Clamp v into [lo, hi].");

    let _ = std::fs::remove_dir_all(f.parent().unwrap());
}

#[test]
fn stdlib_mode_renders_public_surface() {
    let out = Command::new(env!("CARGO_BIN_EXE_hale"))
        .args(["doc", "--stdlib"])
        .output()
        .expect("run doc --stdlib");
    assert!(out.status.success());
    let md = String::from_utf8_lossy(&out.stdout);

    // Public paths, never mangled names.
    assert!(md.contains("### std::metrics::Registry"), "{}", &md[..500]);
    assert!(!md.contains("__StdMetrics"), "mangled name leaked");
    assert!(!md.contains("__metrics_"), "mangled fn leaked");
    // Doc comments flow through with the public signature.
    assert!(
        md.contains("Idempotent on"),
        "counter doc missing"
    );
    assert!(
        md.contains("fn counter(reg: std::metrics::Registry"),
        "public fn signature missing"
    );
    // Signature-table-only fns (no .hl decl) render too.
    assert!(md.contains("### std::str::parse_int"), "sig-table fn missing");
    // Locus methods as members.
    assert!(md.contains("`fn render() -> String`"), "method member missing");
}

/// GH #2417: the standard library cut to one module, one entry, or the
/// entries a word matches, instead of the whole page.
#[test]
fn stdlib_lookup_cuts_the_page_to_a_module_an_entry_or_a_word() {
    let run = |args: &[&str]| {
        let out = Command::new(env!("CARGO_BIN_EXE_hale")).args(args).output().expect("run doc");
        (out.status.success(), String::from_utf8_lossy(&out.stdout).to_string(), String::from_utf8_lossy(&out.stderr).to_string())
    };
    // one module: its entries and no other namespace
    let (ok, md, _) = run(&["doc", "std::metrics"]);
    assert!(ok && md.contains("### std::metrics::Registry") && !md.contains("## std::str"), "{}", &md[..md.len().min(400)]);
    // one entry: that heading alone
    let (ok, md, _) = run(&["doc", "std::str::parse_int"]);
    assert!(ok && md.contains("### std::str::parse_int") && !md.contains("### std::metrics::Registry"), "{}", &md[..md.len().min(400)]);
    assert_eq!(md.matches("\n### ").count(), 1, "one entry only: {}", &md[..md.len().min(400)]);
    // a word, as JSON: every item names it
    let (ok, js, _) = run(&["doc", "--stdlib", "parse_int", "--json"]);
    assert!(ok, "json lookup failed");
    let items: Vec<serde_json::Value> = serde_json::from_str(&js).expect("json");
    assert!(!items.is_empty() && items.iter().all(|i| i["name"].as_str().unwrap_or("").contains("parse_int")), "{js}");
    // nothing matching: exit 1, the nearest leaves named
    let (ok, _, err) = run(&["doc", "std::str::splitlines_everything"]);
    assert!(!ok && err.contains("no entry of the standard library matches"), "{err}");
    // the exact leaf match comes first, in both forms, and a file named like
    // the word in the working directory does not turn the search off
    let dir = std::env::temp_dir().join(format!("hale_doc_test_{}_split", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let from = |args: &[&str]| {
        let out = Command::new(env!("CARGO_BIN_EXE_hale")).args(args).current_dir(&dir).output().expect("run doc");
        (out.status.success(), String::from_utf8_lossy(&out.stdout).to_string())
    };
    // the bare word, in a directory holding nothing by that name
    let (ok, md) = from(&["doc", "split"]);
    let first = md.find("\n### ").map(|i| &md[i..]).unwrap_or("");
    assert!(ok && first.starts_with("\n### std::str::split\n"), "bare word, exact match first: {}", &md[..md.len().min(300)]);
    // with a file named like the word present, --stdlib still searches
    // (and the bare word documents the file, as a path should)
    std::fs::write(dir.join("split"), "").unwrap();
    let (ok, js) = from(&["doc", "--stdlib", "split", "--json"]);
    assert!(ok, "search with a file named split present");
    let items: Vec<serde_json::Value> = serde_json::from_str(&js).expect("json");
    assert_eq!(items.first().and_then(|i| i["name"].as_str()), Some("std::str::split"), "{js}");
    assert!(items.len() < 100, "a search, not the whole page: {} items", items.len());
    // --query takes its value literally: a word spelled like an option is a
    // word nothing matches, never the option
    let out = Command::new(env!("CARGO_BIN_EXE_hale")).args(["doc", "--stdlib", "--query", "--json"]).current_dir(&dir).output().expect("run doc");
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(!out.status.success() && err.contains("no entry of the standard library matches `--json`"), "the option-shaped value is a word, not the flag: {err}");
    assert!(out.stdout.is_empty(), "nothing rendered as JSON");
    let _ = std::fs::remove_dir_all(&dir);
}

/// GH #1076: `hale doc` parses and does not check, so the unit
/// dialect's declarations document before the checker accepts them,
/// each rendered as written.
#[test]
fn unit_dialect_declarations_render_as_written() {
    let dir = std::env::temp_dir().join(format!("hale_doc_test_{}_units", std::process::id()));
    std::fs::create_dir_all(&dir).expect("mkdir");
    let f = dir.join("app.hl");
    std::fs::write(
        &f,
        "/// Microseconds.\nunit us = 1_000 ns;\nunit pct = 1/100;\nunit tick;\n\n\
         /// A ledger amount.\ntype Ledger = quantity Int in cent { round: half_even; }\n\
         type Bucket = quantity Int in 100ms { round: floor; }\n\
         type Celsius = point TempDelta { origin: 273_150 mK; }\n\
         type Session = distinct Int { range: 0..64; }\n\
         type WireStamp = Time in us;\n",
    )
    .expect("write");
    let out = Command::new(env!("CARGO_BIN_EXE_hale"))
        .args(["doc", "--json"])
        .arg(&f)
        .output()
        .expect("run doc --json");
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).expect("valid json");
    let sig = |name: &str| {
        let item = v
            .as_array()
            .expect("array")
            .iter()
            .find(|i| i["name"] == name)
            .unwrap_or_else(|| panic!("no entry `{name}`: {v}"));
        (item["kind"].as_str().unwrap().to_string(), item["signature"].as_str().unwrap().to_string())
    };
    assert_eq!(sig("us"), ("unit".into(), "unit us = 1_000 ns".into()));
    assert_eq!(sig("pct"), ("unit".into(), "unit pct = 1/100".into()));
    assert_eq!(sig("tick"), ("unit".into(), "unit tick".into()));
    assert_eq!(
        sig("Ledger"),
        ("type".into(), "type Ledger = quantity Int in cent { round: half_even; }".into())
    );
    assert_eq!(sig("Bucket").1, "type Bucket = quantity Int in 100ms { round: floor; }");
    assert_eq!(sig("Celsius").1, "type Celsius = point TempDelta { origin: 273_150 mK; }");
    assert_eq!(sig("Session").1, "type Session = distinct Int { range: 0..64; }");
    assert_eq!(sig("WireStamp").1, "type WireStamp = Time in us");
    let _ = std::fs::remove_dir_all(&dir);
}

/// GH #2231: the law's vocabulary is documented. A `///` on a `group`, a
/// `constitution`, a constitution's claim and a main's claim is read, not
/// warned at as documenting nothing, and `hale doc` renders each with its
/// doc.
const LAW_SRC: &str = r#"fn work() -> Int { return 1; }

/// The code that does the work.
group workers = { work };

/// The program's law: the workers never print.
constitution Law {
    /// The workers never print.
    workers_quiet: forbid reaches(workers, effects(stdio));
}

main locus App {
    params { n: Int = 0; }
    claims {
        adopt Law;
        /// Nor do they block.
        never_block: forbid reaches(workers, effects(block));
    }
}

fn main() { App { }; }
"#;

#[test]
fn groups_constitutions_and_claims_are_documented() {
    let dir = std::env::temp_dir().join(format!("hale_doc_test_{}_law", std::process::id()));
    std::fs::create_dir_all(&dir).expect("mkdir");
    let f = dir.join("app.hl");
    std::fs::write(&f, LAW_SRC).expect("write");
    let check = Command::new(env!("CARGO_BIN_EXE_hale")).arg("check").arg(&f).output().expect("run check");
    let stderr = String::from_utf8_lossy(&check.stderr);
    assert!(check.status.success() && !stderr.contains("doc comment"), "every `///` documents something: {stderr}");
    let out = Command::new(env!("CARGO_BIN_EXE_hale")).arg("doc").arg(&f).output().expect("run doc");
    let md = String::from_utf8_lossy(&out.stdout).to_string();
    let json = Command::new(env!("CARGO_BIN_EXE_hale")).arg("doc").arg("--json").arg(&f).output().expect("run doc");
    let sigs = hale_doc(&["--sigs"], &f);
    let sigs_json = hale_doc(&["--sigs", "--json"], &f);
    let _ = std::fs::remove_dir_all(&dir);
    // the outline names the law's vocabulary too
    assert!(sigs.contains("\ngroup workers = { work };\n"), "{sigs}");
    assert!(sigs.contains("\nconstitution Law { workers_quiet; }\n"), "{sigs}");
    let sv: serde_json::Value = serde_json::from_str(&sigs_json).expect("json");
    assert!(
        sv.as_array().unwrap().iter().any(|e| e["kind"] == "group" && e["signature"] == "group workers = { work };"),
        "{sigs_json}"
    );
    assert!(md.contains("### workers\n\n```hale\ngroup workers = { work };\n```\n\nThe code that does the work."), "{md}");
    assert!(md.contains("### Law\n\n```hale\nconstitution Law\n```\n\nThe program's law: the workers never print."), "{md}");
    assert!(md.contains("- `workers_quiet: forbid reaches(workers, effects(stdio));` — The workers never print."), "{md}");
    assert!(md.contains("- `adopt Law;`"), "{md}");
    assert!(md.contains("- `never_block: forbid reaches(workers, effects(block));` — Nor do they block."), "{md}");
    let v: serde_json::Value = serde_json::from_slice(&json.stdout).expect("json");
    let kinds: Vec<(&str, &str)> =
        v.as_array().unwrap().iter().map(|e| (e["kind"].as_str().unwrap(), e["name"].as_str().unwrap())).collect();
    assert!(kinds.contains(&("group", "workers")) && kinds.contains(&("constitution", "Law")), "{kinds:?}");
}

/// `hale doc --sigs`: the seed's surface as an outline. Each file of the
/// seed documents its declarations at length, as a vendored package does;
/// the outline keeps the declarations as written and drops the prose.
const SIGS_TYPES: &str = r#"// shapes of the client

/// A failure, on the value channel. `kind` is stable: "connect",
/// "closed", "timeout"; `detail` is the server's own words, when it gave
/// any, and empty otherwise. Callers match on `kind` and log `detail`.
type ClientError {
    kind: String = "";   // stable
    detail: String = "";
    code: Int = 0;
}

/// How a message is delivered. `AtLeastOnce` keeps every message until
/// the server acknowledges it; `Latest` keeps only the newest per
/// subject, and a newer one replaces an older one still unsent.
@wire_case(snake)
type Delivery = enum {
    /// Every message, until acknowledged.
    AtLeastOnce,
    /// Only the newest per subject.
    Latest,
};

/// Whatever the venue sent: its only variant is the catch-all, so there
/// is no `Raw::variants`.
type Raw = enum { Other(String) `json:", other"` };

/// A report column. `Column::name` is the variant, not the generated fn.
type Column = enum { name, title };

/// A quote as the venue sends it. `last` is absent until the first
/// trade; `expires_at` can be cleared by a later quote.
type Quote {
    symbol: String `json:"sym"`;
    last?: Int;
    expires_at?: Time clearable;
}

/// A session number, within the server's limit.
type Session = distinct Int { range: 0..64; }

/// A count per tag.
type Tally { tag: String; n: Int; }

/// What a publish carries out of the program.
type Outbound { subject: String = ""; data: Bytes = b""; }

/// The outbound stream, one message per publish.
topic ClientOut { payload: Outbound; subject: "client.out"; }

/// Anything a message can be stored in.
interface Store {
    /// Keep one, returning its sequence.
    fn put(k: String) -> Int fallible(ClientError);
}
"#;

const SIGS_CLIENT: &str = r#"/// The longest control line the server accepts, in bytes. A longer one
/// is refused with `-ERR`, and the connection is closed.
const MAX_LINE: Int = 4096;

/// The ids of messages not yet acknowledged, oldest first.
@form(vec)
locus Pending { capacity { heap items of Int; } }

/// Bools have no ordering: no `sort()`.
@form(vec)
locus Flags { capacity { heap xs of Bool; } }

/// A key and one counter: `bump`.
@form(hashmap)
locus Tallies { capacity { pool items of Tally indexed_by tag; } }

/// A richer cell: no `bump`.
@form(hashmap)
locus Quotes { capacity { pool items of Quote indexed_by symbol; } }

/// A client of one server. Open it with `open`, publish with `publish`,
/// and close it with `close`; every method that talks to the server
/// reports a failure as a `ClientError` on the value channel, never as a
/// panic, so a caller can retry or give up as it sees fit.
@sealed
locus Client {
    params {
        url: String = "tcp://127.0.0.1:4222";   // where
        timeout: Duration = 5s;
        delivery: Delivery = Delivery::AtLeastOnce;
    }
    bus { publish ClientOut; }

    /// Connect, or say why not.
    fn open() -> Bool { return true; }

    /// Publish `data` on `subject`. Fails when the connection is closed
    /// or the server refuses the frame.
    fn publish(
        subject: String,
        data: Bytes
    ) fallible(ClientError) {
        return;
    }

    fn __frame(b: Bytes) -> Int { return 0; }

    /// Close the connection; idempotent.
    fn close() { }
}

/// A fresh reply subject under `prefix`.
/* kept for the callers that still pass one */
@unbounded
fn new_inbox(prefix: String) -> String { return prefix + ".1"; }

fn __helper() -> Int { return 0; }
fn main() { }
"#;

fn write_sigs_seed(tag: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("hale_doc_test_{}_{}", std::process::id(), tag)).join("client");
    std::fs::create_dir_all(&dir).expect("mkdir");
    std::fs::write(dir.join("types.hl"), SIGS_TYPES).expect("write");
    std::fs::write(dir.join("client.hl"), SIGS_CLIENT).expect("write");
    dir
}

fn hale_doc(args: &[&str], target: &std::path::Path) -> String {
    let out = Command::new(env!("CARGO_BIN_EXE_hale")).arg("doc").args(args).arg(target).output().expect("run doc");
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8(out.stdout).expect("utf-8")
}

#[test]
fn sigs_outline_is_the_surface_as_written() {
    let dir = write_sigs_seed("sigs");
    let sigs = hale_doc(&["--sigs"], &dir);
    let full = hale_doc(&[], &dir);
    let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    let expected = "// client: signatures

// client.hl
const MAX_LINE: Int = 4096;
@form(vec) locus Pending
  // generated: push(x), get(i) -> T fallible(IndexError), set(i, x) fallible(IndexError), pop() -> T fallible(IndexError), len() -> Int, is_empty() -> Bool, sort(), sort_by(cmp), sort_desc_by(cmp), clear(), truncate(n)
@form(vec) locus Flags
  // generated: push(x), get(i) -> T fallible(IndexError), set(i, x) fallible(IndexError), pop() -> T fallible(IndexError), len() -> Int, is_empty() -> Bool, sort_by(cmp), sort_desc_by(cmp), clear(), truncate(n)
@form(hashmap) locus Tallies
  // generated: get(key) -> T fallible(KeyError), set(value), has(key) -> Bool, remove(key) fallible(KeyError), len() -> Int, is_empty() -> Bool, key_at(i) -> K fallible(IndexError), entry_at(i) -> T fallible(IndexError), bump(key)
@form(hashmap) locus Quotes
  // generated: get(key) -> T fallible(KeyError), set(value), has(key) -> Bool, remove(key) fallible(KeyError), len() -> Int, is_empty() -> Bool, key_at(i) -> K fallible(IndexError), entry_at(i) -> T fallible(IndexError)
@sealed locus Client {
  params { url: String = \"tcp://127.0.0.1:4222\"; timeout: Duration = 5s; delivery: Delivery = Delivery::AtLeastOnce; }
  bus { publish ClientOut; }
  fn open() -> Bool;
  fn publish(subject: String, data: Bytes) fallible(ClientError);
  fn close();
}
@unbounded fn new_inbox(prefix: String) -> String;

// types.hl
type ClientError { kind: String = \"\"; detail: String = \"\"; code: Int = 0; }
@wire_case(snake) type Delivery = enum { AtLeastOnce, Latest }
  // generated: Delivery::name(v) -> String, Delivery::parse(s) -> Delivery fallible(ParseError), Delivery::variants: [Delivery; 2], Delivery::index(v) -> Int
type Raw = enum { Other(String) `json:\", other\"` }
  // generated: Raw::name(v) -> String, Raw::parse(s) -> Raw, Raw::index(v) -> Int
type Column = enum { name, title }
  // generated: Column::parse(s) -> Column fallible(ParseError), Column::variants: [Column; 2], Column::index(v) -> Int
type Quote { symbol: String `json:\"sym\"`; last?: Int; expires_at?: Time clearable; }
  // generated: has_last: Bool, has_expires_at: Bool, clear_expires_at: Bool
type Session = distinct Int { range: 0..64; }
type Tally { tag: String; n: Int; }
type Outbound { subject: String = \"\"; data: Bytes = b\"\"; }
topic ClientOut { payload: Outbound; subject: \"client.out\"; }
interface Store { fn put(k: String) -> Int fallible(ClientError); }
";
    assert_eq!(sigs, expected);
    // No prose, no internal names, no absolute paths.
    assert!(!sigs.contains("__") && !sigs.contains("idempotent") && !sigs.contains("/tmp"), "{sigs}");
    assert!(sigs.len() < full.len(), "--sigs is {} bytes, the full doc {}", sigs.len(), full.len());
}

/// The point of the mode, on a real vendored package (pond's NATS
/// client, nine files): the outline is a fraction of the full reference,
/// and every public declaration is still in it.
#[test]
fn sigs_is_a_fraction_of_the_full_reference() {
    let nats = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../dna/core/pond/realtime/nats");
    let sigs = hale_doc(&["--sigs"], &nats);
    let full = hale_doc(&[], &nats);
    assert!(sigs.len() * 2 < full.len(), "--sigs is {} bytes, the full doc {}", sigs.len(), full.len());
    let json: serde_json::Value = serde_json::from_str(&hale_doc(&["--json"], &nats)).expect("json");
    for e in json.as_array().expect("array") {
        let name = e["name"].as_str().unwrap();
        assert!(sigs.contains(&format!(" {name}")), "`{name}` is missing from the outline");
    }
}

#[test]
fn sigs_json_records_carry_members_and_generated_surfaces() {
    let dir = write_sigs_seed("sigs_json");
    let out = hale_doc(&["--sigs", "--json"], &dir);
    let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    let v: serde_json::Value = serde_json::from_str(&out).expect("valid json");
    let items = v.as_array().expect("array");
    let entry = |name: &str| items.iter().find(|i| i["name"] == name).unwrap_or_else(|| panic!("no `{name}`: {out}"));
    let client = entry("Client");
    assert_eq!(client["kind"], "locus");
    assert_eq!(client["file"], "client.hl");
    assert_eq!(client["signature"], "@sealed locus Client");
    assert_eq!(client["members"][3], "fn publish(subject: String, data: Bytes) fallible(ClientError);");
    assert_eq!(entry("Quote")["generated"], serde_json::json!(["has_last: Bool", "has_expires_at: Bool", "clear_expires_at: Bool"]));
    assert_eq!(entry("new_inbox")["signature"], "@unbounded fn new_inbox(prefix: String) -> String;");
    assert!(items.iter().all(|i| i.get("doc").is_none()), "{out}");
    // One record per line: the outline's size survives the structured form.
    assert_eq!(out.lines().count(), items.len() + 2, "{out}");
}

#[test]
fn sigs_on_the_standard_library() {
    let out = Command::new(env!("CARGO_BIN_EXE_hale"))
        .args(["doc", "--sigs", "--stdlib", "--query", "std::metrics"])
        .output()
        .expect("run doc --sigs --stdlib");
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(text.starts_with("// std: `std::metrics`: signatures\n"), "{text}");
    assert!(text.contains("\nlocus Counter {\n  params { "), "{text}");
    assert!(text.contains("\n  fn inc();\n"), "{text}");
    assert!(!text.contains("```") && !text.contains("**Effects") && !text.contains("###"), "{text}");
}
