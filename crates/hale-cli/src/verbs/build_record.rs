//! Diagnostic provenance for one output. The artifact reader, never this
//! record, supplies the bytes and digest that the proof package describes.
use hale_codegen::codegen::{host_clang_identity, BuildTools, LinkTools, LtoMode};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::process::Command;

#[derive(Serialize, Deserialize)]
struct Tool {
    name: String,
    version: String,
}

impl Tool {
    fn new(name: &str, banner: &str) -> Self {
        let version = banner
            .lines()
            .find(|s| !s.trim().is_empty())
            .unwrap_or("unknown");
        Self {
            name: name.into(),
            version: version.trim().into(),
        }
    }
}

#[derive(Serialize, Deserialize)]
struct BuildRecord {
    compiler_version: String,
    llvm_version: String,
    c_compiler: Option<Tool>,
    linker: Option<Tool>,
    lto: String,
    target: String,
    cpu: String,
    sha256: String,
}

fn sidecar(output: &Path) -> PathBuf {
    let mut name = output.as_os_str().to_owned();
    name.push(".build.json");
    name.into()
}

fn banner(cmd: &mut Command) -> String {
    let Ok(out) = cmd.output() else {
        return String::new();
    };
    // Apple's ld writes its version to stderr.
    let bytes = if out.stdout.is_empty() {
        out.stderr
    } else {
        out.stdout
    };
    String::from_utf8_lossy(&bytes).into_owned()
}

fn identities(link: LinkTools) -> (Option<Tool>, Option<Tool>) {
    let (cc, ld) = match link {
        LinkTools::Unlinked => return (None, None),
        LinkTools::Native { lld } => {
            // Ask the same driver, with exactly the linker's selection flag.
            // The default driver can itself be configured to use LLD.
            let version = if cfg!(target_os = "macos") && !lld {
                banner(Command::new("ld").arg("-v"))
            } else {
                let mut driver = Command::new("clang");
                if lld {
                    driver.arg("-fuse-ld=lld");
                }
                banner(driver.arg("-Wl,--version"))
            };
            let name = if lld || version.split_whitespace().any(|s| s == "LLD") {
                "ld.lld"
            } else {
                "ld"
            };
            (
                Tool::new("clang", host_clang_identity()),
                Tool::new(name, &version),
            )
        }
        LinkTools::Wasm {
            clang,
            clang_version,
            linker,
        } => (
            Tool::new(&clang, &clang_version),
            Tool::new(&linker, &banner(Command::new(&linker).arg("--version"))),
        ),
        LinkTools::Zig { version } => (Tool::new("zig cc", &version), Tool::new("zig", &version)),
    };
    (Some(cc), Some(ld))
}

pub(super) fn write(output: &Path, tools: BuildTools) -> io::Result<()> {
    let mut file = File::open(output)?;
    let mut sha = openssl::sha::Sha256::new();
    let mut buffer = [0; 64 * 1024];
    loop {
        let n = file.read(&mut buffer)?;
        if n == 0 {
            break;
        }
        sha.update(&buffer[..n]);
    }
    let (major, minor, patch) = tools.llvm;
    let (c_compiler, linker) = identities(tools.link);
    let record = BuildRecord {
        compiler_version: env!("CARGO_PKG_VERSION").into(),
        llvm_version: format!("{major}.{minor}.{patch}"),
        c_compiler,
        linker,
        lto: match tools.lto {
            LtoMode::Off => "off",
            LtoMode::Thin => "thin",
            LtoMode::Full => "full",
        }
        .into(),
        target: tools.triple,
        cpu: tools.cpu,
        sha256: sha.finish().iter().map(|b| format!("{b:02x}")).collect(),
    };
    let path = sidecar(output);
    let tmp = path.with_extension(format!("{}.tmp", std::process::id()));
    let mut out = File::create_new(&tmp)?;
    let result = writeln!(out, "{}", serde_json::to_string_pretty(&record)?)
        .and_then(|_| fs::rename(&tmp, &path));
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result
}

// The two artifact emitters return a single JSON member, including a
// trailing comma. Use its digest, even if the file has since been replaced.
fn matching_record(output: &Path, meta: &str) -> Option<BuildRecord> {
    let json = meta.trim_end().strip_suffix(',')?;
    let artifact: Value = serde_json::from_str(&format!("{{{json}}}")).ok()?;
    let path = sidecar(output);
    let info = fs::metadata(&path).ok()?;
    if !info.is_file() || info.len() > 64 * 1024 {
        return None;
    }
    let record: BuildRecord =
        serde_json::from_reader(File::open(path).ok()?.take(64 * 1024)).ok()?;
    (artifact["artifact"]["sha256"].as_str()? == record.sha256).then_some(record)
}

pub(crate) fn manifest_field(output: &Path, meta: &str) -> String {
    let build = serde_json::json!(matching_record(output, meta));
    format!("  \"build\": {build},\n")
}

pub(crate) fn report(manifest: &Value) {
    let build = &manifest["build"];
    if build.is_null() || build["sha256"] != manifest["artifact"]["sha256"] {
        eprintln!("Artifact build record unavailable (no matching .build.json).");
        return;
    }
    eprintln!("Artifact build: {build}");
    if manifest["artifact"]["target"]
        .as_str()
        .is_some_and(|s| s.starts_with("x86_64-") && s.contains("linux"))
        && build["linker"]["name"]
            .as_str()
            .is_some_and(|s| s != "ld.lld")
    {
        eprintln!("Native command proofs are checked only for the LLD link. Build with ld.lld on PATH and HALE_NO_LLD unset.");
    }
}
