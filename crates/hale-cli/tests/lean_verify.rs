//! `hale verify --lean`, `--lean-check` and `--check-lean` on the pilots of
//! RFC #2332 (F.69): the generated Lean package is a fresh emission byte for
//! byte, the committed copies under `tests/lean/pilot/{pilot,families}.lean/`
//! are current, a hand edit is refused, the broken variant is refused at
//! its claim's line and gets no theorem, and — where `lake` is installed —
//! Lean checks every theorem of both pilots inside a pinned budget and
//! refuses a forged certificate as a soundness bug named at the claim.
//! Without `lake` the Lean half says so and is skipped; the rest still
//! holds.
//!
//! Its own binary (`Cargo.toml`): CI's `lean` job names it.

use std::path::{Path, PathBuf};
use std::process::Command;

#[path = "lean_verify/inferred.rs"]
mod inferred;

#[path = "lean_verify/indices.rs"]
mod indices;

#[path = "lean_verify/propositions.rs"]
mod propositions;

#[path = "lean_verify/repetition.rs"]
mod repetition;

#[path = "lean_verify/sampling.rs"]
mod sampling;

#[path = "lean_verify/structural.rs"]
mod structural;

fn hale() -> Command {
    Command::new(env!("CARGO_BIN_EXE_hale"))
}

fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..").canonicalize().expect("the repository root")
}

#[cfg(any(
    all(target_os = "linux", target_arch = "x86_64"),
    all(target_os = "macos", target_arch = "aarch64")
))]
#[path = "../src/verbs/check/lean/allocator_lock.rs"]
mod allocator_lock;

#[test]
#[cfg(any(
    all(target_os = "linux", target_arch = "x86_64"),
    all(target_os = "macos", target_arch = "aarch64")
))]
fn linked_allocator_lock_rejects_calling_lock_in_place_of_unlock() {
    if lake().is_none() {
        return;
    }
    let dir = scratch("allocator-lock");
    std::fs::copy(repo().join("tests/lean/verification/ordinary.hl"), dir.join("main.hl")).unwrap();
    let (code, out, err) = run(&["build", "main.hl", "--target-cpu", "portable", "-o", "app"], &dir);
    assert_eq!(code, 0, "{out} {err}");
    let image = dir.join("app");
    let pkg = dir.join("pkg");
    allocator_lock::check(&image, &pkg).unwrap();
    let manifest: serde_json::Value =
        serde_json::from_slice(&std::fs::read(pkg.join("MANIFEST.json")).unwrap()).unwrap();
    assert_eq!(manifest["roots"][0], "allocator_lock");
    assert_eq!(manifest["whole_program"], false);
    let output = Command::new("lean")
        .current_dir(&pkg)
        .env("LEAN_PATH", &pkg)
        .arg("-DwarningAsError=true")
        .arg(repo().join("tests/lean/verification/lock.lean"))
        .output()
        .unwrap();
    assert!(output.status.success(), "{}\n{}",
        String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr));

    // Retarget the actual direct call. Keep both imports, the argument
    // preparation, every branch and the frame restoration unchanged.
    let mut bytes = std::fs::read(&image).unwrap();
    let offset = manifest["offset"].as_u64().unwrap() as usize;
    let size = manifest["window"].as_u64().unwrap() as usize;
    let code = &mut bytes[offset..offset + size];
    let base = manifest["address"].as_i64().unwrap();
    let lock = manifest["targets"]["pthread_mutex_lock"].as_i64().unwrap();
    let unlock = manifest["targets"]["pthread_mutex_unlock"].as_i64().unwrap();
    let mut redirected = 0;
    if cfg!(target_arch = "aarch64") {
        for (i, word) in code.chunks_exact_mut(4).enumerate() {
            let pc = base + 4 * i as i64;
            let bl = |addr: i64| (0x9400_0000u32 | (((addr - pc) / 4) as u32 & 0x03ff_ffff)).to_le_bytes();
            if word == bl(unlock) {
                word.copy_from_slice(&bl(lock));
                redirected += 1;
            }
        }
    } else {
        for i in 0..code.len().saturating_sub(4) {
            let pc = base + i as i64 + 5;
            let rel = |addr: i64| i32::try_from(addr - pc).unwrap().to_le_bytes();
            if code[i] == 0xe8 && code[i + 1..i + 5] == rel(unlock) {
                code[i + 1..i + 5].copy_from_slice(&rel(lock));
                redirected += 1;
            }
        }
    }
    assert_eq!(redirected, 1);
    let changed = dir.join("changed");
    std::fs::write(&changed, bytes).unwrap();
    let bad = dir.join("bad");
    let refusal = allocator_lock::check(&changed, &bad).unwrap_err();
    assert_eq!(refusal.to_string(), "allocator lock proof refused");
    assert!(!bad.join("MANIFEST.json").exists());
}

fn pilot() -> PathBuf {
    repo().join("tests/lean/pilot")
}

fn scratch(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("hale_lean_verify_{}_{}", std::process::id(), tag));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("mkdir");
    dir
}

fn run(args: &[&str], cwd: &Path) -> (i32, String, String) {
    let out = hale().args(args).current_dir(cwd).output().expect("hale runs");
    (
        out.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&out.stdout).to_string(),
        String::from_utf8_lossy(&out.stderr).to_string(),
    )
}

fn lake() -> Option<PathBuf> {
    if let Ok(path) = std::env::var("PATH") {
        for dir in std::env::split_paths(&path) {
            let c = dir.join("lake");
            if c.is_file() {
                return Some(c);
            }
        }
    }
    let home = std::env::var_os("HOME")?;
    let c = Path::new(&home).join(".elan/bin/lake");
    c.is_file().then_some(c)
}

#[test]
fn wasm_allocator_wraps_size_and_alignment_independently() {
    if lake().is_none() || Command::new("wasm-ld").arg("--version").output().is_err() {
        return;
    }
    let dir = scratch("wasm-allocator");
    std::fs::copy(repo().join("tests/lean/verification/linear.hl"), dir.join("main.hl")).unwrap();
    let (code, out, err) =
        run(&["build", "main.hl", "--target", "wasm32", "-o", "app.wasm"], &dir);
    assert_eq!(code, 0, "{out} {err}");
    let check = |file: &str, name: &str| {
        Command::new("bash")
            .arg(repo().join("scripts/check-wasm-allocator.sh"))
            .args([file, name])
            .current_dir(&dir)
            .output()
            .unwrap()
    };
    let good = check("app.wasm", "checked");
    assert!(good.status.success(), "{}\n{}",
        String::from_utf8_lossy(&good.stdout), String::from_utf8_lossy(&good.stderr));
    let pkg = dir.join("checked");
    assert!(pkg.join("MANIFEST.json").is_file());
    let controls = Command::new("lean")
        .current_dir(&pkg)
        .env("LEAN_PATH", &pkg)
        .arg("-DwarningAsError=true")
        .arg(repo().join("tests/lean/verification/wasm-allocator.lean"))
        .output()
        .unwrap();
    assert!(controls.status.success(), "{}\n{}",
        String::from_utf8_lossy(&controls.stdout), String::from_utf8_lossy(&controls.stderr));

    // The size and alignment parameters are both i64. Redirect one
    // local.get to the other parameter, preserving module validation,
    // the call index and the byte length of every section.
    let mut bytes = std::fs::read(dir.join("app.wasm")).unwrap();
    let at = bytes.windows(7)
        .position(|b| b == [0x20,1,0xa7,0x20,2,0xa7,0x10])
        .expect("wrapped size and alignment before the allocator call");
    bytes[at + 1] = 2;
    std::fs::write(dir.join("changed.wasm"), bytes).unwrap();
    let bad = check("changed.wasm", "refused");
    assert!(!bad.status.success());
    assert!(dir.join("refused/Artifact.lean").is_file());
    assert!(String::from_utf8_lossy(&bad.stdout).contains("Artifact.lean:"));
    assert!(!dir.join("refused/MANIFEST.json").exists());
}

/// Every file under `dir` but `.lake/`, as (relative path, bytes).
fn files_of(dir: &Path) -> Vec<(String, Vec<u8>)> {
    let mut out = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        for entry in std::fs::read_dir(&d).expect("readdir").flatten() {
            let p = entry.path();
            if p.file_name().is_some_and(|n| n == ".lake") {
                continue;
            }
            if p.is_dir() {
                stack.push(p);
            } else {
                let rel = p.strip_prefix(dir).unwrap().to_string_lossy().to_string();
                // what `lake build` writes at the package's root, as the
                // compiler's freshness check (`on_disk`) skips it: checking
                // a committed package with --check-lean must not stale it
                if rel == "lake-manifest.json" {
                    continue;
                }
                out.push((rel, std::fs::read(&p).unwrap()));
            }
        }
    }
    out.sort();
    out
}

/// Two packages are one emission when every file is byte-identical and
/// `MANIFEST.json` is identical less its `toolchain` object (the compiler
/// that wrote it and the digest of everything its analysis took in, which
/// move with every toolchain change whether or not the program's model does).
fn same_emission(fresh: &[(String, Vec<u8>)], kept: &[(String, Vec<u8>)], what: &str) {
    assert_eq!(
        fresh.iter().map(|(p, _)| p.as_str()).collect::<Vec<_>>(),
        kept.iter().map(|(p, _)| p.as_str()).collect::<Vec<_>>(),
        "the committed package's file set differs; regenerate it with `hale verify tests/lean/pilot/{what}.hl --lean tests/lean/pilot/{what}.lean`"
    );
    for ((p, a), (_, b)) in fresh.iter().zip(kept.iter()) {
        if p == "MANIFEST.json" {
            let strip = |t: &[u8]| -> serde_json::Value {
                let mut v: serde_json::Value = serde_json::from_slice(t).expect("manifest parses");
                v.as_object_mut().unwrap().remove("toolchain");
                v
            };
            assert!(strip(a) == strip(b), "MANIFEST.json differs from the committed emission outside its toolchain object; regenerate tests/lean/pilot/{what}.lean");
        } else {
            assert!(a == b, "{p} differs from the committed emission; regenerate tests/lean/pilot/{what}.lean");
        }
    }
}

fn manifest(dir: &Path) -> serde_json::Value {
    serde_json::from_str(&std::fs::read_to_string(dir.join("MANIFEST.json")).expect("MANIFEST.json")).expect("manifest parses")
}

const CLAIMS: [&str; 8] = ["sharded", "lossless", "isolated", "wired", "audited", "one_gateway", "one_ledger", "boundary"];

#[test]
fn the_pilot_emits_a_theorem_per_claim_and_the_committed_package_is_a_fresh_emission() {
    let dir = scratch("emit");
    let pkg = dir.join("pkg");
    let (code, out, err) = run(&["verify", "pilot.hl", "--lean", pkg.to_str().unwrap()], &pilot());
    assert_eq!(code, 0, "verify --lean failed:\n{out}\n{err}");
    assert!(out.contains("8 theorem(s)"), "{out}");
    let m = manifest(&pkg);
    let names: Vec<&str> = m["theorems"].as_array().unwrap().iter().map(|t| t["name"].as_str().unwrap()).collect();
    for c in CLAIMS {
        assert!(names.contains(&c), "no theorem for `{c}`: {names:?}");
    }
    assert_eq!(m["not_emitted"].as_array().unwrap().len(), 0, "{}", m["not_emitted"]);
    assert_eq!(m["schema"], 15);
    assert_eq!(m["analysis_semantics_version"].as_u64().unwrap(), u64::from(hale_types::evidence::ANALYSIS_SEMANTICS_VERSION));
    // Every theorem names its claim's source line, and the model it is
    // proved over: a slice for the edge-consuming claims, the shared model
    // for the rest.
    for t in m["theorems"].as_array().unwrap() {
        assert_eq!(t["source"].as_str().unwrap(), "pilot.hl", "{t}");
        assert!(t["source_line"].as_u64().unwrap() > 0, "{t}");
        let sliced = t["name"] == "isolated" || t["name"] == "boundary";
        assert_eq!(t["slice"].is_string(), sliced, "{t}");
        assert_eq!(t["model"] == "model", !sliced, "{t}");
    }
    // Identical with the committed emission (less the manifest's toolchain
    // object), and the gate agrees.
    let committed = pilot().join("pilot.lean");
    let fresh = files_of(&pkg);
    let kept = files_of(&committed);
    same_emission(&fresh, &kept, "pilot");
    let (code, out, err) = run(&["verify", "pilot.hl", "--lean-check", "pilot.lean"], &pilot());
    assert_eq!(code, 0, "--lean-check refused the committed package:\n{out}\n{err}");
    assert!(out.contains("fresh emission"), "{out}");
    // A second emission is the first, byte for byte.
    let pkg2 = dir.join("pkg2");
    let (code, _, err) = run(&["verify", "pilot.hl", "--lean", pkg2.to_str().unwrap()], &pilot());
    assert_eq!(code, 0, "{err}");
    assert_eq!(files_of(&pkg2), fresh, "two emissions of one program differ");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_gates_locate_claims_from_any_working_directory() {
    // The manifest's source lines come from the snapshot's text, not from
    // a path opened against the working directory, so the committed
    // package is a fresh emission from the repository root as well.
    let (code, out, err) = run(&["verify", "tests/lean/pilot/pilot.hl", "--lean-check", "tests/lean/pilot/pilot.lean"], &repo());
    assert_eq!(code, 0, "--lean-check from the repository root:\n{out}\n{err}");
    let dir = scratch("cwd");
    let pkg = dir.join("pkg");
    let (code, _, err) = run(&["verify", "tests/lean/pilot/pilot.hl", "--lean", pkg.to_str().unwrap()], &repo());
    assert_eq!(code, 0, "{err}");
    let m = manifest(&pkg);
    for t in m["theorems"].as_array().unwrap() {
        assert!(t["source_line"].as_u64().unwrap() > 0, "a claim located at 0:0 from the repository root: {t}");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn claims_are_located_in_their_own_file_when_an_import_shares_its_name() {
    // `shop/shop.hl` imports `shop/lib/shop.hl`. Each theorem row names the
    // root file and the line the claim is on there; a path-suffix lookup
    // took the library and put every claim at its line 2.
    let dir = scratch("samename");
    let pkg = dir.join("pkg");
    let shop = pilot().join("shop");
    let (code, out, err) = run(&["verify", "shop.hl", "--lean", pkg.to_str().unwrap()], &shop);
    assert_eq!(code, 0, "{out}\n{err}");
    let source = std::fs::read_to_string(shop.join("shop.hl")).unwrap();
    let m = manifest(&pkg);
    let rows = m["theorems"].as_array().unwrap();
    assert_eq!(rows.len(), 8, "{}", m["theorems"]);
    for t in rows {
        let name = t["name"].as_str().unwrap();
        let expected = source.lines().position(|l| l.trim_start().starts_with(&format!("{name}:"))).unwrap() + 1;
        assert_eq!(t["source"].as_str().unwrap(), "shop.hl", "{t}");
        assert_eq!(t["source_line"].as_u64().unwrap(), expected as u64, "`{name}` is located on the wrong line: {t}");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_toolchain_change_leaves_the_emission_fresh_and_only_the_program_binding_moves() {
    // The manifest's `toolchain` object is the one thing a toolchain change
    // moves: the compiler that wrote the package and the digest of
    // everything its analysis took in (the whole bundled stdlib among it).
    // A PR touching a stdlib file the pilot never uses must not stale the
    // committed emission, so the fresh-emission gate reads the manifest
    // less that object — while `--check-lean`, which binds a package to the
    // program as this compiler sees it, still refuses one another compiler
    // wrote. Every other top-level field is a function of the program's own
    // inputs (its sources, the model, the law, HaleCore) and is compared.
    let dir = scratch("toolchain");
    let pkg = dir.join("pkg");
    let (code, _, err) = run(&["verify", "pilot.hl", "--lean", pkg.to_str().unwrap()], &pilot());
    assert_eq!(code, 0, "{err}");
    let manifest_path = pkg.join("MANIFEST.json");
    let m = manifest(&pkg);
    let keys: Vec<&str> = m.as_object().unwrap().keys().map(String::as_str).collect();
    assert_eq!(
        keys,
        ["analysis_semantics_version", "atoms", "core_version", "derivation", "fields", "files", "law_digest", "not_emitted", "program", "schema", "shape_hash", "theorems", "toolchain", "types"],
        "a new manifest field must be classified: the program's (compared by the fresh-emission gate) or the toolchain's (inside `toolchain`)"
    );
    for key in ["lean", "compiler", "inputs_digest"] {
        assert!(m["toolchain"][key].is_string(), "toolchain.{key}: {}", m["toolchain"]);
    }
    // Another compiler's toolchain object: a fresh emission still, as the
    // gate reads it.
    let mut edited = m.clone();
    edited["toolchain"]["compiler"] = serde_json::Value::String("0.0.0-other".to_string());
    edited["toolchain"]["inputs_digest"] = serde_json::Value::String("0000000000000000".to_string());
    std::fs::write(&manifest_path, serde_json::to_string_pretty(&edited).unwrap()).unwrap();
    let (code, out, err) = run(&["verify", "pilot.hl", "--lean-check", pkg.to_str().unwrap()], &pilot());
    assert_eq!(code, 0, "a toolchain-only difference must leave the package a fresh emission:\n{out}\n{err}");
    // …but not a package this compiler would attribute to the program.
    let (code, _, err) = run(&["verify", "pilot.hl", "--check-lean", pkg.to_str().unwrap()], &pilot());
    assert_eq!(code, 1, "{err}");
    assert!(err.contains("was not emitted from `pilot.hl` as it is now"), "{err}");
    // A program field moved: not a fresh emission.
    let mut edited = m.clone();
    edited["law_digest"] = serde_json::Value::String("0000000000000000".to_string());
    std::fs::write(&manifest_path, serde_json::to_string_pretty(&edited).unwrap()).unwrap();
    let (code, _, err) = run(&["verify", "pilot.hl", "--lean-check", pkg.to_str().unwrap()], &pilot());
    assert_eq!(code, 1, "{err}");
    assert!(err.contains("differs from a fresh emission: MANIFEST.json"), "{err}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// GH #2410: every committed pilot package names the compiler this
/// checkout is. The fresh-emission gate reads a manifest less its
/// `toolchain` object, so a release that bumps the version without
/// re-emitting the packages (`scripts/release-lean-manifests.sh`) left a
/// stale `inputs_digest` that `--check-lean` refused only at the tag; the
/// version is the part that moves with a release alone, and this holds it.
#[test]
fn every_committed_pilot_package_names_this_compiler() {
    let mut seen = 0;
    for entry in std::fs::read_dir(pilot()).expect("the pilot directory") {
        let dir = entry.unwrap().path();
        if !dir.is_dir() || dir.extension().and_then(|e| e.to_str()) != Some("lean") {
            continue;
        }
        let m = manifest(&dir);
        assert_eq!(
            m["toolchain"]["compiler"].as_str(),
            Some(env!("CARGO_PKG_VERSION")),
            "{} was emitted by another compiler; run scripts/release-lean-manifests.sh v{}",
            dir.display(),
            env!("CARGO_PKG_VERSION")
        );
        // On a change that moves the workspace version (CI's `lean` job sets
        // HALE_LEAN_RELEASE when the base's version differs), the digest is
        // held too: re-emitted by this compiler, every package must name the
        // digest it computes, so a hand-bumped `compiler` beside the previous
        // release's digest fails here and not at the tag (#2471 review).
        // Elsewhere the digest moves with every stdlib change and is not held.
        if std::env::var_os("HALE_LEAN_RELEASE").is_some() {
            let stem = dir.file_stem().unwrap().to_str().unwrap().to_string();
            let fresh = scratch(&format!("release_{stem}")).join("pkg");
            let (code, out, err) = run(&["verify", &format!("{stem}.hl"), "--lean", fresh.to_str().unwrap()], &pilot());
            assert_eq!(code, 0, "{stem}: verify --lean failed:\n{out}\n{err}");
            assert_eq!(
                manifest(&fresh)["toolchain"]["inputs_digest"],
                m["toolchain"]["inputs_digest"],
                "{} names a digest this compiler does not compute; run scripts/release-lean-manifests.sh v{}",
                dir.display(),
                env!("CARGO_PKG_VERSION")
            );
            let _ = std::fs::remove_dir_all(fresh.parent().unwrap());
        }
        seen += 1;
    }
    assert!(seen >= 9, "the nine pilot packages: saw {seen}");
}

/// A program written for one test, beside the pilot so it imports nothing.
fn program(dir: &Path, name: &str, text: &str) -> PathBuf {
    let path = dir.join(name);
    std::fs::write(&path, text).expect("write the program");
    path
}

#[test]
fn two_attribution_claims_over_two_classes_are_two_propositions() {
    // `require attributed(all time)` and `require attributed(all entropy)`
    // over a program that performs neither: both hold, and each theorem
    // must name its own class. An unused class once got the id past the
    // atom table's end — the same id for both — and Lean checked one
    // proposition twice. The classes a law names enter the atom table.
    let dir = scratch("attributed");
    let prog = program(
        &dir,
        "two.hl",
        "locus L {\n    params { n: Int = 0; }\n    fn f() -> Int { return 1; }\n}\nmain locus App {\n    params { l: L = L { }; }\n    claims {\n        t: require attributed(all time);\n        e: require attributed(all entropy);\n    }\n    run() { self.l.f(); }\n}\nfn main() { App { }; }\n",
    );
    let pkg = dir.join("pkg");
    let (code, out, err) = run(&["verify", prog.to_str().unwrap(), "--lean", pkg.to_str().unwrap()], &dir);
    assert_eq!(code, 0, "{out}\n{err}");
    assert!(out.contains("2 theorem(s)"), "{out}");
    let m = manifest(&pkg);
    let atoms: Vec<&str> = m["atoms"].as_array().unwrap().iter().map(|a| a.as_str().unwrap()).collect();
    assert!(atoms.contains(&"time") && atoms.contains(&"entropy"), "the law's classes are in the atom table: {atoms:?}");
    let claims = std::fs::read_to_string(pkg.join("Claims.lean")).unwrap();
    let time = atoms.iter().position(|a| *a == "time").unwrap();
    let entropy = atoms.iter().position(|a| *a == "entropy").unwrap();
    assert!(claims.contains(&format!(".requireAttributed {}\n", time)), "{claims}");
    assert!(claims.contains(&format!(".requireAttributed {}\n", entropy)), "{claims}");
    assert_ne!(time, entropy);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_literal_wire_route_is_not_emitted_rather_than_proved_over_no_route() {
    // `require no_silent_loss(all readers)` where the reader subscribes a
    // literal wire subject no topic declares: the judgment judges that
    // route; the projection's route table is at topic grain and has no row
    // for it. The row is not emitted, with the reason — a theorem over the
    // routes that exist would be about fewer routes than the claim. The
    // same wire as a declared topic is a theorem.
    let dir = scratch("literal");
    let literal = program(
        &dir,
        "literal.hl",
        "type Mail { n: Int = 0; }\nlocus Mailbox {\n    params { got: Int = 0; }\n    bus { subscribe \"demo.mail\" as on_mail of type Mail; }\n    fn on_mail(m: Mail) { self.got = m.n; }\n}\nlocus Sender {\n    params { sent: Int = 0; }\n    bus { publish \"demo.mail\"; }\n    fn send() { \"demo.mail\" <- Mail { n: 1 }; self.sent = 1; }\n}\ngroup readers = { Mailbox };\nmain locus App {\n    params { m: Mailbox = Mailbox { }; s: Sender = Sender { }; }\n    claims { heard: require no_silent_loss(all readers); }\n    run() { self.s.send(); }\n}\nfn main() { App { }; }\n",
    );
    let pkg = dir.join("pkg");
    let (code, out, err) = run(&["verify", literal.to_str().unwrap(), "--lean", pkg.to_str().unwrap()], &dir);
    assert_eq!(code, 0, "{out}\n{err}");
    let m = manifest(&pkg);
    assert_eq!(m["theorems"].as_array().unwrap().len(), 0, "a literal-wire route must not become a theorem: {}", m["theorems"]);
    let not = m["not_emitted"].as_array().unwrap();
    assert_eq!(not.len(), 1, "{not:?}");
    assert_eq!(not[0]["name"], "heard");
    assert!(not[0]["reason"].as_str().unwrap().contains("literal wire subject"), "{}", not[0]["reason"]);
    // The named-route control.
    let named = program(
        &dir,
        "named.hl",
        "type Mail { n: Int = 0; }\ntopic Post { payload: Mail; subject: \"demo.mail\"; }\nlocus Mailbox {\n    params { got: Int = 0; }\n    bus { subscribe Post as on_mail; }\n    fn on_mail(m: Mail) { self.got = m.n; }\n}\nlocus Sender {\n    params { sent: Int = 0; }\n    bus { publish Post; }\n    fn send() { Post <- Mail { n: 1 }; self.sent = 1; }\n}\ngroup readers = { Mailbox };\nmain locus App {\n    params { m: Mailbox = Mailbox { }; s: Sender = Sender { }; }\n    claims { heard: require no_silent_loss(all readers); }\n    run() { self.s.send(); }\n}\nfn main() { App { }; }\n",
    );
    let pkg2 = dir.join("pkg2");
    let (code, out, err) = run(&["verify", named.to_str().unwrap(), "--lean", pkg2.to_str().unwrap()], &dir);
    assert_eq!(code, 0, "{out}\n{err}");
    assert!(out.contains("1 theorem(s)"), "{out}");
    let model = std::fs::read_to_string(pkg2.join("Model.lean")).unwrap();
    assert!(model.contains("routes_0"), "the named route has a row:\n{model}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_publish_on_a_bound_wire_steps_to_the_adapter_s_send() {
    // `bindings { Charged: Out { }; }`: a publish on `Charged` is a step to
    // `Out::send` (GH #2256), as the reachability judgment walks it. The
    // projection's bus edges came from subscriptions alone, so a claim over
    // what the payer reaches was proved over a graph with no path to the
    // adapter, and a `send` that charged would not have been seen. With an
    // effect-free `send` the claim holds and its closure names `Out::send`;
    // with a charging `send` the judgment refuses the claim.
    let dir = scratch("adapter");
    let program_of = |send_body: &str| {
        format!(
            "effect money;\n@effects(is: {{ money }})\nfn charge(n: Int) -> Int {{ return n; }}\nlocus Out {{\n    params {{ sent: Int = 0; }}\n    fn send(subject: String, bytes: Bytes) {{ {send_body} }}\n}}\ntype Ping {{ n: Int = 0; }}\ntopic Charged {{ payload: Ping; }}\nlocus Payer {{\n    params {{ n: Int = 0; }}\n    bus {{ publish Charged; }}\n    fn pay() {{ Charged <- Ping {{ n: 1 }}; self.n = 1; }}\n}}\ngroup payers = {{ Payer }};\nmain locus App {{\n    params {{ p: Payer = Payer {{ }}; }}\n    claims {{ no_spend: forbid reaches(payers, effects(money)); }}\n    bindings {{ Charged: Out {{ }}; }}\n    run() {{ self.p.pay(); }}\n}}\nfn main() {{ App {{ }}; }}\n"
        )
    };
    let quiet = program(&dir, "quiet.hl", &program_of("self.sent = self.sent + 1;"));
    let pkg = dir.join("pkg");
    let (code, out, err) = run(&["verify", quiet.to_str().unwrap(), "--lean", pkg.to_str().unwrap()], &dir);
    assert_eq!(code, 0, "{out}\n{err}");
    assert!(out.contains("1 theorem(s)"), "{out}");
    let model = std::fs::read_to_string(pkg.join("Model.lean")).unwrap();
    let send_id = model
        .lines()
        .find_map(|l| l.split("→ L_fn_").nth(1).filter(|rest| rest.contains("(Out::send)")).and_then(|rest| rest.split(' ').next()).and_then(|n| n.parse::<usize>().ok()))
        .expect("an edge into Out::send");
    let certs = std::fs::read_to_string(pkg.join("Certs.lean")).unwrap();
    let closure = certs.lines().find(|l| l.contains(".closure [")).expect("the closure certificate");
    let members: Vec<usize> = closure.split('[').nth(1).unwrap().trim_end_matches(']').split(',').filter_map(|x| x.trim().parse().ok()).collect();
    assert!(members.contains(&send_id), "the closure must reach the adapter's send (fn {send_id}): {closure}");
    if lake().is_some() {
        let (code, out, err) = run(&["verify", quiet.to_str().unwrap(), "--check-lean", pkg.to_str().unwrap()], &dir);
        assert_eq!(code, 0, "{out}\n{err}");
    }
    // The charging adapter: the judgment refuses the claim, so no theorem.
    let loud = program(&dir, "loud.hl", &program_of("self.sent = charge(1);"));
    let pkg2 = dir.join("pkg2");
    let (code, _, err) = run(&["verify", loud.to_str().unwrap(), "--lean", pkg2.to_str().unwrap()], &dir);
    assert_eq!(code, 1, "a charging adapter violates the claim:\n{err}");
    assert!(err.contains("no_spend"), "{err}");
    let m = manifest(&pkg2);
    assert_eq!(m["theorems"].as_array().unwrap().len(), 0, "{}", m["theorems"]);
    assert_eq!(m["not_emitted"][0]["verdict"], "violated");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_stdlib_logger_s_computed_publish_on_a_bound_wire_steps_to_the_adapter() {
    // `std::log::Logger` publishes to a computed subject bounded by `log.**`;
    // with `AppLog` (`log.app`) bound to `Out`, the reachability judgment
    // walks `Logger::emit -(publishes "log.**")-> Out::send`. The projection
    // carried only the interiors' literal publishes, so the quiet adapter's
    // claim was proved over a graph with no path to `Out::send`. The bounded
    // computed publish now steps from the function that entered the body.
    let dir = scratch("logger");
    let program_of = |send_body: &str| {
        format!(
            "fn forbidden() -> Int {{ return 1; }}\nlocus Out {{\n    params {{ sent: Int = 0; }}\n    fn send(subject: String, bytes: Bytes) {{ {send_body} }}\n}}\ntopic AppLog {{ payload: std::log::LogEvent; subject: \"log.app\"; }}\nlocus Logs {{\n    params {{ n: Int = 0; }}\n    fn log() {{ let l = std::log::Logger {{ name: \"app\" }}; l.info(\"x\"); self.n = 1; }}\n}}\ngroup bad = {{ forbidden }};\ngroup logs = {{ Logs }};\nmain locus Main {{\n    params {{ p: Logs = Logs {{ }}; }}\n    claims {{ c: forbid reaches(logs, bad); }}\n    bindings {{ AppLog: Out {{ }}; }}\n    run() {{ self.p.log(); }}\n}}\nfn main() {{ Main {{ }}; }}\n"
        )
    };
    let quiet = program(&dir, "quiet.hl", &program_of("self.sent = self.sent + 1;"));
    let pkg = dir.join("pkg");
    let (code, out, err) = run(&["verify", quiet.to_str().unwrap(), "--lean", pkg.to_str().unwrap()], &dir);
    assert_eq!(code, 0, "{out}\n{err}");
    assert!(out.contains("1 theorem(s)"), "{out}");
    let model = std::fs::read_to_string(pkg.join("Model.lean")).unwrap();
    let send_id = model
        .lines()
        .find_map(|l| l.split("→ L_fn_").nth(1).filter(|rest| rest.contains("(Out::send)")).and_then(|rest| rest.split(' ').next()).and_then(|n| n.parse::<usize>().ok()))
        .expect("an edge into Out::send from the logger's bounded publish");
    let certs = std::fs::read_to_string(pkg.join("Certs.lean")).unwrap();
    let closure = certs.lines().find(|l| l.contains(".closure [")).expect("the closure certificate");
    let members: Vec<usize> = closure.split('[').nth(1).unwrap().trim_end_matches(']').split(',').filter_map(|x| x.trim().parse().ok()).collect();
    assert!(members.contains(&send_id), "the closure must reach the adapter's send (fn {send_id}): {closure}");
    if lake().is_some() {
        let (code, out, err) = run(&["verify", quiet.to_str().unwrap(), "--check-lean", pkg.to_str().unwrap()], &dir);
        assert_eq!(code, 0, "{out}\n{err}");
    }
    let loud = program(&dir, "loud.hl", &program_of("self.sent = forbidden();"));
    let pkg2 = dir.join("pkg2");
    let (code, _, err) = run(&["verify", loud.to_str().unwrap(), "--lean", pkg2.to_str().unwrap()], &dir);
    assert_eq!(code, 1, "an adapter that calls the forbidden function violates the claim:\n{err}");
    let m = manifest(&pkg2);
    assert_eq!(m["theorems"].as_array().unwrap().len(), 0, "{}", m["theorems"]);
    assert_eq!(m["not_emitted"][0]["verdict"], "violated");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_package_of_another_program_is_refused() {
    // A package states a judgment of ONE program. Emitted from the pilot,
    // then checked as the broken variant (a different law digest and
    // model), it proves nothing about that program and says so.
    let dir = scratch("stale");
    let pkg = dir.join("pkg");
    let (code, _, err) = run(&["verify", "pilot.hl", "--lean", pkg.to_str().unwrap()], &pilot());
    assert_eq!(code, 0, "{err}");
    let (code, out, err) = run(&["verify", "broken.hl", "--check-lean", pkg.to_str().unwrap()], &pilot());
    assert_eq!(code, 1, "a package of another program must be refused:\n{out}\n{err}");
    assert!(err.contains("was not emitted from `broken.hl` as it is now"), "{err}");
    assert!(!out.contains("Lean checked"), "{out}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_hand_edit_is_refused_by_both_gates() {
    let dir = scratch("edit");
    let pkg = dir.join("pkg");
    let (code, _, err) = run(&["verify", "pilot.hl", "--lean", pkg.to_str().unwrap()], &pilot());
    assert_eq!(code, 0, "{err}");
    // An edit to a proof.
    let proofs = pkg.join("Proofs.lean");
    let text = std::fs::read_to_string(&proofs).unwrap();
    std::fs::write(&proofs, format!("{text}-- edited by hand\n")).unwrap();
    let (code, _, err) = run(&["verify", "pilot.hl", "--lean-check", pkg.to_str().unwrap()], &pilot());
    assert_eq!(code, 1, "{err}");
    assert!(err.contains("differs from a fresh emission: Proofs.lean"), "{err}");
    let (code, _, err) = run(&["verify", "pilot.hl", "--check-lean", pkg.to_str().unwrap()], &pilot());
    assert_eq!(code, 1, "{err}");
    assert!(err.contains("edited since generation (digest differs): Proofs.lean"), "{err}");
    // A file the emission does not write.
    std::fs::write(&proofs, text).unwrap();
    std::fs::write(pkg.join("Extra.lean"), "theorem anything : True := trivial\n").unwrap();
    let (code, _, err) = run(&["verify", "pilot.hl", "--lean-check", pkg.to_str().unwrap()], &pilot());
    assert_eq!(code, 1, "{err}");
    assert!(err.contains("not a generated file: Extra.lean"), "{err}");
    let (code, _, err) = run(&["verify", "pilot.hl", "--check-lean", pkg.to_str().unwrap()], &pilot());
    assert_eq!(code, 1, "{err}");
    assert!(err.contains("not a generated file: Extra.lean"), "{err}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_broken_variant_is_refused_at_its_claim_and_gets_no_theorem() {
    let dir = scratch("broken");
    let pkg = dir.join("pkg");
    let source = std::fs::read_to_string(pilot().join("broken.hl")).unwrap();
    let line = source.lines().position(|l| l.trim_start().starts_with("isolated: forbid reaches")).unwrap() + 1;
    let (code, out, err) = run(&["verify", "broken.hl", "--lean", pkg.to_str().unwrap()], &pilot());
    assert_eq!(code, 1, "the violated claim must fail the verify:\n{out}\n{err}");
    assert!(err.contains("isolated"), "{err}");
    assert!(err.contains(&format!("broken.hl:{line}:")), "the refusal names the claim's line {line}:\n{err}");
    let m = manifest(&pkg);
    let names: Vec<&str> = m["theorems"].as_array().unwrap().iter().map(|t| t["name"].as_str().unwrap()).collect();
    assert!(!names.contains(&"isolated"), "a violated claim must not become a theorem: {names:?}");
    assert_eq!(names.len(), 7, "{names:?}");
    let not: Vec<&serde_json::Value> = m["not_emitted"].as_array().unwrap().iter().collect();
    assert_eq!(not.len(), 1, "{not:?}");
    assert_eq!(not[0]["name"], "isolated");
    assert_eq!(not[0]["verdict"], "violated");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn lean_checks_a_four_thousand_key_cover_inside_its_budget() {
    let Some(_) = lake() else {
        eprintln!("skipped: `lake` is not installed");
        return;
    };
    // `decide +kernel`: the kernel evaluates the checker; an elaborator
    // `decide` of this size reached its recursion limit, which is not a
    // verdict and must never be reported as one. The `cover keys`
    // certificate is the stated rows: the kernel computes each key's
    // recipients from the registrations, linear in the keys for a
    // bounded registration count. The recipient list per key it replaced
    // made the check quadratic — 13 s at 512 keys, the kernel's
    // deterministic timeout at 4096 — so this pins the shape with a
    // budget: the whole `lake build` (HaleCore included) under 20 s.
    let dir = scratch("wide");
    let pkg = dir.join("pkg");
    let (code, out, err) = run(&["verify", "wide.hl", "--lean", pkg.to_str().unwrap()], &pilot());
    assert_eq!(code, 0, "{out}\n{err}");
    assert!(out.contains("1 theorem(s)"), "{out}");
    let certs = std::fs::read_to_string(pkg.join("Certs.lean")).unwrap();
    assert!(certs.contains("def cert_0 : Cert := .none"), "the cover certificate is the stated rows:\n{certs}");
    let started = std::time::Instant::now();
    let (code, out, err) = run(&["verify", "wide.hl", "--check-lean", pkg.to_str().unwrap()], &pilot());
    let took = started.elapsed();
    assert_eq!(code, 0, "Lean did not check the 4096-key cover:\n{out}\n{err}");
    assert!(out.contains("Lean checked 1 theorem(s)"), "{out}");
    eprintln!("lake build of the 4096-key package took {:.1} s", took.as_secs_f64());
    assert!(took.as_secs_f64() < 20.0, "the 4096-key cover took {:.1} s; the check's shape has regressed toward quadratic", took.as_secs_f64());
    let _ = std::fs::remove_dir_all(&dir);
}

const FAMILY_CLAIMS: [&str; 7] = ["confined", "purposeful", "apart", "covered", "quiet_birth", "no_secrets", "heard"];

#[test]
fn the_annotations_pilot_proves_bound_causes_and_depends_over_slices() {
    // `annotations.hl`: two `bound` claims over the walked graph, a
    // `causes:` set and a `depends:` set — the LN2b families — each proved
    // over a slice of the model (`model_<ordinal>`), the shared tables
    // stated once.
    let dir = scratch("annotations");
    let pkg = dir.join("pkg");
    let (code, out, err) = run(&["verify", "annotations.hl", "--lean", pkg.to_str().unwrap()], &pilot());
    assert_eq!(code, 0, "verify --lean failed:\n{out}\n{err}");
    assert!(out.contains("4 theorem(s)"), "{out}");
    let m = manifest(&pkg);
    assert_eq!(m["schema"], 15);
    assert_eq!(m["not_emitted"].as_array().unwrap().len(), 0, "{}", m["not_emitted"]);
    let rows = m["theorems"].as_array().unwrap();
    let by_name = |n: &str| rows.iter().find(|t| t["name"] == n).unwrap_or_else(|| panic!("no theorem `{n}`: {rows:?}"));
    assert_eq!(by_name("one_charge")["slice"], "walked vertices the weight table names");
    assert_eq!(by_name("Planner::kick")["slice"], "edges whose source is a root or in the closure");
    assert_eq!(by_name("Archive")["slice"], "upstream rows of the loci the closure names");
    for t in rows {
        assert_eq!(t["model"], format!("model_{}", t["ordinal"]), "{t}");
    }
    let claims = std::fs::read_to_string(pkg.join("Claims.lean")).unwrap();
    let certs = std::fs::read_to_string(pkg.join("Certs.lean")).unwrap();
    let model = std::fs::read_to_string(pkg.join("Model.lean")).unwrap();
    for (form, cert) in [(".bound ", ".fold "), (".causes ", ".closure "), (".depends ", ".loci ")] {
        assert!(claims.contains(form), "Claims.lean lacks `{form}`:\n{claims}");
        assert!(certs.contains(cert), "Certs.lean lacks `{cert}`:\n{certs}");
    }
    // The shared model states no edges, walk or upstream rows; the slices do.
    assert!(model.contains("  edges := []"), "{model}");
    assert!(model.contains("  walk := []"), "{model}");
    assert!(model.contains("def model_0 : Model := { model with walk := walk_0_0 }"), "{model}");
    assert!(model.contains("with upstream := upstream_3_0"), "{model}");
    // The committed package is a fresh emission, and the gate agrees.
    let fresh = files_of(&pkg);
    let kept = files_of(&pilot().join("annotations.lean"));
    same_emission(&fresh, &kept, "annotations");
    let (code, out, err) = run(&["verify", "annotations.hl", "--lean-check", "annotations.lean"], &pilot());
    assert_eq!(code, 0, "--lean-check refused the committed package:\n{out}\n{err}");
    if lake().is_some() {
        let started = std::time::Instant::now();
        let (code, out, err) = run(&["verify", "annotations.hl", "--check-lean", pkg.to_str().unwrap()], &pilot());
        assert_eq!(code, 0, "Lean refused the annotations package:\n{out}\n{err}");
        assert!(out.contains("Lean checked 4 theorem(s)"), "{out}");
        eprintln!("lake build of the annotations pilot took {:.1} s", started.elapsed().as_secs_f64());
    } else {
        eprintln!("skipped the Lean half: `lake` is not installed");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_sets_pilot_proves_its_differences_before_its_claims() {
    // `sets.hl` (F.69, GH #2223): two groups declared as differences —
    // `program except { … }` and `listeners except { Ledger }` — each a
    // `groupDefs` row the package holds to its definition
    // (`groups_defined`) before the claims over them are read; a third is
    // written inline in `books_kept`'s operand.
    let dir = scratch("sets");
    let pkg = dir.join("pkg");
    let (code, out, err) = run(&["verify", "sets.hl", "--lean", pkg.to_str().unwrap()], &pilot());
    assert_eq!(code, 0, "verify --lean failed:\n{out}\n{err}");
    assert!(out.contains("4 theorem(s)"), "{out}");
    let m = manifest(&pkg);
    assert_eq!(m["schema"], 15);
    assert_eq!(m["not_emitted"].as_array().unwrap().len(), 0, "{}", m["not_emitted"]);
    let names: Vec<&str> = m["theorems"].as_array().unwrap().iter().map(|t| t["name"].as_str().unwrap()).collect();
    for c in ["server_quiet", "audited", "two_readers", "books_kept"] {
        assert!(names.contains(&c), "no theorem for `{c}`: {names:?}");
    }
    let model = std::fs::read_to_string(pkg.join("Model.lean")).unwrap();
    let proofs = std::fs::read_to_string(pkg.join("Proofs.lean")).unwrap();
    // Two differences stated, with their bases: `server_path` from
    // `program`, `auditors` from `listeners`.
    assert!(model.contains("def groupDefs_0 : List GroupDef := ["), "{model}");
    // Three: two declared, one written inline in `books_kept`'s operand,
    // whose row reads as the author wrote it.
    assert_eq!(model.matches("except …").count(), 3, "{model}");
    assert!(model.contains("(server_path) = ") && model.contains("(program) except"), "{model}");
    assert!(model.contains("(auditors) = ") && model.contains("(listeners) except"), "{model}");
    assert!(model.contains("(listeners except { Audit }) = "), "{model}");
    assert!(!model.contains("except@"), "the synthesized name never shows:\n{model}");
    assert!(proofs.contains("theorem groups_defined : groupDefsOk model = true := by decide +kernel"), "{proofs}");
    // The committed package is a fresh emission, and the gate agrees.
    let fresh = files_of(&pkg);
    let kept = files_of(&pilot().join("sets.lean"));
    same_emission(&fresh, &kept, "sets");
    let (code, out, err) = run(&["verify", "sets.hl", "--lean-check", "sets.lean"], &pilot());
    assert_eq!(code, 0, "--lean-check refused the committed package:\n{out}\n{err}");
    if lake().is_some() {
        let started = std::time::Instant::now();
        let (code, out, err) = run(&["verify", "sets.hl", "--check-lean", pkg.to_str().unwrap()], &pilot());
        assert_eq!(code, 0, "Lean refused the sets package:\n{out}\n{err}");
        assert!(out.contains("Lean checked 4 theorem(s)"), "{out}");
        eprintln!("lake build of the sets pilot took {:.1} s", started.elapsed().as_secs_f64());
    } else {
        eprintln!("skipped the Lean half: `lake` is not installed");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_listens_pilot_proves_every_listener_on_loopback() {
    // `listens.hl` (F.69, GH #2227): three `require listens(all G,
    // loopback)` laws over a literal host, a `const` host, a Unix socket
    // path and members that listen nowhere; the model states every
    // listener with its owner, and the package proves each law over the
    // stated rows.
    let dir = scratch("listens");
    let pkg = dir.join("pkg");
    let (code, out, err) = run(&["verify", "listens.hl", "--lean", pkg.to_str().unwrap()], &pilot());
    assert_eq!(code, 0, "verify --lean failed:\n{out}\n{err}");
    assert!(out.contains("3 theorem(s)"), "{out}");
    let m = manifest(&pkg);
    assert_eq!(m["schema"], 15);
    assert_eq!(m["not_emitted"].as_array().unwrap().len(), 0, "{}", m["not_emitted"]);
    let names: Vec<&str> = m["theorems"].as_array().unwrap().iter().map(|t| t["name"].as_str().unwrap()).collect();
    for c in ["node_api_on_loopback", "local_listeners", "only_api_exposed"] {
        assert!(names.contains(&c), "no theorem for `{c}`: {names:?}");
    }
    let model = std::fs::read_to_string(pkg.join("Model.lean")).unwrap();
    let claims = std::fs::read_to_string(pkg.join("Claims.lean")).unwrap();
    // Three listeners: the http server in `NodeApi`'s param default (the
    // locus's), the tcp listener in `Gauge::birth` and the Unix acceptor in
    // `Control::birth` (each its hook's), every one on loopback.
    assert!(model.contains("def listens_0 : List ListenRow := ["), "{model}");
    assert_eq!(model.matches("listens on loopback").count(), 3, "{model}");
    assert!(model.contains("(NodeApi) listens on loopback") && model.contains("⟨.locus "), "{model}");
    assert!(model.contains("(Gauge::birth) listens on loopback") && model.contains("(Control::birth) listens on loopback"), "{model}");
    assert_eq!(claims.matches(".requireListens ").count(), 3, "{claims}");
    assert!(claims.contains(".loopback"), "{claims}");
    // The committed package is a fresh emission, and the gate agrees.
    let fresh = files_of(&pkg);
    let kept = files_of(&pilot().join("listens.lean"));
    same_emission(&fresh, &kept, "listens");
    let (code, out, err) = run(&["verify", "listens.hl", "--lean-check", "listens.lean"], &pilot());
    assert_eq!(code, 0, "--lean-check refused the committed package:\n{out}\n{err}");
    if lake().is_some() {
        let started = std::time::Instant::now();
        let (code, out, err) = run(&["verify", "listens.hl", "--check-lean", pkg.to_str().unwrap()], &pilot());
        assert_eq!(code, 0, "Lean refused the listens package:\n{out}\n{err}");
        assert!(out.contains("Lean checked 3 theorem(s)"), "{out}");
        eprintln!("lake build of the listens pilot took {:.1} s", started.elapsed().as_secs_f64());
    } else {
        eprintln!("skipped the Lean half: `lake` is not installed");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_flows_pilot_proves_no_source_value_reaches_a_sink() {
    // `flows.hl` (F.69, GH #2226): GH #2226's two laws — a prompt never
    // reaches the stream, a credential never reaches a log line — and two
    // more: a tagger handed the model and never the prompt (a summary
    // carries an argument back to its own call alone), and nothing of a
    // credential on the stream. The model states every value, dependence
    // and call site; the package proves each law with a summary relation,
    // the closed sets of the inputs it leaves out, and what the sources
    // reach up and down.
    let dir = scratch("flows");
    let pkg = dir.join("pkg");
    let (code, out, err) = run(&["verify", "flows.hl", "--lean", pkg.to_str().unwrap()], &pilot());
    assert_eq!(code, 0, "verify --lean failed:\n{out}\n{err}");
    assert!(out.contains("4 theorem(s)"), "{out}");
    let m = manifest(&pkg);
    assert_eq!(m["schema"], 15);
    assert_eq!(m["not_emitted"].as_array().unwrap().len(), 0, "{}", m["not_emitted"]);
    let names: Vec<&str> = m["theorems"].as_array().unwrap().iter().map(|t| t["name"].as_str().unwrap()).collect();
    for c in ["no_prompt_in_the_stream", "no_credential_in_logs", "no_prompt_in_a_tag", "no_credential_in_the_stream"] {
        assert!(names.contains(&c), "no theorem for `{c}`: {names:?}");
    }
    let types: Vec<&str> = m["types"].as_array().unwrap().iter().map(|t| t.as_str().unwrap()).collect();
    for t in ["Request", "Credential"] {
        assert!(types.contains(&t), "no type `{t}` in {types:?}");
    }
    let model = std::fs::read_to_string(pkg.join("Model.lean")).unwrap();
    let claims = std::fs::read_to_string(pkg.join("Claims.lean")).unwrap();
    let certs = std::fs::read_to_string(pkg.join("Certs.lean")).unwrap();
    // The graphs: every value with what it is, the dependences, and each
    // call site's callee — the log call a standard-library path.
    assert!(model.contains("def fnodes_0 : List FNode := ["), "{model}");
    assert!(model.contains("Api::submit: read .prompt"), "{model}");
    assert!(model.contains("def fedges_0 : List (Node × Node) := ["), "{model}");
    assert!(model.contains(".outside [\"std\", \"log\", \"Logger\", \"info\"]"), "{model}");
    // The second law's sinks are a stdlib module, stated by its path.
    assert!(claims.contains("[[\"std\", \"log\"]]"), "{claims}");
    assert_eq!(claims.matches(".forbidFlows ").count(), 4, "{claims}");
    assert_eq!(certs.matches(".flows ").count(), 4, "every flows law carries its certificate: {certs}");
    // The committed package is a fresh emission, and the gate agrees.
    let fresh = files_of(&pkg);
    let kept = files_of(&pilot().join("flows.lean"));
    same_emission(&fresh, &kept, "flows");
    let (code, out, err) = run(&["verify", "flows.hl", "--lean-check", "flows.lean"], &pilot());
    assert_eq!(code, 0, "--lean-check refused the committed package:\n{out}\n{err}");
    if lake().is_some() {
        let started = std::time::Instant::now();
        let (code, out, err) = run(&["verify", "flows.hl", "--check-lean", pkg.to_str().unwrap()], &pilot());
        assert_eq!(code, 0, "Lean refused the flows package:\n{out}\n{err}");
        assert!(out.contains("Lean checked 4 theorem(s)"), "{out}");
        eprintln!("lake build of the flows pilot took {:.1} s", started.elapsed().as_secs_f64());
    } else {
        eprintln!("skipped the Lean half: `lake` is not installed");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_protocol_pilot_proves_its_safety_claims_through_their_invariants() {
    // `protocol.hl` (F.69, LN4): a request/reply protocol's safety — no
    // reply without a request — through a stated invariant, two `before`s
    // (the birth order; a reply delivered only after a request) and a
    // `forbid concurrent`. The package states the transition system and
    // each claim's inductive invariant with a linear certificate per step.
    let dir = scratch("protocol");
    let pkg = dir.join("pkg");
    let (code, out, err) = run(&["verify", "protocol.hl", "--lean", pkg.to_str().unwrap()], &pilot());
    assert_eq!(code, 0, "verify --lean failed:\n{out}\n{err}");
    assert!(out.contains("4 theorem(s)"), "{out}");
    let m = manifest(&pkg);
    assert_eq!(m["schema"], 15);
    assert_eq!(m["not_emitted"].as_array().unwrap().len(), 0, "{}", m["not_emitted"]);
    let names: Vec<&str> = m["theorems"].as_array().unwrap().iter().map(|t| t["name"].as_str().unwrap()).collect();
    for c in ["answered", "ordered", "replied", "apart"] {
        assert!(names.contains(&c), "no theorem for `{c}`: {names:?}");
    }
    // The counters every fact indexes are named.
    let counters: Vec<&str> = m["counters"].as_array().unwrap().iter().map(|t| t.as_str().unwrap()).collect();
    for c in ["published(Replies)", "delivered(Requests at Server::on_request)", "born(Client)"] {
        assert!(counters.contains(&c), "no counter `{c}` in {counters:?}");
    }
    assert!(counters.iter().any(|c| c.starts_with("owed(Replies, the delivery of `Requests`")), "{counters:?}");
    let model = std::fs::read_to_string(pkg.join("Model.lean")).unwrap();
    let claims = std::fs::read_to_string(pkg.join("Claims.lean")).unwrap();
    let certs = std::fs::read_to_string(pkg.join("Certs.lean")).unwrap();
    assert!(model.contains("def sysSteps_0 : List Transition := ["), "{model}");
    assert!(model.contains("-- step 7: a send of `Replies` by the delivery of `Requests` to `Server::on_request`") || model.contains("a send of `Replies` by the delivery of `Requests` to `Server::on_request`"), "{model}");
    assert!(model.contains("sys := { vars := "), "{model}");
    assert_eq!(claims.matches(".always ").count(), 1, "{claims}");
    assert_eq!(claims.matches(".before ").count(), 2, "{claims}");
    assert_eq!(claims.matches(".apart ").count(), 1, "{claims}");
    assert_eq!(certs.matches("Cert := .always ").count() + certs.matches("Cert := .before ").count() + certs.matches("Cert := .apart ").count(), 4, "{certs}");
    // The topology artifact states the system and the temporal law rows,
    // and an artifact client admits them (the rows re-render to their
    // forms).
    let (code, artifact, err) = run(&["check", "--dump-topology", "protocol.hl"], &pilot());
    assert_eq!(code, 0, "{err}");
    let doc: serde_json::Value = serde_json::from_str(&artifact).unwrap();
    assert_eq!(doc["schema"], "1.26");
    assert!(doc["sys"]["steps"].as_array().is_some_and(|s| !s.is_empty()), "{}", doc["sys"]);
    let laws: Vec<&str> = doc["law"]["rows"].as_array().unwrap().iter().filter_map(|r| r["law"]["form"].as_str()).collect();
    assert_eq!(laws, vec!["always", "before", "before", "concurrent"]);
    let art = dir.join("protocol.topology.json");
    std::fs::write(&art, &artifact).unwrap();
    let (code, out, err) = run(&["topology", "graph", art.to_str().unwrap(), "--format", "mermaid"], &pilot());
    assert_eq!(code, 0, "the artifact client refused the temporal rows:\n{out}\n{err}");
    // The committed package is a fresh emission, and the gate agrees.
    let fresh = files_of(&pkg);
    let kept = files_of(&pilot().join("protocol.lean"));
    same_emission(&fresh, &kept, "protocol");
    let (code, out, err) = run(&["verify", "protocol.hl", "--lean-check", "protocol.lean"], &pilot());
    assert_eq!(code, 0, "--lean-check refused the committed package:\n{out}\n{err}");
    if lake().is_some() {
        let started = std::time::Instant::now();
        let (code, out, err) = run(&["verify", "protocol.hl", "--check-lean", pkg.to_str().unwrap()], &pilot());
        assert_eq!(code, 0, "Lean refused the protocol package:\n{out}\n{err}");
        assert!(out.contains("Lean checked 4 theorem(s)"), "{out}");
        eprintln!("lake build of the protocol pilot took {:.1} s", started.elapsed().as_secs_f64());
        // Forge `answered`'s invariant: drop the in-flight replies, so a
        // reply's send can leave it. Lean refuses the certificate.
        let certs_path = pkg.join("Certs.lean");
        let ordinal = m["theorems"].as_array().unwrap().iter().find(|t| t["name"] == "answered").unwrap()["ordinal"].as_u64().unwrap();
        let needle = format!("def cert_{ordinal} : Cert := .always ⟨[⟨[");
        let start = certs.find(&needle).expect("the answered certificate") + needle.len();
        let end = start + certs[start..].find(']').unwrap();
        // `(replies, -1), (delivered, 1), (in flight, -1)`: drop the last.
        let terms: Vec<&str> = certs[start..end].split("), (").collect();
        assert!(terms.len() == 3, "the invariant names the replies sent, the requests delivered and the replies in flight: {}", &certs[start..end]);
        let forged_terms = format!("{})", terms[..2].join("), ("));
        let forged = format!("{}{}{}", &certs[..start], forged_terms, &certs[end..]);
        std::fs::write(&certs_path, &forged).unwrap();
        let digest: String = openssl::sha::sha256(forged.as_bytes()).iter().map(|b| format!("{:02x}", b)).collect();
        let mut mj: serde_json::Value = manifest(&pkg);
        mj["files"]["Certs.lean"] = serde_json::Value::String(digest);
        std::fs::write(pkg.join("MANIFEST.json"), serde_json::to_string_pretty(&mj).unwrap()).unwrap();
        let (code, out, err) = run(&["verify", "protocol.hl", "--check-lean", pkg.to_str().unwrap()], &pilot());
        assert_eq!(code, 1, "a forged invariant must be refused:\n{out}\n{err}");
        assert!(err.contains("claim `answered`") && err.contains("soundness bug"), "{err}");
    } else {
        eprintln!("skipped the Lean half: `lake` is not installed");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_progress_pilot_proves_its_progress_and_conservation_claims() {
    // `progress.hl` (F.69, LN4): a work line's queues empty under fairness,
    // each through a ranking written in Hale, and its relay conserves the
    // jobs and dones in flight. Lean re-checks each ranking's certificate
    // (no step raises it; a helpful step of the fair group is enabled
    // wherever the claim fails and stays so) and the conservation step by
    // step; a forged ranking is refused.
    let dir = scratch("progress");
    let pkg = dir.join("pkg");
    let (code, out, err) = run(&["verify", "progress.hl", "--lean", pkg.to_str().unwrap()], &pilot());
    assert_eq!(code, 0, "verify --lean failed:\n{out}\n{err}");
    assert!(out.contains("3 theorem(s)"), "{out}");
    let m = manifest(&pkg);
    assert_eq!(m["schema"], 15);
    assert_eq!(m["not_emitted"].as_array().unwrap().len(), 0, "{}", m["not_emitted"]);
    let names: Vec<&str> = m["theorems"].as_array().unwrap().iter().map(|t| t["name"].as_str().unwrap()).collect();
    for c in ["drained", "finished", "kept"] {
        assert!(names.contains(&c), "no theorem for `{c}`: {names:?}");
    }
    let claims = std::fs::read_to_string(pkg.join("Claims.lean")).unwrap();
    let certs = std::fs::read_to_string(pkg.join("Certs.lean")).unwrap();
    assert_eq!(claims.matches(".eventually ").count(), 2, "{claims}");
    assert_eq!(claims.matches(".conserves ").count(), 1, "{claims}");
    assert_eq!(certs.matches("Cert := .eventually ").count(), 2, "{certs}");
    assert_eq!(certs.matches("Cert := .conserves ").count(), 1, "{certs}");
    // The committed package is a fresh emission, and the gate agrees.
    let fresh = files_of(&pkg);
    let kept = files_of(&pilot().join("progress.lean"));
    same_emission(&fresh, &kept, "progress");
    let (code, out, err) = run(&["verify", "progress.hl", "--lean-check", "progress.lean"], &pilot());
    assert_eq!(code, 0, "--lean-check refused the committed package:\n{out}\n{err}");
    if lake().is_some() {
        let (code, out, err) = run(&["verify", "progress.hl", "--check-lean", pkg.to_str().unwrap()], &pilot());
        assert_eq!(code, 0, "Lean refused the progress package:\n{out}\n{err}");
        assert!(out.contains("Lean checked 3 theorem(s)"), "{out}");
        // Forge `drained`'s ranking: the relay's queue alone, which the
        // source's send raises. Lean refuses the certificate.
        let certs_path = pkg.join("Certs.lean");
        let ordinal = m["theorems"].as_array().unwrap().iter().find(|t| t["name"] == "drained").unwrap()["ordinal"].as_u64().unwrap();
        let needle = format!("def cert_{ordinal} : Cert := .eventually ⟨⟨[");
        let start = certs.find(&needle).expect("the drained certificate") + needle.len();
        let end = start + certs[start..].find(']').unwrap();
        let terms: Vec<&str> = certs[start..end].split("), (").collect();
        assert!(terms.len() >= 2, "the ranking counts the queue and the sends in flight: {}", &certs[start..end]);
        let forged_terms = format!("{})", terms[0].trim_end_matches(')'));
        let forged = format!("{}{}{}", &certs[..start], forged_terms, &certs[end..]);
        std::fs::write(&certs_path, &forged).unwrap();
        let digest: String = openssl::sha::sha256(forged.as_bytes()).iter().map(|b| format!("{:02x}", b)).collect();
        let mut mj: serde_json::Value = manifest(&pkg);
        mj["files"]["Certs.lean"] = serde_json::Value::String(digest);
        std::fs::write(pkg.join("MANIFEST.json"), serde_json::to_string_pretty(&mj).unwrap()).unwrap();
        let (code, out, err) = run(&["verify", "progress.hl", "--check-lean", pkg.to_str().unwrap()], &pilot());
        assert_eq!(code, 1, "a forged ranking must be refused:\n{out}\n{err}");
        assert!(err.contains("claim `drained`") && err.contains("soundness bug"), "{err}");
    } else {
        eprintln!("skipped the Lean half: `lake` is not installed");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// Review (LN4 part 3): two variants of the progress pilot that both
/// verifiers must accept. A relay that answers in a loop owes `Done`
/// without bound, yet a count that does not read `Done` (`born(sink)`) is
/// conserved: Lean's most-move skips a zero coefficient's unbounded end, as
/// the checker does. And a relay with a `dissolve()` still drains under
/// its fairness: the fair set leaves out its teardown and the teardown's
/// sends, which no run takes.
#[test]
fn progress_variants_check_in_lean_too() {
    let source = std::fs::read_to_string(pilot().join("progress.hl")).unwrap();
    let looped = source
        .replace("fn on_work(j: Job) { Done <- j; }", "fn on_work(j: Job) {\n        for i in 0..j.n { Done <- j; }\n    }")
        .replace(
            "        kept: require conserves(tokens(topic Work) + tokens(topic Done)) across relay;",
            "        sinks: require conserves(born(sink)) across relay;",
        )
        .replace(
            "        finished: require eventually(pending(topic Done at sink) == 0) under fair(sink)\n        decreases tokens(topic Done) + 2 * tokens(topic Work);\n",
            "",
        );
    // (With a teardown, a send may reach none once it has begun, so the
    // conservation is not claimed there.)
    let torn = source
        .replace("fn on_work(j: Job) { Done <- j; }", "fn on_work(j: Job) { Done <- j; }\n    dissolve() { }")
        .replace("        kept: require conserves(tokens(topic Work) + tokens(topic Done)) across relay;\n", "");
    for (name, src, theorems) in [("looped", looped, 2), ("torn", torn, 2)] {
        let dir = scratch(&format!("progress-{name}"));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("progress.hl"), &src).unwrap();
        let pkg = dir.join("pkg");
        let (code, out, err) = run(&["verify", "progress.hl", "--lean", pkg.to_str().unwrap()], &dir);
        assert_eq!(code, 0, "{name}: verify --lean failed:\n{out}\n{err}");
        assert!(out.contains(&format!("{theorems} theorem(s)")), "{name}: {out}");
        if name == "torn" {
            // No teardown step in a fair set.
            let claims = std::fs::read_to_string(pkg.join("Claims.lean")).unwrap();
            let model = std::fs::read_to_string(pkg.join("Model.lean")).unwrap();
            let torn_steps: Vec<u64> = model
                .lines()
                .filter(|l| l.contains("true⟩, -- step "))
                .map(|l| l.split("-- step ").nth(1).unwrap().split(':').next().unwrap().parse().unwrap())
                .collect();
            assert!(!torn_steps.is_empty(), "the relay's dissolve is a teardown step:\n{model}");
            for line in claims.lines().filter(|l| l.contains(".eventually [")) {
                // `.eventually [P] [G] [born]`: G is the second list.
                let rest = line.split(".eventually ").nth(1).unwrap();
                let mut depth = 0;
                let close = rest.char_indices().find(|(_, c)| {
                    match c {
                        '[' => depth += 1,
                        ']' => depth -= 1,
                        _ => {}
                    }
                    depth == 0
                });
                let after = &rest[close.unwrap().0 + 1..];
                let g = &after[after.find('[').unwrap() + 1..after.find(']').unwrap()];
                let fair: Vec<u64> = g.split(',').filter(|x| !x.trim().is_empty()).map(|x| x.trim().parse().unwrap()).collect();
                assert!(!fair.is_empty(), "{line}");
                for t in &torn_steps {
                    assert!(!fair.contains(t), "{name}: teardown step {t} in a fair set: {line}");
                }
            }
        }
        if lake().is_some() {
            let (code, out, err) = run(&["verify", "progress.hl", "--check-lean", pkg.to_str().unwrap()], &dir);
            assert_eq!(code, 0, "{name}: Lean refused the package:\n{out}\n{err}");
            assert!(out.contains(&format!("Lean checked {theorems} theorem(s)")), "{name}: {out}");
        } else {
            eprintln!("skipped the Lean half: `lake` is not installed");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[test]
fn the_builds_pilot_proves_nothing_in_the_reach_sets_a_forbidden_field() {
    // `builds.hl` (F.69, GH #2224): GH #2224's two laws — the hosted fetch
    // presents no credential, only the vault reader names a vault — and a
    // law over a standard-library type nothing builds; the model states
    // every construction site, the walk's steps into built loci, and the
    // package proves each law over them with a closure certificate.
    let dir = scratch("builds");
    let pkg = dir.join("pkg");
    let (code, out, err) = run(&["verify", "builds.hl", "--lean", pkg.to_str().unwrap()], &pilot());
    assert_eq!(code, 0, "verify --lean failed:\n{out}\n{err}");
    assert!(out.contains("4 theorem(s)"), "{out}");
    let m = manifest(&pkg);
    assert_eq!(m["schema"], 15);
    assert_eq!(m["not_emitted"].as_array().unwrap().len(), 0, "{}", m["not_emitted"]);
    let names: Vec<&str> = m["theorems"].as_array().unwrap().iter().map(|t| t["name"].as_str().unwrap()).collect();
    for c in ["fetch_presents_no_credential", "only_vault_reader_names_vault", "no_std_reader_with_a_bearer", "fetch_names_no_vault"] {
        assert!(names.contains(&c), "no theorem for `{c}`: {names:?}");
    }
    // The type table names the program's types and the standard-library
    // type the third law is about; the field table every field a row sets
    // or a law names.
    let types: Vec<&str> = m["types"].as_array().unwrap().iter().map(|t| t.as_str().unwrap()).collect();
    for t in ["Reader", "Credential", "std::http::BodyReader", "Http"] {
        assert!(types.contains(&t), "no type `{t}` in {types:?}");
    }
    let fields: Vec<&str> = m["fields"].as_array().unwrap().iter().map(|t| t.as_str().unwrap()).collect();
    for f in ["bearer", "vault", "url", "timeout", "token", "n"] {
        assert!(fields.contains(&f), "no field `{f}` in {fields:?}");
    }
    let model = std::fs::read_to_string(pkg.join("Model.lean")).unwrap();
    let claims = std::fs::read_to_string(pkg.join("Claims.lean")).unwrap();
    let certs = std::fs::read_to_string(pkg.join("Certs.lean")).unwrap();
    // The rows: `OwnFetch::get` sets `bearer`, `VaultReader::open` sets
    // `vault`, `Http::make` sets `url` and `timeout`; `HostedFetch::get`
    // and `Http::make` assign their own `n`.
    assert!(model.contains("def builds_0 : List BuildRow := ["), "{model}");
    assert!(model.contains("OwnFetch::get sets [bearer, url] of Reader"), "{model}");
    assert!(model.contains("VaultReader::open sets [vault] of Credential"), "{model}");
    assert!(model.contains("Http::make sets [timeout, url] of Reader"), "{model}");
    assert!(model.contains("def locusBuilds_0 : List LocusBuild := ["), "{model}");
    assert!(model.contains("(main) builds L_locus_") && model.contains("(Builds)"), "`main` builds the main locus: {model}");
    assert!(model.contains("std::http::BodyReader"), "the stdlib type is in the stated table: {model}");
    // `Settings`'s default names a vault, and `HostedFetch::get` builds
    // `Settings` supplying `cred`: the row carries its param and the build
    // the params it supplies, so the default is not evaluated there.
    assert!(model.contains("Settings sets [vault] of Credential in the default of `cred`"), "{model}");
    assert!(model.contains("(HostedFetch::get) builds L_locus_") && model.contains("(Settings)"), "{model}");
    assert_eq!(claims.matches(".forbidBuilds ").count(), 4, "{claims}");
    assert_eq!(certs.matches(".closure ").count(), 4, "every builds law carries its closure: {certs}");
    // The committed package is a fresh emission, and the gate agrees.
    let fresh = files_of(&pkg);
    let kept = files_of(&pilot().join("builds.lean"));
    same_emission(&fresh, &kept, "builds");
    let (code, out, err) = run(&["verify", "builds.hl", "--lean-check", "builds.lean"], &pilot());
    assert_eq!(code, 0, "--lean-check refused the committed package:\n{out}\n{err}");
    if lake().is_some() {
        let started = std::time::Instant::now();
        let (code, out, err) = run(&["verify", "builds.hl", "--check-lean", pkg.to_str().unwrap()], &pilot());
        assert_eq!(code, 0, "Lean refused the builds package:\n{out}\n{err}");
        assert!(out.contains("Lean checked 4 theorem(s)"), "{out}");
        eprintln!("lake build of the builds pilot took {:.1} s", started.elapsed().as_secs_f64());
    } else {
        eprintln!("skipped the Lean half: `lake` is not installed");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn an_imported_difference_is_stated_over_its_own_seed_s_base() {
    // F.69 review: an importer that declares a `base` of its own must not
    // become the base of the application's `guarded`, and the
    // application's `program except { … }` is its own declarations, never
    // the importer's (GH #2217). Each `groupDefs` row names the base the
    // difference was written against.
    let dir = scratch("imported_difference");
    std::fs::create_dir_all(dir.join("app")).unwrap();
    std::fs::create_dir_all(dir.join("importer")).unwrap();
    program(
        &dir.join("app"),
        "app.hl",
        "fn forbidden() { println(\"x\"); }\nfn noisy() { forbidden(); }\nfn quiet() { let n = 1; }\ngroup base = { noisy, quiet };\ngroup guarded = base except { noisy };\ngroup outside = program except { forbidden, noisy, main };\ngroup sinks = { forbidden };\nmain locus App {\n    claims {\n        guarded_clean: forbid reaches(guarded, sinks);\n        outside_clean: forbid reaches(outside, sinks);\n    }\n}\nfn main() { App { }; noisy(); quiet(); }\n",
    );
    program(
        &dir.join("importer"),
        "main.hl",
        "import \"../app\" as app;\nfn benign() { let n = 1; }\nfn quiet() { let n = 2; }\ngroup base = { benign, quiet };\nfn main() { benign(); quiet(); }\n",
    );
    let pkg = dir.join("pkg");
    let importer = dir.join("importer");
    let (code, out, err) = run(&["verify", "main.hl", "--lean", pkg.to_str().unwrap()], &importer);
    assert_eq!(code, 0, "verify --lean failed:\n{out}\n{err}");
    let model = std::fs::read_to_string(pkg.join("Model.lean")).unwrap();
    let row = |group: &str| {
        model
            .lines()
            .find(|l| l.contains(&format!("({group}) = ")))
            .unwrap_or_else(|| panic!("no `groupDefs` row for `{group}`:\n{model}"))
    };
    assert!(row("app::guarded").contains("(app::base) except"), "{model}");
    assert!(row("app::outside").contains("(app::program) except"), "{model}");
    if lake().is_some() {
        let (code, out, err) = run(&["verify", "main.hl", "--check-lean", pkg.to_str().unwrap()], &importer);
        assert_eq!(code, 0, "Lean refused the importer's package:\n{out}\n{err}");
    } else {
        eprintln!("skipped the Lean half: `lake` is not installed");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_role_excluded_through_a_group_beside_its_kept_locus_is_proved() {
    // F.69 review: `mixed = { Todos, role reader }` less `readers` keeps the
    // `Todos` locus and drops the reader's handlers. The difference's
    // function set must leave them out though the kept locus expands to
    // them, or `groups_defined` fails in Lean (and the claim reads a
    // handler the author excluded).
    let dir = scratch("kept_locus");
    let prog = program(
        &dir,
        "kept.hl",
        "role reader;\ntype Change { what: String; }\ntype Query { n: Int; }\ntopic Changed { payload: Change; }\nlocus Todos {\n    bus { publish Changed; }\n    params { n: Int = 0; }\n    fn add(q: Query) -> Int { self.n = self.n + q.n; return self.n; }\n    fn list(q: Query) -> Int { return self.n; }\n    fn stats(q: Query) -> Int { Changed <- Change { what: \"peeked\" }; return self.n; }\n}\nlocus Sink {\n    bus { subscribe Changed as on_change; }\n    params { seen: Int = 0; }\n    fn on_change(c: Change) { self.seen = self.seen + 1; }\n}\napi Todo {\n    rpc Todos::list requires: [reader];\n    rpc Todos::stats requires: [reader];\n}\ngroup mixed = { Todos, role reader };\ngroup readers = { role reader };\ngroup guarded = mixed except { readers };\ngroup writes = { Sink };\nmain locus App {\n    params { t: Todos = Todos { }; s: Sink = Sink { }; }\n    claims { c: forbid reaches(guarded, writes); }\n}\nfn main() { App { }; }\n",
    );
    let pkg = dir.join("pkg");
    let (code, out, err) = run(&["verify", prog.to_str().unwrap(), "--lean", pkg.to_str().unwrap()], &dir);
    assert_eq!(code, 0, "verify --lean failed:\n{out}\n{err}");
    let model = std::fs::read_to_string(pkg.join("Model.lean")).unwrap();
    assert!(model.contains("(guarded) = ") && model.contains("(mixed) except"), "{model}");
    if lake().is_some() {
        let (code, out, err) = run(&["verify", prog.to_str().unwrap(), "--check-lean", pkg.to_str().unwrap()], &dir);
        assert_eq!(code, 0, "Lean refused the package:\n{out}\n{err}");
    } else {
        eprintln!("skipped the Lean half: `lake` is not installed");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn only_edges_into_a_difference_is_proved_over_its_kept_members() {
    // F.69 review: `only edges producers -> guarded { }` where `guarded`
    // subtracts the reader's `Inbox::receive` through `readers`, keeping
    // the `Inbox` locus. The excluded subscriber is no edge into the
    // destination: the claim holds, and Lean proves it.
    let dir = scratch("only_edges_difference");
    let prog = program(&dir, "oe.hl", "role reader;\ntype Change { what: String; }\ntype Query { n: Int; }\ntopic Changed { payload: Change; }\nlocus Producer {\n    bus { publish Changed; }\n    fn emit() { Changed <- Change { what: \"x\" }; }\n}\nlocus Inbox {\n    bus { subscribe Changed as receive; }\n    params { n: Int = 0; }\n    fn receive(c: Change) { self.n = self.n + 1; }\n    fn peek(q: Query) -> Int { return self.n; }\n}\napi Reads { rpc Inbox::receive requires: [reader]; }\ngroup producers = { Producer };\ngroup mixed = { Inbox, role reader };\ngroup readers = { role reader };\ngroup guarded = mixed except { readers };\nmain locus App {\n    params { p: Producer = Producer { }; i: Inbox = Inbox { }; }\n    claims { c: only edges producers -> guarded { }; }\n    run() { self.p.emit(); }\n}\nfn main() { App { }; }\n");
    let pkg = dir.join("pkg");
    let (code, out, err) = run(&["verify", prog.to_str().unwrap(), "--lean", pkg.to_str().unwrap()], &dir);
    assert_eq!(code, 0, "verify --lean failed:\n{out}\n{err}");
    let claims = std::fs::read_to_string(pkg.join("Claims.lean")).unwrap();
    assert!(claims.contains(".onlyEdges"), "{claims}");
    if lake().is_some() {
        let (code, out, err) = run(&["verify", prog.to_str().unwrap(), "--check-lean", pkg.to_str().unwrap()], &dir);
        assert_eq!(code, 0, "Lean refused the package:\n{out}\n{err}");
    } else {
        eprintln!("skipped the Lean half: `lake` is not installed");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_families_pilot_emits_a_theorem_per_claim_and_lean_checks_them() {
    // `families.hl`: `require sealed`, `require attributed`, `require
    // separate_domains`, `cover topic in seed`, `forbid reaches … during`,
    // an `effects(…)` destination and `require no_silent_loss(all G)` —
    // the LN2 families, each certified and stated as a theorem.
    let dir = scratch("families");
    let pkg = dir.join("pkg");
    let (code, out, err) = run(&["verify", "families.hl", "--lean", pkg.to_str().unwrap()], &pilot());
    assert_eq!(code, 0, "verify --lean failed:\n{out}\n{err}");
    assert!(out.contains("7 theorem(s)"), "{out}");
    let m = manifest(&pkg);
    let names: Vec<&str> = m["theorems"].as_array().unwrap().iter().map(|t| t["name"].as_str().unwrap()).collect();
    for c in FAMILY_CLAIMS {
        assert!(names.contains(&c), "no theorem for `{c}`: {names:?}");
    }
    assert_eq!(m["not_emitted"].as_array().unwrap().len(), 0, "{}", m["not_emitted"]);
    assert!(m["atoms"].as_array().unwrap().iter().any(|a| a == "secret_use"), "the atom table names the classes the model labels: {}", m["atoms"]);
    let claims = std::fs::read_to_string(pkg.join("Claims.lean")).unwrap();
    for form in [".requireSealed", ".requireAttributed", ".separateDomains", ".coverSeed", ".forbidReachesEffects", ".noSilentLossGroup", "(some "] {
        assert!(claims.contains(form), "Claims.lean lacks `{form}`:\n{claims}");
    }
    // Every theorem names its claim's line in the root file, not the seed's.
    for t in m["theorems"].as_array().unwrap() {
        assert_eq!(t["source"].as_str().unwrap(), "families.hl", "{t}");
        assert!(t["source_line"].as_u64().unwrap() > 0, "{t}");
    }
    // The committed package is a fresh emission (less the manifest's
    // toolchain object), and the gate agrees.
    let committed = pilot().join("families.lean");
    let fresh = files_of(&pkg);
    let kept = files_of(&committed);
    same_emission(&fresh, &kept, "families");
    let (code, out, err) = run(&["verify", "families.hl", "--lean-check", "families.lean"], &pilot());
    assert_eq!(code, 0, "--lean-check refused the committed package:\n{out}\n{err}");
    if lake().is_some() {
        let started = std::time::Instant::now();
        let (code, out, err) = run(&["verify", "families.hl", "--check-lean", pkg.to_str().unwrap()], &pilot());
        assert_eq!(code, 0, "Lean refused the families package:\n{out}\n{err}");
        assert!(out.contains("Lean checked 7 theorem(s)"), "{out}");
        eprintln!("lake build of the families pilot took {:.1} s", started.elapsed().as_secs_f64());
    } else {
        eprintln!("skipped the Lean half: `lake` is not installed");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn lean_checks_every_theorem_and_refuses_a_forged_certificate() {
    let Some(lake) = lake() else {
        eprintln!("skipped: `lake` is not installed (install the toolchain in lean/HaleCore/lean-toolchain with elan to run the Lean half)");
        return;
    };
    let dir = scratch("lake");
    let pkg = dir.join("pkg");
    let (code, _, err) = run(&["verify", "pilot.hl", "--lean", pkg.to_str().unwrap()], &pilot());
    assert_eq!(code, 0, "{err}");
    let started = std::time::Instant::now();
    let (code, out, err) = run(&["verify", "pilot.hl", "--check-lean", pkg.to_str().unwrap()], &pilot());
    let took = started.elapsed();
    assert_eq!(code, 0, "Lean refused the pilot's package (lake at {}):\n{out}\n{err}", lake.display());
    assert!(out.contains("Lean checked 8 theorem(s)"), "{out}");
    eprintln!("lake build of the pilot took {:.1} s", took.as_secs_f64());
    // Forge the `isolated` certificate: an empty closure cannot contain the
    // gateway's step targets, so Lean refuses it. The manifest's digest is
    // rewritten so the forgery reaches Lean rather than the digest gate.
    let certs_path = pkg.join("Certs.lean");
    let certs = std::fs::read_to_string(&certs_path).unwrap();
    let m = manifest(&pkg);
    let ordinal = m["theorems"].as_array().unwrap().iter().find(|t| t["name"] == "isolated").unwrap()["ordinal"].as_u64().unwrap();
    let needle = format!("def cert_{ordinal} : Cert := .closure [");
    let start = certs.find(&needle).expect("the isolated certificate");
    let end = start + certs[start..].find('\n').unwrap();
    let forged = format!("{}def cert_{ordinal} : Cert := .closure []{}", &certs[..start], &certs[end..]);
    std::fs::write(&certs_path, &forged).unwrap();
    let digest: String = openssl::sha::sha256(forged.as_bytes()).iter().map(|b| format!("{:02x}", b)).collect();
    let manifest_path = pkg.join("MANIFEST.json");
    let mut mj: serde_json::Value = manifest(&pkg);
    mj["files"]["Certs.lean"] = serde_json::Value::String(digest);
    std::fs::write(&manifest_path, serde_json::to_string_pretty(&mj).unwrap()).unwrap();
    let (code, out, err) = run(&["verify", "pilot.hl", "--check-lean", pkg.to_str().unwrap()], &pilot());
    assert_eq!(code, 1, "a forged certificate must be refused:\n{out}\n{err}");
    assert!(err.contains("claim `isolated`"), "{err}");
    assert!(err.contains("soundness bug"), "{err}");
    assert!(err.contains("pilot.hl:"), "the refusal is reported at the claim's source line:\n{err}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn delivery_wildcard_carries_the_concrete_subject() {
    let dir = scratch("incoming_subject");
    let src = std::fs::read_to_string(repo().join("tests/lean/verification/watch.hl")).unwrap();
    let check = |source: &str, clean| {
        std::fs::write(dir.join("main.hl"), source).unwrap();
        let mut args = vec!["verify", "main.hl", "--lean", "pkg", "--lean-derive"];
        if clean && lake().is_some() { args.extend(["--check-lean", "pkg"]); }
        let (code, out, err) = run(&args, &dir);
        assert_eq!(code == 0, clean, "{out} {err}");
        let pkg = dir.join("pkg");
        let proof = std::fs::read_to_string(pkg.join("Derivation.lean")).unwrap();
        for n in [1, 2] {
            assert!(proof.contains(&format!("theorem c_{n}_visible : ∀ c, Exec prog c → ∀ fr, Execution.Visible c fr →")));
            assert!(proof.contains(&format!("c_{n}_visible c he fr (.inl active)")));
        }
        assert!(proof.contains("Execution.topic_accounting"));
        assert_eq!(proof.contains("Execution.depends_semantics"), clean, "{proof}");
    };
    check(&src, true);
    let undeclared = src.replace("depends: { \"buoy.**\" }", "depends: {}");
    assert_ne!(src, undeclared);
    check(&undeclared, false);
    // Removing the calls-only restriction admits a real delivery.
    // Keep both independent results and withhold both execution
    // readings of the violated exclusion.
    let crossing = src.replace(" via { calls }", "");
    std::fs::write(dir.join("main.hl"), crossing).unwrap();
    let (code, out, err) = run(&["verify", "main.hl", "--lean", "cross", "--lean-derive"], &dir);
    assert_eq!(code, 1, "{out} {err}");
    let pkg = dir.join("cross");
    let m = manifest(&pkg);
    assert_eq!(m["not_emitted"][0]["verdict"], "violated", "{m}");
    assert_eq!(m["not_emitted"][0]["name"], "indirect", "{m}");
    let proof = std::fs::read_to_string(pkg.join("Derivation.lean")).unwrap();
    assert!(!proof.contains("c_1_visible") && !proof.contains("c_1_runs"));
    assert!(proof.contains("c_2_visible") && proof.contains("Execution.topic_accounting"));
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn wire_delivery_and_named_endpoint_identity_are_independent() {
    let dir = scratch("wire_names");
    let src = std::fs::read_to_string(pilot().join("annotations.hl")).unwrap();
    // Change the spelling at both ends, leaving the wire, downstream
    // charge and loss policy unchanged. Neither end now declares Plan.
    let literals = src.replace("publish Plan;", "publish \"ann.plan\" of type Cmd;")
        .replace("Plan <-", "\"ann.plan\" <-")
        .replace("subscribe Plan as on_plan;", "subscribe \"ann.plan\" as on_plan of type Cmd;")
        .replace("depends: { Plan,", "depends: { \"ann.plan\",")
        .replace("claims {", "claims {
            writers: count publishers(topic Plan) == 0;
            readers: count subscribers(topic Plan) == 0;
            outbound: require no_silent_loss(all planners);
            inbound: require no_silent_loss(all workers);");
    std::fs::write(dir.join("main.hl"), &literals).unwrap();
    let mut args = vec!["verify", "main.hl", "--lean", "pkg", "--lean-derive"];
    if lake().is_some() { args.extend(["--check-lean", "pkg"]); }
    let (code, out, err) = run(&args, &dir);
    assert_eq!(code, 0, "{out} {err}");
    let m = manifest(&dir.join("pkg"));
    assert_eq!(m["theorems"].as_array().unwrap().len(), 8, "{m}");
    assert_eq!(m["derivation"]["mismatches"], serde_json::json!([]));
    let model = std::fs::read_to_string(dir.join("pkg/Model.lean")).unwrap();
    assert!(model.contains("literalPublishers") && model.contains("literalSubscribers"));

    // A declared publisher, literal receiver and a cost of one. The
    // certificate must include the actual subscriber in the walked row.
    let mixed = src.replace("subscribe Plan as on_plan;", "subscribe \"ann.plan\" as on_plan of type Cmd;");
    std::fs::write(dir.join("main.hl"), &mixed).unwrap();
    let (code, out, err) = run(&args, &dir);
    assert_eq!(code, 0, "{out} {err}");
    let walk = std::fs::read_to_string(dir.join("pkg/Model.lean")).unwrap();
    assert!(walk.lines().any(|line| line.contains("(Planner::kick)") &&
        line.contains(".publish [") && !line.contains(".publish []")), "{walk}");
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn delivery_accounting_checks_every_claimed_group_route() {
    let dir = scratch("group_accounting");
    let mut args = vec!["verify", "families.hl", "--lean", dir.to_str().unwrap(), "--lean-derive"];
    if lake().is_some() {
        args.extend(["--check-lean", dir.to_str().unwrap()]);
    }
    let (code, out, err) = run(&args, &pilot());
    assert_eq!(code, 0, "{out} {err}");
    let m = manifest(&dir);
    let ordinal = &m["theorems"].as_array().unwrap().iter()
        .find(|t| t["name"] == "heard").unwrap()["ordinal"];
    let account = m["derivation"]["runs"].as_array().unwrap().iter()
        .find(|t| t["ordinal"] == *ordinal).unwrap();
    assert_eq!(account["balance"], "conditional");
    let proof = std::fs::read_to_string(dir.join("Derivation.lean")).unwrap();
    assert!(proof.contains("Execution.group_accounting"));
    assert!(proof.contains(&format!("theorem c_{ordinal}_runs : Execution.Delivery")));
    std::fs::remove_dir_all(dir).unwrap();
}

/// F.69 (LN5): `--lean-derive` states the lower rows and the derivation
/// theorem; it is off by default and skipped over its budget, and the
/// manifest says which.
#[test]
fn the_derivation_is_off_by_default_stated_on_request_and_skipped_over_budget() {
    let dir = scratch("derive");
    let plain = dir.join("plain");
    let (code, _, err) = run(&["verify", "pilot.hl", "--lean", plain.to_str().unwrap()], &pilot());
    assert_eq!(code, 0, "{err}");
    let m = manifest(&plain);
    assert!(m["derivation"].is_null(), "off by default: {}", m["derivation"]);
    assert!(!plain.join("Lower.lean").exists() && !plain.join("Derivation.lean").exists());
    assert!(!std::fs::read_to_string(plain.join("Main.lean")).unwrap().contains("Derivation"));
    // Asked for: the lower rows, the theorem, the counts, no mismatch the
    // compiler can see — and the package's files all carry digests.
    let derived = dir.join("derived");
    let (code, out, err) = run(&["verify", "pilot.hl", "--lean", derived.to_str().unwrap(), "--lean-derive"], &pilot());
    assert_eq!(code, 0, "{out}\n{err}");
    assert!(out.contains("derivation stated over"), "{out}");
    let m = manifest(&derived);
    assert_eq!(m["derivation"]["theorem"], "derivation_checked", "{}", m["derivation"]);
    assert_eq!(m["derivation"]["mismatches"].as_array().unwrap().len(), 0, "{}", m["derivation"]);
    assert!(m["derivation"]["rows"].as_u64().unwrap() > 0);
    assert_eq!(m["derivation"]["carried"]["dispatch"], 0, "the pilot dispatches through no interface: {}", m["derivation"]);
    assert_eq!(m["derivation"]["carried"]["stdlib"], 0, "the pilot calls no standard-library body: {}", m["derivation"]);
    for f in ["Lower.lean", "Derivation.lean"] {
        assert!(derived.join(f).exists(), "{f}");
        assert!(m["files"][f].is_string(), "{f} must carry a digest: {}", m["files"]);
    }
    let lower = std::fs::read_to_string(derived.join("Lower.lean")).unwrap();
    assert!(lower.contains("def lower : Lower :="), "{lower}");
    assert!(lower.contains("def full : Model := { model with edges :="), "{lower}");
    assert!(lower.contains("⟨[\"shop\", \"orders\"], false, false⟩"), "the subject table states each wire as a pattern: {lower}");
    let derivation = std::fs::read_to_string(derived.join("Derivation.lean")).unwrap();
    assert!(derivation.contains("theorem derivation_checked : derivationOk lower full = true := by decide +kernel"), "{derivation}");
    // F.69 (LN5b): the program the semantics runs, and the `isolated`
    // claim's reading over its executions, lifted from its slice.
    assert!(lower.contains("def prog : Prog :="), "{lower}");
    let isolated = m["theorems"].as_array().unwrap().iter().find(|t| t["name"] == "isolated").unwrap()["ordinal"].as_u64().unwrap();
    assert!(derivation.contains(&format!("theorem c_{isolated}_full : claim_{isolated}.holds full")), "{derivation}");
    assert!(derivation.contains(&format!("theorem c_{isolated}_runs : ∀ c, Exec prog c →")), "{derivation}");
    assert!(derivation.contains(&format!("theorem c_{isolated}_visible : ∀ c, Exec prog c →")));
    assert!(derivation.contains("¬ InScope"), "{derivation}");
    // Inferring P from P.lower can unfold thousands of rows on a large entry.
    assert!(derivation.contains("forbidReaches_semantics (P := prog) (m := full)"), "{derivation}");
    let runs: Vec<u64> = m["derivation"]["runs"].as_array().unwrap().iter().map(|r| r["ordinal"].as_u64().unwrap()).collect();
    let boundary = m["theorems"].as_array().unwrap().iter().find(|t| t["name"] == "boundary").unwrap()["ordinal"].as_u64().unwrap();
    let lossless = m["theorems"].as_array().unwrap().iter()
        .find(|t| t["name"] == "lossless").unwrap()["ordinal"].as_u64().unwrap();
    assert_eq!(runs, vec![lossless, isolated, boundary], "{}", m["derivation"]);
    let account = &m["derivation"]["runs"][0];
    assert_eq!(account["loss_permissions"], "excluded");
    assert_eq!(account["balance"], "conditional");
    assert_eq!(account["requires"], serde_json::json!(["Execution.Journal.honors"]));
    assert!(derivation.contains("Execution.topic_accounting"));
    assert!(derivation.contains("Execution.onlyEdges_semantics"), "{derivation}");
    assert_eq!(m["derivation"]["runs_skipped"].as_array().unwrap().len(), 0, "{}", m["derivation"]);
    // Over the runs budget the reading is left unstated, and the manifest says so.
    let unread = dir.join("unread");
    let (code, out, _) = run(&["verify", "pilot.hl", "--lean", unread.to_str().unwrap(), "--lean-derive", "--lean-runs-budget", "1"], &pilot());
    assert_eq!(code, 0);
    assert!(out.contains("0 graph theorem(s) read over the executions, 3 not (over budget"), "{out}");
    let mu = manifest(&unread);
    assert_eq!(mu["derivation"]["runs"].as_array().unwrap().len(), 0, "{}", mu["derivation"]);
    let skipped: Vec<_> = mu["derivation"]["runs_skipped"].as_array().unwrap().iter()
        .map(|r| r["ordinal"].as_u64().unwrap()).collect();
    assert_eq!(skipped, runs);
    assert!(!std::fs::read_to_string(unread.join("Derivation.lean")).unwrap().contains("Journal.honors"));
    assert!(!std::fs::read_to_string(unread.join("Derivation.lean")).unwrap().contains("_runs"));
    assert!(!std::fs::read_to_string(unread.join("Derivation.lean")).unwrap().contains("_visible"));
    assert!(std::fs::read_to_string(derived.join("Main.lean")).unwrap().contains("import Derivation"));
    assert!(std::fs::read_to_string(derived.join("lakefile.toml")).unwrap().contains("\"Lower\", \"Derivation\""));
    // The fresh-emission gate reads the derivation too.
    let (code, _, err) = run(&["verify", "pilot.hl", "--lean-check", derived.to_str().unwrap(), "--lean-derive"], &pilot());
    assert_eq!(code, 0, "{err}");
    let (code, _, err) = run(&["verify", "pilot.hl", "--lean-check", derived.to_str().unwrap()], &pilot());
    assert_eq!(code, 1, "a package with the derivation is not a fresh emission without it:\n{err}");
    // Over budget: nothing stated, and the manifest says why.
    let tight = dir.join("tight");
    let (code, out, _) = run(&["verify", "pilot.hl", "--lean", tight.to_str().unwrap(), "--lean-derive", "--lean-derive-budget", "1"], &pilot());
    assert_eq!(code, 0);
    assert!(out.contains("derivation not stated: over budget"), "{out}");
    let m = manifest(&tight);
    assert!(m["derivation"]["skipped"].as_str().unwrap().contains("over budget"), "{}", m["derivation"]);
    assert!(!tight.join("Lower.lean").exists());
    // `none` lifts the budget; a word that is neither is refused.
    let wide = dir.join("wide");
    let (code, _, _) = run(&["verify", "pilot.hl", "--lean", wide.to_str().unwrap(), "--lean-derive", "--lean-derive-budget", "none"], &pilot());
    assert_eq!(code, 0);
    assert_eq!(manifest(&wide)["derivation"]["theorem"], "derivation_checked");
    let (code, _, err) = run(&["verify", "pilot.hl", "--lean", wide.to_str().unwrap(), "--lean-derive", "--lean-derive-budget", "many"], &pilot());
    assert_eq!(code, 2, "{err}");
    assert!(err.contains("--lean-derive-budget takes a row count or `none`"), "{err}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn delivery_effects_require_a_checked_full_graph_closure() {
    let dir = scratch("delivery_effects");
    let pkg = dir.join("pkg");
    let path = pkg.to_str().unwrap();
    let (code, out, err) = run(&["verify", "annotations.hl", "--lean", path, "--lean-derive"], &pilot());
    assert_eq!(code, 0, "{out}\n{err}");
    let m = manifest(&pkg);
    let runs = m["derivation"]["runs"].as_array().unwrap();
    assert_eq!(runs.len(), 2);
    let n = runs[0]["ordinal"].as_u64().unwrap();
    let dependency = runs[1]["ordinal"].as_u64().unwrap();
    assert_eq!(m["theorems"][n as usize]["name"], "Planner::kick");
    let file = pkg.join("Derivation.lean");
    let proof = std::fs::read_to_string(&file).unwrap();
    assert!(proof.contains(&format!("c_{n}_runs : Execution.Observes prog full claim_{n}")));
    assert!(proof.contains("Execution.causes_semantics"));
    assert!(proof.contains(&format!("c_{dependency}_runs : Execution.Ingress prog claim_{dependency}")));
    if lake().is_some() {
        let check = || run(&["verify", "annotations.hl", "--check-lean", path], &pilot());
        let (code, out, err) = check();
        assert_eq!(code, 0, "{out}\n{err}");
        let line = proof.lines().find(|s| s.contains("(declared := ") && s.contains("derivation_checked")).unwrap();
        let prefix = &line[..line.find(") [").unwrap()+1];
        let lost = proof.replace(line, &format!("{prefix} [] derivation_checked (by decide +kernel)"));
        assert_ne!(lost, proof);
        std::fs::write(pkg.join("Lost.lean"), lost).unwrap();
        let rejected = Command::new(lake().unwrap()).current_dir(&pkg)
            .args(["env", "lean", "Lost.lean"]).output().unwrap();
        assert!(!rejected.status.success(), "an empty incoming closure hid the subscription");
        std::fs::remove_file(pkg.join("Lost.lean")).unwrap();

        // Keep the valid sliced claim, but omit all reachable handlers
        // from the additional certificate for the execution theorem.
        let start = proof.find(&format!("check_sound claim_{n} full (.closure [")).unwrap();
        let end = start + proof[start..].find(']').unwrap();
        let forged = format!("{}check_sound claim_{n} full (.closure [{}", &proof[..start], &proof[end..]);
        assert_ne!(proof, forged);
        std::fs::write(file, &forged).unwrap();
        let digest: String = openssl::sha::sha256(forged.as_bytes()).iter().map(|b| format!("{b:02x}")).collect();
        let mut record = manifest(&pkg);
        record["files"]["Derivation.lean"] = serde_json::Value::String(digest);
        std::fs::write(pkg.join("MANIFEST.json"), serde_json::to_vec_pretty(&record).unwrap()).unwrap();
        let (code, out, err) = check();
        assert_eq!(code, 1, "Lean accepted the empty closure: {out}\n{err}");
        assert!(err.contains("soundness bug"), "{err}");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// F.69 (LN5): the kernel re-derives the pilot's relations from its lower
/// rows, and refuses a package whose lower rows no longer derive to what it
/// states — as a soundness bug, not a build failure.
#[test]
fn lean_checks_the_derivation_and_refuses_a_forged_lower_row() {
    let Some(_) = lake() else {
        eprintln!("skipped: `lake` is not installed");
        return;
    };
    let dir = scratch("derive_lake");
    let pkg = dir.join("pkg");
    let (code, _, err) = run(&["verify", "pilot.hl", "--lean", pkg.to_str().unwrap(), "--lean-derive"], &pilot());
    assert_eq!(code, 0, "{err}");
    let (code, out, err) = run(&["verify", "pilot.hl", "--check-lean", pkg.to_str().unwrap()], &pilot());
    assert_eq!(code, 0, "Lean refused the pilot's derivation:\n{out}\n{err}");
    assert!(out.contains("and the derivation of its relations"), "{out}");
    // The reading over the executions was among what the kernel checked.
    assert!(std::fs::read_to_string(pkg.join("Derivation.lean")).unwrap().contains("_runs :"), "the pilot's `isolated` is read over the executions");
    let account = Command::new(lake().unwrap()).current_dir(&pkg)
        .args(["env", "lean", "-DwarningAsError=true"])
        .arg(repo().join("tests/lean/verification/delivery.lean")).output().unwrap();
    assert!(account.status.success(), "{} {}", String::from_utf8_lossy(&account.stdout), String::from_utf8_lossy(&account.stderr));
    // Drop one typed call site from the lower rows: the stated edges then
    // hold a call the lower rows do not derive, and the kernel refuses
    // `derivation_checked`.
    let lower_path = pkg.join("Lower.lean");
    let lower = std::fs::read_to_string(&lower_path).unwrap();
    let start = lower.find("def lower_callSites_0 : List CallSite := [\n").expect("the call sites");
    let row_start = start + lower[start..].find("\n").unwrap() + 1;
    let row_end = row_start + lower[row_start..].find('\n').unwrap() + 1;
    assert!(lower[row_start..row_end].trim_start().starts_with('⟨'), "{}", &lower[row_start..row_end]);
    let forged = format!("{}{}", &lower[..row_start], &lower[row_end..]);
    std::fs::write(&lower_path, &forged).unwrap();
    let digest: String = openssl::sha::sha256(forged.as_bytes()).iter().map(|b| format!("{:02x}", b)).collect();
    let mut mj = manifest(&pkg);
    mj["files"]["Lower.lean"] = serde_json::Value::String(digest);
    std::fs::write(pkg.join("MANIFEST.json"), serde_json::to_string_pretty(&mj).unwrap()).unwrap();
    let (code, out, err) = run(&["verify", "pilot.hl", "--check-lean", pkg.to_str().unwrap()], &pilot());
    assert_eq!(code, 1, "a forged lower row must be refused:\n{out}\n{err}");
    assert!(err.contains("derivation: the compiler stated relations that are not what its own lower rows derive to"), "{err}");
    assert!(err.contains("soundness bug"), "{err}");
    assert!(err.contains("the derivation check failed"), "{err}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// F.69 (LN5): a wire whose text ends in a dot (`"log."`) lies under no
/// `log.**` — `wildcard_match` wants a character after the dot — and the
/// derivation reads it the same way, so the kernel accepts the package
/// (codex review of #2384: the segment-prefix reading derived a hop Rust
/// excludes, and `derivation_checked` refused).
#[test]
fn a_trailing_dot_wire_lies_under_no_wildcard_in_lean_either() {
    let dir = scratch("trailing_dot");
    let src = program(
        &dir,
        "dot.hl",
        r#"
type Line { n: Int = 0; }
topic Dotted { payload: Line; subject: "log."; }
locus Writer {
    params { n: Int = 0; }
    bus { publish Dotted; }
    fn write() { Dotted <- Line { }; }
}
locus Exact {
    params { n: Int = 0; }
    bus { subscribe Dotted as on_line; }
    fn on_line(l: Line) { self.n = self.n + 1; }
}
locus Wide {
    params { n: Int = 0; }
    bus { subscribe "log.**" as on_any of type Line; }
    fn on_any(l: Line) { self.n = self.n + 1; }
}
main locus App {
    params { w: Writer = Writer { }; e: Exact = Exact { }; a: Wide = Wide { }; }
    claims { one: count publishers(topic Dotted) == 1; }
    run() { self.w.write(); }
}
fn main() { App { }; }
"#,
    );
    let pkg = dir.join("pkg");
    let (code, out, err) = run(&["verify", src.file_name().unwrap().to_str().unwrap(), "--lean", pkg.to_str().unwrap(), "--lean-derive"], &dir);
    assert!(out.contains("wrote the Lean package"), "{code}\n{out}\n{err}");
    let m = manifest(&pkg);
    assert_eq!(m["derivation"]["mismatches"].as_array().unwrap().len(), 0, "{}", m["derivation"]);
    let lower = std::fs::read_to_string(pkg.join("Lower.lean")).unwrap();
    assert!(lower.contains("⟨[\"log\", \"\"], false, false⟩"), "the trailing dot is an empty segment: {lower}");
    // The stated edges hold a hop to the exact subscriber and none to the
    // wildcard one.
    let edges = &lower[lower.find("def edgesAll_0").expect("the edge table")..];
    assert!(edges.contains("on_line"), "{edges}");
    assert!(!edges.contains("on_any"), "a hop to the wildcard subscriber must not be stated: {edges}");
    let Some(_) = lake() else {
        eprintln!("skipped: `lake` is not installed");
        return;
    };
    let (_, out, err) = run(&["verify", src.file_name().unwrap().to_str().unwrap(), "--check-lean", pkg.to_str().unwrap()], &dir);
    assert!(out.contains("and the derivation of its relations"), "the kernel must agree with Rust on the trailing dot:\n{out}\n{err}");
    assert!(!err.contains("soundness bug"), "{err}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// F.69 (LN5): a wire `".**"` has the empty root, which overlaps every
/// wildcard root; the derivation reads it so and the kernel accepts the
/// package (codex review of #2384: the root was read as one empty segment,
/// which `["log"]` neither prefixes nor is prefixed by).
#[test]
fn an_empty_root_wildcard_overlaps_every_wildcard_in_lean_too() {
    let dir = scratch("empty_root");
    let src = program(
        &dir,
        "root.hl",
        r#"
type Line { n: Int = 0; }
topic Everything { payload: Line; subject: ".**"; }
locus Writer {
    params { n: Int = 0; }
    bus { publish Everything; }
    fn write() { Everything <- Line { }; }
}
locus Exact {
    params { n: Int = 0; }
    bus { subscribe Everything as on_line; }
    fn on_line(l: Line) { self.n = self.n + 1; }
}
locus Logs {
    params { n: Int = 0; }
    bus { subscribe "log.**" as on_log of type Line; }
    fn on_log(l: Line) { self.n = self.n + 1; }
}
main locus App {
    params { w: Writer = Writer { }; e: Exact = Exact { }; g: Logs = Logs { }; }
    claims { one: count publishers(topic Everything) == 1; }
    run() { self.w.write(); }
}
fn main() { App { }; }
"#,
    );
    let pkg = dir.join("pkg");
    let (code, out, err) = run(&["verify", src.file_name().unwrap().to_str().unwrap(), "--lean", pkg.to_str().unwrap(), "--lean-derive"], &dir);
    assert!(out.contains("wrote the Lean package"), "{code}\n{out}\n{err}");
    let m = manifest(&pkg);
    assert_eq!(m["derivation"]["mismatches"].as_array().unwrap().len(), 0, "{}", m["derivation"]);
    let lower = std::fs::read_to_string(pkg.join("Lower.lean")).unwrap();
    assert!(lower.contains("⟨[\"\"], true, true⟩), -- L_subject_"), "`.**` keeps its dot's empty segment: {lower}");
    let edges = &lower[lower.find("def edgesAll_0").expect("the edge table")..];
    assert!(edges.contains("on_line") && edges.contains("on_log"), "both subscribers are hops: {edges}");
    let Some(_) = lake() else {
        eprintln!("skipped: `lake` is not installed");
        return;
    };
    let (_, out, err) = run(&["verify", src.file_name().unwrap().to_str().unwrap(), "--check-lean", pkg.to_str().unwrap()], &dir);
    assert!(out.contains("and the derivation of its relations"), "the kernel must agree with Rust on the empty root:\n{out}\n{err}");
    assert!(!err.contains("soundness bug"), "{err}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// F.69 (LN5): `".**"` and `"**"` are two spellings: against another `**`
/// pattern both have the empty root and overlap everything, against a
/// concrete subject `".**"` takes only subjects beginning with a dot. A topic
/// on `".**"` and one on `"orders.entry"`, each with its own send and
/// subscriber, derive no hop between them (codex review of #2384: the
/// projection had folded the two spellings).
#[test]
fn a_dot_wildcard_and_a_literal_topic_derive_no_hop_between_them() {
    let dir = scratch("dot_wildcard");
    let src = program(
        &dir,
        "mixed.hl",
        r#"
type Line { n: Int = 0; }
topic Dotted { payload: Line; subject: ".**"; }
topic Orders { payload: Line; subject: "orders.entry"; }
locus Writer {
    params { n: Int = 0; }
    bus { publish Dotted; publish Orders; }
    fn dotted() { Dotted <- Line { }; }
    fn order() { Orders <- Line { }; }
}
locus OnDotted {
    params { n: Int = 0; }
    bus { subscribe Dotted as on_dotted; }
    fn on_dotted(l: Line) { self.n = self.n + 1; }
}
locus OnOrders {
    params { n: Int = 0; }
    bus { subscribe Orders as on_order; }
    fn on_order(l: Line) { self.n = self.n + 1; }
}
main locus App {
    params { w: Writer = Writer { }; d: OnDotted = OnDotted { }; o: OnOrders = OnOrders { }; }
    claims { two: count publishers(topic Orders) == 1; }
    run() { self.w.dotted(); self.w.order(); }
}
fn main() { App { }; }
"#,
    );
    let pkg = dir.join("pkg");
    let (code, out, err) = run(&["verify", src.file_name().unwrap().to_str().unwrap(), "--lean", pkg.to_str().unwrap(), "--lean-derive"], &dir);
    assert!(out.contains("wrote the Lean package"), "{code}\n{out}\n{err}");
    let m = manifest(&pkg);
    assert_eq!(m["derivation"]["mismatches"].as_array().unwrap().len(), 0, "{}", m["derivation"]);
    let lower = std::fs::read_to_string(pkg.join("Lower.lean")).unwrap();
    assert!(lower.contains("⟨[\"\"], true, true⟩), -- L_subject_"), "`.**` keeps its dot's empty segment: {lower}");
    let edges = &lower[lower.find("def edgesAll_0").expect("the edge table")..];
    for row in edges.lines().filter(|l| l.contains("→")) {
        let cross = (row.contains("Writer::dotted") && row.contains("on_order")) || (row.contains("Writer::order") && row.contains("on_dotted"));
        assert!(!cross, "a hop between the dot wildcard and the literal topic: {row}");
    }
    assert!(edges.contains("Writer::dotted") && edges.contains("on_dotted"), "{edges}");
    assert!(edges.contains("Writer::order") && edges.contains("on_order"), "{edges}");
    let Some(_) = lake() else {
        eprintln!("skipped: `lake` is not installed");
        return;
    };
    let (_, out, err) = run(&["verify", src.file_name().unwrap().to_str().unwrap(), "--check-lean", pkg.to_str().unwrap()], &dir);
    assert!(out.contains("and the derivation of its relations"), "the kernel must agree with Rust:\n{out}\n{err}");
    assert!(!err.contains("soundness bug"), "{err}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// F.69 (LN5): re-emitting into a directory removes the files the previous
/// emission wrote (named by its manifest, with their digests) and the new
/// one does not, so a package whose derivation was switched off (or fell
/// over budget) passes both gates; a file that is not the emission's is
/// never touched (codex review of #2384).
#[test]
fn re_emitting_without_the_derivation_removes_its_modules() {
    let dir = scratch("reemit");
    let pkg = dir.join("pkg");
    let (code, _, err) = run(&["verify", "pilot.hl", "--lean", pkg.to_str().unwrap(), "--lean-derive"], &pilot());
    assert_eq!(code, 0, "{err}");
    assert!(pkg.join("Lower.lean").exists() && pkg.join("Derivation.lean").exists());
    let (code, _, err) = run(&["verify", "pilot.hl", "--lean", pkg.to_str().unwrap()], &pilot());
    assert_eq!(code, 0, "{err}");
    assert!(!pkg.join("Lower.lean").exists(), "a stale Lower.lean was left behind");
    assert!(!pkg.join("Derivation.lean").exists(), "a stale Derivation.lean was left behind");
    let (code, out, err) = run(&["verify", "pilot.hl", "--lean-check", pkg.to_str().unwrap()], &pilot());
    assert_eq!(code, 0, "the re-emitted package must be a fresh emission:\n{out}\n{err}");
    // A file that is not the emission's — a note, a hand-written module, a
    // generated module someone edited — is never removed; the gates name it.
    std::fs::write(pkg.join("README.md"), "mine\n").unwrap();
    std::fs::write(pkg.join("Extra.lean"), "-- mine\n").unwrap();
    let (code, _, err) = run(&["verify", "pilot.hl", "--lean", pkg.to_str().unwrap(), "--lean-derive"], &pilot());
    assert_eq!(code, 0, "{err}");
    std::fs::write(pkg.join("Derivation.lean"), "-- edited by hand\n").unwrap();
    let (code, _, err) = run(&["verify", "pilot.hl", "--lean", pkg.to_str().unwrap()], &pilot());
    assert_eq!(code, 0, "{err}");
    assert_eq!(std::fs::read_to_string(pkg.join("README.md")).unwrap(), "mine\n", "an unrelated file was removed");
    assert_eq!(std::fs::read_to_string(pkg.join("Extra.lean")).unwrap(), "-- mine\n", "a hand-written module was removed");
    assert!(!pkg.join("Lower.lean").exists(), "the previous emission's unedited module is removed");
    assert_eq!(std::fs::read_to_string(pkg.join("Derivation.lean")).unwrap(), "-- edited by hand\n", "a generated module edited by hand is not the emission's to remove");
    let (code, _, err) = run(&["verify", "pilot.hl", "--lean-check", pkg.to_str().unwrap()], &pilot());
    assert_eq!(code, 1, "{err}");
    for f in ["README.md", "Extra.lean", "Derivation.lean"] {
        assert!(err.contains(f), "the gate names {f}:\n{err}");
    }
    // A manifest that names a file the emitter does not own, with the
    // file's own digest, does not make it the emitter's to remove.
    let mut mj = manifest(&pkg);
    let extra_digest: String = openssl::sha::sha256(b"-- mine\n").iter().map(|b| format!("{:02x}", b)).collect();
    let outside = pkg.parent().unwrap().join("outside.txt");
    std::fs::write(&outside, "outside\n").unwrap();
    let outside_digest: String = openssl::sha::sha256(b"outside\n").iter().map(|b| format!("{:02x}", b)).collect();
    mj["files"]["Extra.lean"] = serde_json::Value::String(extra_digest);
    mj["files"]["../outside.txt"] = serde_json::Value::String(outside_digest);
    std::fs::write(pkg.join("MANIFEST.json"), serde_json::to_string_pretty(&mj).unwrap()).unwrap();
    let (code, _, err) = run(&["verify", "pilot.hl", "--lean", pkg.to_str().unwrap()], &pilot());
    assert_eq!(code, 0, "{err}");
    assert_eq!(std::fs::read_to_string(pkg.join("Extra.lean")).unwrap(), "-- mine\n", "a file the manifest names but the emitter does not own was removed");
    assert_eq!(std::fs::read_to_string(&outside).unwrap(), "outside\n", "a file outside the package was removed");
    for f in ["README.md", "Extra.lean", "Derivation.lean"] {
        std::fs::remove_file(pkg.join(f)).unwrap();
    }
    let (code, _, err) = run(&["verify", "pilot.hl", "--lean-check", pkg.to_str().unwrap()], &pilot());
    assert_eq!(code, 0, "{err}");
    // Over budget, the same.
    let (code, _, err) = run(&["verify", "pilot.hl", "--lean", pkg.to_str().unwrap(), "--lean-derive"], &pilot());
    assert_eq!(code, 0, "{err}");
    let (code, _, err) = run(&["verify", "pilot.hl", "--lean", pkg.to_str().unwrap(), "--lean-derive", "--lean-derive-budget", "1"], &pilot());
    assert_eq!(code, 0, "{err}");
    assert!(!pkg.join("Lower.lean").exists());
    let (code, _, err) = run(&["verify", "pilot.hl", "--lean-check", pkg.to_str().unwrap(), "--lean-derive", "--lean-derive-budget", "1"], &pilot());
    assert_eq!(code, 0, "{err}");
    if lake().is_some() {
        let (code, out, err) = run(&["verify", "pilot.hl", "--check-lean", pkg.to_str().unwrap()], &pilot());
        assert_eq!(code, 0, "{out}\n{err}");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// F.69 (LN5b): a supervision row joins the handler that declares it, so a
/// child's failure never dispatches to its sibling's handler (codex review
/// of #2385: the join to every handler of the parent stated four triples
/// for two children).
#[test]
fn a_child_s_failure_reaches_only_its_own_handler() {
    let dir = scratch("supervises");
    let src = program(
        &dir,
        "sup.hl",
        r#"
locus Alpha { params { n: Int = 0; } fn go() { self.n = self.n + 1; } }
locus Beta { params { n: Int = 0; } fn go() { self.n = self.n + 1; } }
locus Parent {
    params { a: Alpha = Alpha { }; b: Beta = Beta { }; }
    on_failure(child: Alpha, err: ClosureViolation) { restart(child); }
    on_failure(child: Beta, err: ClosureViolation) { restart(child); }
    fn poke() { self.a.go(); self.b.go(); }
}
group parents = { Parent };
group alphas = { Alpha };
main locus App {
    params { p: Parent = Parent { }; }
    claims { apart: forbid reaches(alphas, parents); }
    run() { self.p.poke(); }
}
fn main() { App { }; }
"#,
    );
    let pkg = dir.join("pkg");
    let (code, out, err) = run(&["verify", src.file_name().unwrap().to_str().unwrap(), "--lean", pkg.to_str().unwrap(), "--lean-derive"], &dir);
    assert!(out.contains("wrote the Lean package"), "{code}\n{out}\n{err}");
    let lower = std::fs::read_to_string(pkg.join("Lower.lean")).unwrap();
    let start = lower.find("def prog_supervises_0").expect("the supervision table");
    let table = &lower[start..start + lower[start..].find("]\n").unwrap()];
    let rows: Vec<&str> = table.lines().filter(|l| l.trim_start().starts_with('(')).collect();
    assert_eq!(rows.len(), 2, "one row per child, each to its own handler:\n{table}");
    for row in &rows {
        let alpha = row.contains("supervises L_locus_") && row.contains("(Alpha)");
        let beta = row.contains("(Beta)");
        assert!(alpha != beta, "{row}");
        if alpha {
            assert!(row.contains("on_failure(Alpha,"), "Alpha's failure reaches Alpha's handler: {row}");
        } else {
            assert!(row.contains("on_failure(Beta,"), "Beta's failure reaches Beta's handler: {row}");
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// F.69 (LN5b): a subscriber built in a `run()` body is a spawned instance
/// of the semantics; the package states the subscription and the hop, and
/// `HaleCore.Semantics` admits the delivery (its `demo` execution is this
/// program's shape). The package checks with the derivation.
#[test]
fn a_listener_built_in_run_is_a_spawned_subscriber() {
    let dir = scratch("spawned");
    let src = program(
        &dir,
        "spawned.hl",
        r#"
type Ping { n: Int = 0; }
topic Pings { payload: Ping; subject: "p"; }
locus Listener {
    params { heard: Int = 0; }
    bus { subscribe Pings as hear; }
    fn hear(p: Ping) { self.heard = self.heard + 1; }
}
group apps = { App };
group listeners = { Listener };
main locus App {
    params { n: Int = 0; }
    bus { publish Pings; }
    claims { heard: require subscribes(some listeners, topic Pings); }
    run() {
        let listener = Listener { };
        Pings <- Ping { };
        self.n = self.n + 1;
    }
}
fn main() { App { }; }
"#,
    );
    let pkg = dir.join("pkg");
    let (code, out, err) = run(&["verify", src.file_name().unwrap().to_str().unwrap(), "--lean", pkg.to_str().unwrap(), "--lean-derive"], &dir);
    assert!(out.contains("wrote the Lean package"), "{code}\n{out}\n{err}");
    let lower = std::fs::read_to_string(pkg.join("Lower.lean")).unwrap();
    let edges = &lower[lower.find("def edgesAll_0").expect("the edge table")..];
    assert!(edges.contains("App::run") && edges.contains("Listener::hear"), "the hop is stated: {edges}");
    let insts = &lower[lower.find("def prog_instances_0").expect("the instance table")..];
    assert!(!insts[..insts.find("]\n").unwrap()].contains("Listener"), "the listener is no arranged instance; the semantics spawns it:\n{insts}");
    if lake().is_some() {
        let (_, out, err) = run(&["verify", src.file_name().unwrap().to_str().unwrap(), "--check-lean", pkg.to_str().unwrap()], &dir);
        assert!(out.contains("and the derivation of its relations"), "{out}\n{err}");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// F.69 (LN5b): two arranged instances of one subscribing locus both hear
/// one publish. The package states both instances; `HaleCore.Semantics`
/// admits the two deliveries from one published message (its `demo2`
/// execution is this program's shape: a delivery leaves the message
/// published for the other recipient, codex review of #2385).
#[test]
fn one_publish_reaches_two_arranged_listeners() {
    let dir = scratch("broadcast");
    let src = program(
        &dir,
        "broadcast.hl",
        r#"
type Ping { n: Int = 0; }
topic Pings { payload: Ping; subject: "p"; }
locus Listener {
    params { heard: Int = 0; }
    bus { subscribe Pings as hear; }
    fn hear(p: Ping) { self.heard = self.heard + 1; }
}
group listeners = { Listener };
main locus App {
    params { n: Int = 0; a: Listener = Listener { }; b: Listener = Listener { }; }
    bus { publish Pings; }
    claims { two: count subscribers(topic Pings) == 1; }
    run() { Pings <- Ping { }; self.n = self.n + 1; }
}
fn main() { App { }; }
"#,
    );
    let pkg = dir.join("pkg");
    let (code, out, err) = run(&["verify", src.file_name().unwrap().to_str().unwrap(), "--lean", pkg.to_str().unwrap(), "--lean-derive"], &dir);
    assert!(out.contains("wrote the Lean package"), "{code}\n{out}\n{err}");
    let lower = std::fs::read_to_string(pkg.join("Lower.lean")).unwrap();
    let start = lower.find("def prog_instances_0").expect("the instance table");
    let table = &lower[start..start + lower[start..].find("]\n").unwrap()];
    let listeners = table.lines().filter(|l| l.trim_start().starts_with('(') && l.contains("(Listener)")).count();
    assert_eq!(listeners, 2, "both arranged listeners are instances the semantics delivers to:\n{table}");
    if lake().is_some() {
        let (_, out, err) = run(&["verify", src.file_name().unwrap().to_str().unwrap(), "--check-lean", pkg.to_str().unwrap()], &dir);
        assert!(out.contains("and the derivation of its relations"), "{out}\n{err}");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// `forbid reaches(…, effects(C))` is refused by Lean itself, not only by
/// the judgment, for a program that breaks it. The judgment emits no theorem
/// for such a program, so this states the claim over the program's own model
/// and edges (`full`) and has the kernel evaluate the checker on it, with the
/// honest closure. Lean read the `labels` rows, which hold author-declared
/// classes only, and tested no root, so it accepted both programs here: one
/// whose server path calls a function that prints, and one whose server path
/// prints itself.
#[test]
fn lean_refuses_an_effect_claim_the_program_breaks() {
    let Some(lake) = lake() else {
        eprintln!("lake is not installed: the Lean half of this test is skipped");
        return;
    };
    let source = |body: &str| {
        format!(
            "fn print_token() {{ println(\"token\"); }}\n\
             fn serve() {{ {body} }}\n\
             group server_path = {{ serve }};\n\
             claims {{ server_quiet: forbid reaches(server_path, effects(stdio)); }}\n\
             fn main() {{ serve(); print_token(); }}\n"
        )
    };
    // `(tag, serve's body, whether serve calls print_token, whether the claim holds)`
    for (tag, body, calls, holds) in [
        ("quiet", "let n = 1;", false, true),
        ("callee", "print_token();", true, false),
        ("itself", "println(\"served\");", false, false),
    ] {
        let dir = scratch(&format!("effects_{tag}"));
        let src = program(&dir, "server.hl", &source(body));
        let package = dir.join("server.lean");
        let (_, out, err) = run(&["verify", "--lean", package.to_str().unwrap(), "--lean-derive", src.to_str().unwrap()], &dir);
        assert_eq!(err.contains("claim `server_quiet` violated") || out.contains("claim `server_quiet` violated"), !holds, "{tag}:\n{out}\n{err}");

        let lower = std::fs::read_to_string(package.join("Lower.lean")).expect("Lower.lean");
        let model = std::fs::read_to_string(package.join("Model.lean")).expect("Model.lean");
        // an index by its display comment: `L_fn_3 (serve)`
        let index = |kind: &str, name: &str| -> usize {
            let text = format!("{model}{lower}");
            let end = text.find(&format!(" ({name})")).unwrap_or_else(|| panic!("{tag}: {name} in\n{text}"));
            let at = text[..end].rfind(&format!("L_{kind}_")).unwrap() + kind.len() + 3;
            text[at..end].parse().unwrap()
        };
        let atoms = manifest(&package)["atoms"].clone();
        let stdio = atoms.as_array().unwrap().iter().position(|a| a == "stdio").expect("the stdio atom");
        let closure = if calls { index("fn", "print_token").to_string() } else { String::new() };
        std::fs::write(
            package.join("Probe.lean"),
            format!(
                "import HaleCore\nimport Model\nimport Lower\nopen HaleCore\n\
                 example : check (.forbidReachesEffects {} [{stdio}] ⟨true, true⟩ [] none) full (.closure [{closure}]) = {holds} := by decide +kernel\n",
                index("group", "server_path"),
            ),
        )
        .unwrap();
        for args in [&["build"][..], &["env", "lean", "Probe.lean"][..]] {
            let done = Command::new(&lake).args(args).current_dir(&package).output().expect("lake runs");
            assert!(
                done.status.success(),
                "{tag}: lake {args:?}\n{}{}",
                String::from_utf8_lossy(&done.stdout),
                String::from_utf8_lossy(&done.stderr)
            );
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[path = "lean_verify/ingest.rs"]
mod ingest;
#[path = "lean_verify/translation.rs"]
mod translation;

#[path = "lean_verify/verification.rs"]
mod verification;

#[cfg(any(
    all(target_os = "linux", target_arch = "x86_64"),
    all(target_os = "macos", target_arch = "aarch64")
))]
#[path = "../src/verbs/check/lean/reservation.rs"]
mod reservation;

#[test]
#[cfg(any(
    all(target_os = "linux", target_arch = "x86_64"),
    all(target_os = "macos", target_arch = "aarch64")
))]
fn linked_reservation_uses_the_private_core_and_rejects_a_changed_return() {
    if lake().is_none() {
        return;
    }
    let dir = scratch("reservation");
    std::fs::copy(repo().join("tests/lean/verification/ordinary.hl"), dir.join("main.hl")).unwrap();
    let (code, out, err) = run(&["build", "main.hl", "--target-cpu", "portable", "-o", "app"], &dir);
    assert_eq!(code, 0, "{out} {err}");
    let image = dir.join("app");
    let pkg = dir.join("pkg");
    reservation::check(&image, &pkg).unwrap();
    let manifest: serde_json::Value =
        serde_json::from_slice(&std::fs::read(pkg.join("MANIFEST.json")).unwrap()).unwrap();
    assert_eq!(manifest["symbol"], "lotus_arena_alloc_nolock");
    assert_eq!(manifest["evidence"], "instruction-semantics");
    assert_eq!(manifest["whole_program"], false);
    let checks = repo().join("tests/lean/verification/machine.lean");
    let output = Command::new("lean")
        .current_dir(&pkg)
        .env("LEAN_PATH", &pkg)
        .arg("-DwarningAsError=true")
        .arg(checks)
        .output()
        .unwrap();
    assert!(output.status.success(), "{}\n{}",
        String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr));

    // Preserve the image format, symbol and all surrounding code. Returning at
    // entry cannot perform the one cursor store required on a hit.
    let mut bytes = std::fs::read(&image).unwrap();
    let offset = manifest["offset"].as_u64().unwrap() as usize;
    let ret: &[u8] = if cfg!(target_arch = "aarch64") {
        &[0xc0, 0x03, 0x5f, 0xd6]
    } else {
        &[0xc3]
    };
    assert_ne!(&bytes[offset..offset + ret.len()], ret);
    bytes[offset..offset + ret.len()].copy_from_slice(ret);
    let changed = dir.join("changed");
    std::fs::write(&changed, bytes).unwrap();
    let bad = dir.join("bad");
    let refusal = reservation::check(&changed, &bad).unwrap_err();
    assert_eq!(refusal.to_string(), "arena reservation proof refused");
    assert!(!bad.join("MANIFEST.json").exists());
}

#[test]
fn dense_group_members_preserve_the_last_chunk_and_exclusions() {
    use std::fmt::Write;
    let dir = scratch("dense_groups");
    let mut src = String::new();
    let mut names = Vec::new();
    for i in 0..1027 {
        let name = format!("leaf_{i:04}");
        writeln!(src, "fn {name}() {{}}").unwrap();
        names.push(name);
    }
    // Several large lists nested in just a few rows overflowed Model.lean.
    // Only the largest group and its difference include the last leaf.
    let mut claims = String::new();
    for i in 0..7 {
        let members = names[..names.len() - i].join(", ");
        writeln!(src, "group route{i} = {{ {members} }};").unwrap();
        writeln!(claims, "    safe{i}: forbid reaches(route{i}, target);").unwrap();
    }
    src.push_str("group tail = route0 except { route1 };\n");
    src.push_str("fn sink() {}\ngroup target = { sink };\n");
    writeln!(
        src,
        "claims {{\n{claims}    last: forbid reaches(tail, target);\n}}"
    )
    .unwrap();
    src.push_str("fn main() {}\n");
    let source = dir.join("main.hl");
    std::fs::write(&source, &src).unwrap();
    let (code, out, err) = run(
        &["verify", "main.hl", "--lean", "pkg", "--lean-derive"],
        &dir,
    );
    assert_eq!(code, 0, "{out}\n{err}");
    let model = std::fs::read_to_string(dir.join("pkg/Model.lean")).unwrap();
    assert!(model.contains("def groupFns_0_4 : List Fn := [\n  1024,\n  1025,\n  1026,\n]"));
    assert!(model.contains("def exceptFns_0_4 : List Fn := [\n  1024,\n  1025,\n]"));
    let mut args = vec!["verify", "main.hl", "--lean-derive", "--lean-check", "pkg"];
    if lake().is_some() {
        args.extend(["--check-lean", "pkg"]);
    }
    let (code, out, err) = run(&args, &dir);
    assert_eq!(code, 0, "{out}\n{err}");

    let changed = src.replace("fn leaf_1026() {}", "fn leaf_1026() { sink(); }");
    assert_ne!(changed, src);
    std::fs::write(source, changed).unwrap();
    let (code, out, err) = run(
        &["verify", "main.hl", "--lean-derive", "--lean", "changed"],
        &dir,
    );
    assert_eq!(code, 1, "{out}\n{err}");
    let report: serde_json::Value =
        serde_json::from_slice(&std::fs::read(dir.join("changed/MANIFEST.json")).unwrap()).unwrap();
    let open = report["not_emitted"].as_array().unwrap();
    assert_eq!(open.len(), 2, "{open:?}");
    assert_eq!(open[0]["name"], "safe0");
    assert_eq!(open[1]["name"], "last");
    assert_eq!(report["theorems"].as_array().unwrap().len(), 6);
    std::fs::remove_dir_all(dir).unwrap();
}

/// The slice has a one-edge tail. The full table also includes main's call.
/// Exercise both destinations, including an effect present outside the slice.
#[test]
fn large_slices_check_every_chunk_for_groups_and_effects() {
    let dir = scratch("slice_chunks");
    let mut leaves = String::new();
    let mut calls = String::new();
    for i in 0..257 {
        leaves.push_str(&format!("fn leaf_{i:03}() {{}}\n"));
        calls.push_str(&format!("    leaf_{i:03}();\n"));
    }
    // Keep the generated program in a single template. The corpus
    // extractor must never see the tail of scan as a standalone file.
    let src = format!(r#"effect write;
@effects(is: {{ write }})
fn commit() {{}}
{leaves}fn scan() {{
{calls}}}
group tasks = {{ scan }};
group sinks = {{ commit }};
main locus App {{
    claims {{
        no_commit: forbid reaches(tasks, sinks);
        no_writes: forbid reaches(tasks, effects(write));
    }}
}}
fn main() {{ App {{ }}; scan(); }}
"#);
    let source = dir.join("main.hl");
    std::fs::write(&source, &src).unwrap();
    let (code, out, err) = run(&["verify", "main.hl", "--lean", "pkg", "--lean-derive"], &dir);
    assert_eq!(code, 0, "{out}\n{err}");
    let pkg = dir.join("pkg");
    let lists = std::fs::read_to_string(pkg.join("Certs.lean")).unwrap();
    let certs = std::fs::read_to_string(pkg.join("Proofs.lean")).unwrap();
    let rows = manifest(&pkg);
    for n in [0, 1] {
        assert!(lists.contains(&format!(
            "def cert_{n} : Cert := .closure (closureFns_{n}_0 ++ closureFns_{n}_1)"
        )));
        let line = rows["theorems"][n]["line"].as_u64().unwrap() as usize;
        let theorem = certs.lines().nth(line - 1).unwrap();
        assert!(theorem.starts_with(&format!("theorem c_{n} :")));
        assert!(theorem.ends_with(&format!(
            "check_sound claim_{n} model_{n} cert_{n} Closure_{n}.ok"
        )));
        assert!(certs.contains(&format!("private theorem included_1 : edges_{n}_1.all")));
    }
    let proof = std::fs::read_to_string(pkg.join("Derivation.lean")).unwrap();
    assert_eq!(proof.matches("namespace HaleSlice").count(), 1);
    for n in [0, 1] {
        let (_, rest) = proof.split_once(&format!("namespace Slice_{n}\n")).unwrap();
        let (slice, _) = rest.split_once(&format!("end Slice_{n}")).unwrap();
        // Retain every edge, including the tail after three full blocks.
        assert_eq!(slice.matches("private theorem kept_0_block_").count(), 4);
        assert!(slice.contains("HaleSlice.split 64 kept_0_block_2 kept_0_block_3"));
        assert!(slice.contains("private theorem kept_1 : edgesAll_1.all"));
        assert!(proof.contains(&format!("Slice_{n}.ok c_{n}")));
        assert!(proof.contains(&format!("theorem c_{n}_runs ")));
    }

    let (code, out, err) = run(&["verify", "main.hl", "--lean", "tight", "--lean-derive",
        "--lean-runs-budget", "1"], &dir);
    assert_eq!(code, 0, "{out}\n{err}");
    let skipped = manifest(&dir.join("tight"));
    assert_eq!(skipped["derivation"]["runs_skipped"].as_array().unwrap().len(), 2);
    assert!(!std::fs::read_to_string(dir.join("tight/Derivation.lean")).unwrap().contains("HaleSlice"));

    if let Some(lake) = lake() {
        let (code, out, err) = run(&["verify", "main.hl", "--check-lean", "pkg"], &dir);
        assert_eq!(code, 0, "{out}\n{err}");
        // Keep the complete slice and remove only the last certificate chunk.
        // Ask the kernel directly, independently of the manifest digests.
        let truncated = "import Proofs\nopen HaleCore\n\
            example : check claim_0 model_0 (.closure closureFns_0_0) = false := by decide +kernel\n\
            example : check claim_1 model_1 (.closure closureFns_1_0) = false := by decide +kernel\n";
        std::fs::write(pkg.join("Truncated.lean"), truncated).unwrap();
        let result = Command::new(&lake)
            .current_dir(&pkg)
            .args(["env", "lean", "Truncated.lean"])
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "{}\n{}",
            String::from_utf8_lossy(&result.stdout),
            String::from_utf8_lossy(&result.stderr)
        );

        // Move the final destination out of the closure and into the roots.
        // This still satisfies the slice membership test. The edge from scan
        // requires the destination in the certificate itself.
        let (prefix, _) = certs
            .split_once("private theorem ok : check claim_0")
            .unwrap();
        let forged = prefix
            .replace(
                "roots := model_0.",
                "roots := edges_0_1.map (·.dst) ++ model_0.",
            )
            .replace(
                "closure S => S |",
                "closure S => S.filter (fun f => !(edges_0_1.map (·.dst)).contains f) |",
            );
        assert!(forged.contains("roots := edges_0_1.map") && forged.contains("S.filter"));
        std::fs::write(pkg.join("Forged.lean"), format!("{forged}end Closure_0\n")).unwrap();
        let result = Command::new(&lake)
            .current_dir(&pkg)
            .args(["env", "lean", "Forged.lean"])
            .output()
            .unwrap();
        let errors = String::from_utf8_lossy(&result.stdout);
        assert!(
            !result.status.success()
                && errors.contains("edges_0_1.all")
                && errors.contains("is false"),
            "{errors}"
        );

        // Drop the last slice chunk but retain the full edge inventory.
        // Check the emitted outgoing-edge obligations directly so that neither
        // a stale digest nor a later type error can account for the refusal.
        let (prefix, _) = proof.split_once("private theorem closed_0").unwrap();
        let short = prefix.replace("HaleSlice.kept model_0 ", "HaleSlice.kept { model_0 with edges := edges_0_0 } ");
        assert_ne!(short, prefix);
        std::fs::write(pkg.join("Missing.lean"), format!("{short}end Slice_0\n")).unwrap();
        let result = Command::new(lake).current_dir(&pkg)
            .args(["env", "lean", "Missing.lean"]).output().unwrap();
        let errors = String::from_utf8_lossy(&result.stdout);
        assert!(!result.status.success() && errors.contains("edgesAll_1.all") && errors.contains("is false"), "{errors}");
    }
    // The final leaf now reaches the sink and carries its effect.
    std::fs::write(source, src.replace("fn leaf_256() {}", "fn leaf_256() { commit(); }")).unwrap();
    let (code, out, err) = run(&["verify", "main.hl", "--lean", "changed", "--lean-derive"], &dir);
    assert_eq!(code, 1, "{out}\n{err}");
    assert!(manifest(&dir.join("changed"))["theorems"].as_array().unwrap().is_empty());
    std::fs::remove_dir_all(dir).unwrap();
}

// The last 65 calls belong to the selected caller. Each membership
// lookup can still visit all 1,026 edges, including the unrelated calls.
#[test]
fn short_slices_check_the_last_membership_in_a_large_table() {
    let dir = scratch("long_membership");
    let mut leaves = String::new();
    let mut inside = String::new();
    let mut outside = String::new();
    for i in 0..1024 {
        leaves.push_str(&format!("fn leaf_{i:04}() {{}}\n"));
        let calls = if i < 959 { &mut outside } else { &mut inside };
        calls.push_str(&format!("    leaf_{i:04}();\n"));
    }
    let src = format!(
        r#"effect write;
@effects(is: {{ write }})
fn commit() {{}}
{leaves}fn unrelated() {{
{outside}}}
fn visit() {{
{inside}}}
group tasks = {{ visit }};
group sinks = {{ commit }};
main locus App {{
    claims {{
        no_commit: forbid reaches(tasks, sinks);
        no_writes: forbid reaches(tasks, effects(write));
    }}
}}
fn main() {{ App {{ }}; unrelated(); visit(); }}
"#
    );
    let source = dir.join("main.hl");
    std::fs::write(&source, &src).unwrap();
    let (code, out, err) = run(
        &["verify", "main.hl", "--lean", "pkg", "--lean-derive"],
        &dir,
    );
    assert_eq!(code, 0, "{out}\n{err}");
    let pkg = dir.join("pkg");
    let proof = std::fs::read_to_string(pkg.join("Derivation.lean")).unwrap();
    let certs = std::fs::read_to_string(pkg.join("Proofs.lean")).unwrap();
    for n in [0, 1] {
        assert!(!certs.contains(&format!("namespace Closure_{n}\n")));
        assert!(proof.contains(&format!("Slice_{n}.ok c_{n}")));
        assert!(proof.contains(&format!("theorem c_{n}_runs ")));
    }
    assert_eq!(
        proof
            .matches("HaleSlice.split 63 sub_0_block_0 sub_0_block_1")
            .count(),
        2
    );
    assert_eq!(
        proof
            .matches("private theorem kept_4 : edgesAll_4.all")
            .count(),
        2
    );
    if let Some(lake) = lake() {
        let (code, out, err) = run(&["verify", "main.hl", "--check-lean", "pkg"], &dir);
        assert_eq!(code, 0, "{out}\n{err}");
        // Change only the table searched for the last two slice edges.
        // A checker that lost the tail would have no failing obligation.
        let (prefix, _) = proof.split_once("private theorem sub_0 :").unwrap();
        let forged = prefix.replace(
            "(edges_0_0.drop 63).all (HaleSlice.subset full)",
            "(edges_0_0.drop 63).all (HaleSlice.subset { full with edges := [] })",
        );
        assert_ne!(prefix, forged);
        std::fs::write(pkg.join("Last.lean"), format!("{forged}end Slice_0\n")).unwrap();
        let result = Command::new(lake)
            .current_dir(&pkg)
            .args(["env", "lean", "Last.lean"])
            .output()
            .unwrap();
        let errors = String::from_utf8_lossy(&result.stdout);
        assert!(
            !result.status.success()
                && errors.contains("List.drop 63 edges_0_0")
                && errors.contains("HaleSlice.subset")
                && errors.contains("is false"),
            "{errors}"
        );
    }
    let changed = src.replace("fn leaf_1023() {}", "fn leaf_1023() { commit(); }");
    std::fs::write(source, changed).unwrap();
    let (code, out, err) = run(
        &["verify", "main.hl", "--lean", "changed", "--lean-derive"],
        &dir,
    );
    assert_eq!(code, 1, "{out}\n{err}");
    let manifest = manifest(&dir.join("changed"));
    assert!(manifest["theorems"].as_array().unwrap().is_empty());
    let rejected = manifest["not_emitted"].as_array().unwrap();
    assert_eq!(rejected.len(), 2);
    assert!(rejected.iter().all(|r| r["verdict"] == "violated"));
    std::fs::remove_dir_all(dir).unwrap();
}
