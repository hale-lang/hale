//! Phase 2i — stale-CLI hash check.
//!
//! Hashes the identity-covered sources this CLI binary is built from
//! (`hale_graph::identity::identity_files`), emits the hash, the file
//! count and the workspace path as `cargo:rustc-env` variables. At
//! runtime, `stale.rs` holds the on-disk tree against them and warns
//! when they disagree (the user edited a compiler, runtime or stdlib
//! source after building the CLI binary, so what it emits is stale
//! relative to what the workspace now shows).
//!
//! Resolves `apps/log-router/FRICTION.md` 2026-05-10
//! stale-cli-silent-drops-subscribers: agent ran
//! `cargo test -p hale-codegen` (which rebuilds codegen but
//! leaves the existing `target/debug/hale` binary linked against
//! the previous codegen.rlib), then invoked
//! `target/debug/hale build`, which emitted binaries against
//! the older lowering and silently dropped user-defined bus
//! subscribers. With the hash check in place, the same sequence
//! now prints a one-line warning pointing the agent at
//! `cargo build -p hale-cli`.

use std::env;
use std::fs;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

/// `hale mcp` docs-search: embed spec/*.md into the binary (864 KB
/// in a 66 MB binary) so an installed hale grounds language rules
/// with no sibling checkout. Generates OUT_DIR/spec_embed.rs with
/// a (name, contents) table.
fn embed_spec() {
    let manifest = PathBuf::from(
        std::env::var("CARGO_MANIFEST_DIR").expect("manifest dir"),
    );
    let spec_dir = manifest.join("../../spec");
    println!("cargo:rerun-if-changed={}", spec_dir.display());
    let mut entries: Vec<PathBuf> = fs::read_dir(&spec_dir)
        .map(|rd| {
            rd.flatten()
                .map(|e| e.path())
                .filter(|p| p.extension().is_some_and(|x| x == "md"))
                .collect()
        })
        .unwrap_or_default();
    entries.sort();
    let mut out = String::from(
        "pub static SPEC_FILES: &[(&str, &str)] = &[\n",
    );
    for p in &entries {
        println!("cargo:rerun-if-changed={}", p.display());
        let name = p.file_name().unwrap().to_string_lossy();
        writeln!(
            out,
            "    ({:?}, include_str!({:?})),",
            name,
            p.canonicalize().unwrap().display().to_string()
        )
        .unwrap();
    }
    out.push_str("];\n");
    let dest = PathBuf::from(std::env::var("OUT_DIR").unwrap())
        .join("spec_embed.rs");
    fs::write(dest, out).unwrap();
}

/// The chapters and sections bound to `system:dna` rather than
/// `language:hale`: paths below the repository root, a directory prefix
/// or a file.
const LIBRARY_DNA: &[&str] = &["docs/src/dna/", "docs/src/parts/organism.md", "docs/src/parts/habitat.md", "spec/dna.md", "spec/model.md"];

fn walk_md(dir: &std::path::Path, out: &mut Vec<PathBuf>) {
    let Ok(rd) = fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let p = e.path();
        if p.is_dir() {
            println!("cargo:rerun-if-changed={}", p.display());
            walk_md(&p, out);
        } else if p.extension().is_some_and(|x| x == "md") {
            out.push(p);
        }
    }
}

/// A heading's slug: lowercase, every run of non-alphanumerics one `-`.
fn slug(heading: &str) -> String {
    let mut s = String::new();
    for c in heading.chars() {
        if c.is_ascii_alphanumeric() {
            s.push(c.to_ascii_lowercase());
        } else if !s.is_empty() && !s.ends_with('-') {
            s.push('-');
        }
    }
    s.trim_end_matches('-').to_string()
}

/// The toolchain's library (`hale habitat graft` seeds it): every chapter of the
/// book and every `## ` section of the spec, one idea each, generated from
/// the tree so a new chapter joins by existing. Generates
/// OUT_DIR/library_embed.rs with a `LIBRARY` table of
/// `(name, title, target, text, content digest)`; the book's chapters are
/// `include_str!`, the spec's sections are split here, outside code fences.
fn embed_library() {
    let manifest = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").expect("manifest dir"));
    let root = manifest.join("../../").canonicalize().expect("repository root");
    let docs = root.join("docs/src");
    let spec = root.join("spec");
    println!("cargo:rerun-if-changed={}", docs.display());
    println!("cargo:rerun-if-changed={}", spec.display());
    let target_of = |rel: &str| {
        if LIBRARY_DNA.iter().any(|d| if d.ends_with('/') { rel.starts_with(d) } else { rel == *d }) {
            "system:dna"
        } else {
            "language:hale"
        }
    };
    let mut out = String::from("pub static LIBRARY: &[(&str, &str, &str, &str, &str)] = &[\n");
    let mut chapters = Vec::new();
    walk_md(&docs, &mut chapters);
    chapters.sort();
    for p in &chapters {
        let rel = p.strip_prefix(&root).unwrap().to_string_lossy().replace('\\', "/");
        if rel == "docs/src/SUMMARY.md" {
            continue;
        }
        println!("cargo:rerun-if-changed={}", p.display());
        let text = fs::read_to_string(p).unwrap();
        let title = text.lines().find_map(|l| l.strip_prefix("# ")).unwrap_or("").trim().to_string();
        let name = format!("library/{}", rel.strip_prefix("docs/src/").unwrap().strip_suffix(".md").unwrap());
        let digest: String = sha256(text.as_bytes()).iter().map(|b| format!("{b:02x}")).collect();
        writeln!(
            out,
            "    ({name:?}, {title:?}, {:?}, include_str!({:?}), {:?}),",
            target_of(&rel),
            p.display().to_string(),
            format!("sha256:{digest}")
        )
        .unwrap();
    }
    let mut files: Vec<PathBuf> = fs::read_dir(&spec)
        .map(|rd| rd.flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x == "md")).collect())
        .unwrap_or_default();
    files.sort();
    for p in &files {
        println!("cargo:rerun-if-changed={}", p.display());
        let rel = p.strip_prefix(&root).unwrap().to_string_lossy().replace('\\', "/");
        let stem = p.file_stem().unwrap().to_string_lossy().to_string();
        let text = fs::read_to_string(p).unwrap();
        let mut sections: Vec<(String, String)> = Vec::new(); // (heading, text)
        let mut fenced = false;
        for line in text.split_inclusive('\n') {
            if line.trim_start().starts_with("```") || line.trim_start().starts_with("~~~") {
                fenced = !fenced;
            }
            if !fenced && line.starts_with("## ") {
                sections.push((line[3..].trim().to_string(), String::new()));
            }
            if let Some((_, body)) = sections.last_mut() {
                body.push_str(line);
            }
        }
        let mut seen: Vec<String> = Vec::new();
        for (heading, body) in sections {
            let base = slug(&heading);
            let mut s = base.clone();
            let mut n = 1;
            while seen.contains(&s) {
                n += 1;
                s = format!("{base}-{n}");
            }
            seen.push(s.clone());
            let digest: String = sha256(body.as_bytes()).iter().map(|b| format!("{b:02x}")).collect();
            writeln!(
                out,
                "    ({:?}, {heading:?}, {:?}, {body:?}, {:?}),",
                format!("library/spec/{stem}#{s}"),
                target_of(&rel),
                format!("sha256:{digest}")
            )
            .unwrap();
        }
    }
    out.push_str("];\n");
    fs::write(PathBuf::from(std::env::var("OUT_DIR").unwrap()).join("library_embed.rs"), out).unwrap();
}

/// Minimal SHA-256 (no deps; build-script only). FIPS 180-4.
fn sha256(data: &[u8]) -> [u8; 32] {
    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b,
        0x59f111f1, 0x923f82a4, 0xab1c5ed5, 0xd807aa98, 0x12835b01,
        0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7,
        0xc19bf174, 0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc,
        0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da, 0x983e5152,
        0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147,
        0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc,
        0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
        0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819,
        0xd6990624, 0xf40e3585, 0x106aa070, 0x19a4c116, 0x1e376c08,
        0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f,
        0x682e6ff3, 0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208,
        0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
    ];
    let mut h: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f,
        0x9b05688c, 0x1f83d9ab, 0x5be0cd19,
    ];
    let mut msg = data.to_vec();
    let bitlen = (data.len() as u64).wrapping_mul(8);
    msg.push(0x80);
    while msg.len() % 64 != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bitlen.to_be_bytes());
    for chunk in msg.chunks(64) {
        let mut w = [0u32; 64];
        for (i, word) in w.iter_mut().take(16).enumerate() {
            *word = u32::from_be_bytes(
                chunk[i * 4..i * 4 + 4].try_into().unwrap(),
            );
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7)
                ^ w[i - 15].rotate_right(18)
                ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17)
                ^ w[i - 2].rotate_right(19)
                ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }
        let (mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh) =
            (h[0], h[1], h[2], h[3], h[4], h[5], h[6], h[7]);
        for i in 0..64 {
            let s1 = e.rotate_right(6)
                ^ e.rotate_right(11)
                ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let t1 = hh
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(K[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2)
                ^ a.rotate_right(13)
                ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let t2 = s0.wrapping_add(maj);
            hh = g;
            g = f;
            f = e;
            e = d.wrapping_add(t1);
            d = c;
            c = b;
            b = a;
            a = t1.wrapping_add(t2);
        }
        h[0] = h[0].wrapping_add(a);
        h[1] = h[1].wrapping_add(b);
        h[2] = h[2].wrapping_add(c);
        h[3] = h[3].wrapping_add(d);
        h[4] = h[4].wrapping_add(e);
        h[5] = h[5].wrapping_add(f);
        h[6] = h[6].wrapping_add(g);
        h[7] = h[7].wrapping_add(hh);
    }
    let mut out = [0u8; 32];
    for (i, word) in h.iter().enumerate() {
        out[i * 4..i * 4 + 4].copy_from_slice(&word.to_be_bytes());
    }
    out
}


/// GH #296 review round 3: the RECORD/REPLAY toolchain identity —
/// a length-framed SHA-256 over every compiler-side source that
/// shapes what a build emits or how a recording is produced,
/// parsed, and served, plus the rustc version and the git commit
/// when available. The files it frames are
/// `hale_graph::identity::identity_files`, the selection the DNA
/// toolchain cache key folds too (F.40 phase 0, step 0.4): the
/// identity-covered crates — the parser, the type checker, the model
/// schema, the graph core, codegen with EVERY runtime TU incl.
/// lotus_obs.c, the stdlib's tables AND its `.hl` seeds (which
/// `hale-stdlib/src` embeds by `include_str!`, so hashing that
/// crate's Rust alone missed them), and this CLI — then the lock
/// file and the ts-shim manifest. A semantic producer moving between
/// these crates cannot make a later edit invisible to replay
/// identity. The stale-binary hash (`stale_src_hash`) folds the same
/// selection.
fn toolchain_digest(workspace_root: &PathBuf) {
    let mut buf: Vec<u8> = Vec::new();
    let frame = |b: &[u8], buf: &mut Vec<u8>| {
        buf.extend_from_slice(&(b.len() as u64).to_le_bytes());
        buf.extend_from_slice(b);
    };
    let rustc = std::process::Command::new(
        env::var("RUSTC").unwrap_or_else(|_| "rustc".into()),
    )
    .arg("--version")
    .output()
    .map(|o| o.stdout)
    .unwrap_or_default();
    frame(&rustc, &mut buf);
    let commit = std::process::Command::new("git")
        .args(["rev-parse", "HEAD"])
        .current_dir(workspace_root)
        .output()
        .map(|o| o.stdout)
        .unwrap_or_default();
    frame(&commit, &mut buf);
    let files: Vec<PathBuf> = hale_graph::identity::identity_files(workspace_root);
    for f in &files {
        println!("cargo:rerun-if-changed={}", f.display());
        let rel = f
            .strip_prefix(workspace_root)
            .unwrap_or(f)
            .to_string_lossy()
            .into_owned();
        frame(rel.as_bytes(), &mut buf);
        frame(&fs::read(f).unwrap_or_default(), &mut buf);
    }
    let d = sha256(&buf);
    let hex: String = d.iter().map(|b| format!("{:02x}", b)).collect();
    println!("cargo:rustc-env=HALE_TOOLCHAIN_SHA256={}", hex);
}

/// The stale-binary hash (F.40 phase 4, I4): the shared selection
/// folded with the shared fold, and how many files it holds, for
/// `stale.rs` to hold the tree on disk against by the same walk and
/// the same fold. Each covered directory re-runs this script, so a
/// file added or removed re-bakes it; the files themselves are
/// declared by `toolchain_digest`.
fn stale_src_hash(workspace_root: &PathBuf) {
    for d in hale_graph::identity::covered_dirs(workspace_root, &[]) {
        println!("cargo:rerun-if-changed={}", d.display());
    }
    let files = hale_graph::identity::identity_files(workspace_root);
    let hash = hale_graph::identity::fold_files(workspace_root, &files);
    println!("cargo:rustc-env=HALE_STALE_SRC_HASH={hash:016x}");
    println!("cargo:rustc-env=HALE_STALE_SRC_COUNT={}", files.len());
    println!("cargo:rustc-env=HALE_STALE_ROOT={}", workspace_root.display());
}

/// The release public key the toolchain checks a downloaded release
/// against (`dna/release.rs`): `release/pubkey` (SPKI PEM) when the
/// repository holds one, built in whole; `None` before the key exists.
/// Generates OUT_DIR/release_pubkey.rs. The directory is watched, not the
/// file, so its absence does not rerun this script on every build.
fn release_pubkey(root: &Path) {
    let dir = root.join("release");
    let key = dir.join("pubkey");
    println!("cargo:rerun-if-changed={}", dir.display());
    let body = if key.is_file() {
        format!("Some(include_bytes!({:?}))", key.canonicalize().unwrap().display().to_string())
    } else {
        "None".to_string()
    };
    let out = format!("/// `release/pubkey` at build time, or `None`.\npub(crate) const RELEASE_PUBKEY: Option<&[u8]> = {body};\n");
    fs::write(PathBuf::from(env::var("OUT_DIR").unwrap()).join("release_pubkey.rs"), out).unwrap();
}

/// Fleet signatures' ML-DSA-65 (`src/sign.rs`): PQClean's `ml-dsa-65`
/// `clean` units and its Keccak, vendored for the runtime under
/// `hale-codegen/runtime/third_party/pqclean`, compiled with the glue
/// `src/fleet_mldsa65.c` into one static library. The same sources the
/// runtime's `std::crypto::mldsa` links, so a signature the CLI writes is
/// one a Hale program verifies.
///
/// Every external symbol of theirs is renamed into `hale_fleet_pqclean_*`
/// with a `-D` define (`PQCLEAN_MLDSA65_CLEAN_<fn>`, each Keccak function
/// `fips202.h` declares, and `PQCLEAN_randombytes`), so no copy of PQClean
/// or of a Keccak anything else links can meet these. The names are read
/// from the vendored text, so a re-vendored tree renames what it declares.
fn fleet_mldsa65() {
    let manifest = PathBuf::from(env::var("CARGO_MANIFEST_DIR").expect("manifest dir"));
    let pq = manifest.join("../hale-codegen/runtime/third_party/pqclean");
    let set = pq.join("ml-dsa-65");
    let common = pq.join("common");
    let glue = manifest.join("src/fleet_mldsa65.c");
    println!("cargo:rerun-if-changed={}", set.display());
    println!("cargo:rerun-if-changed={}", common.display());
    println!("cargo:rerun-if-changed={}", glue.display());

    let mut units: Vec<PathBuf> = Vec::new();
    let mut names: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
    let mut files: Vec<PathBuf> = fs::read_dir(&set)
        .expect("vendored ml-dsa-65")
        .flatten()
        .map(|e| e.path())
        .collect();
    files.sort();
    const PREFIX: &str = "PQCLEAN_MLDSA65_CLEAN_";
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
        let short = n.strip_prefix(PREFIX).or_else(|| n.strip_prefix("PQCLEAN_")).unwrap_or(n);
        let new = if n.starts_with(PREFIX) {
            format!("hale_fleet_pqclean_mldsa65_{short}")
        } else {
            format!("hale_fleet_pqclean_{short}")
        };
        b.define(n, Some(new.as_str()));
    }
    b.files(&units).file(common.join("fips202.c")).file(&glue);
    b.compile("hale_fleet_mldsa65");
}

fn main() {
    embed_spec();
    fleet_mldsa65();
    embed_library();
    let manifest_dir = env::var("CARGO_MANIFEST_DIR")
        .expect("CARGO_MANIFEST_DIR set by cargo");
    // crates/hale-cli/ -> crates/ -> <repo-root>/
    let workspace_root = PathBuf::from(&manifest_dir)
        .parent()
        .and_then(|p| p.parent())
        .map(|p| p.to_path_buf());
    let Some(root) = workspace_root.as_ref() else {
        // Manifest dir is not under the workspace shape we
        // expect; emit empty env vars so the runtime check
        // skips itself.
        println!("cargo:rustc-env=HALE_STALE_SRC_HASH=");
        println!("cargo:rustc-env=HALE_STALE_SRC_COUNT=0");
        println!("cargo:rustc-env=HALE_STALE_ROOT=");
        println!("cargo:rustc-env=HALE_TOOLCHAIN_SHA256=");
        println!("cargo:rustc-env=HALE_HABITAT_PIN=");
        release_pubkey(Path::new(&manifest_dir));
        return;
    };
    toolchain_digest(root);
    stale_src_hash(root);
    release_pubkey(root);
    println!("cargo:rerun-if-changed={}", root.join("Dockerfile").display());
    println!("cargo:rerun-if-changed={}", root.join("hale.pin").display());
    // the pin is HEAD's commit: rerun when HEAD moves, or the habitat image
    // a rebuilt toolchain asks for is the commit it was first built at (a
    // checkout that changed no watched source kept the old pin)
    for watched in git_head_files(root) {
        println!("cargo:rerun-if-changed={}", watched.display());
    }
    let pin = std::process::Command::new("git")
        .args(["rev-parse", "HEAD"])
        .current_dir(root)
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .filter(|s| s.len() == 40 && s.chars().all(|c| c.is_ascii_hexdigit()))
        .or_else(|| {
            fs::read_to_string(root.join("hale.pin"))
                .ok()
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
        })
        .unwrap_or_default();
    println!("cargo:rustc-env=HALE_HABITAT_PIN={pin}");

    // macOS: LLVM 18+ links against zstd, but the homebrew
    // `llvm@18` formula ships its libs in
    // `/opt/homebrew/Cellar/llvm@18/.../lib` while libzstd lives
    // in `/opt/homebrew/lib` (Apple Silicon) or `/usr/local/lib`
    // (Intel). The default linker search path includes neither,
    // so users hit `ld: library 'zstd' not found` on first build.
    // We inject the standard homebrew library dirs into the link
    // search path; cargo accepts paths that don't exist on the
    // host without warning, so this is a no-op on Linux.
    if env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos") {
        for path in [
            "/opt/homebrew/lib",
            "/opt/homebrew/opt/zstd/lib",
            "/opt/homebrew/opt/llvm@18/lib",
            "/usr/local/lib",
            "/usr/local/opt/zstd/lib",
            "/usr/local/opt/llvm@18/lib",
        ] {
            if std::path::Path::new(path).is_dir() {
                println!("cargo:rustc-link-search=native={}", path);
            }
        }
    }
}

/// The files whose change moves `git rev-parse HEAD` in `root`: HEAD itself
/// (detached, it holds the commit), and, when it names a branch, that
/// branch's ref and `packed-refs`. Paths come from `git rev-parse
/// --git-path`, so a worktree's own HEAD is the one watched. None outside a
/// git checkout (a source tarball pins through `hale.pin`).
fn git_head_files(root: &Path) -> Vec<PathBuf> {
    let git = |args: &[&str]| -> Option<String> {
        std::process::Command::new("git")
            .args(args)
            .current_dir(root)
            .output()
            .ok()
            .filter(|o| o.status.success())
            .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
            .filter(|s| !s.is_empty())
    };
    let path = |p: &str| -> Option<PathBuf> { git(&["rev-parse", "--git-path", p]).map(|g| root.join(g)) };
    let mut out = Vec::new();
    if let Some(head) = path("HEAD") {
        if let Ok(text) = fs::read_to_string(&head) {
            if let Some(r) = text.trim().strip_prefix("ref: ") {
                out.extend(path(r));
                out.extend(path("packed-refs"));
            }
        }
        out.push(head);
    }
    out
}
