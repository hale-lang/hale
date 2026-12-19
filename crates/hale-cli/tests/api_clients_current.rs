//! GH #1417, R8a: the clients committed in this repository are what their
//! surfaces generate (`scripts/api-clients.sh --check`), and a client whose
//! surface moved is refused with the drift named.

use std::path::{Path, PathBuf};
use std::process::Command;

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn hale(args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_hale")).args(args).env("HALE_SKIP_STALE_CHECK", "1").output().expect("run hale")
}

/// Every committed client is current: the script regenerates each one in
/// memory and compares, so a change to the rows, the generator or the
/// preamble that was not followed by `scripts/api-clients.sh` fails here.
#[test]
fn every_committed_client_is_current() {
    let out = Command::new("bash")
        .arg(root().join("scripts/api-clients.sh"))
        .arg("--check")
        .current_dir(root())
        .env("HALE_BIN", env!("CARGO_BIN_EXE_hale"))
        .output()
        .expect("run scripts/api-clients.sh");
    assert!(
        out.status.success(),
        "a committed client is stale; run scripts/api-clients.sh:\n{}",
        String::from_utf8_lossy(&out.stderr)
    );
}

/// A client generated against a surface that has since moved is refused,
/// and the refusal says which digest it was made against.
#[test]
fn a_client_of_a_moved_surface_is_refused() {
    let dir = std::env::temp_dir().join(format!("hale_api_client_drift_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let program = dir.join("program.hl");
    let src = std::fs::read_to_string(root().join("tests/api-contract/program.hl")).unwrap();
    std::fs::write(&program, &src).unwrap();
    let client = dir.join("client.hl");
    let (p, c) = (program.to_str().unwrap(), client.to_str().unwrap());
    let made = hale(&["api", "client", "--surface", "Public", "--lang", "hale", "--out", c, p]);
    assert!(made.status.success(), "{}", String::from_utf8_lossy(&made.stderr));
    let text = std::fs::read_to_string(&client).unwrap();
    assert!(text.contains("const SURFACE_DIGEST: String = \"fnv1a64:a8930d6e7998e986\";"), "the client names the digest in a constant");
    assert!(text.contains("(fnv1a64:a8930d6e7998e986)"), "and in a comment");
    let ok = hale(&["api", "client", "--surface", "Public", "--lang", "hale", "--check", c, p]);
    assert!(ok.status.success(), "{}", String::from_utf8_lossy(&ok.stderr));
    // a row moves: the surface's digest moves with it
    std::fs::write(&program, src.replace("rpc Orders::cancel requires: [trader];", "rpc Orders::cancel requires: [operator];")).unwrap();
    let stale = hale(&["api", "client", "--surface", "Public", "--lang", "hale", "--check", c, p]);
    assert_eq!(stale.status.code(), Some(1), "{}", String::from_utf8_lossy(&stale.stderr));
    let err = String::from_utf8_lossy(&stale.stderr);
    assert!(err.contains("made against Public fnv1a64:a8930d6e7998e986"), "names the digest it was made against: {err}");
    assert!(err.contains("the surface is now fnv1a64:"), "and the digest now: {err}");
    // a hand edit that leaves the digest alone is drift too
    std::fs::write(&program, &src).unwrap();
    std::fs::write(&client, text.replace("fn orders_place", "fn orders_place_by_hand")).unwrap();
    let edited = hale(&["api", "client", "--surface", "Public", "--lang", "hale", "--check", c, p]);
    assert_eq!(edited.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&edited.stderr).contains("is not what it generates"));
    let _ = std::fs::remove_dir_all(&dir);
}

/// Two runs, and two checkouts, generate the same bytes.
#[test]
fn a_client_is_the_same_bytes_on_two_runs_and_two_checkouts() {
    let dir = std::env::temp_dir().join(format!("hale_api_client_det_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let elsewhere = dir.join("a/deeper/checkout");
    std::fs::create_dir_all(&elsewhere).unwrap();
    let copy = elsewhere.join("program.hl");
    std::fs::copy(root().join("tests/api-contract/program.hl"), &copy).unwrap();
    let original = root().join("tests/api-contract/program.hl");
    let run = |program: &Path, lang: &str| {
        let out = hale(&["api", "client", "--surface", "Admin", "--lang", lang, program.to_str().unwrap()]);
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        out.stdout
    };
    for lang in ["hale", "ts"] {
        let (a, b, c) = (run(&original, lang), run(&original, lang), run(&copy, lang));
        assert!(!a.is_empty());
        assert_eq!(a, b, "{lang}: two runs");
        assert_eq!(a, c, "{lang}: two checkouts");
        assert!(!String::from_utf8_lossy(&a).contains("hale_api_client_det"), "{lang}: no path of the checkout");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// Two JSON keys that spell one Hale identifier (`a-b`, `a_b`) are two fields of the client: the
/// first keeps `a_b`, the second is `a_b_2`, the client checks, `--check` accepts it, and both
/// wire keys round-trip.
#[test]
fn keys_that_spell_one_identifier_are_two_fields_with_both_wire_keys() {
    let dir = std::env::temp_dir().join(format!("hale_api_client_keys_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let program = dir.join("program.hl");
    std::fs::write(
        &program,
        "type Payload {\n    a: Int `json:\"a-b\"`;\n    b: Int `json:\"a_b\"`;\n}\nlocus Echo { fn echo(p: Payload) -> Payload { return p; } }\napi Public { rpc Echo::echo; }\nfn main() { }\n",
    )
    .unwrap();
    let client = dir.join("client.hl");
    let (p, c) = (program.to_str().unwrap(), client.to_str().unwrap());
    let made = hale(&["api", "client", "--surface", "Public", "--lang", "hale", "--out", c, p]);
    assert!(made.status.success(), "{}", String::from_utf8_lossy(&made.stderr));
    let text = std::fs::read_to_string(&client).unwrap();
    // each field carries its wire key where its name is not it, so the api codec reads both
    assert!(text.contains("a_b: Int `json:\"a-b\"`;") && text.contains("a_b_2: Int `json:\"a_b\"`;"), "{text}");
    let checked = hale(&["check", c]);
    assert!(checked.status.success(), "{}{}", String::from_utf8_lossy(&checked.stdout), String::from_utf8_lossy(&checked.stderr));
    let current = hale(&["api", "client", "--surface", "Public", "--lang", "hale", "--check", c, p]);
    assert!(current.status.success(), "{}", String::from_utf8_lossy(&current.stderr));
    // both keys cross the wire: the encoder writes them, the decoder reads them
    let probe = dir.join("probe.hl");
    let main = "\nfn main() {\n    println(Payload::api_encode(Payload { a_b: 1, a_b_2: 2 }));\n    let d = Payload::api_decode(\"{\\\"a-b\\\":5,\\\"a_b\\\":7}\") or { return; };\n    println(to_string(d.a_b) + \" \" + to_string(d.a_b_2));\n}\n";
    std::fs::write(&probe, format!("{text}{main}")).unwrap();
    let ran = hale(&["run", probe.to_str().unwrap()]);
    assert!(ran.status.success(), "{}{}", String::from_utf8_lossy(&ran.stdout), String::from_utf8_lossy(&ran.stderr));
    assert_eq!(String::from_utf8_lossy(&ran.stdout), "{\"a-b\":1,\"a_b\":2}\n5 7\n");
    let _ = std::fs::remove_dir_all(&dir);
}

/// GH #2443: `--out` makes the file's missing parent directories, as
/// `hale api export --out` does.
#[test]
fn the_client_out_file_s_parents_are_made() {
    let dir = std::env::temp_dir().join(format!("hale_api_client_parents_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let program = dir.join("program.hl");
    std::fs::write(&program, std::fs::read_to_string(root().join("tests/api-contract/program.hl")).unwrap()).unwrap();
    let client = dir.join("gen").join("clients").join("desk.ts");
    let made = hale(&["api", "client", "--surface", "Public", "--lang", "ts", "--out", client.to_str().unwrap(), program.to_str().unwrap()]);
    assert!(made.status.success(), "{}", String::from_utf8_lossy(&made.stderr));
    assert!(client.is_file(), "the client is written under directories that did not exist");
    let _ = std::fs::remove_dir_all(&dir);
}

/// Two hubs may each have a stream of one name (a program's `Ticks` on one,
/// an imported `Ticks` on the other). Their clients' declarations are told
/// apart by the hub's name, and each still subscribes to `Ticks` (#2518
/// review: the generators refused the second).
#[test]
fn two_hubs_streams_of_one_name_are_two_subscriptions() {
    let dir = std::env::temp_dir().join(format!("hale_api_client_two_hubs_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("lib")).unwrap();
    std::fs::create_dir_all(dir.join("app")).unwrap();
    std::fs::write(dir.join("lib/lib.hl"), "type Tick { far: Int; }\ntopic Ticks { payload: Tick; }\n").unwrap();
    std::fs::write(
        dir.join("app/main.hl"),
        r#"import "../lib" as lib;
type Tick { near: Int; }
topic Ticks { payload: Tick; }
topic Alone { payload: Tick; }
locus Subscribe { fn far_off_ticks(t: Tick) -> Tick { return t; } }
api Public { rpc Subscribe::far_off_ticks; }
locus Tokens {
    fn principal(token: String) -> std::api::Principal { return std::api::Principal { mode: "bearer", name: token }; }
    fn refused() -> String { return "no"; }
}
locus Maker {
    bus { publish Ticks; publish Alone; publish lib::Ticks; }
    fn make(n: Int) { Ticks <- Tick { near: n }; Alone <- Tick { near: n }; lib::Ticks <- lib::Tick { far: n }; }
}
main locus Desk {
    params {
        bearer: Tokens = Tokens { };
        near: ws::Hub = ws::Hub { bind: "127.0.0.1:0", principals: self.bearer, as: "24h" };
        far: ws::Hub = ws::Hub { bind: "127.0.0.1:0", principals: self.bearer, as: "far-off" };
        maker: Maker = Maker { };
    }
    bindings {
        Ticks: self.near requires: [], bound: 4, on_full: drop_old;
        Alone: self.near requires: [], bound: 4, on_full: drop_old;
        lib::Ticks: self.far requires: [], bound: 4, on_full: drop_old;
    }
    run() { self.maker.make(1); }
}
fn main() { Desk { }; }
"#,
    )
    .unwrap();
    let app = dir.join("app");
    for (lang, declared, wire) in [
        ("ts", ["function subscribeHub24hTicks(", "function subscribeFarOffTicks2(", "function subscribeAlone("], "__apiSubscribe(opts, \"Ticks\","),
        ("js", ["function subscribeHub24hTicks(", "function subscribeFarOffTicks2(", "function subscribeAlone("], "__apiSubscribe(opts, \"Ticks\","),
        ("hale", ["Hub24hTicksSubscription", "FarOffTicks2Subscription", "AloneSubscription"], r#"\"topic\":\"Ticks\""#),
    ] {
        let made = hale(&["api", "client", "--surface", "Public", "--lang", lang, app.to_str().unwrap()]);
        let text = String::from_utf8_lossy(&made.stdout).to_string();
        assert!(made.status.success(), "{lang}: {}", String::from_utf8_lossy(&made.stderr));
        for d in declared {
            assert!(text.contains(d), "{lang}: no `{d}` in\n{text}");
        }
        assert_eq!(text.matches(wire).count(), 2, "{lang}: both subscribe to `Ticks`:\n{text}");
        if lang == "hale" {
            let client = dir.join("client.hl");
            std::fs::write(&client, &text).unwrap();
            let checked = hale(&["check", client.to_str().unwrap()]);
            assert!(checked.status.success(), "{}{}", String::from_utf8_lossy(&checked.stdout), String::from_utf8_lossy(&checked.stderr));
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
}
