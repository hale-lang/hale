//! The OpenSSL a build links, and what `hale build` says about a program
//! that uses `std::io::tls` when it is older than 3.5 (spec/stdlib.md §
//! std::io::tls).
//!
//! `std::io::tls`'s default key exchange groups put the hybrid
//! post-quantum `X25519MLKEM768` first. OpenSSL has ML-KEM from 3.5 on;
//! linked against an older one, the default drops it and offers X25519
//! and P-256, which the runtime does silently (`lotus_tls.c`). The build
//! is where the author hears of it: a program whose own source names
//! `std::io::tls` is warned once, naming the version, and one whose
//! `std::io::tls::Options` literal asks for an ML-KEM group by name (a
//! string literal `groups`, the name without the `?` that makes it
//! optional) is refused, since every connect it makes with those options
//! would be.
//!
//! **Which OpenSSL.** What the binary will actually link, not the headers
//! the runtime compiles against: for a native build a probe compiled and
//! linked exactly as the program is (`clang`, `-lssl -lcrypto`, the macOS
//! prefix's static archives when the build uses them) and run, printing
//! `OpenSSL_version_num()` and `OpenSSL_version()`. The answer is cached
//! in the build's cache directory under the identity of the `libcrypto`
//! the link resolves (its path, size and modification time, as `clang
//! -print-file-name` finds it), so an OpenSSL upgrade asks again; and in
//! the process, so a test run asks once. A cross build cannot run the
//! target's library, so it reads the version its sysroot's
//! `include/openssl/opensslv.h` declares (`scripts/target-sysroot.sh`
//! builds the headers and the archives together). A wasm32 build has no
//! TLS. When the version cannot be found the build says nothing rather
//! than guess.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Mutex, OnceLock};

use crate::codegen::{BuildOptions, CodegenError, CompileTarget};

/// The OpenSSL a build links.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LinkedOpenSsl {
    /// `OPENSSL_VERSION_NUMBER`'s encoding: `0xMNN00PP0` for 3.x
    /// (3.0.13 is `0x300000d0`), `0xMNNFFPPS` before.
    pub number: u64,
    /// How it names itself (`OpenSSL 3.0.13 30 Jan 2024`).
    pub text: String,
}

impl LinkedOpenSsl {
    /// Whether it has the ML-KEM groups (OpenSSL 3.5 and later).
    pub fn has_mlkem(&self) -> bool {
        self.number >= 0x3050_0000
    }
}

/// The OpenSSL `options` builds link, when it can be found.
pub fn linked_openssl(options: &BuildOptions) -> Option<LinkedOpenSsl> {
    match options.target {
        CompileTarget::Wasm32 => None,
        CompileTarget::Foreign(spec) => {
            let root = crate::codegen::target_sysroot(&spec, options).ok()?;
            let text = std::fs::read_to_string(root.join("include/openssl/opensslv.h")).ok()?;
            header_version(&text)
        }
        CompileTarget::Native => native(options),
    }
}

/// The version an `opensslv.h` declares: 3.x's `OPENSSL_VERSION_MAJOR` /
/// `_MINOR` / `_PATCH`, or an older one's `OPENSSL_VERSION_NUMBER`.
pub fn header_version(text: &str) -> Option<LinkedOpenSsl> {
    let define = |name: &str| -> Option<&str> {
        text.lines().find_map(|l| {
            let l = l.trim_start().strip_prefix('#')?.trim_start().strip_prefix("define")?;
            let mut it = l.split_whitespace();
            (it.next()? == name).then(|| it.next()).flatten()
        })
    };
    let int = |name: &str| define(name).and_then(|v| v.trim_end_matches(['L', 'U', 'l', 'u']).parse::<u64>().ok());
    if let (Some(major), Some(minor), Some(patch)) =
        (int("OPENSSL_VERSION_MAJOR"), int("OPENSSL_VERSION_MINOR"), int("OPENSSL_VERSION_PATCH"))
    {
        return Some(LinkedOpenSsl {
            number: (major << 28) | (minor << 20) | (patch << 4),
            text: format!("OpenSSL {major}.{minor}.{patch} (the target sysroot's headers)"),
        });
    }
    let hex = define("OPENSSL_VERSION_NUMBER")?.trim_end_matches(['L', 'l']);
    let number = u64::from_str_radix(hex.strip_prefix("0x").or_else(|| hex.strip_prefix("0X"))?, 16).ok()?;
    let (major, minor, fix) = (number >> 28, (number >> 20) & 0xff, (number >> 12) & 0xff);
    Some(LinkedOpenSsl { number, text: format!("OpenSSL {major}.{minor}.{fix} (the target sysroot's headers)") })
}

/// The probe: what the program's own link resolves `libcrypto` to answers
/// for itself when run.
const PROBE_C: &str = "#include <stdio.h>\n\
unsigned long OpenSSL_version_num(void);\n\
const char *OpenSSL_version(int t);\n\
int main(void) { printf(\"%lx\\n%s\\n\", OpenSSL_version_num(), OpenSSL_version(0)); return 0; }\n";

/// The link arguments for OpenSSL, as the program's link spells them.
fn link_args(options: &BuildOptions) -> Vec<String> {
    if crate::codegen::CompileTarget::Native.spec().is_macos() {
        if let Some(prefix) = crate::codegen::macos_openssl_prefix(options) {
            let (ssl, crypto) = (prefix.join("lib/libssl.a"), prefix.join("lib/libcrypto.a"));
            if ssl.exists() && crypto.exists() {
                return vec![ssl.display().to_string(), crypto.display().to_string()];
            }
            return vec![format!("-L{}/lib", prefix.display()), "-lssl".into(), "-lcrypto".into()];
        }
    }
    vec!["-lssl".into(), "-lcrypto".into()]
}

/// Who `libcrypto` is, as the link finds it: the file and its size and
/// modification time. `None` when it cannot be named (the answer is then
/// asked fresh, never cached on disk).
fn library_identity(options: &BuildOptions, args: &[String]) -> Option<String> {
    let file = match args.iter().find(|a| a.ends_with("libcrypto.a")) {
        Some(a) => PathBuf::from(a),
        None => {
            let name = if crate::codegen::CompileTarget::Native.spec().is_macos() { "libcrypto.dylib" } else { "libcrypto.so" };
            let mut c = Command::new("clang");
            if let Some(sdk) = &options.macos_sdkroot {
                c.env("SDKROOT", sdk);
            }
            for a in args.iter().filter(|a| a.starts_with("-L")) {
                c.arg(a);
            }
            let out = c.arg(format!("-print-file-name={name}")).output().ok()?;
            let p = PathBuf::from(String::from_utf8_lossy(&out.stdout).trim());
            if !p.is_absolute() {
                return None;
            }
            p
        }
    };
    let real = std::fs::canonicalize(&file).ok()?;
    let meta = std::fs::metadata(&real).ok()?;
    let mtime = meta.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok()?.as_nanos();
    Some(format!("{}|{}|{}", real.display(), meta.len(), mtime))
}

fn native(options: &BuildOptions) -> Option<LinkedOpenSsl> {
    static ASKED: OnceLock<Mutex<BTreeMap<String, Option<LinkedOpenSsl>>>> = OnceLock::new();
    let args = link_args(options);
    let identity = library_identity(options, &args);
    // the link line and the resolved library, joined by separators neither
    // holds
    let memo_key = format!("{}\u{1e}{}", args.join("\u{1f}"), identity.as_deref().unwrap_or(""));
    let memo = ASKED.get_or_init(|| Mutex::new(BTreeMap::new()));
    if let Some(v) = memo.lock().ok()?.get(&memo_key) {
        return v.clone();
    }
    let cached = identity.as_ref().map(|id| {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        (id, &args, PROBE_C).hash(&mut h);
        crate::codegen::runtime_cache_dir(options).join(format!("openssl-version-{:016x}.txt", h.finish()))
    });
    let answer = cached
        .as_deref()
        .and_then(|p| std::fs::read_to_string(p).ok())
        .and_then(|t| parse_probe(&t))
        .or_else(|| {
            let v = run_probe(options, &args)?;
            if let Some(p) = &cached {
                let _ = std::fs::create_dir_all(p.parent().unwrap_or(Path::new(".")));
                let tmp = p.with_extension(format!("tmp{}", std::process::id()));
                if std::fs::write(&tmp, format!("{:x}\n{}\n", v.number, v.text)).is_ok() {
                    let _ = std::fs::rename(&tmp, p);
                }
            }
            Some(v)
        });
    if let Ok(mut m) = memo.lock() {
        m.insert(memo_key, answer.clone());
    }
    answer
}

fn parse_probe(text: &str) -> Option<LinkedOpenSsl> {
    let mut lines = text.lines();
    let number = u64::from_str_radix(lines.next()?.trim(), 16).ok()?;
    let name = lines.next()?.trim().to_string();
    (!name.is_empty()).then_some(LinkedOpenSsl { number, text: name })
}

/// Compile, link and run the probe in a directory of its own.
fn run_probe(options: &BuildOptions, args: &[String]) -> Option<LinkedOpenSsl> {
    static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let n = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("hale-openssl-probe-{}-{n}", std::process::id()));
    std::fs::create_dir_all(&dir).ok()?;
    let src = dir.join("probe.c");
    let bin = dir.join("probe");
    let answer = (|| {
        std::fs::write(&src, PROBE_C).ok()?;
        let mut c = Command::new("clang");
        if let Some(sdk) = &options.macos_sdkroot {
            c.env("SDKROOT", sdk);
        }
        let built = c.arg("-w").arg(&src).arg("-o").arg(&bin).args(args).output().ok()?;
        if !built.status.success() {
            return None;
        }
        let ran = Command::new(&bin).output().ok()?;
        if !ran.status.success() {
            return None;
        }
        parse_probe(&String::from_utf8_lossy(&ran.stdout))
    })();
    let _ = std::fs::remove_dir_all(&dir);
    answer
}

/// What `hale build` says about TLS for `programs` (the program's own
/// seeds, the appended stdlib files left out) built with `options`:
/// nothing when it names no `std::io::tls` or the linked OpenSSL has
/// ML-KEM (or cannot be found); a warning, once, when it is older than
/// 3.5; a refusal at the first `std::io::tls::Options` literal whose
/// string-literal `groups` names an ML-KEM group without `?`. A `groups`
/// that is no literal is not known before the program runs, where an
/// unavailable group is refused per connect; the warning covers it.
pub fn tls_build_check<'a>(
    programs: impl IntoIterator<Item = &'a hale_syntax::ast::Program>,
    options: &BuildOptions,
) -> Result<Option<String>, CodegenError> {
    let uses = hale_types::tls_use::tls_use(programs);
    if !uses.uses {
        return Ok(None);
    }
    let Some(linked) = linked_openssl(options) else { return Ok(None) };
    if linked.has_mlkem() {
        return Ok(None);
    }
    if let Some((group, span)) = uses.required_mlkem.first() {
        return Err(CodegenError::Refused(
            format!(
                "the TLS group `{group}` is not available in the linked {}: hybrid post-quantum key exchange \
                 needs OpenSSL 3.5 or later, so every connect with these options would fail. Link an OpenSSL \
                 3.5 or later, or write `?{group}` to offer it only where it exists",
                linked.text
            ),
            *span,
        ));
    }
    Ok(Some(format!(
        "warning: this program uses std::io::tls and links {}, which has no ML-KEM: hybrid post-quantum key \
         exchange (X25519MLKEM768) is unavailable, and the default groups fall back to X25519 and P-256. \
         OpenSSL 3.5 or later offers it.",
        linked.text
    )))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_sysroots_header_names_its_version() {
        let three = "# define OPENSSL_VERSION_MAJOR  3\n# define OPENSSL_VERSION_MINOR  5\n# define OPENSSL_VERSION_PATCH  1\n";
        let v = header_version(three).expect("3.x");
        assert_eq!(v.number, 0x3050_0010);
        assert!(v.has_mlkem());
        assert!(v.text.starts_with("OpenSSL 3.5.1"));
        let old = "# define OPENSSL_VERSION_NUMBER  0x1010117fL\n";
        let v = header_version(old).expect("1.1.1");
        assert!(!v.has_mlkem());
        assert!(v.text.starts_with("OpenSSL 1.1.1"));
        assert!(header_version("nothing here").is_none());
        assert!(!LinkedOpenSsl { number: 0x3000_00d0, text: String::new() }.has_mlkem());
    }

    #[test]
    fn a_probes_answer_reads_back() {
        let v = parse_probe("300000d0\nOpenSSL 3.0.13 30 Jan 2024\n").expect("parses");
        assert_eq!(v.number, 0x3000_00d0);
        assert_eq!(v.text, "OpenSSL 3.0.13 30 Jan 2024");
        assert!(parse_probe("zz\n").is_none());
    }
}
