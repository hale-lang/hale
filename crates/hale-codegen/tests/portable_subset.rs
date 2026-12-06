//! The portable subset (F.40 phase 3, P3 3 of 3;
//! `notes/f40-capability-matrix.md` § 5, item 4): the programs whose
//! stdout agrees byte for byte between the native binary and the wasm32
//! module run under node.
//!
//! Each program is built for both targets and run on both, and the two
//! outputs are compared. A `fn main` program is built for wasm32 as it
//! is (the loader runs `main`), or, where the design names it so,
//! through `--wrap-main`'s rewrite (the playground's examples). The
//! comparison proves agreement for these programs and nothing outside
//! them: no namespace or operation is `Lower` on wasm32 because a
//! program here happens to call it (that is the lowering contracts' and
//! probes' job). Skipped, naming what is missing, when node, clang or
//! wasm-ld is absent; CI installs all three.

use std::path::PathBuf;
use std::process::Command;

use hale_codegen::{BuildOptions, CompileTarget};

#[path = "support/harness.rs"]
mod harness;
#[path = "support/build.rs"]
mod build_opts;
#[path = "support/wasm_module.rs"]
mod wasm_module;

fn tool(name: &str) -> Option<String> {
    [name.to_string(), format!("{name}-18")].into_iter().find(|c| Command::new(c).arg("--version").output().is_ok())
}

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// How the wasm32 build reaches `main`.
#[derive(Clone, Copy, PartialEq)]
enum Entry {
    /// The module's `main`, which the loader runs.
    Main,
    /// `--wrap-main`: `fn main` becomes the `@export` entry's body.
    Wrapped,
}

/// The design's programs: `crates/hale-codegen/tests/wasm_target.rs`'s
/// struct sum, sum of squares and wrapped main, its string and decimal
/// formatting with `console_log` replaced by `println`,
/// `crates/hale-cli/tests/wasm_link_is_quiet.rs`'s byte and string
/// views, and `crates/hale-types/tests/wasm_target_gating.rs`'s
/// portable stdlib program.
const PROGRAMS: &[(&str, Entry, &str)] = &[
    (
        "struct_sum",
        Entry::Main,
        r#"
        type Point { a: Int; b: Int; c: Int; }
        fn struct_sum() -> Int {
            let mut p = Point { a: 0, b: 0, c: 0 };
            let mut i = 1;
            while i <= 10 {
                p.a = p.a + i;
                p.b = p.a * 2;
                p.c = p.a + p.b;
                i = i + 1;
            }
            return p.a + p.b + p.c;
        }
        fn main() { println("STRUCTSUM=", struct_sum()); }
        "#,
    ),
    (
        "sum_of_squares",
        Entry::Main,
        r#"
        fn compute() -> Int {
            let mut acc = 0;
            let mut i = 1;
            while i <= 10 { acc = acc + i * i; i = i + 1; }
            return acc;
        }
        fn main() { println("compute=", compute()); }
        "#,
    ),
    (
        "wrapped_main",
        Entry::Wrapped,
        r#"
        fn main() {
            let msg: String = "wrapped-main-ran";
            println(msg);
        }
        "#,
    ),
    (
        "string_int_concat",
        Entry::Main,
        r#"
        fn main() {
            println("n=" + 5);
            println("neg=" + (0 - 42));
            println(7 + "=seven");
            println("{\"kind\":" + 3 + ",\"ref\":" + 11 + "}");
            println("f=" + 3.5);
        }
        "#,
    ),
    (
        // a Float's text is the runtime's own formatter, not the libc's:
        // the shortest that reads back, the same bytes on both targets
        "float_text",
        Entry::Main,
        r#"
        fn main() {
            println(0.1 + 0.2);
            println(99.999995);
            println(100.0 / 3.0);
            println(100.0);
            println(1234567.0);
            println(1e-300);
            println(1.7976931348623157e308);
            println(5e-324);
            println(-0.0);
            println("t=" + to_string(2.0 / 3.0) + " i=" + f"{1e21}");
        }
        "#,
    ),
    (
        // reading a Float back is the runtime's own exact reader, not the
        // libc's strtod (the wasm shim's read 5e-324 as 0): each edge's
        // text, and the text of what it reads as, the same on both targets,
        // so the same bits
        "float_read_back",
        Entry::Main,
        r#"
        fn show(t: String) {
            if std::str::can_parse_float(t) {
                let v = std::str::parse_float(t) or 0.0;
                println(t + " -> " + to_string(v) + " " + to_string(std::str::parse_float(to_string(v)) or 0.0));
            } else {
                println(t + " -> refused");
            }
        }
        fn main() {
            show("5e-324");
            show("4.9406564584124654e-324");
            show("2.4703282292062328e-324");
            show("2.4703282292062327e-324");
            show("2.2250738585072014e-308");
            show("2.2250738585072011e-308");
            show("1.7976931348623157e308");
            show("1.7976931348623158e308");
            show("1.5e-310");
            show("9007199254740993");
            show("9007199254740995");
            show("1e23");
            show("0.30000000000000004");
            show("1e-400");
            show("1e400");
            show(to_string(5e-324));
            show(to_string(1.7976931348623157e308));
        }
        "#,
    ),
    (
        "decimal",
        Entry::Main,
        r#"
        fn main() {
            println("a=" + 5.0d);
            println("b=" + 19.99d);
            println("neg=" + (0.0d - 2.5d));
            println("mul=" + (19.99d * 3.0d));
            println("div=" + (10.0d / 4.0d));
            println("tf=" + std::decimal::to_float(19.99d));
        }
        "#,
    ),
    (
        "byte_and_string_views",
        Entry::Main,
        r#"
        fn main() {
            let b = std::bytes::BytesBuilder { initial_cap: 64 };
            b.append(std::bytes::from_string("hello"));
            let v = b.view();
            println("len=", len(v));
            println("b0=", std::bytes::at(v, 0) or -1);
            let t = b.text_view();
            println(t);
        }
        "#,
    ),
    (
        "decimal_from",
        Entry::Main,
        r#"
        fn main() {
            println("i=" + std::decimal::from_int(-7));
            println("f=" + (std::decimal::from_float(19.99) or 0.0d));
            println("half=" + (std::decimal::from_float(0.0009765625) or 0.0d));
            println("big=" + (std::decimal::from_float(1.0e29) or 0.0d));
            println("nan=" + (std::decimal::from_float(std::math::nan()) or -1.0d));
        }
        "#,
    ),
    // Ed25519 (Monocypher, compiled for wasm32 by the link): RFC 8032's
    // TEST 1 key pair and signature, and its verification.
    (
        "ed25519",
        Entry::Main,
        r#"
        fn main() {
            let seed = std::hex::decode("9d61b19deffd5a60ba844af492ec2cc44449c5697b326919703bac031cae7f60") or b"";
            let (pk, sk) = std::crypto::ed25519_keypair(seed) or (b"", b"");
            println("pk=" + std::hex::encode(pk));
            let sig = std::crypto::ed25519_sign(sk, b"") or b"";
            println("sig=" + std::hex::encode(sig));
            println(std::crypto::ed25519_verify(pk, b"", sig));
            println(std::crypto::ed25519_verify(pk, b"x", sig));
        }
        "#,
    ),
    // spec/crypto.md's Monocypher primitives, compiled for wasm32 by the
    // same link (Argon2id's work area from the bundled libc's `malloc`):
    // an XChaCha20-Poly1305 seal and open, BLAKE2b-512("abc"), RFC 9106's
    // Argon2id vector and RFC 7748 § 6.1's X25519 secret.
    (
        "monocypher_symmetric",
        Entry::Main,
        r#"
        fn fill(v: Int, n: Int) -> Bytes {
            let mut b = b"";
            let mut i = 0;
            while i < n {
                b = std::bytes::concat(b, std::bytes::from_int(v));
                i = i + 1;
            }
            return b;
        }

        fn main() {
            let key = std::crypto::aead::xchacha20poly1305::Key { key: fill(7, 32) };
            let sealed = std::crypto::aead::xchacha20poly1305::seal(key, fill(9, 24), b"portable", b"ad") or b"";
            println("sealed=" + std::hex::encode(sealed));
            let opened = std::crypto::aead::xchacha20poly1305::open(key, fill(9, 24), sealed, b"ad") or b"refused";
            println("opened=" + std::str::from_bytes(opened));
            println("blake2b=" + std::hex::encode(std::crypto::blake2b(b"abc")));
            let tag = std::crypto::argon2id_with(fill(1, 32), fill(2, 16), fill(3, 8), fill(4, 12), 32, 3, 4, 32) or b"";
            println("argon2id=" + std::hex::encode(tag));
            let a = std::hex::decode("77076d0a7318a57d3c16c17251b26645df4c2f87ebc0992ab177fba51db92c2a") or b"";
            let b = std::hex::decode("de9edb7d7b7dc1b4d35b61c2ece435373f8343c85b78674dadfc7e146f882b4f") or b"";
            let k = std::crypto::x25519::shared(a, b) or b"";
            println("x25519=" + std::hex::encode(k));
        }
        "#,
    ),
    // #2302 review: Argon2id's work area is reused on wasm32, whose `free`
    // reclaims nothing: 70 checks of 64 MiB in one instance stay within
    // wasm32's 4 GiB, where an area a call (4.4 GiB) would not.
    (
        "monocypher_argon2_reuse",
        Entry::Main,
        r#"
        fn main() {
            let mut i = 0;
            let mut tag = b"";
            while i < 70 {
                tag = std::crypto::argon2id_with(b"password", b"saltsalt", b"", b"", 65536, 1, 1, 32) or b"";
                i = i + 1;
            }
            println("checks=", i, " tag=" + std::hex::encode(tag));
        }
        "#,
    ),
    (
        "portable_stdlib",
        Entry::Main,
        r#"
        fn main() {
            let n = std::str::parse_int("42") or 0;
            let b = std::bytes::BytesBuilder { };
            b.append_u32_le(n);
            println("n=", n);
        }
        "#,
    ),
];

/// The playground's examples, built for wasm32 through `--wrap-main`
/// as `play/build.sh` builds them.
const PLAY: &[&str] = &["collections", "decimal", "closure", "enums", "fallible", "jobqueue"];

fn run_native(name: &str, src: &str) -> Result<String, String> {
    let bin = harness::unique_bin(&format!("hale_portable_{name}_native"));
    let opts = BuildOptions { target: CompileTarget::Native, ..build_opts::options() };
    build_opts::build_source(src, &bin, &opts).map_err(|e| format!("native build: {e}"))?;
    let out = Command::new(&bin).output().map_err(|e| format!("run: {e}"))?;
    let _ = std::fs::remove_file(&bin);
    if !out.status.success() {
        return Err(format!("native run exited {:?}: {}", out.status.code(), String::from_utf8_lossy(&out.stderr)));
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

fn run_wasm(name: &str, src: &str, program: &hale_syntax::ast::Program, entry: Entry, node: &str) -> Result<String, String> {
    let mut program = program.clone();
    if entry == Entry::Wrapped && !hale_syntax::desugar::wrap_main_as_wasm_export(&mut program) {
        return Err("--wrap-main found no `fn main` to wrap".to_string());
    }
    let wasm = harness::unique_bin(&format!("hale_portable_{name}")).with_extension("wasm");
    let opts = BuildOptions { target: CompileTarget::Wasm32, ..build_opts::options() };
    let built = if entry == Entry::Wrapped {
        // wrapped by the `--wrap-main` desugar above, which no source text spells: built from the AST
        build_opts::build_program(&program, &wasm, &[], &opts)
    } else {
        build_opts::build_source(src, &wasm, &opts)
    };
    built.map_err(|e| format!("wasm32 build: {e}"))?;
    let held = wasm_module::backstop(&format!("portable_subset::{name}"), &program, &wasm);
    let loader = wasm.with_extension("mjs");
    let out = Command::new(node).arg(&loader).output().map_err(|e| format!("node: {e}"))?;
    let _ = std::fs::remove_file(&wasm);
    let _ = std::fs::remove_file(&loader);
    held?;
    if !out.status.success() {
        return Err(format!("node exited {:?}: {}", out.status.code(), String::from_utf8_lossy(&out.stderr)));
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

#[test]
fn the_portable_subset_prints_the_same_bytes_natively_and_under_node() {
    let missing: Vec<&str> = ["clang", "wasm-ld", "node"].into_iter().filter(|t| tool(t).is_none()).collect();
    if !missing.is_empty() {
        eprintln!("SKIP the portable subset: {} not found", missing.join(", "));
        return;
    }
    let node = tool("node").expect("checked above");
    let mut cases: Vec<(String, Entry, String)> =
        PROGRAMS.iter().map(|(n, e, s)| (n.to_string(), *e, s.to_string())).collect();
    for name in PLAY {
        let path = repo_root().join(format!("play/examples/{name}.hl"));
        let src = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
        cases.push((format!("play/{name}"), Entry::Wrapped, src));
    }
    let failures: Vec<String> = std::thread::scope(|s| {
        let handles: Vec<_> = cases
            .iter()
            .map(|(name, entry, src)| {
                let node = &node;
                s.spawn(move || {
                    let program = hale_syntax::parse_source(src).map_err(|e| format!("{name}: parse: {e:?}"))?;
                    let tag = name.replace('/', "_");
                    let native = run_native(&tag, src).map_err(|e| format!("{name}: {e}"))?;
                    let wasm = run_wasm(&tag, src, &program, *entry, node).map_err(|e| format!("{name}: {e}"))?;
                    if native.is_empty() {
                        return Err(format!("{name}: printed nothing"));
                    }
                    if native != wasm {
                        return Err(format!("{name}: the outputs differ\n--- native\n{native}--- wasm32 under node\n{wasm}"));
                    }
                    Ok(())
                })
            })
            .collect();
        handles.into_iter().filter_map(|h| h.join().expect("a case thread").err()).collect()
    });
    assert!(failures.is_empty(), "{}", failures.join("\n\n"));
}

/// #2302 review: on wasm32 a larger Argon2id work area that cannot be had
/// (one past wasm32's 4 GiB) is that call's refusal, and the area the
/// module already holds stays for the calls that fit it: the same check
/// again answers the same tag. Wasm32 only: natively the large area would
/// be granted (and filled).
#[test]
fn argon2id_on_wasm32_keeps_its_area_when_a_larger_one_is_refused() {
    let missing: Vec<&str> = ["clang", "wasm-ld", "node"].into_iter().filter(|t| tool(t).is_none()).collect();
    if !missing.is_empty() {
        eprintln!("SKIP: {} not found", missing.join(", "));
        return;
    }
    let node = tool("node").expect("checked above");
    let src = r#"
        fn main() {
            let first = std::crypto::argon2id_with(b"password", b"saltsalt", b"", b"", 65536, 1, 1, 32) or b"";
            let larger = std::crypto::argon2id_with(b"password", b"saltsalt", b"", b"", 4190000, 1, 1, 32) or b"refused";
            let again = std::crypto::argon2id_with(b"password", b"saltsalt", b"", b"", 65536, 1, 1, 32) or b"";
            println("first=", len(first), " larger=" + std::str::from_bytes(larger), " again=", len(again), " same=", std::crypto::constant_time_eq(first, again));
        }
    "#;
    let program = hale_syntax::parse_source(src).expect("parses");
    let out = run_wasm("argon2_refused_growth", src, &program, Entry::Main, &node).expect("runs under node");
    assert_eq!(out.trim(), "first=32 larger=refused again=32 same=true", "{out}");
}


/// `xchacha20poly1305::credential_key` resolves a `std::secret::Credential`
/// (the environment, a file, the vault's HTTP API), none of which wasm32
/// has: a program that names it is refused there, naming `std::env`. It
/// lives in a file of its own (`crypto_credential_key.hl`), so a program
/// that uses the rest of the cipher without it is not (the portable
/// subset's xchacha20poly1305 case, and the Argon2id one above).
#[test]
fn credential_key_is_refused_on_wasm32() {
    let missing: Vec<&str> = ["clang", "wasm-ld", "node"].into_iter().filter(|t| tool(t).is_none()).collect();
    if !missing.is_empty() {
        eprintln!("SKIP: {} not found", missing.join(", "));
        return;
    }
    let node = tool("node").expect("checked above");
    let src = r#"
        fn main() {
            let k = std::crypto::aead::xchacha20poly1305::credential_key(std::secret::Credential { vault: "k" }, b"", b"v1") or std::crypto::aead::xchacha20poly1305::Key { };
            println("ready=", k.ready());
        }
    "#;
    let program = hale_syntax::parse_source(src).expect("parses");
    let err = run_wasm("credential_key_wasm", src, &program, Entry::Main, &node).expect_err("refused on wasm32");
    assert!(err.contains("wasm32 build") && err.contains("std::env"), "{err}");
}
