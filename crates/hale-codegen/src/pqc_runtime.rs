//! ML-KEM (FIPS 203) and ML-DSA (FIPS 204) as part of the runtime, for a
//! program that reaches `std::crypto::mlkem` or `std::crypto::mldsa`
//! (F.67).
//!
//! PQClean's `clean` implementations of `ml-kem-{512,768,1024}` and
//! `ml-dsa-{44,65,87}`, with its shared Keccak (`common/fips202`), are
//! vendored unmodified under `runtime/third_party/pqclean` (CC0; the
//! README there names the upstream commit and each file's licence). They
//! are portable C99 with no assembly and no platform code; the only libc
//! they reach is `malloc`/`free` (the incremental SHAKE state) and
//! `memcpy`/`memset`, so they build wherever the runtime's cc step does,
//! the musl cross targets included. `runtime/lotus_pqc.c` is the glue:
//! bytes in, bytes out, and no entropy of its own (the Hale side draws it).
//!
//! As with Monocypher (`monocypher_runtime`), each `.c` is one translation
//! unit, assembled by replacing every quoted `#include` with the text of
//! the header of that name — from the unit's own parameter set first,
//! then `common` — so no include directory is staged and no two sets'
//! `params.h` meet. Every unit is compiled once per flag set into the
//! content-addressed object cache and linked only into a program that
//! reaches `lotus_mlkem_*` or `lotus_mldsa_*`. Each set's non-static
//! symbols carry PQClean's per-set prefix, so the six sets link together.

use crate::codegen::{compile_cached_runtime_object_with, BuildOptions, CodegenError};
use std::path::PathBuf;

#[path = "pqc_sources.rs"]
mod sources;
use sources::PQCLEAN_FILES;

/// The glue: the whole C surface `std::crypto::mlkem` / `mldsa` lowers to.
const GLUE: &str = include_str!("../runtime/lotus_pqc.c");

/// Whether this C symbol is the post-quantum surface's, so the link needs
/// the objects.
pub(crate) fn is_pqc_symbol(name: &str) -> bool {
    name.starts_with("lotus_mlkem_") || name.starts_with("lotus_mldsa_")
}

fn header(set: &str, name: &str) -> Option<&'static str> {
    PQCLEAN_FILES
        .iter()
        .find(|(s, f, _)| *s == set && *f == name)
        .or_else(|| PQCLEAN_FILES.iter().find(|(s, f, _)| *s == "common" && *f == name))
        .map(|(_, _, text)| *text)
}

/// `source` with each quoted include replaced by its header's text, the
/// set's own before `common`'s, each header once (its own guard would
/// drop a second copy anyway).
fn inline_includes(set: &str, source: &str, seen: &mut Vec<String>) -> String {
    let mut out = String::with_capacity(source.len());
    for line in source.split_inclusive('\n') {
        let trimmed = line.trim();
        let quoted = trimmed
            .strip_prefix("#include \"")
            .and_then(|rest| rest.strip_suffix('"'));
        match quoted.and_then(|name| header(set, name).map(|text| (name, text))) {
            Some((name, text)) => {
                if !seen.iter().any(|s| s == name) {
                    seen.push(name.to_string());
                    out.push_str(&inline_includes(set, text, seen));
                    out.push('\n');
                }
            }
            None => out.push_str(line),
        }
    }
    out
}

/// The translation units, assembled: `(stem, source)`.
pub(crate) fn units() -> Vec<(String, String)> {
    let mut out = Vec::new();
    for (set, file, text) in PQCLEAN_FILES {
        if let Some(stem) = file.strip_suffix(".c") {
            let mut seen = Vec::new();
            out.push((format!("pqc-{set}-{stem}"), inline_includes(set, text, &mut seen)));
        }
    }
    let mut seen = Vec::new();
    out.push(("pqc-glue".to_string(), inline_includes("common", GLUE, &mut seen)));
    out
}

/// The objects, compiled (or taken from the cache) with `cflags`.
pub(crate) fn pqc_objects(
    options: &BuildOptions,
    cc: &[String],
    cc_version: &str,
    cflags: &[String],
) -> Result<Vec<PathBuf>, CodegenError> {
    units()
        .iter()
        .map(|(stem, source)| compile_cached_runtime_object_with(options, cc, cc_version, source, stem, cflags))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every quoted include is replaced, so no unit looks for a header on
    /// disk, and each parameter set's units carry their own set's prefix.
    #[test]
    fn every_unit_is_self_contained() {
        let units = units();
        // 9 ML-KEM files and 8 ML-DSA files a set, the Keccak, the glue
        assert_eq!(units.len(), 9 * 3 + 8 * 3 + 2, "{:?}", units.iter().map(|u| &u.0).collect::<Vec<_>>());
        for (stem, source) in &units {
            for line in source.lines() {
                assert!(!line.trim_start().starts_with("#include \""), "{stem}: {line}");
            }
        }
        let kem768 = units.iter().find(|(s, _)| s == "pqc-ml-kem-768-kem").expect("ml-kem-768's kem.c");
        assert!(kem768.1.contains("PQCLEAN_MLKEM768_CLEAN_crypto_kem_keypair_derand"));
        assert!(!kem768.1.contains("PQCLEAN_MLKEM512_CLEAN"), "no other set's header in it");
    }

    #[test]
    fn the_symbols_are_the_glue_s() {
        assert!(is_pqc_symbol("lotus_mlkem_keygen"));
        assert!(is_pqc_symbol("lotus_mldsa_verify"));
        assert!(!is_pqc_symbol("lotus_ed25519_sign"));
    }
}
