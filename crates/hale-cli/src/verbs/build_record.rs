//! Diagnostic provenance for one output. The artifact reader, never this
//! record, supplies the bytes and digest that the proof package describes.
use hale_codegen::codegen::{host_clang_identity, BuildTools, LinkTools, LtoMode};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::fs::{self, File};
use std::io::{self, Read};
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

// Keep the basename (also embedded in the Wasm loader) but give each
// builder its own directory on the output filesystem. Reopening a public
// path for hashing could attribute a concurrent builder's bytes to us.
pub(super) struct Staged {
    dir: PathBuf,
    pub(super) path: PathBuf,
}

impl Drop for Staged {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

impl Staged {
    pub(super) fn new(output: &Path, options: &mut hale_codegen::BuildOptions) -> io::Result<Self> {
        // Ordinary native objects can be linked across clang releases.
        // For a recorded build we also need to know which one made them.
        // Wasm and cross builds already key their objects by compiler.
        if matches!(options.target, hale_codegen::CompileTarget::Native) {
            let digest = openssl::sha::sha256(host_clang_identity().as_bytes());
            options.cache_dir.push(format!("clang-{}", hex(digest)));
        }
        if options.dump_ir_beside_output && options.dump_ir.is_none() {
            options.dump_ir = Some(output.with_extension("ll"));
        }
        let name = output.file_name().ok_or(io::ErrorKind::InvalidInput)?;
        let mut builder = fs::DirBuilder::new();
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
        for nonce in 0u64.. {
            let dir = output.with_file_name(format!(".hale-build-{}-{nonce}", std::process::id()));
            match builder.create(&dir) {
                Ok(()) => {
                    return Ok(Self {
                        path: dir.join(name),
                        dir,
                    })
                }
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(e),
            }
        }
        unreachable!()
    }

    pub(super) fn publish(self, output: &Path, tools: BuildTools) -> io::Result<()> {
        let wasm = matches!(tools.link, LinkTools::Wasm { .. });
        let record = record(&self.path, tools)?;
        let json = sidecar(&self.path);
        fs::write(&json, serde_json::to_vec_pretty(&record)?)?;

        // Serialize just the renames, using the shared parent inode so
        // competing writers cannot interleave the artifact and record.
        // A reader between renames still checks the artifact digest.
        let parent = output
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        let lock = File::open(parent)?;
        lock.lock()?;
        fs::rename(&self.path, output)?;
        if wasm && self.path.with_extension("mjs") != self.path {
            fs::rename(
                self.path.with_extension("mjs"),
                output.with_extension("mjs"),
            )?;
        }
        fs::rename(json, sidecar(output))
    }
}

fn hex(digest: [u8; 32]) -> String {
    digest.iter().map(|b| format!("{b:02x}")).collect()
}

fn record(output: &Path, tools: BuildTools) -> io::Result<BuildRecord> {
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
    Ok(BuildRecord {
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
        sha256: hex(sha.finish()),
    })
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
