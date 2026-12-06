//! SLH-DSA (FIPS 205) as part of the runtime, for a program that reaches
//! `std::crypto::slhdsa`.
//!
//! slhdsa-c (the pq-code-package project's portable C) is vendored
//! unmodified under `runtime/third_party/slhdsa` (Apache-2.0 OR ISC OR
//! MIT; the README there names the upstream commit and the files): its
//! FIPS 205 core (`slh_dsa.c`), the SHA2 instantiation that defines the
//! six SHA2 parameter sets (`slh_sha2.c`) and its own SHA-256 and SHA-512
//! (`sha2_256.c`, `sha2_512.c`). The SHAKE half, the pre-hash modes and the
//! test drivers are left out. It is portable C99 with no assembly and no
//! platform code; the only libc it reaches is `memcpy`/`memset`/`memmove`/
//! `memcmp`, and no allocation, so it builds wherever the runtime's cc step
//! does, the musl cross targets included. `runtime/lotus_slhdsa.c` is the
//! glue: bytes in, bytes out, and no entropy of its own (the Hale side
//! draws it).
//!
//! A sibling of `pqc_runtime`, not part of it, so a program that signs
//! with ML-DSA links none of SLH-DSA and one that signs with SLH-DSA none
//! of PQClean. As there, each `.c` is one translation unit, assembled by
//! replacing every quoted `#include` with the text of the vendored header
//! of that name, so no include directory is staged; every unit is compiled
//! once per flag set into the content-addressed object cache and linked
//! only into a program that reaches `lotus_slhdsa_*`.

use crate::codegen::{compile_cached_runtime_object_with, BuildOptions, CodegenError};
use std::path::PathBuf;

/// Every vendored file the units are assembled from, `(file, text)`.
const SLHDSA_FILES: &[(&str, &str)] = &[
    ("cbmc.h", include_str!("../runtime/third_party/slhdsa/cbmc.h")),
    ("plat_local.h", include_str!("../runtime/third_party/slhdsa/plat_local.h")),
    ("sha2_256.c", include_str!("../runtime/third_party/slhdsa/sha2_256.c")),
    ("sha2_512.c", include_str!("../runtime/third_party/slhdsa/sha2_512.c")),
    ("sha2_api.h", include_str!("../runtime/third_party/slhdsa/sha2_api.h")),
    ("slh_adrs.h", include_str!("../runtime/third_party/slhdsa/slh_adrs.h")),
    ("slh_dsa.c", include_str!("../runtime/third_party/slhdsa/slh_dsa.c")),
    ("slh_dsa.h", include_str!("../runtime/third_party/slhdsa/slh_dsa.h")),
    ("slh_param.h", include_str!("../runtime/third_party/slhdsa/slh_param.h")),
    ("slh_sha2.c", include_str!("../runtime/third_party/slhdsa/slh_sha2.c")),
    ("slh_sys.h", include_str!("../runtime/third_party/slhdsa/slh_sys.h")),
    ("slh_var.h", include_str!("../runtime/third_party/slhdsa/slh_var.h")),
];

/// The glue: the whole C surface `std::crypto::slhdsa` lowers to.
const GLUE: &str = include_str!("../runtime/lotus_slhdsa.c");

/// Whether this C symbol is SLH-DSA's, so the link needs the objects.
pub(crate) fn is_slhdsa_symbol(name: &str) -> bool {
    name.starts_with("lotus_slhdsa_")
}

fn header(name: &str) -> Option<&'static str> {
    SLHDSA_FILES.iter().find(|(f, _)| *f == name).map(|(_, text)| *text)
}

/// `source` with each quoted include replaced by its header's text, each
/// header once (its own guard would drop a second copy anyway).
fn inline_includes(source: &str, seen: &mut Vec<String>) -> String {
    let mut out = String::with_capacity(source.len());
    for line in source.split_inclusive('\n') {
        let quoted = line
            .trim()
            .strip_prefix("#include \"")
            .and_then(|rest| rest.strip_suffix('"'));
        match quoted.and_then(|name| header(name).map(|text| (name, text))) {
            Some((name, text)) => {
                if !seen.iter().any(|s| s == name) {
                    seen.push(name.to_string());
                    out.push_str(&inline_includes(text, seen));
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
    for (file, text) in SLHDSA_FILES {
        if let Some(stem) = file.strip_suffix(".c") {
            out.push((format!("slhdsa-{stem}"), inline_includes(text, &mut Vec::new())));
        }
    }
    out.push(("slhdsa-glue".to_string(), inline_includes(GLUE, &mut Vec::new())));
    out
}

/// The objects, compiled (or taken from the cache) with `cflags`.
pub(crate) fn slhdsa_objects(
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
    /// disk, and the glue sees the parameter sets it names.
    #[test]
    fn every_unit_is_self_contained() {
        let units = units();
        // the core, the SHA2 instantiation, SHA-256, SHA-512, the glue
        assert_eq!(units.len(), 5, "{:?}", units.iter().map(|u| &u.0).collect::<Vec<_>>());
        for (stem, source) in &units {
            for line in source.lines() {
                assert!(!line.trim_start().starts_with("#include \""), "{stem}: {line}");
            }
        }
        let glue = units.iter().find(|(s, _)| s == "slhdsa-glue").expect("the glue");
        assert!(glue.1.contains("extern const slh_param_t slh_dsa_sha2_128s;"));
        let sha2 = units.iter().find(|(s, _)| s == "slhdsa-slh_sha2").expect("slh_sha2.c");
        assert!(sha2.1.contains("const slh_param_t slh_dsa_sha2_256s"));
    }

    #[test]
    fn the_symbols_are_the_glue_s() {
        assert!(is_slhdsa_symbol("lotus_slhdsa_keygen"));
        assert!(is_slhdsa_symbol("lotus_slhdsa_verify"));
        assert!(!is_slhdsa_symbol("lotus_mldsa_sign"));
        assert!(!crate::pqc_runtime::is_pqc_symbol("lotus_slhdsa_sign"));
    }
}
