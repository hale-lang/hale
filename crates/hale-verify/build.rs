//! ML-DSA-65 for the release verifier: PQClean's `ml-dsa-65` `clean` units
//! and its Keccak, vendored for the runtime under
//! `hale-codegen/runtime/third_party/pqclean`, compiled with the glue
//! `src/mldsa65.c` into one static library. The same sources the runtime's
//! `std::crypto::mldsa` links, so a release signature is one a Hale program
//! verifies byte for byte.
//!
//! Every external symbol of theirs is renamed into `hale_verify_pqclean_*`
//! with a `-D` define (`PQCLEAN_MLDSA65_CLEAN_<fn>`, each Keccak function
//! `fips202.h` declares, and `PQCLEAN_randombytes`), so no other copy of
//! PQClean or of a Keccak linked beside it can meet these. The names are
//! read from the vendored text, so a re-vendored tree renames what it
//! declares. (The approach of the fleet signer's build, under its own
//! prefix.)

use std::collections::BTreeSet;
use std::fs;
use std::path::PathBuf;

fn main() {
    let manifest = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").expect("manifest dir"));
    let pq = manifest.join("../hale-codegen/runtime/third_party/pqclean");
    let set = pq.join("ml-dsa-65");
    let common = pq.join("common");
    let glue = manifest.join("src/mldsa65.c");
    println!("cargo:rerun-if-changed={}", set.display());
    println!("cargo:rerun-if-changed={}", common.display());
    println!("cargo:rerun-if-changed={}", glue.display());

    const PREFIX: &str = "PQCLEAN_MLDSA65_CLEAN_";
    let mut units: Vec<PathBuf> = Vec::new();
    let mut names: BTreeSet<String> = BTreeSet::new();
    let mut files: Vec<PathBuf> = fs::read_dir(&set)
        .expect("vendored ml-dsa-65")
        .flatten()
        .map(|e| e.path())
        .collect();
    files.sort();
    for f in &files {
        let ext = f.extension().and_then(|x| x.to_str()).unwrap_or("");
        if ext == "c" {
            units.push(f.clone());
        }
        if ext != "c" && ext != "h" {
            continue;
        }
        println!("cargo:rerun-if-changed={}", f.display());
        let text = fs::read_to_string(f).expect("vendored source");
        let mut rest = text.as_str();
        while let Some(at) = rest.find(PREFIX) {
            let tail = &rest[at + PREFIX.len()..];
            let end = tail
                .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
                .unwrap_or(tail.len());
            // a function or object, never a constant or a header guard
            // (those are upper case, and renaming a guard would skip it)
            if tail.starts_with(|c: char| c.is_ascii_lowercase()) {
                names.insert(format!("{PREFIX}{}", &tail[..end]));
            }
            rest = &tail[end..];
        }
    }
    let fips202_h = fs::read_to_string(common.join("fips202.h")).expect("vendored fips202.h");
    for line in fips202_h.lines() {
        if let Some(decl) = line.trim().strip_prefix("void ") {
            if let Some(name) = decl.split('(').next() {
                names.insert(name.trim().to_string());
            }
        }
    }
    names.insert("PQCLEAN_randombytes".to_string());

    let mut b = cc::Build::new();
    b.include(&set).include(&common).warnings(false);
    for n in &names {
        let short = n
            .strip_prefix(PREFIX)
            .or_else(|| n.strip_prefix("PQCLEAN_"))
            .unwrap_or(n);
        let new = if n.starts_with(PREFIX) {
            format!("hale_verify_pqclean_mldsa65_{short}")
        } else {
            format!("hale_verify_pqclean_{short}")
        };
        b.define(n, Some(new.as_str()));
    }
    b.files(&units).file(common.join("fips202.c")).file(&glue);
    b.compile("hale_verify_mldsa65");
}
