//! An organism's own host commands, run on a host the habitat manages:
//! `hale habitat organism place <organism> <command> --host <h>` and
//! `unplace`. The organism declares each in its manifest, and the habitat
//! knows nothing of what it does:
//!
//! ```text
//! [dna.host.node]
//! platforms = ["linux", "macos"]
//! root = true
//! install   = ["hale", "run", "node", "install", "--id", "{id}", "--api", "{api_url}"]
//! uninstall = ["hale", "run", "node", "uninstall", "--id", "{id}"]
//! inputs = ["id", "api_url"]
//! api_service = "api"                                  # whose published URL is {api_url} (default "api")
//! service = "voice-node-{id}"                          # what the install leaves running: a systemd unit or launchd label
//! requires = { linux = ["docker", "gpu"], macos = ["gpu"] }   # what the host must have (or a list: on every platform)
//!
//! [dna.secrets.operator-token]                         # a secret the command reads (dna/secrets.rs)
//! kind = "drawn"
//! readers = ["api", "host.node"]
//! ```
//!
//! The habitat provisions what any host command needs to run at all, which
//! is the same for every organism: the hale toolchain at the organism's pin
//! (its manifest's `[dna] toolchain`, else the habitat's own), installed from the release into a
//! directory of the habitat's on the host, one per version, and what that
//! toolchain builds with (git, curl, tar, clang, OpenSSL's and zlib's
//! headers), with the host's package manager. What only the organism knows
//! (a GPU's drivers, its runtimes) is its command's own.
//!
//! The command runs in the organism's source at the revision the habitat
//! pins for its sapling, cloned on the host, with the toolchain it declares.
//! Everything runs over the person's own SSH logins, as `host add` makes the
//! habitat's account; `--host local`, the habitat's own machine, runs each
//! script here with `sh` when the habitat runs on this machine, else over
//! the login the pointer names (`Target`). Each secret the seed declares
//! with `host.<command>` among its readers is read from the habitat's vault
//! (here, or on the habitat's machine over the person's login through the
//! pointer), held in this process's memory alone, and written over the
//! login's stdin into the organism's vault directory on the target
//! (`~/.local/share/hale/hosted/<organism>.vault`, mode 700, each entry
//! 600) for the run alone: the command is handed `HALE_VAULT_DIR` and each
//! `HALE_SECRET_<NAME>` (a family's: its members' entries, one a line)
//! through `env` (sudo resets the environment), beside the habitat's name
//! (`HALE_DNA_HABITAT_NAME`) and the memory the habitat's own containers
//! on the host may hold (`HALE_DNA_HOST_RESERVED_BYTES`, `reserved.rs`),
//! which every run is handed, and
//! the entries are removed however it ends. A value never reaches a command
//! line, this machine's disk or the head. A command that needs root runs
//! under the person's sudo: asked first whether it needs a password, which
//! is asked for here and handed over the run's stdin when it does
//! (`sudo.rs`), refused at once off a terminal.

use std::collections::BTreeMap;
use std::process::{Command, Stdio};

/// What an organism declares for one host command.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct HostCommand {
    pub platforms: Vec<String>,
    pub root: bool,
    pub install: Vec<String>,
    pub uninstall: Vec<String>,
    pub inputs: Vec<String>,
    pub api_service: String,
    /// What the install leaves running on the host, outside compose: the
    /// system service's name (a systemd unit on Linux, a launchd label in
    /// the system domain on macOS), `{id}` filled in; "" when it names none.
    pub service: String,
    /// What the host must have before the command runs (`REQUIRES`), by
    /// platform; a list declares the same on every platform.
    pub requires: BTreeMap<String, Vec<String>>,
}

/// What a host command may require of a host, each checked from what the
/// host says of itself before anything is installed or run.
const REQUIRES: &[&str] = &["docker", "systemd", "nvidia-gpu", "apple-silicon", "gpu"];

/// The inputs a host command may take, by name.
const INPUTS: &[&str] = &["id", "api_url"];

/// What a declaration of the operator token before `[dna.secrets]` is told.
const SUPERSEDED: &str = "superseded by [dna.secrets]: declare the secret and name host.<command> among its readers";
const PLATFORMS: &[&str] = &["linux", "macos"];

/// The host commands a manifest declares (`[dna.host.<name>]`), checked.
pub(super) fn host_commands(manifest: &str) -> Result<BTreeMap<String, HostCommand>, String> {
    let doc: toml::Table = toml::from_str(manifest).map_err(|e| format!("hale.toml: {e}"))?;
    let mut out = BTreeMap::new();
    let Some(hosts) = doc.get("dna").and_then(|d| d.get("host")) else { return Ok(out) };
    let hosts = hosts.as_table().ok_or("[dna.host] is a table of host commands")?;
    for (name, t) in hosts {
        let t = t.as_table().ok_or_else(|| format!("[dna.host.{name}] is a table"))?;
        let strs = |k: &str| -> Result<Vec<String>, String> {
            match t.get(k) {
                None => Ok(Vec::new()),
                Some(v) => v.as_array().ok_or_else(|| format!("[dna.host.{name}] {k} is a list of strings"))?.iter().map(|x| x.as_str().map(str::to_string).ok_or_else(|| format!("[dna.host.{name}] {k} is a list of strings"))).collect(),
            }
        };
        if t.contains_key("operator_token") {
            return Err(format!("[dna.host.{name}] operator_token is {SUPERSEDED}"));
        }
        for k in t.keys() {
            if !["platforms", "root", "install", "uninstall", "inputs", "api_service", "service", "requires", "readings"].contains(&k.as_str()) {
                return Err(format!("[dna.host.{name}] has no `{k}`"));
            }
        }
        super::placements::check_readings(name, t)?;
        let c = HostCommand {
            platforms: strs("platforms")?,
            root: t.get("root").map(|v| v.as_bool().ok_or_else(|| format!("[dna.host.{name}] root is true or false"))).transpose()?.unwrap_or(false),
            install: strs("install")?,
            uninstall: strs("uninstall")?,
            inputs: strs("inputs")?,
            api_service: t.get("api_service").and_then(|v| v.as_str()).unwrap_or("api").to_string(),
            service: match t.get("service") {
                None => String::new(),
                Some(v) => v.as_str().ok_or_else(|| format!("[dna.host.{name}] service is a string"))?.to_string(),
            },
            requires: match t.get("requires") {
                None => BTreeMap::new(),
                Some(toml::Value::Array(_)) => {
                    let all = strs("requires")?;
                    PLATFORMS.iter().map(|p| (p.to_string(), all.clone())).collect()
                }
                Some(toml::Value::Table(by)) => {
                    let mut out = BTreeMap::new();
                    for (platform, v) in by {
                        if !PLATFORMS.contains(&platform.as_str()) {
                            return Err(format!("[dna.host.{name}] requires.{platform}: a platform is linux or macos"));
                        }
                        let list = v.as_array().ok_or_else(|| format!("[dna.host.{name}] requires.{platform} is a list of strings"))?.iter().map(|x| x.as_str().map(str::to_string).ok_or_else(|| format!("[dna.host.{name}] requires.{platform} is a list of strings"))).collect::<Result<Vec<_>, _>>()?;
                        out.insert(platform.clone(), list);
                    }
                    out
                }
                Some(_) => return Err(format!("[dna.host.{name}] requires is a list, or a table of lists by platform")),
            },
        };
        if let Some(q) = c.requires.values().flatten().find(|q| !REQUIRES.contains(&q.as_str())) {
            return Err(format!("[dna.host.{name}] requires `{q}`: one of {}", REQUIRES.join(", ")));
        }
        if c.service.contains(|ch: char| !(ch.is_ascii_alphanumeric() || "-_.@{}".contains(ch))) {
            return Err(format!("[dna.host.{name}] service `{}`: letters, digits, `-`, `_`, `.`, `@` and `{{id}}`", c.service));
        }
        if c.install.is_empty() || c.uninstall.is_empty() {
            return Err(format!("[dna.host.{name}] names its install and its uninstall"));
        }
        if let Some(p) = c.platforms.iter().find(|p| !PLATFORMS.contains(&p.as_str())) {
            return Err(format!("[dna.host.{name}] platform `{p}`: linux or macos"));
        }
        if c.inputs.iter().any(|i| i == "operator_token_file") || c.install.iter().chain(&c.uninstall).any(|a| a.contains("{operator_token_file}")) {
            return Err(format!("[dna.host.{name}] input operator_token_file is {SUPERSEDED}"));
        }
        if let Some(i) = c.inputs.iter().find(|i| !INPUTS.contains(&i.as_str())) {
            return Err(format!("[dna.host.{name}] input `{i}`: one of {}", INPUTS.join(", ")));
        }
        out.insert(name.clone(), c);
    }
    Ok(out)
}

/// `argv` with each `{input}` it names filled in; refused when it names
/// one the command does not declare, or one with no value.
pub(super) fn fill(argv: &[String], declared: &[String], values: &BTreeMap<&str, String>) -> Result<Vec<String>, String> {
    argv.iter()
        .map(|a| {
            let mut out = a.clone();
            for name in INPUTS {
                let token = format!("{{{name}}}");
                if out.contains(&token) {
                    if !declared.iter().any(|d| d == name) {
                        return Err(format!("`{a}` names {token}, which the command does not declare among its inputs"));
                    }
                    let v = values.get(name).filter(|v| !v.is_empty()).ok_or_else(|| format!("no value for {token}"))?;
                    out = out.replace(&token, v);
                }
            }
            Ok(out)
        })
        .collect()
}

/// A word for the remote shell, single-quoted.
pub(super) fn sq(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

/// The organism's working tree on the target, under the login's home.
fn tree(organism: &str) -> String {
    format!("$HOME/.local/share/hale/hosted/{organism}")
}

/// What the host is, read before anything is touched: one `<what> <value>`
/// a line. A login's non-interactive shell has a short PATH, so Homebrew's
/// and `/usr/local`'s are added.
pub(super) fn facts_script() -> String {
    format!(
        r#"PATH="$PATH:/usr/local/bin:/opt/homebrew/bin"
echo "home $HOME"; echo "user $(id -un)"; echo "os $(uname -s)"; echo "arch $(uname -m)"
for c in git curl tar; do command -v $c >/dev/null 2>&1 && echo "have $c"; done
case "$(uname -s)" in
Darwin)
  xcode-select -p >/dev/null 2>&1 && echo "have clang" && echo "have zlib"
  for b in /opt/homebrew/bin/brew /usr/local/bin/brew; do [ -x "$b" ] && {{ echo "pkg brew $b"; break; }}; done
  for o in /opt/homebrew/opt/openssl@3 /usr/local/opt/openssl@3; do [ -f "$o/include/openssl/ssl.h" ] && {{ echo "have openssl"; break; }}; done
  [ "$(uname -m)" = arm64 ] && echo "fact apple-silicon"
  # docker on a Mac runs in a VM (Docker Desktop, Colima, OrbStack), whose
  # memory is the Mac's whatever its containers use
  m=$(docker info --format '{{{{.MemTotal}}}}' 2>/dev/null) && [ -n "$m" ] && echo "vm-memory $m" ;;
*)
  command -v clang >/dev/null 2>&1 && echo "have clang"
  [ -f /usr/include/openssl/ssl.h ] && echo "have openssl"
  [ -f /usr/include/zlib.h ] && echo "have zlib"
  for m in apt-get dnf; do command -v $m >/dev/null 2>&1 && {{ echo "pkg $m $(command -v $m)"; break; }}; done
  [ -d /run/systemd/system ] && echo "fact systemd"
  command -v nvidia-smi >/dev/null 2>&1 && nvidia-smi -L 2>/dev/null | grep -q '^GPU ' && echo "fact nvidia-gpu"
  # an AMD GPU (ROCm's /dev/kfd, or a render node AMD's) or an Intel one
  # (a render node Intel's) is a GPU too, as a Vulkan or ROCm runtime uses it
  g=; [ -e /dev/kfd ] && g=1
  for r in /sys/class/drm/renderD*/device/vendor; do [ -r "$r" ] && case "$(cat "$r")" in 0x1002|0x8086) g=1 ;; esac; done
  [ -n "$g" ] && echo "fact gpu" ;;
esac
docker info >/dev/null 2>&1 && echo "fact docker"
for t in "$HOME"/{TOOLCHAINS}/*/bin/hale; do [ -x "$t" ] && echo "toolchain $(basename "$(dirname "$(dirname "$t")")")"; done
true"#
    )
}

/// Where the habitat keeps the toolchains it installs on a host, under the
/// login's home: one directory per release, `<version>/bin/hale`.
const TOOLCHAINS: &str = ".local/share/hale/toolchains";

/// What the host said of itself (`facts_script`).
#[derive(Debug, Default, PartialEq)]
pub(super) struct Facts {
    pub home: String,
    /// the login's user name there, as its sudo asks for its password
    pub user: String,
    pub os: String,
    pub arch: String,
    /// git, curl, tar, clang, openssl, zlib: what is there of what a toolchain builds with
    pub have: Vec<String>,
    /// the package manager and its path: apt-get, dnf or brew
    pub pkg: Option<(String, String)>,
    /// what `requires` is checked against
    pub facts: Vec<String>,
    /// the toolchains already installed, by version
    pub toolchains: Vec<String>,
    /// the memory of the VM docker runs in there (a Mac's), 0 for none
    pub vm_memory: u64,
}

pub(super) fn facts(out: &str) -> Facts {
    let mut f = Facts::default();
    for l in out.lines() {
        let (k, v) = l.split_once(' ').unwrap_or((l, ""));
        let v = v.trim().to_string();
        match k {
            "home" => f.home = v,
            "user" => f.user = v,
            "os" => f.os = v,
            "arch" => f.arch = v,
            "have" if !f.have.contains(&v) => f.have.push(v),
            "pkg" => f.pkg = v.split_once(' ').map(|(m, p)| (m.to_string(), p.to_string())),
            "fact" => f.facts.push(v),
            "toolchain" => f.toolchains.push(v),
            "vm-memory" => f.vm_memory = v.parse().unwrap_or(0),
            _ => {}
        }
    }
    f
}

/// What a toolchain builds with, in the order it is needed.
const PREREQUISITES: &[&str] = &["git", "curl", "tar", "clang", "openssl", "zlib"];

/// The package `pkg` installs a prerequisite as; `None` when it does not
/// (clang on macOS is the Command Line Tools', not Homebrew's).
fn package_of(pkg: &str, what: &str) -> Option<&'static str> {
    Some(match (pkg, what) {
        ("apt-get", "git") | ("dnf", "git") | ("brew", "git") => "git",
        ("apt-get", "curl") | ("dnf", "curl") | ("brew", "curl") => "curl",
        ("apt-get", "tar") | ("dnf", "tar") => "tar",
        ("apt-get", "clang") | ("dnf", "clang") => "clang",
        ("apt-get", "openssl") => "libssl-dev",
        ("dnf", "openssl") => "openssl-devel",
        ("brew", "openssl") => "openssl@3",
        ("apt-get", "zlib") => "zlib1g-dev",
        ("dnf", "zlib") => "zlib-devel",
        _ => return None,
    })
}

/// The prerequisites the host lacks, and the packages that install them:
/// refused, naming what is missing, when the host has no package manager
/// the habitat knows or a prerequisite has no package there.
pub(super) fn missing_packages(f: &Facts) -> Result<(Vec<String>, Vec<&'static str>), String> {
    let missing: Vec<String> = PREREQUISITES.iter().filter(|p| !f.have.iter().any(|h| h == *p)).map(|p| p.to_string()).collect();
    if missing.is_empty() {
        return Ok((missing, Vec::new()));
    }
    let Some((pkg, _)) = &f.pkg else {
        return Err(format!("it lacks {} and has no package manager the habitat knows (apt-get, dnf, Homebrew): install them there, then run this again", missing.join(", ")));
    };
    let mut packages = Vec::new();
    for m in &missing {
        match package_of(pkg, m) {
            Some(p) => packages.push(p),
            None if m == "clang" && pkg == "brew" => return Err("it has no Command Line Tools (clang): run `xcode-select --install` there, then run this again".to_string()),
            None => return Err(format!("it lacks {m}, which {pkg} does not install here: install it, then run this again")),
        }
    }
    Ok((missing, packages))
}

/// The packages installed with the host's package manager: under the
/// person's sudo for apt-get and dnf, as the login for Homebrew (which
/// refuses root).
pub(super) fn packages_script(pkg: &str, path: &str, packages: &[&str], sudo: &str) -> String {
    let list = packages.iter().map(|p| sq(p)).collect::<Vec<_>>().join(" ");
    match pkg {
        "apt-get" => format!("set -e; {sudo} env DEBIAN_FRONTEND=noninteractive {p} update -q; {sudo} env DEBIAN_FRONTEND=noninteractive {p} install -y -q {list}", p = sq(path)),
        "dnf" => format!("set -e; {sudo} {p} install -y -q {list}", p = sq(path)),
        _ => format!("set -e; {p} install -q {list}", p = sq(path)),
    }
}

/// Whether the host has what a command requires: the requirements it lacks.
pub(super) fn unmet(requires: &[String], f: &Facts) -> Vec<String> {
    let has = |x: &str| f.facts.iter().any(|y| y == x);
    requires.iter().filter(|q| !(has(q) || (q.as_str() == "gpu" && (has("nvidia-gpu") || has("apple-silicon"))))).cloned().collect()
}

/// The release target of a host's `uname -s` and `uname -m`, as the
/// release names its archives; `None` where none is built.
pub(super) fn release_target(os: &str, arch: &str) -> Option<&'static str> {
    match (os, arch) {
        ("Linux", "x86_64") => Some("x86_64-unknown-linux-gnu"),
        ("Linux", "aarch64") | ("Linux", "arm64") => Some("aarch64-unknown-linux-gnu"),
        ("Darwin", "arm64") => Some("aarch64-apple-darwin"),
        _ => None,
    }
}

/// A pin as its release's tag: `0.30.1` and `v0.30.1` are both `v0.30.1`,
/// and a nightly's version is its nightly's tag (`nightly_tag`).
pub(super) fn release_tag(pin: &str) -> String {
    let p = pin.trim();
    if let Some(tag) = nightly_tag(p) {
        return tag;
    }
    if p.starts_with('v') { p.to_string() } else { format!("v{p}") }
}

/// A nightly build's version as the tag of the pre-release it ships in:
/// `0.37.1-nightly.20261121+8fd8d68` is `nightly-2026-11-21`, and a day's
/// second, `0.37.1-nightly.20261121.2+…`, `nightly-2026-11-21.2`
/// (.github/workflows/nightly.yml). Anything else is `None`.
fn nightly_tag(version: &str) -> Option<String> {
    let pre = version.split('+').next()?.split_once("-nightly.")?.1;
    let (day, n) = match pre.split_once('.') {
        Some((day, n)) => (day, Some(n)),
        None => (pre, None),
    };
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    if day.len() != 8 || !digits(day) || n.is_some_and(|n| !digits(n)) {
        return None;
    }
    let mut tag = format!("nightly-{}-{}-{}", &day[..4], &day[4..6], &day[6..]);
    if let Some(n) = n {
        tag = format!("{tag}.{n}");
    }
    Some(tag)
}

/// The first half of installing toolchain `tag` from its release (under
/// `base`, `release::RELEASES` but in tests) on the host: the archive, its
/// `.sha256` and the `.sha256.sig` downloaded into a fresh directory, which
/// is kept for `toolchain_install_script`; printed: that directory, and the
/// two small files' exact bytes as hex (`od`, POSIX), for this toolchain to
/// check against its built-in release key. No signature is a missing
/// `sig` line, never a failure here: whether that is allowed is decided
/// where the key is.
pub(super) fn toolchain_fetch_script(tag: &str, target: &str, base: &str) -> String {
    format!(
        r#"set -e; PATH="$PATH:/usr/local/bin:/opt/homebrew/bin"
t={tag}; a="hale-$t-{target}.tar.gz"; u={base}"/$t/$a"
w=$(mktemp -d); trap 'rm -rf "$w"' EXIT
curl -fsSL -o "$w/$a" "$u"; curl -fsSL -o "$w/$a.sha256" "$u.sha256"
curl -fsSL -o "$w/$a.sha256.sig" "$u.sha256.sig" 2>/dev/null || rm -f "$w/$a.sha256.sig"
echo "staging $w"
printf 'sums '; od -An -v -tx1 "$w/$a.sha256" | tr -d ' \n'; echo
if [ -f "$w/$a.sha256.sig" ]; then printf 'sig '; od -An -v -tx1 "$w/$a.sha256.sig" | tr -d ' \n'; echo; fi
trap - EXIT"#,
        tag = sq(tag),
        base = sq(base.trim_end_matches('/')),
    )
}

/// The second half: the archive `toolchain_fetch_script` left in `staging`
/// held to `digest` (the sha256 the release signed, checked here, not
/// read from the host again), unpacked beside, and moved into place under
/// `$HOME/<TOOLCHAINS>/<tag>` whole, so a failed install leaves nothing
/// half there. The staging directory goes however it ends.
pub(super) fn toolchain_install_script(tag: &str, target: &str, staging: &str, digest: &str) -> String {
    format!(
        r#"set -e; PATH="$PATH:/usr/local/bin:/opt/homebrew/bin"
t={tag}; a="hale-$t-{target}.tar.gz"; w={staging}; trap 'rm -rf "$w"' EXIT
dest="$HOME/{TOOLCHAINS}/$t"
if command -v sha256sum >/dev/null 2>&1; then got=$(sha256sum "$w/$a" | awk '{{print $1}}'); else got=$(shasum -a 256 "$w/$a" | awk '{{print $1}}'); fi
if [ "$got" != {digest} ]; then echo "$a's sha256 is $got, not the release's {digest}" >&2; exit 1; fi
mkdir -p "$w/bin" "$(dirname "$dest")"; tar -xzf "$w/$a" -C "$w/bin"; chmod +x "$w/bin/hale"
rm -rf "$dest.new"; mkdir -p "$dest.new"; mv "$w/bin" "$dest.new/bin"; rm -rf "$dest"; mv "$dest.new" "$dest"
"$dest/bin/hale" --version | head -n 1"#,
        tag = sq(tag),
        staging = sq(staging),
        digest = sq(digest),
    )
}

/// Toolchain `tag` installed on the host `run` runs scripts on, from its
/// release under `base`: fetched there, its signed `.sha256` checked HERE
/// against `key` (this toolchain's built-in release key, never one fetched
/// beside the archive), then the archive held to that digest there and
/// installed. With no key built in, the sha256 alone, said. The answer is
/// the installed `hale --version` line and how the archive was checked.
pub(super) fn install_toolchain(
    run: &dyn Fn(&str) -> Result<String, String>,
    tag: &str,
    target: &str,
    base: &str,
    key: Option<&hale_verify::PublicKey>,
    allow_unsigned: bool,
) -> Result<(String, super::release::Checked), String> {
    let asset = format!("hale-{tag}-{target}.tar.gz");
    let said = run(&toolchain_fetch_script(tag, target, base))?;
    let field = |name: &str| said.lines().find_map(|l| l.strip_prefix(name).and_then(|r| r.strip_prefix(' '))).map(str::trim);
    let staging = field("staging").filter(|s| s.starts_with('/')).ok_or_else(|| format!("fetching {asset} left no staging directory"))?.to_string();
    let checked = (|| {
        let sums = field("sums").and_then(hale_verify::decode_hex).ok_or_else(|| format!("{asset}.sha256 did not come back"))?;
        let sig = match field("sig") {
            Some(h) => Some(hale_verify::decode_hex(h).ok_or_else(|| format!("{asset}.sha256.sig did not come back whole"))?),
            None => None,
        };
        super::release::check_sums(key, allow_unsigned, &asset, &sums, sig.as_deref())
    })();
    let (digest, checked) = match checked {
        Ok(c) => c,
        Err(why) => {
            // nothing of a refused release stays on the host
            let _ = run(&format!("rm -rf {}", sq(&staging)));
            return Err(why);
        }
    };
    let out = run(&toolchain_install_script(tag, target, &staging, &digest))?;
    Ok((out.lines().last().unwrap_or("").trim().to_string(), checked))
}

/// The organism's source at `revision` of `repo` in its tree on the target
/// (cloned once, fetched after): its manifest.
pub(super) fn source_script(organism: &str, repo: &str, revision: &str) -> String {
    format!(
        r#"set -e; d="{t}"; mkdir -p "$(dirname "$d")"
if [ -d "$d/.git" ]; then git -C "$d" fetch -q origin; else git clone -q {r} "$d"; fi
git -C "$d" -c advice.detachedHead=false checkout -q {v}
echo "manifest"; cat "$d/hale.toml""#,
        t = tree(organism),
        r = sq(repo),
        v = sq(revision)
    )
}

/// Whether `repo` names its repository by a path on the machine that
/// recorded it (git reads it as one): an absolute path, `./`, `../`, a
/// bare relative path, or a `file://` URL. A URL of any other scheme
/// (`https://`, `ssh://`, `git://`) and the scp-style `[user@]host:path`
/// (`git@host:org/repo`, a colon before any slash) name a repository a
/// host reaches on its own.
pub(super) fn is_local_path(repo: &str) -> bool {
    let r = repo.trim();
    if r.is_empty() {
        return false;
    }
    if let Some((scheme, _)) = r.split_once("://") {
        if !scheme.is_empty() && scheme.chars().all(|c| c.is_ascii_alphanumeric() || "+-.".contains(c)) {
            return scheme.eq_ignore_ascii_case("file");
        }
    }
    match (r.find(':'), r.find('/')) {
        (Some(colon), Some(slash)) => colon > slash,
        (Some(_), None) => false,
        _ => true,
    }
}

/// Whether a sapling repository that is a path reaches the host the
/// scripts run on (`at`): only when they run on this machine. Through a
/// pointer the path is on the person's machine, where the nursery was
/// added, and the habitat's own machine holds only its shipped mirror, so
/// even the habitat's own machine is reached by URL alone.
pub(super) fn path_reaches(at: &Target) -> bool {
    *at == Target::Here
}

/// Why `place` refuses a sapling whose repository is a path, on a host it
/// does not reach (`shown`): the host clones the repository itself.
pub(super) fn local_path_refusal(organism: &str, repo: &str, revision: &str, shown: &str) -> String {
    let commit = if revision.is_empty() { "<commit>" } else { revision };
    format!(
        "`{organism}`'s sapling repository is `{repo}`, a path on the machine that added its nursery, and {shown} clones the sapling's repository itself: a path on this machine reaches no other host. Push the commit and add the nursery as `<url>#<commit>` (`hale habitat nursery add https://…#{commit}`), then place again; a path places only on the machine it is on (`--host local`)"
    )
}

/// The manifest `source_script` printed.
pub(super) fn source(out: &str) -> String {
    out.split_once("manifest\n").map(|(_, b)| b).unwrap_or("").to_string()
}

/// The toolchain an organism declares it runs on (`[dna] toolchain` in its
/// manifest, as a codebase's `toolchain` is), or `None`.
pub(super) fn pinned_toolchain(manifest: &str) -> Option<String> {
    let t: toml::Table = toml::from_str(manifest).ok()?;
    t.get("dna")?.get("toolchain")?.as_str().map(str::to_string).filter(|s| !s.trim().is_empty())
}

/// The platform word `uname -s` answers for.
pub(super) fn platform_of(uname: &str) -> &'static str {
    match uname {
        "Linux" => "linux",
        "Darwin" => "macos",
        _ => "",
    }
}

/// The organism's tree under `home` on the target, spelled out.
fn tree_at(home: &str, organism: &str) -> String {
    format!("{home}/.local/share/hale/hosted/{organism}")
}

/// The organism's vault directory on the target, beside its tree: where the
/// secrets a host command reads are put for its run (mode 700, each entry
/// 600), and removed from when it ends.
fn vault_at(home: &str, organism: &str) -> String {
    format!("{}.vault", tree_at(home, organism))
}

/// One secret a host command reads: its vault entry (a family's: its
/// members' common prefix, `<entry>--`), the variable the command is handed
/// the entries' names in, and the entries handed (a family's members, in
/// their labels' order, `members`).
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Handed {
    pub name: String,
    pub entry: String,
    pub var: String,
    pub family: bool,
    /// declared `optional`: its readers do without it
    pub optional: bool,
    pub entries: Vec<String>,
}

impl Handed {
    /// The labels of a family's members handed, in order.
    pub(super) fn labels(&self) -> Vec<&str> {
        self.entries.iter().filter_map(|e| e.strip_prefix(self.entry.as_str())).collect()
    }
}

/// The secrets the seed declares with `host.<command>` among their readers
/// (a family's members not yet known: `members`).
pub(super) fn handed(declared: &BTreeMap<String, crate::dna::secrets::Declared>, command: &str, record_id: &str) -> Vec<Handed> {
    declared
        .iter()
        .filter(|(_, d)| d.hosts().contains(&command))
        .map(|(name, d)| {
            let entry = crate::dna::secrets::vault_entry(record_id, name);
            if d.family {
                Handed { name: name.clone(), entry: format!("{entry}--"), var: crate::dna::secrets::env_var(name), family: true, optional: d.optional, entries: Vec::new() }
            } else {
                Handed { name: name.clone(), entry: entry.clone(), var: crate::dna::secrets::env_var(name), family: false, optional: d.optional, entries: vec![entry] }
            }
        })
        .collect()
}

/// A family's members the vault holds (`held`, as `habitat_vault` read it
/// for its prefix `prefix`), each a value under a label, in the labels' order.
pub(super) fn members(held: &BTreeMap<String, Option<String>>, prefix: &str) -> Vec<String> {
    held.iter().filter(|(e, v)| v.is_some() && e.strip_prefix(prefix).is_some_and(crate::dna::secrets::label_ok)).map(|(e, _)| e.clone()).collect()
}

/// What a run is handed of `secrets`, given what the habitat's vault holds
/// (`held`, as `habitat_vault` read their entries): the secrets handed (a
/// family with every member it holds; an optional family with none, and a
/// required one an uninstall goes on without, handed EMPTY: its variable
/// set, so a reader tells "none handed over" from "not declared"), a line
/// per secret it does without (an optional slot unset, never handed; on an
/// uninstall, a required one the vault lacks), and the refusal an install
/// meets for a required secret the vault lacks (a slot no person filled, a
/// family with no member, a drawn secret never drawn). An uninstall is never
/// refused for a missing secret.
pub(super) fn settle(mut secrets: Vec<Handed>, held: &BTreeMap<String, Option<String>>, install: bool, organism: &str) -> (Vec<Handed>, Vec<String>, Option<String>) {
    let mut kept = Vec::new();
    let mut skipped = Vec::new();
    let mut unset = Vec::new();
    for h in secrets.iter_mut() {
        if h.family {
            h.entries = members(held, &h.entry);
        }
        let present = if h.family { !h.entries.is_empty() } else { matches!(held.get(&h.entry), Some(Some(_))) };
        if present {
            kept.push(h.clone());
            continue;
        }
        let remedy = if h.family {
            format!("`hale habitat organism {organism} dna secret set {} --member <label>`", h.name)
        } else {
            format!("`hale habitat organism {organism} dna secret set {}` for a slot, `hale habitat organism {organism} dna upgrade` for a drawn one", h.name)
        };
        if h.optional || !install {
            let why = if h.optional { "optional" } else { "the uninstall goes on without it" };
            if h.family {
                skipped.push(format!("{}: a family with no member ({why}), handed empty", h.name));
                kept.push(h.clone());
            } else {
                skipped.push(format!("{}: unset ({why}), not handed", h.name));
            }
        } else if h.family {
            unset.push(format!("{} (a family with no member: {remedy})", h.name));
        } else {
            unset.push(format!("{} (unset: {remedy})", h.name));
        }
    }
    let refusal = (!unset.is_empty()).then(|| format!("it reads secrets the habitat's vault does not hold: {}", unset.join(", ")));
    (kept, skipped, refusal)
}

/// The script that writes one entry into the vault directory `vault` on the
/// target, its value on stdin: the directory made 700 and the entry 600
/// before a byte is written.
pub(super) fn vault_put_script(vault: &str, entry: &str) -> String {
    format!("umask 077; mkdir -p {d} && chmod 700 {d} && cat > {f} && chmod 600 {f}", d = sq(vault), f = sq(&format!("{vault}/{entry}")))
}

/// The variable a host command is handed the habitat's name in, as an
/// organism's services are (`dna::HABITAT_NAME_ENV`).
const HABITAT_NAME_ENV: &str = "HALE_DNA_HABITAT_NAME";

/// The habitat a host command is run for: the one this machine's pointer
/// names when there is one, else this machine's own.
fn habitat_name() -> String {
    super::remote::pointer().and_then(|p| p["name"].as_str().filter(|n| !n.is_empty()).map(str::to_string)).unwrap_or_else(super::habitat_label)
}

/// The command run on the target, in the organism's tree at `dir`: handed
/// the habitat's name (`HALE_DNA_HABITAT_NAME`, `habitat`; none when it is
/// empty), what of the host's memory the habitat holds
/// (`HALE_DNA_HOST_RESERVED_BYTES`, `reserved`; `reserved.rs`),
/// `HALE_VAULT_DIR` (`vault`) and each secret's
/// `HALE_SECRET_<NAME>` through `env`, which sudo keeps where it resets the
/// inherited environment; the entries (written before) removed however it
/// ends, and the directory with them once empty; `sudo` with the
/// provisioned `hale` by its path when the command needs root.
#[allow(clippy::too_many_arguments)]
pub(super) fn run_script(dir: &str, argv: &[String], hale: &str, root: bool, sudo: &str, habitat: &str, revision: &str, reserved: u64, vault: &str, secrets: &[Handed]) -> String {
    let mut words: Vec<String> = argv.iter().map(|a| sq(a)).collect();
    if argv.first().map(String::as_str) == Some("hale") {
        words[0] = sq(hale);
    }
    let run = words.join(" ");
    let mut vars: Vec<String> = Vec::new();
    if !habitat.is_empty() {
        vars.push(sq(&format!("{HABITAT_NAME_ENV}={habitat}")));
    }
    // the revision the command's source is at (the sapling's pinned
    // commit): a command that fetches a published build of itself names it
    if !revision.is_empty() {
        vars.push(sq(&format!("HALE_DNA_REVISION={revision}")));
    }
    vars.push(sq(&format!("{}={reserved}", super::reserved::RESERVED_ENV)));
    let trap = if secrets.is_empty() {
        String::new()
    } else {
        // an entry's name is the vault's (letters, digits, `-`, `_`): safe as
        // a word; a family's variable holds its members' entries, one a line
        let files = secrets.iter().flat_map(|h| &h.entries).map(|e| format!("\"$vd\"/{e}")).collect::<Vec<_>>().join(" ");
        vars.push(sq(&format!("HALE_VAULT_DIR={vault}")));
        vars.extend(secrets.iter().map(|h| sq(&format!("{}={}", h.var, h.entries.join("\n")))));
        format!("vd={}; trap 'rm -f {files}; rmdir \"$vd\" 2>/dev/null' EXIT; ", sq(vault))
    };
    let env = format!("env {} ", vars.join(" "));
    format!(
        r#"cd {t} || exit 1; {trap}{s}{env}{run}"#,
        t = sq(dir),
        s = if root { format!("{sudo} ") } else { String::new() },
    )
}

/// What the plan says of the habitat's share of `host`'s memory: its own
/// services' limits (`own`) and its organisms' allocations' there.
/// What the habitat holds of a host's memory: its containers' limits there
/// (`own`, `organisms`), or, where docker runs in a VM (`vm`, a Mac's), the
/// whole VM when it is more, since the Mac gives the VM all of it.
pub(super) fn reserved_total(own: u64, organisms: u64, vm: u64) -> u64 {
    (own + organisms).max(vm)
}

fn reserve_line(host: &str, own: u64, organisms: u64, vm: u64) -> String {
    use super::reserved::{mib, RESERVED_ENV};
    let total = reserved_total(own, organisms, vm);
    if vm > own + organisms {
        return format!("{} on {host}: the VM docker runs in there, which holds the habitat's containers ({} of their limits), handed as {RESERVED_ENV}={total}", mib(vm), mib(own + organisms));
    }
    let what = match (own > 0, organisms > 0) {
        (false, false) => format!("the habitat runs nothing on {host} that declares a memory limit"),
        (true, false) => format!("{} on {host}: the habitat's own services' memory limits", mib(total)),
        (false, true) => format!("{} on {host}: the memory limits of its organisms' allocations there", mib(total)),
        (true, true) => format!("{} on {host}: the habitat's own services' memory limits ({}) and its organisms' allocations' there ({})", mib(total), mib(own), mib(organisms)),
    };
    format!("{what}, handed as {RESERVED_ENV}={total}")
}

/// The script that says, of each of `entries` in the vault directory
/// `dir`, whether it holds a value (`missing <entry>`, or `entry <entry>
/// <bytes>`) and, with `values`, the value itself right after its line. An
/// entry ending in `--` is a family's prefix: each entry under it is said.
pub(super) fn vault_script(dir: &str, entries: &[String], values: bool) -> String {
    let list = entries.iter().map(|e| sq(e)).collect::<Vec<_>>().join(" ");
    format!(
        r#"d={d}; say() {{ f="$d/$1"; if [ -s "$f" ]; then echo "entry $1 $(wc -c < "$f" | tr -d ' ')"; {cat}else echo "missing $1"; fi; }}; for n in {list}; do case "$n" in *--) for m in "$d/$n"*; do [ -f "$m" ] && say "${{m##*/}}"; done;; *) say "$n";; esac; done; true"#,
        d = sq(dir),
        cat = if values { r#"cat "$f"; "# } else { "" },
    )
}

/// What `vault_script` printed: each entry's value (`None` when the vault
/// holds none; `Some("")` for one present when values were not asked).
pub(super) fn vault_said(out: &str, values: bool) -> Result<BTreeMap<String, Option<String>>, String> {
    let mut got = BTreeMap::new();
    let mut rest = out;
    while !rest.is_empty() {
        let (line, after) = rest.split_once('\n').unwrap_or((rest, ""));
        rest = after;
        if let Some(n) = line.strip_prefix("missing ") {
            got.insert(n.to_string(), None);
        } else if let Some(e) = line.strip_prefix("entry ") {
            let (n, len) = e.rsplit_once(' ').ok_or("the vault said something unreadable")?;
            let len: usize = len.parse().map_err(|_| "the vault said something unreadable".to_string())?;
            if values {
                let value = rest.get(..len).ok_or("the vault's answer ended early")?;
                rest = &rest[len..];
                got.insert(n.to_string(), Some(value.to_string()));
            } else {
                got.insert(n.to_string(), Some(String::new()));
            }
        } else if !line.is_empty() {
            return Err("the vault said something unreadable".to_string());
        }
    }
    Ok(got)
}

/// The habitat's vault, asked of `entries`: on its machine over the
/// person's login when this machine points at a habitat elsewhere, else
/// this machine's own (`HALE_VAULT_DIR`, else the cache's). A value is read
/// into memory alone.
fn habitat_vault(entries: &[String], values: bool) -> Result<BTreeMap<String, Option<String>>, String> {
    if entries.is_empty() {
        return Ok(BTreeMap::new());
    }
    if let Some(p) = super::remote::pointer() {
        let out = super::remote::vault_on_machine(&p, |dir| vault_script(dir, entries, values))?;
        return vault_said(&out, values);
    }
    let dir = crate::dna::vault_local_dir().ok_or("the vault is served over HTTP (HALE_VAULT_ADDR): a host command is handed a secret from a local vault alone")?;
    let mut got = BTreeMap::new();
    // a family's prefix asks for each entry under it
    let mut asked: Vec<String> = Vec::new();
    for e in entries {
        if e.ends_with("--") {
            let listed = std::fs::read_dir(&dir).map(|r| r.filter_map(|d| d.ok()).filter_map(|d| d.file_name().to_str().map(str::to_string)).filter(|n| n.starts_with(e.as_str())).collect::<Vec<_>>()).unwrap_or_default();
            asked.extend(listed);
        } else {
            asked.push(e.clone());
        }
    }
    for e in &asked {
        let v = std::fs::read(dir.join(e)).ok().filter(|b| !b.is_empty());
        let v = match v {
            None => None,
            Some(b) => Some(if values { String::from_utf8(b).map_err(|_| format!("the vault's {e} is not text"))? } else { String::new() }),
        };
        got.insert(e.clone(), v);
    }
    Ok(got)
}

/// The name the habitat's rows give its own machine (an allocation's host,
/// a placement's): `--host local` places there.
pub(super) const LOCAL: &str = "local";

/// Whether `name` names the habitat's own machine: `local` when the habitat
/// runs on this one, or the name it is reached by, whole or by its first
/// label (`rack-a` for `rack-a.lan`):
/// the pointer's host when the habitat runs on another machine (`up
/// --host`), else the habitat's address where it runs, or this machine's
/// own hostname for a habitat on this one.
pub(super) fn names_own_machine(name: &str, pointer: Option<&serde_json::Value>) -> bool {
    // `local` is the machine the person types on: the habitat's own only
    // when the habitat runs on it
    if name == LOCAL {
        return pointer.is_none();
    }
    let mut names: Vec<String> = Vec::new();
    match pointer.and_then(|p| p["host"].as_str()).filter(|h| !h.is_empty()) {
        Some(h) => names.push(h.to_string()),
        None => {
            let at = super::habitat_address();
            if at != "127.0.0.1" && at != "localhost" {
                names.push(at);
            }
            if let Some(h) = this_hostname() {
                names.push(h);
            }
        }
    }
    names_one_of(name, &names)
}

/// Whether `name` is one of `names`, whole or by its first label (a bare
/// name never matches a dotted one's later labels).
fn names_one_of(name: &str, names: &[String]) -> bool {
    names.iter().any(|n| n.eq_ignore_ascii_case(name) || (!name.contains('.') && n.split('.').next().is_some_and(|l| l.eq_ignore_ascii_case(name))))
}

fn this_hostname() -> Option<String> {
    let out = std::process::Command::new("hostname").output().ok()?;
    let h = String::from_utf8_lossy(&out.stdout).trim().to_string();
    (out.status.success() && !h.is_empty()).then_some(h)
}

/// The host `name` as the habitat's rows call it. `local` is the machine
/// the person types on: the habitat's own (`local` in its rows) when the
/// habitat runs here; through a pointer, the host the habitat added that is
/// this machine (`this_machine_host`), refused, naming the one `host add`
/// that makes it one, when there is none. Any other name: a host the
/// habitat added, by that name; else `local` when it names the habitat's
/// own machine (`names_own_machine`); else `name` as given (refused where
/// it is used).
pub(super) fn host_key(name: &str, pointer: Option<&serde_json::Value>, hosts: impl FnOnce() -> Result<Vec<serde_json::Value>, String>) -> Result<String, String> {
    if name == LOCAL && pointer.is_none() {
        return Ok(LOCAL.to_string());
    }
    let rows = hosts()?;
    if name == LOCAL {
        return this_machine_host(&rows, is_this_machine).ok_or_else(|| not_a_host_here(pointer));
    }
    if rows.iter().any(|h| h["name"] == name) {
        return Ok(name.to_string());
    }
    Ok(if names_own_machine(name, pointer) { LOCAL.to_string() } else { name.to_string() })
}

/// The host the habitat added that is this machine (`here` says whether an
/// address is one of this machine's), by its name: the first `ready` row
/// whose address resolves to one, `None` for none.
pub(super) fn this_machine_host(rows: &[serde_json::Value], here: impl Fn(&str) -> bool) -> Option<String> {
    rows.iter()
        .filter(|h| h["state"] == "ready")
        .find(|h| here(h["address"].as_str().filter(|a| !a.is_empty()).or(h["name"].as_str()).unwrap_or("")))
        .and_then(|h| h["name"].as_str().map(str::to_string))
}

/// Whether `address` (a name or an IP) resolves to an address of this
/// machine's own, the loopback aside: one a socket here can bind.
pub(super) fn is_this_machine(address: &str) -> bool {
    use std::net::ToSocketAddrs;
    let Ok(addrs) = (address, 0u16).to_socket_addrs() else { return false };
    addrs.into_iter().any(|a| !a.ip().is_loopback() && std::net::UdpSocket::bind((a.ip(), 0)).is_ok())
}

/// Why `--host local` has nowhere to go: this machine points at a habitat
/// on another and is no host of it yet.
fn not_a_host_here(pointer: Option<&serde_json::Value>) -> String {
    let at = pointer.and_then(|p| p["host"].as_str()).unwrap_or("another machine");
    format!(
        "`local` is this machine, and it is no host of the habitat, which runs on {at}: join it once, from here, by a name {at} reaches it at (`hale habitat host join <this machine's name>`: the habitat reaches it on its services' ports, never logs in), and `--host local` places here; `--host {at}` is the habitat's own machine"
    )
}

/// Where a host command's scripts run: over the person's own SSH login to
/// a host, or here, with `sh`, when the host is the habitat's own machine
/// and the habitat runs on this one. The scripts are the same either way.
#[derive(Debug, Clone, PartialEq)]
pub(super) enum Target {
    Ssh { host: String, user: Option<String>, port: Option<u16> },
    Here,
}

impl Target {
    /// What `--host <host>` names: `local`, the habitat's own machine
    /// (`local_with`); else a host the habitat added (`hosts`, read only
    /// then), `ready`, over the login to it.
    pub(super) fn of(host: &str, pointer: Option<&serde_json::Value>, hosts: impl FnOnce() -> Result<Vec<serde_json::Value>, String>) -> Result<Target, String> {
        if host == LOCAL {
            return Ok(Target::local_with(pointer));
        }
        let row = hosts()?.into_iter().find(|h| h["name"] == host).ok_or_else(|| format!("`{host}` is no host of the habitat (`hale habitat host add {host}`; the habitat's own machine is `--host {LOCAL}`, or its own name)"))?;
        if row["state"] != "ready" {
            return Err(format!("`{host}` is {}, not ready (`hale habitat host probe {host}`)", row["state"].as_str().unwrap_or("unknown")));
        }
        // the host is this machine (a person placing on their own): its
        // scripts run here, with no SSH to oneself
        if pointer.is_some() && this_machine_host(std::slice::from_ref(&row), is_this_machine).is_some() {
            return Ok(Target::Here);
        }
        // a machine that joined from itself is reached by no one's login:
        // its scripts run there, from it
        if row["provider"] == "joined" {
            return Err(format!("`{host}` joined the habitat from itself, and nothing logs in there: run this on {host} (`--host local` there)"));
        }
        let port = row["port"].as_u64().and_then(|n| u16::try_from(n).ok()).filter(|n| *n > 0);
        Ok(Target::Ssh { host: host.to_string(), user: None, port })
    }

    /// The habitat's own machine: this one, unless this machine points at
    /// a habitat on another (`pointer`), reached over the pointer's login.
    pub(super) fn local_with(pointer: Option<&serde_json::Value>) -> Target {
        match pointer {
            None => Target::Here,
            Some(p) => Target::Ssh {
                host: p["host"].as_str().unwrap_or("").to_string(),
                user: p["user"].as_str().filter(|u| !u.is_empty()).map(str::to_string),
                port: p["ssh_port"].as_u64().and_then(|n| u16::try_from(n).ok()).filter(|n| *n > 0),
            },
        }
    }

    /// The habitat's own machine, as this machine finds it.
    pub(super) fn local() -> Target {
        Target::local_with(super::remote::pointer().as_ref())
    }

    /// How a line says the scripts get there.
    pub(super) fn how(&self) -> &'static str {
        match self {
            Target::Ssh { .. } => "over your SSH login",
            Target::Here => "on this machine",
        }
    }

    /// A script of the habitat's whose last line is its outcome (`readings`:
    /// `hale-node: …`), made with the `sudo` that suits the run: the outcome,
    /// or why it failed.
    pub(super) fn outcome(&self, script: impl Fn(&str) -> String) -> Result<String, String> {
        match self {
            Target::Ssh { host, user, port } => super::remote::login_script(host, user.as_deref(), *port, script),
            Target::Here => super::readings::run_here(&script(super::readings::sudo_word(std::io::IsTerminal::is_terminal(&std::io::stdin())))),
        }
    }

    /// The command that runs `script` there: `ssh` (`-tt` at a terminal),
    /// or `sh -c` here, without this process's `HALE_*` and `LOTUS_*`
    /// variables (a login there starts without them, and the habitat's vault
    /// directory is no command's).
    fn command(&self, script: &str, terminal: bool) -> Command {
        match self {
            Target::Ssh { host, user, port } => {
                let mut c = Command::new("ssh");
                if let Some(cfg) = std::env::var("HALE_HABITAT_SSH_CONFIG").ok().filter(|v| !v.is_empty()) {
                    c.args(["-F", &cfg]);
                }
                c.args(["-o", "BatchMode=yes"]);
                // the vault values a placement sends travel this connection:
                // post-quantum key exchange only, as the provider's own
                c.args(["-o", &format!("KexAlgorithms={}", super::remote::pq_kex())]);
                // a fresh connection: a shared master keeps the exchange
                // it negotiated, whatever this one pins
                c.args(["-o", "ControlPath=none"]);
                if terminal {
                    c.arg("-tt");
                }
                if let Some(p) = port {
                    c.args(["-p", &p.to_string()]);
                }
                if let Some(u) = user {
                    c.args(["-l", u]);
                }
                c.arg(host).arg(super::remote::posix(script));
                c
            }
            Target::Here => {
                let mut c = Command::new("sh");
                c.args(["-c", script]);
                for (k, _) in std::env::vars_os() {
                    if k.to_str().is_some_and(|k| k.starts_with("HALE_") || k.starts_with("LOTUS_")) {
                        c.env_remove(k);
                    }
                }
                c
            }
        }
    }

    /// `script` run there, with `stdin` handed to it when given (never at a
    /// terminal), else at a terminal when this is one (sudo asks there). Its
    /// output, or why it failed.
    fn run(&self, script: &str, stdin: Option<&str>, terminal: bool) -> Result<String, String> {
        use std::io::Write;
        let (prog, at) = match self {
            Target::Ssh { host, .. } => ("ssh", format!("on {host}")),
            Target::Here => ("sh", "here".to_string()),
        };
        let mut c = self.command(script, terminal);
        if terminal {
            let st = c.stdin(Stdio::inherit()).stdout(Stdio::inherit()).stderr(Stdio::inherit()).status().map_err(|e| format!("{prog}: {e}"))?;
            return if st.success() { Ok(String::new()) } else { Err(format!("it failed {at} (exit {})", st.code().unwrap_or(-1))) };
        }
        let mut child = c.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().map_err(|e| format!("{prog}: {e}"))?;
        if let (Some(text), Some(mut w)) = (stdin, child.stdin.take()) {
            w.write_all(text.as_bytes()).map_err(|e| format!("{prog}: {e}"))?;
        }
        let out = child.wait_with_output().map_err(|e| format!("{prog}: {e}"))?;
        if out.status.success() {
            Ok(String::from_utf8_lossy(&out.stdout).into_owned())
        } else {
            let err = String::from_utf8_lossy(&out.stderr);
            Err(err.lines().filter(|l| !l.trim().is_empty()).last().unwrap_or("it failed and said nothing").to_string())
        }
    }

    /// `script`, which runs a command under the login's sudo (`auth.sudo()`
    /// in it), run there as `auth` says: with no password needed, as `run`
    /// runs it (at a terminal, over `ssh -tt`); with one, the password
    /// handed as the first line of its stdin, which `sudo::FED` reads
    /// whole and no further, with no remote terminal to echo it back; its
    /// output shown as it comes, and what is typed here after it forwarded
    /// to the script's own stdin.
    fn run_as_root(&self, script: &str, auth: &Auth, terminal: bool) -> Result<String, String> {
        match auth {
            Auth::AsEver => self.run(script, None, terminal),
            Auth::Fed(pw) => self.fed(script, pw, true).map(|_| String::new()),
        }
    }

    /// Whether `pw` is the login's sudo password there (`sudo::CHECK`, which
    /// leaves no ticket): `false` for a wrong one, an error for any other
    /// refusal.
    fn check_password(&self, pw: &super::sudo::Password) -> Result<bool, String> {
        match self.fed(super::sudo::CHECK, pw, false) {
            Ok(_) => Ok(true),
            Err(said) if super::sudo::wrong_password(&said) => Ok(false),
            Err(said) => Err(said.lines().filter(|l| !l.trim().is_empty()).last().unwrap_or("sudo refused and said nothing").to_string()),
        }
    }

    /// `script` run there with `pw` as the first line of its stdin: its
    /// output shown and this terminal's input forwarded after the password
    /// (`shown`), else read back. Its output, or what it said failing (all
    /// of its error output when it was read back).
    fn fed(&self, script: &str, pw: &super::sudo::Password, shown: bool) -> Result<String, String> {
        use std::sync::atomic::{AtomicBool, Ordering};
        let (prog, at) = match self {
            Target::Ssh { host, .. } => ("ssh", format!("on {host}")),
            Target::Here => ("sh", "here".to_string()),
        };
        let mut c = self.command(script, false);
        c.stdin(Stdio::piped());
        if shown {
            c.stdout(Stdio::inherit()).stderr(Stdio::inherit());
        } else {
            c.stdout(Stdio::piped()).stderr(Stdio::piped());
        }
        let mut child = c.spawn().map_err(|e| format!("{prog}: {e}"))?;
        let mut w = child.stdin.take().ok_or_else(|| format!("{prog}: no stdin"))?;
        pw.feed(&mut w).map_err(|e| format!("{prog}: {e}"))?;
        if !shown {
            drop(w);
            let out = child.wait_with_output().map_err(|e| format!("{prog}: {e}"))?;
            return if out.status.success() {
                Ok(String::from_utf8_lossy(&out.stdout).into_owned())
            } else if out.status.code() == Some(255) && prog == "ssh" {
                Err(format!("ssh did not connect {at}: {}", String::from_utf8_lossy(&out.stderr).trim()))
            } else {
                Err(String::from_utf8_lossy(&out.stderr).into_owned())
            };
        }
        // what is typed here goes on to the script, until it ends
        let stop = std::sync::Arc::new(AtomicBool::new(false));
        let forwarding = {
            let stop = stop.clone();
            std::thread::spawn(move || {
                let mut buf = [0u8; 4096];
                while !stop.load(Ordering::Relaxed) {
                    let mut pfd = libc::pollfd { fd: 0, events: libc::POLLIN, revents: 0 };
                    // SAFETY: one valid pollfd
                    let n = unsafe { libc::poll(&mut pfd, 1, 200) };
                    if n < 0 && std::io::Error::last_os_error().kind() != std::io::ErrorKind::Interrupted {
                        break;
                    }
                    if n <= 0 || stop.load(Ordering::Relaxed) {
                        continue;
                    }
                    // SAFETY: `buf` is valid for its length
                    let r = unsafe { libc::read(0, buf.as_mut_ptr().cast(), buf.len()) };
                    if r <= 0 || std::io::Write::write_all(&mut w, &buf[..r as usize]).is_err() {
                        break;
                    }
                }
            })
        };
        let st = child.wait().map_err(|e| format!("{prog}: {e}"));
        stop.store(true, Ordering::Relaxed);
        let _ = forwarding.join();
        let st = st?;
        if st.success() {
            Ok(String::new())
        } else {
            Err(format!("it failed {at} (exit {})", st.code().unwrap_or(-1)))
        }
    }
}

/// How a script that needs the login's sudo gets it there.
pub(super) enum Auth {
    /// sudo needs no password there: the script's `sudo` runs as ever
    AsEver,
    /// the person's password, asked for here and handed over the run's stdin
    Fed(super::sudo::Password),
}

impl Auth {
    /// The sudo the script runs its command under.
    pub(super) fn sudo(&self) -> &'static str {
        match self {
            Auth::AsEver => "sudo",
            Auth::Fed(_) => super::sudo::FED,
        }
    }
}

/// `script` (which runs under `sudo`) made one command under that sudo:
/// a script that calls sudo more than once (apt-get's update, then its
/// install) is handed one password line, which one sudo reads.
pub(super) fn under_one_sudo(sudo: &str, script: impl Fn(&str) -> String) -> String {
    if sudo == super::sudo::FED {
        format!("{sudo} sh -c {}", sq(&script("")))
    } else {
        script(sudo)
    }
}

/// The login's sudo on `shown` (reached by `at`), settled before a script
/// that needs it runs there: asked whether it needs a password, over the
/// same login; at a terminal the password asked for here, naming `login`
/// (`user@host`), and checked (a wrong one asked again, `sudo::TRIES`
/// times); off a terminal a password needed is refused at once.
fn sudo_for(at: &Target, login: &str, shown: &str, tty: bool) -> Result<Auth, String> {
    use super::sudo::{decide, needs, Decision};
    let said = at.run(super::sudo::PROBE, None, false).map_err(|w| format!("asking {shown} whether its sudo needs a password: {w}"))?;
    match decide(needs(&said), tty, login, shown) {
        Decision::AsEver => Ok(Auth::AsEver),
        Decision::Refuse(why) => Err(why),
        Decision::Ask => {
            for _ in 0..super::sudo::TRIES {
                let pw = super::sudo::ask(&format!("sudo password for {login}: "))?;
                if at.check_password(&pw).map_err(|w| format!("sudo on {shown} refused {login}: {w}"))? {
                    return Ok(Auth::Fed(pw));
                }
                eprintln!("that is not {login}'s sudo password");
            }
            Err(format!("sudo on {shown} refused {login}'s password {} times: nothing was run there", super::sudo::TRIES))
        }
    }
}

/// `hale habitat organism place|unplace <organism> <command> --host <h> [--id <id>] [--plan]`,
/// and `unplace … --forget` (GH #2463).
pub(super) fn place(args: &[String], install: bool) -> std::process::ExitCode {
    use std::process::ExitCode;
    let verb = if install { "place" } else { "unplace" };
    let usage = format!("usage: hale habitat organism {verb} <organism> <command> --host <host>|local [--id <id>] [--plan]{}", if install { "" } else { " [--forget]" });
    let (Some(organism), Some(name)) = (args.first().filter(|a| !a.starts_with('-')), args.get(1).filter(|a| !a.starts_with('-'))) else {
        eprintln!("{usage}");
        return ExitCode::from(2);
    };
    let (mut host, mut id, mut plan, mut forget) = (None, None, false, false);
    let mut i = 2;
    while i < args.len() {
        match (args[i].as_str(), args.get(i + 1)) {
            ("--host", Some(h)) => {
                host = Some(h.clone());
                i += 2;
            }
            ("--id", Some(v)) => {
                id = Some(v.clone());
                i += 2;
            }
            ("--plan", _) => {
                plan = true;
                i += 1;
            }
            ("--forget", _) if !install => {
                forget = true;
                i += 1;
            }
            _ => {
                eprintln!("{usage}");
                return ExitCode::from(2);
            }
        }
    }
    let Some(host) = host else {
        eprintln!("{usage}");
        return ExitCode::from(2);
    };
    if forget {
        return match forget_placement(organism, name, &host, id.as_deref(), plan) {
            Ok(()) => ExitCode::SUCCESS,
            Err(why) => {
                eprintln!("hale habitat organism unplace {organism} {name}: {why}");
                ExitCode::from(1)
            }
        };
    }
    match place_lines(organism, name, &host, id.as_deref(), plan, install) {
        Ok(()) => ExitCode::SUCCESS,
        Err(why) => {
            eprintln!("hale habitat organism {verb} {organism} {name}: {why}");
            ExitCode::from(1)
        }
    }
}

/// GH #2463: `unplace --forget`: the record's row of a placement the
/// habitat can no longer reach (one on `local` made where the habitat once
/// ran, a host gone), removed without running anything on its host. The
/// host is taken as the record names it, unresolved, since resolving it is
/// what fails; a service still running there is the person's to stop.
fn forget_placement(organism: &str, command: &str, host: &str, id: Option<&str>, plan: bool) -> Result<(), String> {
    let id = id.map(str::to_string).unwrap_or_else(|| host.split('.').next().unwrap_or(host).to_string());
    if plan {
        println!("{:<8}{organism}'s `{command}` {id} on {host} forgotten in the habitat's record; nothing runs on {host}", "unplace");
        return Ok(());
    }
    super::placements::record(organism, command, host, &id, "", "", "", "", ("", ""), false)?;
    println!("{:<8}nothing was run on {host}: a service of it still running there is yours to stop", "note");
    Ok(())
}

fn rows(member: &str, field: &str) -> Result<Vec<serde_json::Value>, String> {
    let v = super::sapling::head_call(member, serde_json::json!({ "limit": 500 }))?;
    Ok(v[field].as_str().and_then(|t| serde_json::from_str(t).ok()).unwrap_or_default())
}

pub(super) fn place_lines(organism: &str, name: &str, host: &str, id: Option<&str>, plan: bool, install: bool) -> Result<(), String> {
    // the organism, its sapling's source, and the target host, as the head knows them
    let index = super::sapling::head_call("Commands::index", serde_json::json!({ "limit": 500 }))?;
    let organisms: Vec<serde_json::Value> = index["organisms"].as_str().and_then(|t| serde_json::from_str(t).ok()).unwrap_or_default();
    let key = organisms.iter().find(|o| o["name"] == organism).and_then(|o| o["key"].as_str()).map(|k| k[..12.min(k.len())].to_string()).ok_or_else(|| format!("the habitat grafted no organism `{organism}`"))?;
    let sapling = rows("Commands::saplings", "saplings")?.into_iter().find(|s| s["name"] == organism).ok_or_else(|| format!("`{organism}` was not grafted from a sapling the habitat pins: a host command runs the organism's source at its sapling's pinned revision"))?;
    let (repo, revision) = (sapling["repo"].as_str().unwrap_or("").to_string(), sapling["revision"].as_str().unwrap_or("").to_string());
    // the tree that revision is, recorded with the placement: an upgrade
    // re-places what was placed at another
    let digest = sapling["digest"].as_str().unwrap_or("").to_string();
    // where its scripts run: the habitat's own machine (`local`) here or
    // over the pointer's login, any other host over the login to it
    // the habitat's own machine by any name it answers to is `local`
    let host = &host_key(host, super::remote::pointer().as_ref(), || rows("Commands::hosts", "hosts"))?;
    let host = host.as_str();
    let at = Target::of(host, super::remote::pointer().as_ref(), || rows("Commands::hosts", "hosts"))?;
    // the host as a person knows it: the habitat's own machine by its name
    let shown = super::shown_host(host);
    let id = id.map(str::to_string).unwrap_or_else(|| shown.split('.').next().unwrap_or(&shown).to_string());

    // the host clones the sapling's repository itself (`source_script`): a
    // path reaches none but the machine it is on, so refused before
    // anything runs there (`organism upgrade`'s re-place comes here too).
    // `unplace` goes on: a placed command's tree is there already, and
    // only fetches.
    if install && is_local_path(&repo) && !path_reaches(&at) {
        return Err(local_path_refusal(organism, &repo, &revision, &shown));
    }

    let tty = std::io::IsTerminal::is_terminal(&std::io::stdin());

    // what the host is, read before anything is touched
    super::progress(&format!("reading what {shown} is, {}", at.how()));
    let f = facts(&at.run(&facts_script(), None, false)?);
    if f.home.is_empty() {
        return Err(format!("{shown} named no home for your login"));
    }
    let release = release_target(&f.os, &f.arch).ok_or_else(|| format!("{shown} is {} {}, for which hale builds no release", f.os, f.arch))?;
    // the login, as its sudo asks for its password
    let login = if f.user.is_empty() { format!("your login on {shown}") } else { format!("{}@{shown}", f.user) };
    // the login's sudo, settled once, when it is first needed
    let mut auth: Option<Auth> = None;

    // what any toolchain builds with: installed first, since the source needs git
    let (missing, packages) = missing_packages(&f).map_err(|w| format!("{shown}: {w}"))?;
    let builds = if packages.is_empty() {
        format!("{:<8}git, curl, tar, clang, OpenSSL and zlib are on {shown}", "builds")
    } else {
        let (pkg, path) = f.pkg.clone().unwrap_or_default();
        let via = if pkg == "brew" { "Homebrew".to_string() } else { format!("{pkg}, through your sudo") };
        if plan {
            let line = format!("{:<8}{shown} lacks {}: would install {} with {via}", "builds", missing.join(", "), packages.join(" "));
            if missing.iter().any(|m| m == "git") {
                println!("{line}");
                println!("{:<8}the rest of the plan reads {organism}'s source on {shown}, which needs git there first", "note");
                return Ok(());
            }
            line
        } else if pkg == "brew" {
            super::progress(&format!("installing {} on {shown} with {via}", packages.join(" ")));
            at.run(&packages_script(&pkg, &path, &packages, "sudo"), None, false)?;
            format!("{:<8}{} installed on {shown} with {via}", "builds", packages.join(" "))
        } else {
            let a = sudo_for(&at, &login, &shown, tty).map_err(|why| format!("{shown} lacks {}, which installing needs your sudo for: {why}", missing.join(", ")))?;
            super::progress(&format!("installing {} on {shown} with {via}", packages.join(" ")));
            at.run_as_root(&under_one_sudo(a.sudo(), |sudo| packages_script(&pkg, &path, &packages, sudo)), &a, tty)?;
            auth = Some(a);
            format!("{:<8}{} installed on {shown} with {via}", "builds", packages.join(" "))
        }
    };

    // its source on the target: the declaration and the toolchain it pins
    super::progress(&format!("fetching {organism}'s source at {revision} on {shown}"));
    let manifest = source(&at.run(&source_script(organism, &repo, &revision), None, false)?);
    let commands = host_commands(&manifest)?;
    let cmd = commands.get(name).ok_or_else(|| format!("{organism} declares no host command `{name}` at {revision} ([dna.host.{name}]{})", if commands.is_empty() { String::new() } else { format!("; it declares {}", commands.keys().cloned().collect::<Vec<_>>().join(", ")) }))?;
    let platform = platform_of(&f.os);
    if !cmd.platforms.is_empty() && !cmd.platforms.iter().any(|x| x == platform) {
        return Err(format!("`{name}` runs on {}; {shown} is {}", cmd.platforms.join(" and "), if f.os.is_empty() { "unknown" } else { &f.os }));
    }
    let requires = cmd.requires.get(platform).cloned().unwrap_or_default();
    let unmet = unmet(&requires, &f);
    if !unmet.is_empty() {
        return Err(format!("`{name}` requires {} on {platform}; {shown} lacks {}", requires.join(", "), unmet.join(", ")));
    }
    // the toolchain it declares, else the habitat's own (this one's)
    let pinned = pinned_toolchain(&manifest);
    let tag = release_tag(pinned.as_deref().unwrap_or(env!("CARGO_PKG_VERSION")));
    let whose = if pinned.is_some() { format!("{organism}'s pin") } else { format!("{organism} declares none (`[dna] toolchain`): the habitat's own") };
    let have_toolchain = f.toolchains.iter().any(|t| *t == tag);
    let dir = tree_at(&f.home, organism);
    let hale = format!("{}/{TOOLCHAINS}/{tag}/bin/hale", f.home);

    // its inputs: the id, the api's URL where its service is published
    let mut values: BTreeMap<&str, String> = BTreeMap::new();
    values.insert("id", id.clone());
    let needs = |i: &str| cmd.inputs.iter().any(|x| x == i);
    // the secrets it reads ([dna.secrets.<name>] naming host.<command>)
    let declared = crate::dna::secrets::declared(&manifest)?;
    let reads_secrets = declared.values().any(|d| d.hosts().contains(&name));
    let allocations = if needs("api_url") || reads_secrets { rows("Commands::allocations", "allocations")? } else { Vec::new() };
    if needs("api_url") {
        let services = allocations.iter().find(|a| a["instance"].as_str().is_some_and(|k| k.starts_with(&key)) && a["role"] == "services").ok_or_else(|| format!("{organism} has no services allocation: its application runs nowhere yet"))?;
        let links = services["links"].as_array().cloned().unwrap_or_default();
        let url = links.iter().find(|l| l["service"] == cmd.api_service.as_str()).and_then(|l| l["url"].as_str()).filter(|u| !u.is_empty()).map(str::to_string);
        values.insert("api_url", url.ok_or_else(|| format!("{organism}'s `{}` publishes no address another host reaches", cmd.api_service))?);
    }
    let secrets = if reads_secrets {
        // the organism's record, which its vault entries are named for
        let record = allocations.iter().filter(|a| a["instance"].as_str().is_some_and(|k| k.starts_with(&key))).find_map(|a| a["organism"].as_str().filter(|o| o.len() >= 12)).ok_or_else(|| format!("the habitat holds no allocation of {organism} naming its record, which its secrets' vault entries are named for"))?;
        handed(&declared, name, record)
    } else {
        Vec::new()
    };
    let vault = vault_at(&f.home, organism);
    // which of them the habitat's vault holds, asked before anything runs:
    // a required one it lacks refuses an install (`--plan` too), never an
    // uninstall; an optional one is done without
    let held = habitat_vault(&secrets.iter().map(|h| h.entry.clone()).collect::<Vec<_>>(), false)?;
    let (secrets, skipped, refusal) = settle(secrets, &held, install, organism);
    if let Some(why) = refusal {
        return Err(format!("`{name}` {why}"));
    }
    let argv = fill(if install { &cmd.install } else { &cmd.uninstall }, &cmd.inputs, &values)?;
    let service = if cmd.service.is_empty() { String::new() } else { fill(&[cmd.service.clone()], &cmd.inputs, &values)?.remove(0) };

    // what of the host's memory the habitat itself holds, read from the
    // compose files on its machine (here, or over the pointer's login)
    super::progress(&format!("reading what the habitat runs on {shown}"));
    let pointer = super::remote::pointer();
    let habitats_machine = host == LOCAL || pointer.as_ref().is_some_and(|p| p["host"] == host);
    let listed = match &pointer {
        Some(p) => super::remote::habitat_on_machine(p, super::reserved::files_script),
        None => Target::Here.run(&super::reserved::files_script(&super::local_habitat_dir()), None, false),
    }
    .map_err(|w| format!("reading what the habitat runs on {shown}: {w}"))?;
    let (own, organisms) = super::reserved::reserved(&super::reserved::files_said(&listed)?, host, habitats_machine);

    println!("{:<8}{organism}'s `{name}` on {shown} ({platform}{}), as {organism} {revision} declares it", if install { "place" } else { "unplace" }, if cmd.root { ", as root through your sudo" } else { "" });
    if host == LOCAL {
        println!("{:<8}{} the habitat's own machine, reached {}", "host", if shown == LOCAL { "this machine is".to_string() } else { format!("{shown} is") }, match &at {
            Target::Ssh { host: h, .. } => format!("over your SSH login to {h}"),
            Target::Here => at.how().to_string(),
        });
    } else if at == Target::Here {
        println!("{:<8}{shown} is this machine, a host of the habitat: its scripts run here", "host");
    }
    println!("{:<8}{}", "runs", argv.join(" "));
    println!("{builds}");
    if !requires.is_empty() {
        println!("{:<8}{} on {platform}: {shown} has them", "needs", requires.join(", "));
    }
    println!("{:<8}{tag}, {whose}: {}", "hale", if have_toolchain { format!("in {}/{TOOLCHAINS}/{tag} on {shown}", f.home) } else if plan { format!("would install it in {}/{TOOLCHAINS}/{tag} from its release, {}", f.home, match super::release::built_in_key() { Ok(Some(k)) => format!("its signature checked against the release key {}", k.key_id()), Ok(None) => "checked against its sha256 alone (this toolchain was built without a release key)".to_string(), Err(e) => e }) } else { format!("installing it in {}/{TOOLCHAINS}/{tag} from its release", f.home) });
    println!("{:<8}in {dir} on {shown}, with {hale}", "from");
    if !secrets.is_empty() {
        let said = secrets.iter().map(|h| if h.family { format!("{} (a family: {})", h.name, h.labels().join(", ")) } else { h.name.clone() }).collect::<Vec<_>>().join(", ");
        println!("{:<8}{said}, from the habitat's vault into {vault} on {shown} (700, each 600) for the run alone, handed as HALE_VAULT_DIR and {}", "secrets", secrets.iter().map(|h| h.var.as_str()).collect::<Vec<_>>().join(", "));
    }
    for s in &skipped {
        println!("{:<8}{s}", "skips");
    }
    println!("{:<8}{}", "reserve", reserve_line(&shown, own, organisms, f.vm_memory));
    if !service.is_empty() {
        println!("{:<8}{service}, {} on {shown}", "service", if platform == "macos" { "a launchd service in the system domain" } else { "a systemd unit" });
    }
    println!("{}", super::placements::plan_line(host, &manifest, name, install));
    if plan {
        return Ok(());
    }
    if cmd.root && auth.is_none() {
        auth = Some(sudo_for(&at, &login, &shown, tty)?);
    }
    if !have_toolchain {
        super::progress(&format!("installing hale {tag} on {shown}"));
        let key = super::release::built_in_key()?;
        let (version, checked) = install_toolchain(&|s| at.run(s, None, false), &tag, release, super::release::RELEASES, key.as_ref(), super::release::unsigned_allowed())?;
        println!("{:<8}{tag} installed on {shown} ({version}), {}", "hale", checked.said());
    }
    if secrets.iter().any(|h| !h.entries.is_empty()) {
        // each value from the habitat's vault, held here in memory alone,
        // onto the target over the login's stdin
        super::progress(&format!("handing {organism}'s secrets to {shown}"));
        let entries: Vec<String> = secrets.iter().flat_map(|h| h.entries.iter().cloned()).collect();
        let values = habitat_vault(&entries, true)?;
        for e in &entries {
            let value = values.get(e).cloned().flatten().ok_or_else(|| format!("the habitat's vault no longer holds {e}"))?;
            if let Err(why) = at.run(&vault_put_script(&vault, e), Some(&value), false) {
                // what was written goes again
                let _ = at.run(&format!("rm -rf {}", sq(&vault)), None, false);
                return Err(format!("{e} into {vault} on {shown}: {why}"));
            }
        }
    }
    // said whatever the terminal: a build that runs for minutes is not a hang
    eprintln!("... {} {organism}'s `{name}` {} {shown} (its {} may build for a few minutes)", if install { "placing" } else { "taking" }, if install { "on" } else { "off" }, if install { "install" } else { "uninstall" });
    let sudo = auth.as_ref().map(Auth::sudo).unwrap_or("sudo");
    let script = run_script(&dir, &argv, &hale, cmd.root, sudo, &habitat_name(), &revision, reserved_total(own, organisms, f.vm_memory), &vault, &secrets);
    match (&auth, cmd.root) {
        (Some(a), true) => at.run_as_root(&script, a, tty)?,
        _ => at.run(&script, None, tty)?,
    };
    println!("{:<8}{organism}'s `{name}` {} on {shown}", "done", if install { "placed" } else { "taken off" });
    if !service.is_empty() {
        // what the command says it leaves running, as the host's own service manager sees it
        let state = service_state(&at.run(&service_script(&service), None, false)?);
        let want = if install { "running" } else { "absent" };
        if state != want {
            return Err(format!("{organism}'s `{name}` finished, but its service {service} on {shown} is {state}, not {want}"));
        }
        println!("{:<8}{service} on {shown}: {state}", "service");
    }
    super::placements::record(organism, name, host, &id, &service, platform, &manifest, &tag, (&revision, &digest), install)?;
    Ok(())
}

/// What the host's service manager says of `service`: `running`, `stopped`
/// (known, not running) or `absent`, a line of its own.
fn service_script(service: &str) -> String {
    let s = sq(service);
    format!(
        "if [ \"$(uname -s)\" = Darwin ]; then out=$(launchctl print system/{s} 2>/dev/null) || {{ echo 'state absent'; exit 0; }}; case \"$out\" in *'state = running'*) echo 'state running';; *) echo 'state stopped';; esac; \
         else st=$(systemctl is-active {s} 2>/dev/null); case \"$st\" in active|activating|reloading) echo 'state running';; *) if systemctl cat {s} >/dev/null 2>&1; then echo 'state stopped'; else echo 'state absent'; fi;; esac; fi"
    )
}

fn service_state(out: &str) -> String {
    out.lines().find_map(|l| l.strip_prefix("state ")).map(|s| s.trim().to_string()).unwrap_or_else(|| "unknown".to_string())
}

#[cfg(test)]
mod tests {
    /// A toolchain installed from a release on disk (`file://`, a fake
    /// archive whose `hale` prints a version), through the same two scripts
    /// and check a host gets, under a scratch `$HOME`, against a throwaway
    /// release key handed in where the built-in one would be.
    #[test]
    fn a_toolchain_installs_only_as_its_signature_says() {
        use super::super::release::Checked;
        use hale_verify::sign::SecretKey;
        use std::process::Command;
        let root = std::env::temp_dir().join(format!("hale-toolchain-install-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let (home, rel) = (root.join("home"), root.join("releases"));
        let (tag, target) = ("v9.9.9", "x86_64-unknown-linux-gnu");
        let asset = format!("hale-{tag}-{target}.tar.gz");
        let dir = rel.join(tag);
        std::fs::create_dir_all(root.join("pkg")).unwrap();
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::create_dir_all(&home).unwrap();
        std::fs::write(root.join("pkg/hale"), "#!/bin/sh\necho 'hale 9.9.9'\n").unwrap();
        assert!(Command::new("tar").args(["-czf"]).arg(dir.join(&asset)).arg("-C").arg(root.join("pkg")).arg("hale").status().unwrap().success());
        let digest = hale_verify::hex(&hale_verify::sha256(&std::fs::read(dir.join(&asset)).unwrap()));
        let sums = format!("{digest}  {asset}\n");
        std::fs::write(dir.join(format!("{asset}.sha256")), &sums).unwrap();
        let key = SecretKey::from_seed([11; 32]);
        let pk = key.public_key();
        let sig_path = dir.join(format!("{asset}.sha256.sig"));
        std::fs::write(&sig_path, key.sign_release(sums.as_bytes()).unwrap()).unwrap();

        let run = |s: &str| -> Result<String, String> {
            let o = Command::new("sh").arg("-c").arg(s).env("HOME", &home).env("TMPDIR", &root).output().map_err(|e| e.to_string())?;
            if o.status.success() { Ok(String::from_utf8_lossy(&o.stdout).into_owned()) } else { Err(String::from_utf8_lossy(&o.stderr).trim().to_string()) }
        };
        let base = format!("file://{}", rel.display());
        let installed = home.join(format!("{TOOLCHAINS}/{tag}/bin/hale"));
        let staged = || std::fs::read_dir(&root).unwrap().flatten().filter(|e| e.file_name().to_string_lossy().starts_with("tmp.")).count();
        let reset = || {
            let _ = std::fs::remove_dir_all(home.join(".local"));
        };

        // signed by the key: installed, and said so
        let (version, checked) = install_toolchain(&run, tag, target, &base, Some(&pk), false).unwrap();
        assert_eq!((version.as_str(), checked), ("hale 9.9.9", Checked::Signed(pk.key_id())));
        assert!(installed.exists());
        assert_eq!(staged(), 0, "the staging directory goes");
        reset();

        // signed by another key: refused, nothing installed or left staged
        let stranger = SecretKey::from_seed([12; 32]).public_key();
        let why = install_toolchain(&run, tag, target, &base, Some(&stranger), false).unwrap_err();
        assert!(why.contains("does not verify"), "{why}");
        assert!(!installed.exists());
        assert_eq!(staged(), 0);

        // the archive swapped under a signed sha256: refused where it lands
        let good = std::fs::read(dir.join(&asset)).unwrap();
        std::fs::write(dir.join(&asset), b"another archive").unwrap();
        let why = install_toolchain(&run, tag, target, &base, Some(&pk), false).unwrap_err();
        assert!(why.contains("not the release's"), "{why}");
        assert!(!installed.exists());
        assert_eq!(staged(), 0);
        std::fs::write(dir.join(&asset), &good).unwrap();

        // no signature: refused with the key, unless allowed; without a key, the sha256
        std::fs::remove_file(&sig_path).unwrap();
        let why = install_toolchain(&run, tag, target, &base, Some(&pk), false).unwrap_err();
        assert!(why.contains("has no signature"), "{why}");
        assert!(!installed.exists());
        assert_eq!(staged(), 0);
        assert_eq!(install_toolchain(&run, tag, target, &base, Some(&pk), true).unwrap().1, Checked::UnsignedAllowed);
        reset();
        let (version, checked) = install_toolchain(&run, tag, target, &base, None, false).unwrap();
        assert_eq!((version.as_str(), checked), ("hale 9.9.9", Checked::NoKey));
        assert!(installed.exists());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_macs_docker_vm_is_held_whole() {
        // a Mac whose docker VM is 12 GiB, its containers' limits 1920 MiB:
        // the VM is what the habitat holds there
        let f = super::facts("home /Users/r\nos Darwin\narch arm64\nvm-memory 12884901888\n");
        assert_eq!(f.vm_memory, 12 << 30);
        assert_eq!(super::reserved_total(1920 << 20, 0, f.vm_memory), 12 << 30);
        let line = super::reserve_line("rack-a.lan", 1920 << 20, 0, f.vm_memory);
        assert!(line.contains("12288 MiB on rack-a.lan: the VM docker runs in there") && line.contains("(1920 MiB of their limits)") && line.ends_with("=12884901888"), "{line}");
        // no VM (Linux), or a VM smaller than the limits: the limits
        assert_eq!(super::reserved_total(1920 << 20, 512 << 20, 0), (1920 + 512) << 20);
        assert_eq!(super::reserved_total(3 << 30, 0, 2 << 30), 3 << 30);
        assert_eq!(super::facts("os Linux\n").vm_memory, 0);
    }

    #[test]
    fn the_habitats_own_machine_answers_to_its_name() {
        let pointer = serde_json::json!({ "host": "habitat-box.lab.lan", "name": "h" });
        for n in ["habitat-box.lab.lan", "habitat-box", "HABITAT-BOX"] {
            assert!(super::names_own_machine(n, Some(&pointer)), "{n}");
        }
        // `local` is the machine the person types on: the habitat's own
        // only when the habitat runs there
        assert!(super::names_own_machine("local", None));
        for n in ["local", "gpu-1.lab.lan", "lab", "habitat-box.other.lan", "box"] {
            assert!(!super::names_own_machine(n, Some(&pointer)), "{n}");
        }
        // a host the habitat added keeps its own name, whatever it looks like
        let added = || Ok(vec![serde_json::json!({ "name": "habitat-box", "state": "ready" })]);
        assert_eq!(super::host_key("habitat-box", Some(&pointer), added).unwrap(), "habitat-box");
        let none = || Ok(Vec::new());
        assert_eq!(super::host_key("habitat-box.lab.lan", Some(&pointer), none).unwrap(), "local");
        assert_eq!(super::host_key("gpu-1.lab.lan", Some(&pointer), || Ok(Vec::new())).unwrap(), "gpu-1.lab.lan");
        // with no pointer `local` is the habitat's own machine, as ever
        assert_eq!(super::host_key("local", None, || Ok(Vec::new())).unwrap(), "local");
        // through a pointer, `local` is this machine: the added host that is
        // it, or refused naming the `host add` that makes it one
        let rows = vec![
            serde_json::json!({ "name": "gpu-1.lab.lan", "address": "gpu-1.lab.lan", "state": "ready" }),
            serde_json::json!({ "name": "desk.lab.lan", "address": "desk.lab.lan", "state": "ready" }),
        ];
        assert_eq!(super::this_machine_host(&rows, |a| a == "desk.lab.lan").as_deref(), Some("desk.lab.lan"));
        assert_eq!(super::this_machine_host(&rows, |_| false), None);
        let why = super::host_key("local", Some(&pointer), || Ok(Vec::new())).unwrap_err();
        assert!(why.contains("no host of the habitat, which runs on habitat-box.lab.lan") && why.contains("hale habitat host join") && why.contains("`--host habitat-box.lab.lan`"), "{why}");
    }

    use super::*;

    const VOICE: &str = r#"
[dna]
needs = ["memory"]

[dna.host.node]
platforms = ["linux", "macos"]
root = true
install   = ["hale", "run", "node", "install", "--id", "{id}", "--api", "{api_url}"]
uninstall = ["hale", "run", "node", "uninstall", "--id", "{id}"]
inputs = ["id", "api_url"]
service = "voice-node-{id}"

[dna.secrets.operator-token]
kind = "drawn"
readers = ["api", "host.node"]

[dna.secrets.upstream-key]
kind = "slot"
readers = ["api"]
"#;

    #[test]
    fn a_host_command_is_read_and_checked() {
        let c = host_commands(VOICE).unwrap();
        let node = &c["node"];
        assert!(node.root && node.platforms == ["linux", "macos"] && node.api_service == "api" && node.service == "voice-node-{id}");
        assert!(host_commands(&VOICE.replace("voice-node-{id}", "voice node")).unwrap_err().contains("service"));
        assert!(host_commands("[dna]\nneeds = []\n").unwrap().is_empty());
        let refuse = |extra: &str| host_commands(&VOICE.replace("root = true", extra)).unwrap_err();
        assert!(refuse("root = true\ncolor = \"red\"").contains("has no `color`"));
        assert!(refuse("root = true\nplatforms = [\"windows\"]").contains("platform") || host_commands(&VOICE.replace("[\"linux\", \"macos\"]", "[\"windows\"]")).is_err());
    }

    #[test]
    fn the_operator_token_of_old_is_superseded_by_declared_secrets() {
        let old = VOICE.replace("service = ", "operator_token = [\"voice-api\", \"admin-token\"]\nservice = ");
        let why = host_commands(&old).unwrap_err();
        assert!(why.contains("operator_token is superseded by [dna.secrets]") && why.contains("host.<command> among its readers"), "{why}");
        let why = host_commands(&VOICE.replace("inputs = [\"id\", \"api_url\"]", "inputs = [\"id\", \"api_url\", \"operator_token_file\"]")).unwrap_err();
        assert!(why.contains("operator_token_file is superseded by [dna.secrets]"), "{why}");
        let why = host_commands(&VOICE.replace("\"{id}\", \"--api\"", "\"{id}\", \"--token\", \"{operator_token_file}\", \"--api\"")).unwrap_err();
        assert!(why.contains("superseded"), "{why}");
        // api_service and {api_url} stay
        let c = host_commands(&VOICE.replace("service = ", "api_service = \"web\"\nservice = ")).unwrap();
        assert_eq!(c["node"].api_service, "web");
    }

    #[test]
    fn a_host_command_is_handed_the_secrets_it_reads_and_no_other() {
        let declared = crate::dna::secrets::declared(VOICE).unwrap();
        let id = "abcdef0123456789abcdef0123456789abcdef0123456789abcdef0123456789";
        let h = handed(&declared, "node", id);
        let entry = format!("secret-dna_{}-operator-token", &id[..56]);
        assert_eq!(h, vec![Handed { name: "operator-token".into(), entry: entry.clone(), var: crate::dna::secrets::env_var("operator-token"), family: false, optional: false, entries: vec![entry] }]);
        assert!(handed(&declared, "other", id).is_empty());
        // a family: every member the vault holds, in its labels' order
        let fam = crate::dna::secrets::declared(&VOICE.replace("[dna.secrets.upstream-key]\nkind = \"slot\"\nreaders = [\"api\"]", "[dna.secrets.model-token]\nkind = \"slot\"\nfamily = true\nreaders = [\"host.node\"]")).unwrap();
        let mut h = handed(&fam, "node", id);
        let prefix = format!("secret-dna_{}-model-token--", &id[..56]);
        assert!(h[0].family && h[0].entry == prefix && h[0].entries.is_empty(), "{h:?}");
        let mut held = BTreeMap::new();
        held.insert(format!("{prefix}work"), Some(String::new()));
        held.insert(format!("{prefix}home"), Some(String::new()));
        held.insert(format!("{prefix}gone"), None);
        held.insert(format!("{prefix}x.tmp"), Some(String::new()));
        h[0].entries = members(&held, &prefix);
        assert_eq!(h[0].labels(), ["home", "work"]);
        let s = run_script("/d", &["x".into()], "/h", false, "sudo", "", "", 0, "/v", &h);
        assert!(s.contains(&format!("'{}={prefix}home\n{prefix}work'", crate::dna::secrets::env_var("model-token"))), "{s}");
        assert!(s.contains(&format!("\"$vd\"/{prefix}home \"$vd\"/{prefix}work")), "{s}");
        assert!(Command::new("sh").args(["-n", "-c", &s]).status().unwrap().success(), "{s}");
    }

    /// What a run is handed when the vault lacks a secret: an install is
    /// refused for a required one alone; an optional slot is not handed, an
    /// optional family is handed empty (set); an uninstall is never refused.
    #[test]
    fn an_optional_secret_is_done_without_and_an_uninstall_is_never_refused() {
        let toml = format!(
            "{VOICE}\n[dna.secrets.extra]\nkind = \"slot\"\noptional = true\nreaders = [\"host.node\"]\n\n[dna.secrets.tokens]\nkind = \"slot\"\nfamily = true\noptional = true\nreaders = [\"host.node\"]\n\n[dna.secrets.keys]\nkind = \"slot\"\nfamily = true\nreaders = [\"host.node\"]\n"
        );
        let declared = crate::dna::secrets::declared(&toml).unwrap();
        let id = "abcdef0123456789abcdef0123456789abcdef0123456789abcdef0123456789";
        let all = handed(&declared, "node", id);
        let entry = |n: &str| crate::dna::secrets::vault_entry(id, n);
        let names = |v: &[Handed]| v.iter().map(|h| h.name.clone()).collect::<Vec<_>>();
        // the vault holds the drawn token and one member of the required family
        let mut held = BTreeMap::new();
        held.insert(entry("operator-token"), Some(String::new()));
        held.insert(entry("extra"), None);
        held.insert(format!("{}--a", entry("keys")), Some(String::new()));
        let (kept, skipped, refusal) = settle(all.clone(), &held, true, "voice");
        assert_eq!(refusal, None);
        assert_eq!(names(&kept), ["keys", "operator-token", "tokens"]);
        let tokens = kept.iter().find(|h| h.name == "tokens").unwrap();
        assert!(tokens.entries.is_empty(), "an optional family with no member is handed empty");
        assert_eq!(skipped, ["extra: unset (optional), not handed", "tokens: a family with no member (optional), handed empty"]);
        // its variable is set, and empty; the optional slot's is not set at all
        let s = run_script("/d", &["x".into()], "/h", true, "sudo", "", "", 0, "/v", &kept);
        assert!(s.contains(&format!("'{}='", crate::dna::secrets::env_var("tokens"))), "{s}");
        assert!(!s.contains(&crate::dna::secrets::env_var("extra")), "{s}");
        assert!(Command::new("sh").args(["-n", "-c", &s]).status().unwrap().success(), "{s}");
        // a required secret the vault lacks refuses an install, naming its remedy
        let (_, _, refusal) = settle(all.clone(), &BTreeMap::new(), true, "voice");
        let why = refusal.unwrap();
        assert!(why.contains("operator-token (unset: ") && why.contains("keys (a family with no member: `hale habitat organism voice dna secret set keys --member <label>`)"), "{why}");
        assert!(!why.contains("extra") && !why.contains("tokens"), "an optional one never refuses: {why}");
        // and never an uninstall: what exists is handed, the rest said
        let (kept, skipped, refusal) = settle(all, &BTreeMap::new(), false, "voice");
        assert_eq!(refusal, None);
        assert_eq!(names(&kept), ["keys", "tokens"]);
        assert!(skipped.contains(&"operator-token: unset (the uninstall goes on without it), not handed".to_string()), "{skipped:?}");
        assert!(skipped.contains(&"keys: a family with no member (the uninstall goes on without it), handed empty".to_string()), "{skipped:?}");
    }

    #[test]
    fn inputs_fill_their_places_and_nothing_undeclared_does() {
        let c = &host_commands(VOICE).unwrap()["node"];
        let mut v = BTreeMap::new();
        v.insert("id", "gpu-1".to_string());
        v.insert("api_url", "http://10.0.0.5:8080".to_string());
        let argv = fill(&c.install, &c.inputs, &v).unwrap();
        assert_eq!(argv.join(" "), "hale run node install --id gpu-1 --api http://10.0.0.5:8080");
        assert!(fill(&["{api_url}".to_string()], &["id".to_string()], &v).unwrap_err().contains("does not declare"));
        v.remove("api_url");
        assert!(fill(&c.install, &c.inputs, &v).unwrap_err().contains("no value"));
    }

    #[test]
    fn a_host_says_what_it_is_and_what_it_lacks() {
        let f = facts("home /home/x\nos Linux\narch aarch64\nhave git\nhave curl\nhave tar\nhave clang\nhave zlib\npkg apt-get /usr/bin/apt-get\nfact systemd\nfact nvidia-gpu\nfact docker\ntoolchain v0.30.0\n");
        assert_eq!((f.home.as_str(), f.os.as_str(), f.arch.as_str()), ("/home/x", "Linux", "aarch64"));
        assert_eq!(f.pkg, Some(("apt-get".to_string(), "/usr/bin/apt-get".to_string())));
        assert_eq!(f.toolchains, ["v0.30.0"]);
        // a host lacking only OpenSSL's headers
        assert_eq!(missing_packages(&f).unwrap(), (vec!["openssl".to_string()], vec!["libssl-dev"]));
        let dnf = Facts { pkg: Some(("dnf".into(), "/usr/bin/dnf".into())), ..facts("have curl\nhave tar\n") };
        assert_eq!(missing_packages(&dnf).unwrap().1, ["git", "clang", "openssl-devel", "zlib-devel"]);
        assert!(missing_packages(&facts("have curl\n")).unwrap_err().contains("no package manager"));
        let mac = facts("os Darwin\narch arm64\nhave git\nhave curl\nhave tar\npkg brew /opt/homebrew/bin/brew\nfact apple-silicon\n");
        assert!(missing_packages(&mac).unwrap_err().contains("xcode-select --install"));
        let mac = Facts { have: vec!["git".into(), "curl".into(), "tar".into(), "clang".into(), "zlib".into()], ..mac };
        assert_eq!(missing_packages(&mac).unwrap().1, ["openssl@3"]);
        assert!(missing_packages(&Facts { have: PREREQUISITES.iter().map(|p| p.to_string()).collect(), ..Facts::default() }).unwrap().1.is_empty());
    }

    #[test]
    fn requires_is_checked_against_the_host() {
        let gpu = facts("fact nvidia-gpu\nfact docker\nfact systemd\n");
        let mac = facts("fact apple-silicon\n");
        let req = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert!(unmet(&req(&["gpu", "docker", "systemd"]), &gpu).is_empty());
        assert!(unmet(&req(&["gpu"]), &mac).is_empty());
        assert_eq!(unmet(&req(&["gpu", "docker"]), &mac), ["docker"]);
        assert_eq!(unmet(&req(&["nvidia-gpu"]), &mac), ["nvidia-gpu"]);
        // an AMD or Intel GPU on Linux is a `gpu`, never an `nvidia-gpu`
        let amd = facts("fact gpu\nfact docker\nfact systemd\n");
        assert!(unmet(&req(&["gpu", "docker"]), &amd).is_empty());
        assert_eq!(unmet(&req(&["nvidia-gpu"]), &amd), ["nvidia-gpu"]);
        let probe = facts_script();
        assert!(probe.contains("[ -e /dev/kfd ] && g=1") && probe.contains("0x1002|0x8086) g=1") && probe.contains("[ -n \"$g\" ] && echo \"fact gpu\""), "the Linux probe counts ROCm and AMD or Intel render nodes: {probe}");
        assert!(std::process::Command::new("sh").args(["-n", "-c", &probe]).status().unwrap().success());
        let flat = host_commands(&VOICE.replace("root = true", "root = true\nrequires = [\"gpu\", \"docker\"]")).unwrap();
        assert_eq!((flat["node"].requires["linux"].clone(), flat["node"].requires["macos"].clone()), (req(&["gpu", "docker"]), req(&["gpu", "docker"])));
        // voice's: docker on Linux alone, where its runtimes are containers
        let by = host_commands(&VOICE.replace("root = true", "root = true\nrequires = { linux = [\"docker\", \"nvidia-gpu\"], macos = [\"apple-silicon\"] }")).unwrap();
        assert_eq!(by["node"].requires["linux"], req(&["docker", "nvidia-gpu"]));
        assert_eq!(by["node"].requires["macos"], req(&["apple-silicon"]));
        assert!(unmet(&by["node"].requires["macos"], &mac).is_empty());
        assert!(host_commands(&VOICE.replace("root = true", "root = true\nrequires = { windows = [\"gpu\"] }")).unwrap_err().contains("requires.windows"));
        assert!(host_commands(&VOICE.replace("root = true", "root = true\nrequires = { linux = [\"tpu\"] }")).unwrap_err().contains("requires `tpu`"));
        assert!(host_commands(&VOICE.replace("root = true", "root = true\nrequires = [\"tpu\"]")).unwrap_err().contains("requires `tpu`"));
    }

    /// A sapling added from a checkout records the checkout's path as its
    /// repository, and a host clones the repository itself (GH #2010): a
    /// path is refused on any host but the machine it is on, before
    /// anything runs there, saying to push and add the nursery by URL.
    #[test]
    fn a_sapling_repository_that_is_a_path_places_only_where_it_is() {
        for path in ["/home/dev/src/voice", "./voice", "../voice", ".", "..", "voice", "src/voice", "file:///home/dev/src/voice", "FILE:///srv/voice", "/srv/a:b"] {
            assert!(is_local_path(path), "{path} is a path");
        }
        for url in ["https://github.com/hale-lang/voice", "http://git.example.test/voice.git", "ssh://git@git.example.test/voice.git", "git://git.example.test/voice", "git+ssh://git.example.test/voice", "git@git.example.test:hale-lang/voice.git", "git.example.test:voice", "", "  "] {
            assert!(!is_local_path(url), "{url:?} is no path");
        }
        let ssh = Target::Ssh { host: "gpu-1.example.test".to_string(), user: None, port: None };
        // this machine (`local` on a habitat here, or a host the habitat
        // added that is this machine): the path is there
        assert!(path_reaches(&Target::Here));
        // the habitat's own machine reached through a pointer (`local` in
        // its rows) holds only the nursery's mirror, not the path
        assert!(!path_reaches(&Target::local_with(Some(&serde_json::json!({ "host": "habitat.example.test" })))), "the habitat's own machine through a pointer");
        // any other host clones it, and the path is not there
        assert!(!path_reaches(&ssh));
        let why = local_path_refusal("voice", "/home/dev/src/voice", "0123abc", "gpu-1.example.test");
        assert!(why.contains("`/home/dev/src/voice`") && why.contains("gpu-1.example.test clones the sapling's repository itself"), "{why}");
        assert!(why.contains("a path on this machine reaches no other host"), "{why}");
        assert!(why.contains("Push the commit and add the nursery as `<url>#<commit>` (`hale habitat nursery add https://…#0123abc`)"), "{why}");
        assert!(local_path_refusal("voice", "./voice", "", "h").contains("https://…#<commit>"));
    }

    #[test]
    fn the_toolchain_is_the_organisms_pin_from_its_release() {
        assert_eq!(pinned_toolchain("[dna]\nneeds = []\ntoolchain = \"v0.30.1\"\n").as_deref(), Some("v0.30.1"));
        assert_eq!(pinned_toolchain("[dna]\nneeds = []\n"), None);
        assert_eq!((release_tag("0.30.1"), release_tag("v0.30.1")), ("v0.30.1".to_string(), "v0.30.1".to_string()));
        // a nightly's version is installed from its nightly pre-release
        assert_eq!(release_tag("0.37.1-nightly.20261121+8fd8d68"), "nightly-2026-11-21");
        assert_eq!(release_tag("v0.37.1-nightly.20261121.2+8fd8d68"), "nightly-2026-11-21.2");
        assert_eq!(release_tag("0.38.0-rc.1"), "v0.38.0-rc.1");
        assert_eq!(release_tag("0.37.1-nightly.2026112+8fd8d68"), "v0.37.1-nightly.2026112+8fd8d68");
        assert_eq!(release_target("Linux", "aarch64"), Some("aarch64-unknown-linux-gnu"));
        assert_eq!(release_target("Darwin", "arm64"), Some("aarch64-apple-darwin"));
        assert_eq!(release_target("Darwin", "x86_64"), None);
        assert_eq!(source("Cloning…\nmanifest\n[dna]\nneeds = []\n"), "[dna]\nneeds = []\n");
    }

    #[test]
    fn the_plan_names_the_habitats_share_of_the_host() {
        assert_eq!(reserve_line("gpu", 0, 0, 0), "the habitat runs nothing on gpu that declares a memory limit, handed as HALE_DNA_HOST_RESERVED_BYTES=0");
        assert_eq!(reserve_line("gpu", 0, 512 << 20, 0), "512 MiB on gpu: the memory limits of its organisms' allocations there, handed as HALE_DNA_HOST_RESERVED_BYTES=536870912");
        assert_eq!(reserve_line("local", 1920 << 20, 128 << 20, 0), "2048 MiB on local: the habitat's own services' memory limits (1920 MiB) and its organisms' allocations' there (128 MiB), handed as HALE_DNA_HOST_RESERVED_BYTES=2147483648");
    }

    #[test]
    fn the_run_uses_the_hosts_hale_under_sudo_and_hands_the_secrets_through_env() {
        let vault = vault_at("/home/x", "voice");
        assert_eq!(vault, "/home/x/.local/share/hale/hosted/voice.vault");
        let secrets = vec![Handed { name: "operator-token".into(), entry: "secret-dna_ab-operator-token".into(), var: crate::dna::secrets::env_var("operator-token"), family: false, optional: false, entries: vec!["secret-dna_ab-operator-token".into()] }];
        let argv: Vec<String> = vec!["hale".into(), "run".into(), "node".into(), "install".into()];
        let s = run_script("/home/x/.local/share/hale/hosted/voice", &argv, "/usr/local/bin/hale", true, "sudo", "home", "", 2415919104, &vault, &secrets);
        assert!(s.starts_with("cd '/home/x/.local/share/hale/hosted/voice' || exit 1; vd='/home/x/.local/share/hale/hosted/voice.vault'; trap 'rm -f \"$vd\"/secret-dna_ab-operator-token; rmdir \"$vd\" 2>/dev/null' EXIT; "), "{s}");
        // sudo resets the environment: `env` after it hands them over, the
        // habitat's name first, then the habitat's share of the host's memory
        let token = crate::dna::secrets::env_var("operator-token");
        assert!(s.contains(&format!("sudo env 'HALE_DNA_HABITAT_NAME=home' 'HALE_DNA_HOST_RESERVED_BYTES=2415919104' 'HALE_VAULT_DIR=/home/x/.local/share/hale/hosted/voice.vault' '{token}=secret-dna_ab-operator-token' '/usr/local/bin/hale' 'run' 'node' 'install'")), "{s}");
        // as the login, the same through env; with no secret, the habitat's
        // name and share alone and no trap; with no name, the share alone
        // (0 when the habitat runs nothing there: always handed)
        let user = run_script("/d", &argv, "/h", false, "sudo", "home", "", 0, &vault, &secrets);
        assert!(user.contains("; env 'HALE_DNA_HABITAT_NAME=home' 'HALE_DNA_HOST_RESERVED_BYTES=0' 'HALE_VAULT_DIR=") && !user.contains("sudo"), "{user}");
        let named = run_script("/d", &argv, "/h", true, "sudo", "home", "", 0, &vault, &[]);
        assert_eq!(named, "cd '/d' || exit 1; sudo env 'HALE_DNA_HABITAT_NAME=home' 'HALE_DNA_HOST_RESERVED_BYTES=0' '/h' 'run' 'node' 'install'");
        let quoted = run_script("/d", &argv, "/h", false, "sudo", "it's", "", 0, &vault, &[]);
        assert!(Command::new("sh").args(["-n", "-c", &quoted]).status().unwrap().success(), "{quoted}");
        assert!(quoted.contains("env 'HALE_DNA_HABITAT_NAME=it'\\''s' "), "{quoted}");
        let bare = run_script("/d", &argv, "/h", true, "sudo", "", "", 0, &vault, &[]);
        assert_eq!(bare, "cd '/d' || exit 1; sudo env 'HALE_DNA_HOST_RESERVED_BYTES=0' '/h' 'run' 'node' 'install'");
        // the value goes on stdin, never into the script
        let put = vault_put_script(&vault, "secret-dna_ab-operator-token");
        assert_eq!(put, "umask 077; mkdir -p '/home/x/.local/share/hale/hosted/voice.vault' && chmod 700 '/home/x/.local/share/hale/hosted/voice.vault' && cat > '/home/x/.local/share/hale/hosted/voice.vault/secret-dna_ab-operator-token' && chmod 600 '/home/x/.local/share/hale/hosted/voice.vault/secret-dna_ab-operator-token'");
        let asked = vault_script("/v", &["a".to_string(), "b".to_string()], true);
        assert_eq!(service_state("noise\nstate running\n"), "running");
        assert_eq!(service_state(""), "unknown");
        for script in [
            s,
            user,
            put,
            asked,
            vault_script("/v", &["a".to_string()], false),
            source_script("voice", "https://github.com/hale-lang/voice", "v1.2.0"),
            service_script("voice-node-gpu-1"),
            facts_script(),
            toolchain_fetch_script("v0.30.1", "aarch64-unknown-linux-gnu", super::super::release::RELEASES),
            toolchain_install_script("v0.30.1", "aarch64-unknown-linux-gnu", "/tmp/tmp.x", "ab"),
            packages_script("apt-get", "/usr/bin/apt-get", &["libssl-dev", "clang"], "sudo"),
            packages_script("brew", "/opt/homebrew/bin/brew", &["openssl@3"], "sudo"),
        ] {
            assert!(Command::new("sh").args(["-n", "-c", &script]).status().unwrap().success(), "{script}");
        }
    }

    /// `--host local` is the habitat's own machine: here when the habitat
    /// runs on this machine, over the pointer's login when it runs on
    /// another; any other name a host the habitat added, over the login to it.
    #[test]
    fn the_host_names_where_the_scripts_run() {
        let unread = || -> Result<Vec<serde_json::Value>, String> { panic!("the habitat's own machine is no host row") };
        assert_eq!(Target::of(LOCAL, None, unread).unwrap(), Target::Here);
        let pointer = serde_json::json!({ "name": "home", "host": "habitat-box.lan", "user": "op", "ssh_port": 2222, "head": "http://habitat-box.lan:8801" });
        assert_eq!(Target::of(LOCAL, Some(&pointer), unread).unwrap(), Target::Ssh { host: "habitat-box.lan".into(), user: Some("op".into()), port: Some(2222) });
        let bare = serde_json::json!({ "host": "habitat-box.lan", "user": "", "ssh_port": 0 });
        assert_eq!(Target::local_with(Some(&bare)), Target::Ssh { host: "habitat-box.lan".into(), user: None, port: None });
        // a host the habitat added, pointer or not
        let hosts = || Ok(vec![serde_json::json!({ "name": "gpu-1.lan", "state": "ready", "port": 2200 }), serde_json::json!({ "name": "new.lan", "state": "probing", "port": 0 })]);
        for p in [None, Some(&pointer)] {
            assert_eq!(Target::of("gpu-1.lan", p, hosts).unwrap(), Target::Ssh { host: "gpu-1.lan".into(), user: None, port: Some(2200) });
        }
        let why = Target::of("other.lan", None, hosts).unwrap_err();
        assert_eq!(why, "`other.lan` is no host of the habitat (`hale habitat host add other.lan`; the habitat's own machine is `--host local`, or its own name)");
        assert!(Target::of("new.lan", None, hosts).unwrap_err().contains("is probing, not ready"));
        assert_eq!((Target::Here.how(), Target::of(LOCAL, Some(&pointer), unread).unwrap().how()), ("on this machine", "over your SSH login"));
        // the transport: ssh with the login's user and port (the script
        // run by sh, whatever the login shell), or sh here
        let ssh = Target::Ssh { host: "habitat-box.lan".into(), user: Some("op".into()), port: Some(2222) }.command("true", false);
        let args: Vec<_> = ssh.get_args().map(|a| a.to_string_lossy().into_owned()).collect();
        assert_eq!(ssh.get_program(), "ssh");
        assert!(args.ends_with(&["-p".into(), "2222".into(), "-l".into(), "op".into(), "habitat-box.lan".into(), "exec /bin/sh -c 'true'".into()]), "{args:?}");
        // the operator's login carries placement's secrets: post-quantum
        // key exchange only, whatever the login's own SSH config allows
        assert!(args.contains(&format!("KexAlgorithms={}", super::super::remote::pq_kex())), "{args:?}");
        assert!(args.contains(&"ControlPath=none".to_string()), "never over a shared master connection: {args:?}");
        let here = Target::Here.command("true", false);
        assert_eq!((here.get_program().to_string_lossy().into_owned(), here.get_args().map(|a| a.to_string_lossy().into_owned()).collect::<Vec<_>>()), ("sh".to_string(), vec!["-c".to_string(), "true".to_string()]));
    }

    /// A password reaches sudo as the first line of the run's stdin and
    /// nowhere else; a script that calls sudo twice is made one sudo, so
    /// one line serves it; without a password the scripts are as ever.
    #[test]
    fn a_password_is_handed_to_one_sudo_on_its_stdin() {
        let pw = super::super::sudo::Password::of("s3cr3t");
        let out = Target::Here.fed(r#"IFS= read -r p; [ "$p" = s3cr3t ] && echo handed; cat"#, &pw, false).unwrap();
        assert_eq!(out, "handed\n", "the password is the first line, and nothing follows it");
        let fed = super::super::sudo::FED;
        let apt = |sudo: &str| packages_script("apt-get", "/usr/bin/apt-get", &["clang", "zlib1g-dev"], sudo);
        let once = under_one_sudo(fed, apt);
        assert!(once.starts_with("sudo -k -S -p '' sh -c 'set -e; ") && once.matches("sudo").count() == 1, "{once}");
        assert_eq!(under_one_sudo("sudo", apt), apt("sudo"), "no password: as ever");
        let run = run_script("/d", &["x".into()], "/h", true, fed, "", "", 0, "/v", &[]);
        assert_eq!(run, "cd '/d' || exit 1; sudo -k -S -p '' env 'HALE_DNA_HOST_RESERVED_BYTES=0' 'x'");
        for script in [once, run] {
            assert!(Command::new("sh").args(["-n", "-c", &script]).status().unwrap().success(), "{script}");
        }
        assert_eq!((Auth::AsEver.sudo(), Auth::Fed(pw).sudo()), ("sudo", fed));
        assert_eq!(facts("home /home/op\nuser op\n").user, "op");
    }

    /// A script run here is the same script, its output read back, its
    /// stdin handed over, its failure its last words.
    #[test]
    fn a_script_runs_here_as_it_runs_over_a_login() {
        assert_eq!(Target::Here.run("echo placed; echo here", None, false).unwrap(), "placed\nhere\n");
        assert_eq!(Target::Here.run("cat", Some("two\nlines"), false).unwrap(), "two\nlines");
        assert_eq!(Target::Here.run("echo noise; echo first >&2; echo why >&2; exit 3", None, false).unwrap_err(), "why");
        // a secret onto the habitat's own machine, as onto a host: 700 and 600
        let home = std::env::temp_dir().join(format!("hale-hosted-here-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        let vault = vault_at(&home.display().to_string(), "voice");
        Target::Here.run(&vault_put_script(&vault, "secret-dna_ab-operator-token"), Some("s3cret"), false).unwrap();
        let entry = std::path::Path::new(&vault).join("secret-dna_ab-operator-token");
        assert_eq!(std::fs::read_to_string(&entry).unwrap(), "s3cret");
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(std::fs::metadata(&vault).unwrap().permissions().mode() & 0o777, 0o700);
        assert_eq!(std::fs::metadata(&entry).unwrap().permissions().mode() & 0o777, 0o600);
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn the_habitats_vault_says_what_it_holds_and_each_value_whole() {
        let dir = std::env::temp_dir().join(format!("hale-hosted-vault-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("a"), "two\nlines").unwrap();
        std::fs::write(dir.join("e"), "").unwrap();
        std::fs::write(dir.join("f--one"), "1").unwrap();
        std::fs::write(dir.join("f--two"), "22").unwrap();
        let entries = vec!["a".to_string(), "b".to_string(), "e".to_string(), "f--".to_string(), "g--".to_string()];
        let run = |values: bool| {
            let out = Command::new("sh").args(["-c", &vault_script(&dir.display().to_string(), &entries, values)]).output().unwrap();
            vault_said(&String::from_utf8(out.stdout).unwrap(), values).unwrap()
        };
        let got = run(true);
        assert_eq!(got["a"].as_deref(), Some("two\nlines"));
        // a family's prefix says each member; one with none says nothing
        assert_eq!((got["f--one"].as_deref(), got["f--two"].as_deref()), (Some("1"), Some("22")));
        assert_eq!(members(&got, "f--"), ["f--one", "f--two"]);
        assert!(members(&got, "g--").is_empty());
        assert_eq!((got["b"].as_deref(), got["e"].as_deref()), (None, None));
        let held = run(false);
        assert_eq!((held["a"].as_deref(), held["b"].as_deref()), (Some(""), None));
        assert!(vault_said("entry a 10\nshort", true).unwrap_err().contains("ended early"));
        assert!(vault_said("noise\n", false).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
