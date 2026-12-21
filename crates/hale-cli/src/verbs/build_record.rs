//! Diagnostic provenance for one output. The artifact reader, never this
//! record, supplies the bytes and digest that the proof package describes.
use hale_codegen::codegen::{host_clang_identity, BuildTools, LinkTools, LtoMode};
use object::{read::Bytes, Object, ObjectSection};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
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
    source: String,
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

        // The digest is bound to this private file. If publications
        // interleave, verification ignores a mismatched sidecar.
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
        source: "sidecar".into(),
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

fn matching_record(output: &Path, digest: &str) -> Option<BuildRecord> {
    let path = sidecar(output);
    let info = fs::metadata(&path).ok()?;
    if !info.is_file() || info.len() > 64 * 1024 {
        return None;
    }
    let record: BuildRecord =
        serde_json::from_reader(File::open(path).ok()?.take(64 * 1024)).ok()?;
    (record.source == "sidecar" && digest == record.sha256).then_some(record)
}

// ELF .comment contains NUL-separated banners from several producers.
// Do not select one as the compiler of the runtime or infer a linker
// version from the machine running verification.
fn elf_comments(build: &mut Value, data: &[u8]) {
    let mut compilers = Vec::new();
    let mut linkers = Vec::new();
    for line in data
        .split(|b| *b == 0)
        .filter_map(|s| std::str::from_utf8(s).ok())
        .flat_map(str::lines)
    {
        if let Some(banner) = line.strip_prefix("Linker: ") {
            linkers.push(banner);
        } else if !line.is_empty() {
            compilers.push(line);
        }
    }
    build["compilers"] = json!(compilers);
    build["linker_lines"] = json!(linkers);
    if let [banner] = linkers.as_slice() {
        let name = banner
            .split_whitespace()
            .any(|s| s == "LLD")
            .then_some("ld.lld");
        build["linker"] = json!({"name":name, "version":banner});
    }
}

// Use object’s bounded byte reader for the Wasm custom section. A
// producer can be a language, SDK or tool, so preserve its field name.
fn wasm_producers(mut bytes: Bytes<'_>) -> Option<Vec<Value>> {
    fn string<'a>(b: &mut Bytes<'a>) -> Option<&'a str> {
        let len = u32::try_from(b.read_uleb128().ok()?).ok()?;
        std::str::from_utf8(b.read_bytes(len as usize).ok()?.0).ok()
    }
    let mut found = None;
    while !bytes.is_empty() {
        let id = *bytes.read::<u8>().ok()?;
        let len = u32::try_from(bytes.read_uleb128().ok()?).ok()?;
        let mut section = bytes.read_bytes(len as usize).ok()?;
        if id != 0 || string(&mut section)? != "producers" {
            continue;
        }
        if found.is_some() || section.len() > 64 * 1024 {
            return None;
        }
        let mut producers = Vec::new();
        for _ in 0..section.read_uleb128().ok()? {
            let field = string(&mut section)?;
            for _ in 0..section.read_uleb128().ok()? {
                let name = string(&mut section)?;
                let version = string(&mut section)?;
                producers.push(json!({"field":field, "name":name, "version":version}));
            }
        }
        if !section.is_empty() {
            return None;
        }
        found = Some(producers);
    }
    found
}

fn macho_tools(file: &object::read::macho::MachOFile64<'_>) -> Option<Vec<Value>> {
    use object::macho::{BuildToolVersion, TOOL_CLANG, TOOL_LD, TOOL_SWIFT};
    let endian = file.endian();
    let mut commands = file.macho_load_commands().ok()?;
    let mut tools = Vec::new();
    while let Some(cmd) = commands.next().ok()? {
        let Some(header) = cmd.build_version().ok()? else {
            continue;
        };
        let entries = Bytes(cmd.raw_data())
            .read_slice_at::<BuildToolVersion<_>>(
                std::mem::size_of_val(header),
                header.ntools.get(endian) as usize,
            )
            .ok()?;
        for entry in entries {
            let id = entry.tool.get(endian);
            let name = match id {
                TOOL_LD => Some("ld"),
                TOOL_CLANG => Some("clang"),
                TOOL_SWIFT => Some("swift"),
                _ => None,
            };
            let v = entry.version.get(endian);
            let version = format!("{}.{}.{}", v >> 16, (v >> 8) & 255, v & 255);
            tools.push(json!({"id":id, "name":name, "version":version}));
        }
    }
    (!tools.is_empty()).then_some(tools)
}

fn artifact_record(output: &Path, digest: &str) -> Value {
    let mut build = json!({
        "source":"artifact", "sha256":digest, "cpu":null, "lto":null, "target":null,
        "compiler_version":null, "llvm_version":null, "c_compiler":null, "linker":null
    });
    let Ok(bytes) = fs::read(output) else {
        return build;
    };
    // The path may have been replaced since the proof read the bytes.
    if hex(openssl::sha::sha256(&bytes)) != digest {
        return build;
    }
    if let Some(sections) = bytes.strip_prefix(b"\0asm\x01\0\0\0") {
        build["producers"] = json!(wasm_producers(Bytes(sections)));
    } else if let Ok(file) = object::File::parse(bytes.as_slice()) {
        match &file {
            object::File::Elf64(_) => {
                let comments = file.section_by_name(".comment").and_then(|s| s.data().ok());
                elf_comments(&mut build, comments.unwrap_or_default());
            }
            object::File::MachO64(m) => {
                let tools = macho_tools(m);
                if let Some(entries) = &tools {
                    for tool in entries {
                        match tool["name"].as_str() {
                            Some("ld") => build["linker"] = tool.clone(),
                            Some("clang") => build["c_compiler"] = tool.clone(),
                            _ => (),
                        }
                    }
                }
                build["tools"] = json!(tools);
            }
            _ => (),
        }
    }
    build
}

// The two emitters supply one JSON member followed by a comma. Match
// the sidecar against the digest of the exact bytes used for the proof.
pub(crate) fn manifest_field(output: &Path, meta: &str) -> String {
    let json = meta.trim_end().trim_end_matches(',');
    let artifact: Value = serde_json::from_str(&format!("{{{json}}}")).unwrap_or_default();
    let build = artifact["artifact"]["sha256"].as_str().map(|digest| {
        matching_record(output, digest)
            .map(|record| json!(record))
            .unwrap_or_else(|| artifact_record(output, digest))
    });
    format!("  \"build\": {},\n", json!(build))
}

pub(crate) fn report(manifest: &Value) {
    let build = &manifest["build"];
    if build.is_null() || build["sha256"] != manifest["artifact"]["sha256"] {
        eprintln!("Artifact build record unavailable.");
        return;
    }
    eprintln!("Artifact build: {build}");
    if manifest["artifact"]["target"]
        .as_str()
        .is_some_and(|s| s.starts_with("x86_64-") && s.contains("linux"))
    {
        let lld = if build["source"] == "sidecar" {
            eprintln!(
                "Recorded linker: {} ({}).",
                build["linker"]["name"], build["linker"]["version"]
            );
            build["linker"]["name"] == "ld.lld"
        } else if let Some(lines) = build["linker_lines"].as_array() {
            if lines.is_empty() {
                eprintln!("No linker line in ELF .comment. The linker is unknown.");
            } else {
                for line in lines {
                    eprintln!("ELF .comment linker: {line}");
                }
            }
            lines
                .iter()
                .filter_map(Value::as_str)
                .any(|line| line.split_whitespace().any(|s| s == "LLD"))
        } else {
            return;
        };
        if !lld {
            eprintln!("Compare with an LLD build of the same source and target. Put ld.lld on PATH, unset HALE_NO_LLD, then rebuild and verify again.");
        }
    }
}
