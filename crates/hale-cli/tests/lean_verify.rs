//! `hale verify --lean`, `--lean-check` and `--check-lean` on the pilot of
//! RFC #2332 (F.69): the generated Lean package is a fresh emission byte for
//! byte, its committed copy under `tests/lean/pilot/pilot.lean/` is current,
//! a hand edit is refused, the broken variant is refused at its claim's
//! line and gets no theorem, and — where `lake` is installed — Lean
//! checks every theorem and refuses a forged certificate as a soundness
//! bug named at the claim. Without `lake` the Lean half says so and is
//! skipped; the rest still holds.
//!
//! Its own binary (`Cargo.toml`): CI's `lean` job names it.

use std::path::{Path, PathBuf};
use std::process::Command;

fn hale() -> Command {
    Command::new(env!("CARGO_BIN_EXE_hale"))
}

fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..").canonicalize().expect("the repository root")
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
                out.push((rel, std::fs::read(&p).unwrap()));
            }
        }
    }
    out.sort();
    out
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
    assert_eq!(m["schema"], 1);
    assert_eq!(m["analysis_semantics_version"].as_u64().unwrap(), u64::from(hale_types::evidence::ANALYSIS_SEMANTICS_VERSION));
    // Every theorem names its claim's source line.
    for t in m["theorems"].as_array().unwrap() {
        assert_eq!(t["source"].as_str().unwrap(), "pilot.hl", "{t}");
        assert!(t["source_line"].as_u64().unwrap() > 0, "{t}");
    }
    // Byte-identical with the committed emission, and the gate agrees.
    let committed = pilot().join("pilot.lean");
    let fresh = files_of(&pkg);
    let kept = files_of(&committed);
    assert_eq!(
        fresh.iter().map(|(p, _)| p.as_str()).collect::<Vec<_>>(),
        kept.iter().map(|(p, _)| p.as_str()).collect::<Vec<_>>(),
        "the committed package's file set differs; regenerate it with `hale verify tests/lean/pilot/pilot.hl --lean tests/lean/pilot/pilot.lean`"
    );
    for ((p, a), (_, b)) in fresh.iter().zip(kept.iter()) {
        assert!(a == b, "{p} differs from the committed emission; regenerate tests/lean/pilot/pilot.lean");
    }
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
fn lean_checks_a_five_hundred_key_certificate() {
    let Some(_) = lake() else {
        eprintln!("skipped: `lake` is not installed");
        return;
    };
    // `decide +kernel`: the kernel evaluates the checker; an elaborator
    // `decide` of this size reached its recursion limit, which is not a
    // verdict and must never be reported as one.
    let dir = scratch("wide");
    let pkg = dir.join("pkg");
    let (code, out, err) = run(&["verify", "wide.hl", "--lean", pkg.to_str().unwrap()], &pilot());
    assert_eq!(code, 0, "{out}\n{err}");
    assert!(out.contains("1 theorem(s)"), "{out}");
    let started = std::time::Instant::now();
    let (code, out, err) = run(&["verify", "wide.hl", "--check-lean", pkg.to_str().unwrap()], &pilot());
    assert_eq!(code, 0, "Lean did not check the 512-key certificate:\n{out}\n{err}");
    assert!(out.contains("Lean checked 1 theorem(s)"), "{out}");
    eprintln!("lake build of the 512-key package took {:.1} s", started.elapsed().as_secs_f64());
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
