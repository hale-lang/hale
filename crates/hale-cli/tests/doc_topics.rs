//! `hale doc`'s reference is whole, and its pages for what the language has
//! built in (`src/verbs/doc_topics.rs`) are true (downstream handoff: agents
//! read the compiler's binary for `ws::Hub`, `@repo` and `@form`'s methods).
//!
//! * every public `std::` path has an entry or a page;
//! * every page's example is a program `hale verify` takes with no finding;
//! * a form's page lists the methods the checker synthesizes, and its
//!   example calls each of them;
//! * a transport's page names every field its literal takes: the params of
//!   its library locus, less the ones the compiler writes, and the fields
//!   the compiler reads off the literal.

use std::collections::BTreeSet;
use std::path::PathBuf;
use std::process::Command;

fn hale(args: &[&str]) -> (bool, String, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_hale")).args(args).output().expect("run hale");
    (
        out.status.success(),
        String::from_utf8_lossy(&out.stdout).to_string(),
        String::from_utf8_lossy(&out.stderr).to_string(),
    )
}

fn items(query: &str) -> Vec<serde_json::Value> {
    let (ok, js, err) = hale(&["doc", "--stdlib", "--query", query, "--json"]);
    assert!(ok, "{query}: {err}");
    serde_json::from_str(&js).expect("json")
}

fn pages() -> Vec<serde_json::Value> {
    let (ok, js, err) = hale(&["doc", "--stdlib", "--json"]);
    assert!(ok, "{err}");
    let all: Vec<serde_json::Value> = serde_json::from_str(&js).expect("json");
    let pages: Vec<serde_json::Value> = all.into_iter().filter(|i| i["kind"] == "builtin").collect();
    assert!(pages.len() >= 16, "{} pages", pages.len());
    pages
}

fn text<'a>(v: &'a serde_json::Value, key: &str) -> &'a str {
    v[key].as_str().unwrap_or("")
}

/// The fenced program of a page.
fn example(page: &serde_json::Value) -> String {
    let doc = text(page, "doc");
    let from = doc.find("```hale\n").expect("an example") + "```hale\n".len();
    doc[from..from + doc[from..].find("\n```").expect("a closed fence")].to_string()
}

#[test]
fn every_public_path_is_documented() {
    let (ok, js, err) = hale(&["doc", "--stdlib", "--json"]);
    assert!(ok, "{err}");
    let all: Vec<serde_json::Value> = serde_json::from_str(&js).expect("json");
    let named: BTreeSet<&str> = all.iter().map(|i| text(i, "name")).collect();
    for (path, _) in hale_codegen::stdlib_path_renames() {
        let path = path.join("::");
        if named.contains(path.as_str()) {
            continue;
        }
        // one a page stands for: the path finds that page, and it alone
        let found = items(&path);
        assert!(found.len() == 1 && found[0]["kind"] == "builtin", "`{path}` has no entry and no page: {found:#?}");
    }
    // no signature names a type the reader cannot write
    for i in &all {
        let sigs = std::iter::once(text(i, "signature"))
            .chain(i["members"].as_array().into_iter().flatten().map(|m| text(m, "signature")));
        for s in sigs {
            assert!(!s.contains("__Std"), "{}: {s}", text(i, "name"));
        }
    }
}

#[test]
fn every_page_s_example_is_a_program_verify_takes() {
    let root = std::env::temp_dir().join(format!("hale_doc_topics_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    for (n, page) in pages().iter().enumerate() {
        let dir: PathBuf = root.join(format!("p{n}"));
        std::fs::create_dir_all(&dir).expect("mkdir");
        std::fs::write(dir.join("main.hl"), example(page) + "\n").expect("write");
        let d = dir.to_str().unwrap();
        for args in [["verify", d], ["build", d]] {
            let out = Command::new(env!("CARGO_BIN_EXE_hale")).args(args).current_dir(&dir).output().expect("run hale");
            assert!(
                out.status.success(),
                "{}: hale {}\n{}{}",
                text(page, "name"),
                args[0],
                String::from_utf8_lossy(&out.stdout),
                String::from_utf8_lossy(&out.stderr)
            );
        }
        let (formatted, _, err) = hale(&["fmt", "--check", d]);
        assert!(formatted, "{}: not in the canonical form\n{err}", text(page, "name"));
    }
    let _ = std::fs::remove_dir_all(&root);
}

/// The example calls every method the page lists, so `verify` above holds
/// each one's name, arguments and whether it fails; and a call of any other
/// is refused, so the list is whole.
#[test]
fn a_form_s_page_lists_its_methods() {
    for (form, other) in [
        ("vec", "has"),
        ("hashmap", "push"),
        ("set", "get"),
        ("ring_buffer", "is_empty"),
        ("heap", "get"),
        ("lru_cache", "is_empty"),
    ] {
        let page = &items(&format!("@form({form})"))[0];
        let program = example(page);
        let methods: Vec<&str> = page["members"].as_array().unwrap().iter().map(|m| text(m, "signature")).collect();
        assert!(!methods.is_empty(), "{form}");
        for m in &methods {
            let call = format!(".{}(", m.split('(').next().unwrap());
            assert!(program.contains(&call), "{form}'s example never calls `{m}`:\n{program}");
        }
        assert!(!methods.iter().any(|m| m.starts_with(&format!("{other}("))), "{form} has no `{other}`: {methods:?}");
        // its bare word finds it first
        assert_eq!(text(&items(form)[0], "name"), format!("@form({form})"));
    }
}

#[test]
fn a_transport_s_page_names_every_field_it_takes() {
    // what the compiler writes into the literal, or keeps in the locus
    const WRITTEN: &[&str] = &[
        "tid", "closed", "stops", "pending", "routes", "surface", "files", "streams", "name", "kind", "rows", "expiring",
        "revised", "has_expiry", "has_revised", "address", "stopped", "offered", "admitted", "rpc", "conns", "pends",
        "exposure",
    ];
    for (page, path, read_off) in [
        ("http::Rest", ["std", "api", "http", "Rest"], &["codec", "fallback", "hubs"][..]),
        ("http::Rpc", ["std", "api", "http", "Rpc"], &["codec"][..]),
        ("mcp::Rpc", ["std", "api", "mcp", "Rpc"], &[][..]),
        ("grpc::Rpc", ["std", "api", "grpc", "Rpc"], &["codec"][..]),
        ("unix::Rpc", ["std", "api", "unix", "Rpc"], &[][..]),
        ("intra_process::Rpc", ["std", "api", "intra_process", "Rpc"], &[][..]),
        ("ws::Hub", ["std", "api", "ws", "Hub"], &["as"][..]),
        ("udp::Hub", ["std", "api", "udp", "Hub"], &["as"][..]),
    ] {
        let (_, mangled) = hale_codegen::stdlib_path_renames().iter().find(|(p, _)| *p == path).expect("a public path");
        let locus = hale_codegen::stdlib_doc_sources()
            .iter()
            .flat_map(|s| hale_syntax::parse_source(s).expect("the stdlib parses").items)
            .find_map(|i| match i {
                hale_syntax::ast::TopDecl::Locus(l) if l.name.name == *mangled => Some(l),
                _ => None,
            })
            .expect("its locus");
        let params = locus.members.iter().find_map(|m| match m {
            hale_syntax::ast::LocusMember::Params(p) => Some(p.params.iter().map(|p| p.name.name.clone()).collect::<Vec<_>>()),
            _ => None,
        });
        let want: BTreeSet<String> = params
            .expect("params")
            .into_iter()
            .filter(|p| !WRITTEN.contains(&p.as_str()))
            .chain(read_off.iter().map(|f| f.to_string()))
            .collect();
        let found = items(page);
        assert_eq!(found.len(), 1, "{page}");
        let sig = text(&found[0], "signature");
        let inner = sig[sig.find('{').unwrap() + 1..sig.rfind('}').unwrap()].to_string();
        let got: BTreeSet<String> = inner
            .split(", ")
            .filter_map(|f| f.split(':').next())
            .map(|f| f.trim().to_string())
            .filter(|f| !f.is_empty())
            .collect();
        assert_eq!(got, want, "{page}: the fields its page names, and the ones its literal takes");
    }
}

/// The words a reader comes with (the handoff's, and the library path a
/// diagnostic spells) reach the page, before anything else.
#[test]
fn the_words_a_reader_has_find_the_page() {
    for (word, page) in [
        ("repo", "@repo"),
        ("@repo", "@repo"),
        ("ws::Hub", "ws::Hub"),
        ("std::api::ws::Hub", "ws::Hub"),
        ("mcp", "mcp::Rpc"),
        ("std::api::http::Rest", "http::Rest"),
        ("unix", "unix::Rpc"),
        ("serve", "api::serve"),
        ("hashmap", "@form(hashmap)"),
        ("@form", "@form"),
    ] {
        assert_eq!(text(&items(word)[0], "name"), page, "`hale doc {word}`");
    }
    for word in ["Hub", "Rpc"] {
        let names: Vec<String> = items(word).iter().take(2).map(|i| text(i, "name").to_string()).collect();
        assert!(names.iter().all(|n| n.ends_with(&format!("::{word}"))), "`hale doc {word}`: {names:?}");
    }
    // the wire behavior of a response is its entry's
    let response = &items("takeover_raw")[0];
    assert_eq!(text(response, "name"), "std::http::Response");
    let members = response["members"].to_string();
    // a takeover over TLS is the session's, not the fd's (#2529 review)
    assert!(text(response, "doc").contains("`req.conn_tls`") && text(response, "doc").contains("`std::io::tls::send_bytes`"));
    assert!(text(response, "doc").contains("`HEAD`") && members.contains("takeover_raw: Bool") && members.contains("headers: String"));
}

/// `--sigs` states each thing once: a struct's fields are its signature's,
/// and a form's methods its one generated line.
#[test]
fn the_outline_states_a_field_and_a_method_once() {
    let outline = |query: &str| {
        let (ok, out, err) = hale(&["doc", "--sigs", "--stdlib", "--query", query]);
        assert!(ok, "{query}: {err}");
        out
    };
    for (query, field) in [("std::http::Response", "takeover_raw: Bool;"), ("std::http::Request", "conn_tls: Int;")] {
        let out = outline(query);
        assert_eq!(out.matches(field).count(), 1, "{out}");
        assert_eq!(out.matches('{').count(), 1, "one body: {out}");
    }
    let ring = outline("@form(ring_buffer)");
    assert!(
        ring.contains("{ capacity { pool events of T; } }\n  // generated: push(x) -> Bool, pop() -> T fallible(EmptyError), "),
        "{ring}"
    );
    assert_eq!(ring.matches("push(x)").count(), 1, "{ring}");
}
