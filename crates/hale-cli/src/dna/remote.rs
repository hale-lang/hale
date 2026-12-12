//! `hale habitat up --host <name>`: the habitat on another machine.
//!
//! The habitat runs where its host is: its genome, record, memory, vault
//! and compose project live on that machine, brought up there by the same
//! `hale habitat up` that brings a local habitat up, run in the habitat's
//! toolchain image over the person's own SSH login. The machine needs
//! docker and nothing else. The admin machine keeps a pointer in the
//! local habitat's directory: the habitat's name, the host, the head's URL
//! (`https://<host>:<port>`, also `head.url`), the habitat's CA its head and
//! face are verified against (`remote-ca.pem`), the head's launch token
//! (`face-state/head.token`) and the record's identity. Every verb on the
//! admin machine reaches the head through that pointer; the verbs that
//! act on the habitat's machine itself (`up`, `down`) run there over SSH.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::process::{Command, ExitCode, Stdio};

use super::{default_habitat_image_tag, face_state_dir, published_image, head_url_file, http_surface_call, manifest_pin_in_text, usage_text, HABITAT_PIN, HALE_GIT};
use crate::dna::local_habitat_dir;

/// The pointer's file, in the local habitat's directory.
const POINTER: &str = "remote.json";

/// The variables a container on the habitat's machine is told its address
/// by: the address its person-facing listeners bind (`LISTEN`) and the
/// name the habitat is reached by (`ADDRESS`).
pub(super) const LISTEN_ENV: &str = "HALE_DNA_HABITAT_LISTEN";
pub(super) const ADDRESS_ENV: &str = "HALE_DNA_HABITAT_ADDRESS";
/// The record a run of `hale habitat` on the machine must find there
/// before it stops or removes anything (`down`): the pointer's identity.
pub(super) const EXPECT_ENV: &str = "HALE_DNA_HABITAT_EXPECT";

/// What the person's environment carries to the containers on the
/// habitat's machine, as a local `up` hands it to its body and face.
const FORWARDED: &[&str] = &[
    "HALE_DNA_DISCOVER",
    "HALE_DNA_GRAFANA",
    "HALE_DNA_TRUSTED_LOCAL",
    "HALE_DNA_WAIT_SCALE",
    "HALE_DNA_FORGE",
    "HALE_DNA_COMPOSE",
    "HALE_DNA_SUITE_TAG",
    "LOTUS_DRAIN_GRACE_MS",
    "HALE_DNA_MEMORY_DSN_OWNER",
    "HALE_DNA_NATS_URL_OWNER",
];

fn pointer_path() -> PathBuf {
    PathBuf::from(local_habitat_dir()).join(POINTER)
}

/// The pointer to a habitat on another machine, when this machine holds one.
pub(super) fn pointer() -> Option<serde_json::Value> {
    pointer_at(&PathBuf::from(local_habitat_dir()))
}

/// GH #1758: the pointer the habitat directory `dir` holds, if any.
pub(super) fn pointer_at(dir: &std::path::Path) -> Option<serde_json::Value> {
    let text = std::fs::read_to_string(dir.join(POINTER)).ok()?;
    serde_json::from_str(&text).ok().filter(|v: &serde_json::Value| v["host"].as_str().is_some_and(|h| !h.is_empty()))
}

/// The refusal of a verb that acts on the habitat's genome on this machine
/// while the habitat runs on another.
pub(super) fn refuse_local(verb: &str) -> Option<ExitCode> {
    let p = pointer()?;
    eprintln!(
        "hale habitat {verb}: the habitat `{}` runs on {} (`hale habitat up --host {}`), and `{verb}` acts on a habitat's genome on this machine; it has no route through the head",
        p["name"].as_str().unwrap_or(""),
        p["host"].as_str().unwrap_or(""),
        p["host"].as_str().unwrap_or("")
    );
    Some(ExitCode::from(2))
}

/// How the person reaches the machine over SSH: their own login.
#[derive(Clone, Default)]
struct Target {
    host: String,
    user: Option<String>,
    port: Option<u16>,
}

impl Target {
    fn of(p: &serde_json::Value) -> Target {
        Target {
            host: p["host"].as_str().unwrap_or("").to_string(),
            user: p["user"].as_str().filter(|u| !u.is_empty()).map(str::to_string),
            port: p["ssh_port"].as_u64().and_then(|n| u16::try_from(n).ok()).filter(|n| *n > 0),
        }
    }
    fn ssh(&self, tty: bool) -> Command {
        let mut c = Command::new("ssh");
        if let Some(cfg) = std::env::var("HALE_HABITAT_SSH_CONFIG").ok().filter(|v| !v.is_empty()) {
            c.args(["-F", &cfg]);
        }
        c.args(["-o", "BatchMode=yes"]);
        c.args(["-o", &format!("KexAlgorithms={}", pq_kex())]);
        // a shared master connection keeps the exchange it negotiated:
        // a fresh one, so the pin above is the one in force
        c.args(["-o", "ControlPath=none"]);
        if tty {
            c.arg("-tt");
        }
        if let Some(p) = self.port {
            c.args(["-p", &p.to_string()]);
        }
        if let Some(u) = &self.user {
            c.args(["-l", u]);
        }
        c.arg(&self.host);
        c
    }
    /// `script` run by the login shell there: its stdout, or why not.
    fn run(&self, script: &str) -> Result<String, String> {
        let out = self.ssh(false).arg(posix(script)).stdin(Stdio::null()).output().map_err(|e| format!("ssh: {e}"))?;
        if out.status.success() {
            Ok(String::from_utf8_lossy(&out.stdout).into_owned())
        } else {
            Err(format!("ssh {}: {}", self.host, String::from_utf8_lossy(&out.stderr).trim()))
        }
    }
}

/// What a habitat hands ssh as the remote command: `script` run by `sh`,
/// whatever the person's login shell is. ssh hands its command to that
/// shell, and a script written for `sh` is not always one zsh or fish
/// reads alike (zsh refuses a glob that matches nothing, where `sh` passes
/// it on), so each script is the argument of an `sh -c` the login shell
/// only has to start.
pub(super) fn posix(script: &str) -> String {
    format!("exec /bin/sh -c {}", sq(script))
}

/// A script of the habitat's (`readings`) run on `host` over the person's
/// own login, made with the `sudo` that suits the run: at a terminal the
/// session has one (sudo asks there), its output shown as it comes and its
/// outcome line kept back; elsewhere `sudo -n` and the output captured.
/// The outcome, or why it failed.
/// The post-quantum key exchanges every SSH connection the habitat makes
/// admits, in preference order (the `ssh` provider's `PQ_KEX` in
/// dna/core/ssh_provider.hl): ML-KEM-768 and Streamlined NTRU Prime, each
/// hybridized with X25519.
pub(super) const PQ_KEX: [&str; 2] = ["mlkem768x25519-sha256", "sntrup761x25519-sha512@openssh.com"];

/// `PQ_KEX` narrowed to the exchanges this machine's `ssh` knows (`ssh -Q
/// kex`, read once): an OpenSSH before 9.9 refuses a `KexAlgorithms` naming
/// `mlkem768x25519-sha256` outright, though it speaks `sntrup761x25519`.
/// When it knows neither (or cannot say), the whole list is handed over,
/// and ssh refuses it with its own reason rather than falling back to a
/// classical exchange.
pub(super) fn pq_kex() -> String {
    static KNOWN: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    KNOWN
        .get_or_init(|| {
            let known = Command::new("ssh").args(["-Q", "kex"]).output().map(|o| String::from_utf8_lossy(&o.stdout).into_owned()).unwrap_or_default();
            pq_kex_of(&known)
        })
        .clone()
}

/// `PQ_KEX` narrowed to those `known` lists one per line; all of it when
/// none is.
fn pq_kex_of(known: &str) -> String {
    let have: Vec<&str> = PQ_KEX.iter().copied().filter(|k| known.lines().any(|l| l.trim() == *k)).collect();
    if have.is_empty() { PQ_KEX.join(",") } else { have.join(",") }
}

pub(super) fn login_script(host: &str, user: Option<&str>, port: Option<u16>, script: impl Fn(&str) -> String) -> Result<String, String> {
    use std::io::{Read, Write};
    let t = Target { host: host.to_string(), user: user.map(str::to_string), port };
    let tty = std::io::IsTerminal::is_terminal(&std::io::stdin());
    let mut child = t
        .ssh(tty)
        .arg(posix(&script(super::readings::sudo_word(tty))))
        .stdin(if tty { Stdio::inherit() } else { Stdio::null() })
        .stdout(Stdio::piped())
        .stderr(if tty { Stdio::inherit() } else { Stdio::piped() })
        .spawn()
        .map_err(|e| format!("ssh: {e}"))?;
    let mut all = String::new();
    if let Some(mut out) = child.stdout.take() {
        let mut pending = String::new();
        let mut buf = [0u8; 4096];
        let mut shown = std::io::stdout();
        while let Ok(n) = out.read(&mut buf) {
            if n == 0 {
                break;
            }
            let chunk = String::from_utf8_lossy(&buf[..n]).into_owned();
            all.push_str(&chunk);
            if !tty {
                continue;
            }
            // a terminal's: every line but the outcome, and a prompt (a
            // line not ended yet that cannot be the outcome) at once
            pending.push_str(&chunk);
            while let Some(i) = pending.find('\n') {
                let line: String = pending.drain(..=i).collect();
                let bare = line.trim_start_matches('\r');
                if !super::readings::OUTCOMES.iter().any(|m| bare.starts_with(m)) {
                    let _ = shown.write_all(line.as_bytes());
                }
            }
            let p = pending.trim_start_matches('\r');
            let held = super::readings::OUTCOMES.iter().any(|m| m.starts_with(p) || p.starts_with(m));
            if !pending.is_empty() && !held {
                let _ = shown.write_all(pending.as_bytes());
                pending.clear();
            }
            let _ = shown.flush();
        }
    }
    let mut err = String::new();
    if let Some(mut e) = child.stderr.take() {
        let _ = e.read_to_string(&mut err);
    }
    let status = child.wait().map_err(|e| format!("ssh: {e}"))?;
    if status.success() {
        Ok(super::readings::outcome_of(&all))
    } else if status.code() == Some(255) {
        Err(format!("ssh {host} did not connect{}", if err.trim().is_empty() { String::new() } else { format!(": {}", err.trim()) }))
    } else {
        Err(super::readings::last_words(&err, &all))
    }
}

/// The habitat's key on a host it places on, put there or taken off over
/// the person's own SSH login, as `up --host` reaches a machine: the line
/// `add_host` answers, appended to `user`'s `~/.ssh/authorized_keys` once,
/// or every line carrying the habitat's comment (`habitat-<key>`) removed.
/// The habitat's own key never authorizes itself.
pub(super) fn authorize_key(host: &str, user: &str, port: Option<u16>, line: &str) -> Result<(), String> {
    let t = Target { host: host.to_string(), user: Some(user.to_string()).filter(|u| !u.is_empty()), port };
    t.run(&authorize_script(line)).map(|_| ())
}

fn authorize_script(line: &str) -> String {
    format!(
        "umask 077; mkdir -p ~/.ssh && touch ~/.ssh/authorized_keys && {{ grep -qxF {l} ~/.ssh/authorized_keys || printf '%s\\n' {l} >> ~/.ssh/authorized_keys; }}",
        l = sq(line)
    )
}

pub(super) fn unauthorize_key(host: &str, user: &str, port: Option<u16>, comment: &str) -> Result<(), String> {
    let t = Target { host: host.to_string(), user: Some(user.to_string()).filter(|u| !u.is_empty()), port };
    t.run(&unauthorize_script(comment)).map(|_| ())
}

fn unauthorize_script(comment: &str) -> String {
    format!(
        "f=~/.ssh/authorized_keys; [ -f \"$f\" ] || exit 0; awk -v c={c} '$NF != c' \"$f\" > \"$f.hale.$$\" && cat \"$f.hale.$$\" > \"$f\"; rm -f \"$f.hale.$$\"",
        c = sq(comment)
    )
}

/// The account a habitat logs into a host as, when the person names none:
/// one of its own (`hale-<allocation key>`), never the person's, made over
/// their login (`provision_user`) and removed with the host
/// (`remove_user`). One per habitat, so two habitats on one host never
/// share a login, and one's teardown never removes the other's.
pub(super) fn habitat_user(identity: &str) -> String {
    format!("hale-{}", &identity[..12.min(identity.len())])
}

/// Whether `user` is an account the habitat made (`habitat_user`).
pub(super) fn is_habitat_user(user: &str) -> bool {
    user.strip_prefix("hale-").is_some_and(|k| k.len() == 12 && k.chars().all(|c| c.is_ascii_hexdigit()))
}

/// The habitat's own account on a host, made over the person's login with
/// their sudo (asked at their terminal), with no sudo of its own and the
/// habitat's key its only `authorized_keys` line. On Linux a system user
/// with its own home, in the `docker` group (which is root-equivalent: this
/// keeps the habitat out of the person's account, not out of the host). On
/// macOS a hidden user (`dscl`, a uid below 500, no password, so nothing
/// but the key logs it in) admitted to Remote Login when Remote Login is
/// limited to a group; docker there is the person's own and stays theirs,
/// so a Mac host offers the habitat no compose. Any other system is
/// refused by name.
pub(super) fn provision_user(host: &str, port: Option<u16>, user: &str, line: &str) -> Result<(), String> {
    let t = Target { host: host.to_string(), user: None, port };
    let tty = std::io::IsTerminal::is_terminal(&std::io::stdin());
    let ran = t
        .ssh(tty)
        .arg(posix(&provision_script(user, line, tty)))
        .stdin(if tty { Stdio::inherit() } else { Stdio::null() })
        .status()
        .map_err(|e| format!("ssh: {e}"))?;
    if ran.success() {
        Ok(())
    } else {
        Err(format!("making the account {user} there failed (above){}", if tty { "" } else { "; run it at a terminal, where sudo can ask" }))
    }
}

fn provision_script(user: &str, line: &str, tty: bool) -> String {
    let sudo = if tty { "sudo" } else { "sudo -n" };
    format!(
        r#"set -e; u={u}; l={l}; S="{s}"
case "$(uname -s)" in
Linux)
  command -v useradd >/dev/null || {{ echo 'this host has no useradd: --user names an account you made' >&2; exit 1; }}
  id "$u" >/dev/null 2>&1 || $S useradd --system --create-home --shell /bin/sh "$u"
  if getent group docker >/dev/null; then $S usermod -aG docker "$u"; fi
  h=$(getent passwd "$u" | cut -d: -f6); g=$(id -gn "$u") ;;
Darwin)
  if ! id "$u" >/dev/null 2>&1; then
    taken=$(dscl . -list /Users UniqueID | awk '{{print $2}}')
    uid=401; while [ $uid -lt 500 ] && printf '%s\n' "$taken" | grep -qx "$uid"; do uid=$((uid + 1)); done
    [ $uid -lt 500 ] || {{ echo 'no free uid below 500 for a hidden account' >&2; exit 1; }}
    $S dscl . -create "/Users/$u"
    $S dscl . -create "/Users/$u" UniqueID "$uid"
    $S dscl . -create "/Users/$u" PrimaryGroupID 20
    $S dscl . -create "/Users/$u" UserShell /bin/sh
    $S dscl . -create "/Users/$u" RealName "the hale habitat's account"
    $S dscl . -create "/Users/$u" NFSHomeDirectory "/Users/$u"
    $S dscl . -create "/Users/$u" Password '*'
    $S dscl . -create "/Users/$u" IsHidden 1
    $S install -d -m 755 -o "$u" -g staff "/Users/$u"
  fi
  if dscl . -read /Groups/com.apple.access_ssh >/dev/null 2>&1; then $S dseditgroup -o edit -a "$u" -t user com.apple.access_ssh; fi
  h=$(dscl . -read "/Users/$u" NFSHomeDirectory | awk '{{print $2}}'); g=staff ;;
*) echo "$(uname -s) is neither Linux nor macOS: --user names an account you made" >&2; exit 1 ;;
esac
$S install -d -m 700 -o "$u" -g "$g" "$h/.ssh"
$S sh -c 'f="$1/.ssh/authorized_keys"; touch "$f"; grep -qxF "$2" "$f" || printf "%s\n" "$2" >> "$f"; chown "$3" "$f"; chmod 600 "$f"' sh "$h" "$l" "$u""#,
        u = sq(user),
        l = sq(line),
        s = sudo
    )
}

/// The habitat's own account taken off a host, its home with it, over the
/// person's login with their sudo; nothing when it is not there.
pub(super) fn remove_user(host: &str, port: Option<u16>, user: &str) -> Result<(), String> {
    if !is_habitat_user(user) {
        return Err(format!("{user} is not an account the habitat made"));
    }
    let t = Target { host: host.to_string(), user: None, port };
    let tty = std::io::IsTerminal::is_terminal(&std::io::stdin());
    let sudo = if tty { "sudo" } else { "sudo -n" };
    let ran = t
        .ssh(tty)
        .arg(posix(&remove_user_script(user, sudo)))
        .stdin(if tty { Stdio::inherit() } else { Stdio::null() })
        .status()
        .map_err(|e| format!("ssh: {e}"))?;
    if ran.success() {
        Ok(())
    } else {
        Err(format!("removing the account {user} there failed{}", if tty { "" } else { " (sudo needs a terminal)" }))
    }
}

/// The account removed, its sessions ended first: the habitat's own SSH
/// session there, and on Linux the user manager logind started for it, are
/// still exiting just after the habitat's last act, and `userdel` refuses a
/// user with a process. Retried a few seconds; its home goes with it. On
/// macOS the record is deleted with `dscl` and its home under /Users with
/// it, and it leaves the Remote Login group.
fn remove_user_script(user: &str, sudo: &str) -> String {
    format!(
        r#"u={u}; S="{s}"; id "$u" >/dev/null 2>&1 || exit 0
case "$(uname -s)" in
Darwin)
  $S pkill -KILL -u "$u" 2>/dev/null
  h=$(dscl . -read "/Users/$u" NFSHomeDirectory 2>/dev/null | awk '{{print $2}}')
  if dscl . -read /Groups/com.apple.access_ssh >/dev/null 2>&1; then $S dseditgroup -o edit -d "$u" -t user com.apple.access_ssh 2>/dev/null; fi
  $S dscl . -delete "/Users/$u" || exit 1
  case "$h" in "/Users/$u") $S rm -rf "$h" ;; esac ;;
*)
  $S loginctl terminate-user "$u" 2>/dev/null; $S pkill -KILL -u "$u" 2>/dev/null
  for _ in 1 2 3 4 5 6 7 8 9 10; do $S userdel -r "$u" 2>/dev/null && exit 0; sleep 1; done; $S userdel -r "$u" ;;
esac"#,
        u = sq(user),
        s = sudo
    )
}

/// The image `image` removed from the host `host` over the person's own
/// login, by its exact reference and never forced, at the `address` and
/// `port` its record held, as `user` unless that was the habitat's own
/// account (gone with the forget; the person's own login then). The host's
/// name is never tried in its place: it may reach another machine, whose
/// "no such image" would clear the note while the image stays. Ok once
/// docker there removed it or says there is no such image; Err when it
/// keeps it (a container uses it), docker there does not answer, or the
/// login does not reach the host.
pub(super) fn remove_image_over(host: &str, address: &str, user: &str, port: Option<u16>, image: &str) -> Result<(), String> {
    if !super::images::is_reference(image) {
        return Err(format!("`{image}` is no image's reference"));
    }
    if address.is_empty() {
        return Err(format!("the address {host} was reached at is not known"));
    }
    let login = Some(user.to_string()).filter(|u| !u.is_empty() && !is_habitat_user(u));
    let t = Target { host: address.to_string(), user: login, port };
    t.run(&remove_image_script(image)).map(|_| ()).map_err(|why| why.replace(&format!("{IMAGE_KEPT} "), ""))
}

/// What the removal script says when docker on the host keeps the image.
const IMAGE_KEPT: &str = "hale-image-kept:";

fn remove_image_script(image: &str) -> String {
    format!(
        "r={i}; docker image rm \"$r\" >/dev/null 2>&1 && exit 0; e=$(docker image inspect \"$r\" 2>&1 >/dev/null); s=$?; if [ $s -ne 0 ] && printf '%s' \"$e\" | grep -qi 'no such image'; then exit 0; fi; if [ $s -eq 0 ]; then echo '{k} a container there still uses it' >&2; else echo \"{k} docker there did not answer: $e\" >&2; fi; exit 3",
        i = sq(image),
        k = IMAGE_KEPT
    )
}

/// What taking the habitat's login off a host is: its own account removed
/// whole, or the line its key took out of an account `--user` named.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Login {
    Account,
    KeyLine,
}

/// What the habitat whose own account is `own` (`habitat_user`) takes off a
/// host it logs into as `user`: that account, or its key's line (`comment`)
/// out of an account `--user` named. Another habitat's account (a
/// `hale-<id>` that is not `own`) is never one: two habitats on a host each
/// remove their own.
pub(super) fn login_removal(user: &str, own: &str, comment: &str) -> Result<Login, String> {
    if is_habitat_user(user) {
        return if user == own {
            Ok(Login::Account)
        } else {
            Err(format!("{user} is another habitat's account (this habitat's is {}), never removed by this one", if own.is_empty() { "unknown" } else { own }))
        };
    }
    if user.is_empty() || comment.is_empty() {
        return Err("the habitat's login there is not known".to_string());
    }
    Ok(Login::KeyLine)
}

/// The habitat's own account its key's comment (`key_comment`) names, ""
/// when it names none.
pub(super) fn own_user_of(comment: &str) -> String {
    comment.strip_prefix("habitat-").map(|k| format!("hale-{k}")).filter(|u| is_habitat_user(u)).unwrap_or_default()
}

/// The command that takes the habitat's login off a host by hand, run there.
pub(super) fn by_hand(user: &str, comment: &str, login: Login) -> String {
    match login {
        Login::Account => format!("`sudo userdel -r {user}` (macOS: `sudo dscl . -delete /Users/{user} && sudo rm -rf /Users/{user}`)"),
        Login::KeyLine => format!(
            "as {user}: `awk -v c={c} '$NF != c' ~/.ssh/authorized_keys > ~/.ssh/authorized_keys.hale && cat ~/.ssh/authorized_keys.hale > ~/.ssh/authorized_keys && rm ~/.ssh/authorized_keys.hale`",
            c = sq(comment)
        ),
    }
}

/// The habitat's login taken off `host` over the person's own login (`host
/// remove`, `down --forget`): what was done, or (Err) what is left there
/// and the command that removes it. The account goes with sudo, which asks
/// at the person's terminal: off one nothing is run, and the command is
/// printed instead.
pub(super) fn take_off_login(host: &str, port: Option<u16>, user: &str, own: &str, comment: &str) -> Result<String, String> {
    let tty = std::io::IsTerminal::is_terminal(&std::io::stdin());
    take_off_login_with(host, user, own, comment, tty, &mut |login| match login {
        Login::Account => remove_user(host, port, user),
        Login::KeyLine => unauthorize_key(host, user, port, comment),
    })
}

fn take_off_login_with(
    host: &str,
    user: &str,
    own: &str,
    comment: &str,
    tty: bool,
    run: &mut dyn FnMut(Login) -> Result<(), String>,
) -> Result<String, String> {
    let login = login_removal(user, own, comment).map_err(|why| format!("the habitat's login {user} on {host} is kept: {why}"))?;
    let left = |why: &str| match login {
        Login::Account => format!("the habitat's account {user} is left on {host} ({why}): run there {}", by_hand(user, comment, login)),
        Login::KeyLine => format!("the habitat's key is left in {user}@{host}:~/.ssh/authorized_keys ({why}): run there {}", by_hand(user, comment, login)),
    };
    if !tty {
        return Err(left("not at a terminal, where sudo and ssh can ask"));
    }
    match run(login) {
        Ok(()) => Ok(match login {
            Login::Account => format!("the habitat's account {user} is removed from {host}, its home with it, over your SSH login"),
            Login::KeyLine => format!("the habitat's key is out of {user}@{host}:~/.ssh/authorized_keys, over your SSH login"),
        }),
        Err(why) => Err(left(&why)),
    }
}

/// The comment the habitat's public key carries (`habitat-<allocation
/// key>`, the record identity's first 12 hex digits).
pub(super) fn key_comment(identity: &str) -> String {
    format!("habitat-{}", &identity[..12.min(identity.len())])
}

/// A word for the remote shell, single-quoted.
fn sq(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

/// What the machine says of itself: its user's home, uid, gid and name.
/// The docker socket's group is not among them: it is the daemon's, read
/// where the run there mounts it (`in_image`), since the login's shell may
/// see another socket or none (a VM's docker, as Colima's on macOS).
struct Machine {
    home: String,
    uid: String,
    gid: String,
    user: String,
    /// `uname -s` of the login's shell: `Darwin` when the machine's docker
    /// runs in a VM (Colima, Docker Desktop), whose containers never own
    /// the machine's own addresses.
    os: String,
}

fn probe(t: &Target) -> Result<Machine, String> {
    let said = t.run("printf '%s\\n' \"$HOME\"; id -u; id -g; id -un; uname -s; docker version --format '{{.Server.Version}}' >/dev/null 2>&1 && echo docker")?;
    let lines: Vec<&str> = said.lines().map(str::trim).collect();
    if lines.len() < 6 || lines[5] != "docker" {
        return Err(format!("{} answers over SSH, but its docker does not (the habitat's machine needs docker and the user's access to its socket)", t.host));
    }
    if lines[0].is_empty() || !lines[0].starts_with('/') {
        return Err(format!("{} names no home directory for its user", t.host));
    }
    Ok(Machine { home: lines[0].to_string(), uid: lines[1].to_string(), gid: lines[2].to_string(), user: lines[3].to_string(), os: lines[4].to_string() })
}

/// The habitat's directory on its machine and what holds it (the user's
/// data directory, mounted into every container run there).
fn data_dir(m: &Machine) -> String {
    format!("{}/.local/share/hale", m.home)
}

fn habitat_dir(m: &Machine) -> String {
    format!("{}/habitat/local", data_dir(m))
}

/// The address the habitat's person-facing listeners bind on the machine:
/// the address its name resolves to here, which a Linux docker's host
/// network owns; on a machine whose docker runs in a VM (macOS), every
/// interface of the VM, since the VM owns none of the machine's addresses
/// and its port forwarding publishes what listens there on the machine.
fn listen_on(os: &str, resolved: impl FnOnce() -> Result<String, String>) -> Result<String, String> {
    if os == "Darwin" {
        return Ok("0.0.0.0".to_string());
    }
    resolved()
}

/// The address the machine is reached at from here, as this machine
/// resolves its name.
fn listen_address(host: &str) -> Result<String, String> {
    super::ipv4_or_first(host, &super::resolved(host)?)
}

/// How the toolchain image reaches the machine, from the platforms
/// (`<os>/<arch>`) of the machine's docker, of the tag there ("" when it
/// has none) and of the tag here ("" when this docker has none), and
/// whether this toolchain is a release's build: there already; sent from
/// this machine's docker (`docker save | docker load`); for a release's
/// build, the published image pulled for the machine's platform; else built
/// there from this toolchain's commit. A tag of another platform is never
/// used or sent, since the machine could not run it without emulation.
#[derive(Debug, PartialEq)]
enum ImageRoute {
    There,
    Send,
    Pull { mismatch: Option<String> },
    Build { mismatch: Option<String> },
}

fn image_route(machine: &str, there: &str, here: &str, release: bool) -> ImageRoute {
    if !there.is_empty() && there == machine {
        return ImageRoute::There;
    }
    if !here.is_empty() && here == machine {
        return ImageRoute::Send;
    }
    let mismatch = [there, here].iter().find(|p| !p.is_empty()).map(|p| p.to_string());
    if release {
        ImageRoute::Pull { mismatch }
    } else {
        ImageRoute::Build { mismatch }
    }
}

/// The commit a tag names, from `git ls-remote <repo> refs/tags/<tag>
/// refs/tags/<tag>^{}`: an annotated tag's peeled line, else the tag's own.
fn tag_commit(ls_remote: &str, tag: &str) -> Option<String> {
    let own = format!("refs/tags/{tag}");
    let peeled = format!("refs/tags/{tag}^{{}}");
    let mut found = None;
    for (sha, name) in ls_remote.lines().filter_map(|l| l.split_once('\t')) {
        if name.trim() == peeled {
            return Some(sha.trim().to_string());
        }
        if name.trim() == own {
            found = Some(sha.trim().to_string());
        }
    }
    found
}

/// Whether this toolchain is the build of its version's release: the
/// release tag `v<version>` on the toolchain's repository (a nightly's,
/// its `nightly-YYYY-MM-DD` tag) names this build's commit. A build from
/// any other commit shares the version string and is never one; so is any
/// build when the tag cannot be read.
fn is_release_build() -> bool {
    let pin = HABITAT_PIN.trim();
    if pin.is_empty() {
        return false;
    }
    let tag = super::hosted::release_tag(env!("CARGO_PKG_VERSION"));
    let out = Command::new("git")
        .args(["ls-remote", HALE_GIT, &format!("refs/tags/{tag}"), &format!("refs/tags/{tag}^{{}}")])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output();
    match out {
        Ok(o) if o.status.success() => tag_commit(&String::from_utf8_lossy(&o.stdout), &tag).is_some_and(|c| c == pin),
        _ => false,
    }
}

/// `<os>/<arch>` of a docker answer, `amd64` and `x86_64` alike.
fn platform(os: &str, arch: &str) -> String {
    let arch = match arch.trim() {
        "x86_64" => "amd64",
        "aarch64" => "arm64",
        a => a,
    };
    format!("{}/{arch}", os.trim())
}

fn ensure_image(t: &Target, tag: &str) -> Result<String, String> {
    let machine = t.run("docker version --format '{{.Server.Os}} {{.Server.Arch}}'")?;
    let (os, arch) = machine.trim().split_once(' ').unwrap_or(("", ""));
    let machine = platform(os, arch);
    let there = t.run(&format!("docker image inspect --format '{{{{.Os}}}} {{{{.Architecture}}}}' {} 2>/dev/null || true", sq(tag)))?;
    let there = there.trim().split_once(' ').map(|(o, a)| platform(o, a)).unwrap_or_default();
    let here = Command::new("docker").args(["image", "inspect", "--format", "{{.Os}} {{.Architecture}}", tag]).output().ok().filter(|o| o.status.success()).map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string()).unwrap_or_default();
    let here = here.split_once(' ').map(|(o, a)| platform(o, a)).unwrap_or_default();
    let route = image_route(&machine, &there, &here, is_release_build());
    if route == ImageRoute::There {
        return Ok(format!("{:<8}{tag} (on {} already, {machine})", "image", t.host));
    }
    if route == ImageRoute::Send {
        super::progress(&format!("sending the image {tag} to {}", t.host));
        let mut save = Command::new("docker").args(["save", tag]).stdout(Stdio::piped()).spawn().map_err(|e| format!("docker save: {e}"))?;
        let stdout = save.stdout.take().ok_or("docker save: no output")?;
        let loaded = t.ssh(false).arg(posix("docker load -q")).stdin(stdout).stdout(Stdio::null()).status().map_err(|e| format!("ssh: {e}"))?;
        let saved = save.wait().map_err(|e| format!("docker save: {e}"))?;
        if !saved.success() || !loaded.success() {
            return Err(format!("the image {tag} could not be sent to {}", t.host));
        }
        return Ok(format!("{:<8}{tag} (sent from this machine, {machine})", "image"));
    }
    let mismatch = match &route {
        ImageRoute::Pull { mismatch: Some(p) } | ImageRoute::Build { mismatch: Some(p) } => format!(" ({tag} is {p} and {} runs {machine})", t.host),
        _ => String::new(),
    };
    if matches!(route, ImageRoute::Pull { .. }) {
        let published = published_image();
        super::progress(&format!("pulling {published} on {}{mismatch}", t.host));
        let ours = Command::new(std::env::current_exe().map_err(|e| e.to_string())?).arg("--version").output().map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string()).unwrap_or_default();
        // pulled, its digest held to the release's signature before anything
        // of it runs there, then run and tagged by that digest alone
        let key = super::release::built_in_key()?;
        let release_tag = super::hosted::release_tag(env!("CARGO_PKG_VERSION"));
        let mut there = |args: &[&str]| t.run(&docker_line(args)).ok();
        let why = match super::release::adopt_published(&published, &release_tag, tag, &ours, Some(&machine), key.as_ref(), &super::release::curl, &mut there) {
            Ok(pinned) => return Ok(format!("{:<8}{tag} (pulled there as {published}, {pinned})", "image")),
            Err(super::release::NotAdopted::NotPulled) => format!("has no {machine} image"),
            Err(super::release::NotAdopted::AnotherBuild) => "is another build".to_string(),
            Err(super::release::NotAdopted::Unsigned(why)) => format!("is refused ({why})"),
        };
        super::progress(&format!("{published} {why} on {}; building it there instead", t.host));
    }
    build_there(t, tag, &machine, &mismatch)
}

/// A docker command as a script line for the host: every argument quoted,
/// its output and nothing else on stdout (`pull -q` prints the reference).
pub(super) fn docker_line(args: &[&str]) -> String {
    let mut s = "docker".to_string();
    for a in args {
        s.push(' ');
        s.push_str(&sq(a));
    }
    s
}

/// The toolchain image built on the machine from this toolchain's commit
/// on its repository, the source a local habitat's compose renders as its
/// `build:`. Its docker needs BuildKit (the `buildx` plugin): the
/// Dockerfile builds only the stages the chosen one needs.
fn build_there(t: &Target, tag: &str, machine: &str, mismatch: &str) -> Result<String, String> {
    let pin = HABITAT_PIN.trim();
    if pin.is_empty() {
        return Err(format!("no image of this toolchain reaches {}{mismatch}, and this toolchain was built outside a git checkout, so it names no commit to build one from (`--image <tag>` names an image there)", t.host));
    }
    let short = &pin[..12.min(pin.len())];
    if t.run("docker buildx version >/dev/null 2>&1 && echo yes || echo no")?.trim() != "yes" {
        return Err(format!(
            "building the toolchain image on {h} needs docker's buildx plugin there, which it lacks (Docker Desktop and Linux's docker packages ship it; Homebrew's docker does not). With Homebrew, once:\n  ssh {h} 'brew install docker-buildx && mkdir -p ~/.docker/cli-plugins && ln -sfn \"$(brew --prefix)/opt/docker-buildx/bin/docker-buildx\" ~/.docker/cli-plugins/docker-buildx'",
            h = t.host
        ));
    }
    super::progress(&format!("building the image {tag} on {} from hale-lang/hale@{short}{mismatch}; once per toolchain commit, and a first build compiles the compiler (tens of minutes)", t.host));
    let context = format!("{HALE_GIT}#{pin}");
    let built = t
        .ssh(false)
        .arg(posix(&format!("docker build -t {} {}", sq(tag), sq(&context))))
        .stdin(Stdio::null())
        .stdout(std::process::Stdio::from(std::io::stderr()))
        .status()
        .map_err(|e| format!("ssh: {e}"))?;
    if !built.success() {
        return Err(format!("building {tag} on {} from {context} failed (above); the commit must be on GitHub, so push it, or `--image <tag>` names an image there", t.host));
    }
    Ok(format!("{:<8}{tag} (built on {} from hale-lang/hale@{short}, {machine})", "image", t.host))
}

/// The `docker run` on the machine that runs `hale habitat <args>` in the
/// toolchain image as its user, with its data directory and the docker
/// socket, on the host's network: the same `hale` a local habitat runs.
/// At a terminal (`tty`) the run is interactive with a terminal of its own.
fn in_image(m: &Machine, p: &serde_json::Value, args: &[&str], tty: bool) -> String {
    in_image_io(m, p, args, if tty { ImageIo::Terminal } else { ImageIo::None })
}

/// What a run in the toolchain image is given of this side's stdin: none,
/// the stream as it is (a pipe, `-i`), or a terminal (`-i -t`).
#[derive(Clone, Copy, PartialEq, Debug)]
enum ImageIo {
    None,
    Stdin,
    Terminal,
}

fn in_image_io(m: &Machine, p: &serde_json::Value, args: &[&str], io: ImageIo) -> String {
    in_image_with(m, p, args, io, false)
}

/// The host a run in the toolchain image dials a port published on the
/// habitat machine's loopback at, when that is not its own `127.0.0.1`:
/// on a Mac, docker runs in a VM, and `--network host` is the VM's network,
/// so the Mac's loopback (where the habitat publishes its Forgejo, its
/// memory and its nerves) is `host.docker.internal`, as the habitat's own
/// `body` and `face` reach it there.
fn image_loopback_host(m: &Machine) -> Option<&'static str> {
    (m.os == "Darwin").then_some("host.docker.internal")
}

/// `in_image_io`; with `loopback`, the run is told where the machine's
/// loopback is (`HALE_DNA_LOOPBACK_HOST`, and the name mapped to the
/// host's gateway) when that is not its own.
fn in_image_with(m: &Machine, p: &serde_json::Value, args: &[&str], io: ImageIo, loopback: bool) -> String {
    let data = data_dir(m);
    let image = p["image"].as_str().unwrap_or("");
    let mut env = vec![
        ("HOME", m.home.clone()),
        ("USER", m.user.clone()),
        ("XDG_DATA_HOME", format!("{}/.local/share", m.home)),
        // state a run there keeps (an organism head's launch token and
        // key) under the data directory every run there mounts
        ("XDG_STATE_HOME", format!("{data}/state")),
        ("HALE_DNA_HABITAT", habitat_dir(m)),
        ("HALE_VAULT_DIR", format!("{data}/vault")),
        ("HALE_HABITAT_IMAGE", image.to_string()),
        (LISTEN_ENV, p["listen"].as_str().unwrap_or("127.0.0.1").to_string()),
        (ADDRESS_ENV, p["host"].as_str().unwrap_or("").to_string()),
        (EXPECT_ENV, p["identity"].as_str().unwrap_or("").to_string()),
        // the machine's exporter is the person's login's to install over
        // SSH (a Mac's is launchd's, outside the image), never the image's
        ("HALE_DNA_NODE_EXPORTER", "off".to_string()),
    ];
    let reach = if loopback { image_loopback_host(m) } else { None };
    if let Some(host) = reach {
        env.push(("HALE_DNA_LOOPBACK_HOST", host.to_string()));
    }
    for k in FORWARDED {
        if let Ok(v) = std::env::var(k) {
            if !v.is_empty() {
                env.push((k, v));
            }
        }
    }
    // the socket's group as the run sees it: the daemon's socket, mounted
    // the same way into the same image
    let mut line = format!(
        "mkdir -p {d} && sg=$(docker run --rm --entrypoint stat -v /var/run/docker.sock:/var/run/docker.sock {i} -c %g /var/run/docker.sock) && exec docker run --rm {it}--network host --label {lb} --user {u}:{g} --group-add \"$sg\" -v {d}:{d} -v /var/run/docker.sock:/var/run/docker.sock -w {h}",
        d = sq(&data),
        i = sq(image),
        lb = sq(&format!("hale.habitat.dir={}", habitat_dir(m))),
        it = match io {
            ImageIo::Terminal => "-i -t ",
            ImageIo::Stdin => "-i ",
            ImageIo::None => "",
        },
        u = sq(&m.uid),
        g = sq(&m.gid),
        h = sq(&m.home),
    );
    if let Some(host) = reach {
        line.push_str(&format!(" --add-host {}", sq(&format!("{host}:host-gateway"))));
    }
    for (k, v) in env {
        line.push_str(&format!(" -e {}", sq(&format!("{k}={v}"))));
    }
    line.push_str(&format!(" {} habitat", sq(image)));
    for a in args {
        line.push(' ');
        line.push_str(&sq(a));
    }
    line
}

/// The habitat's state on its machine the pointer is made from: the head's
/// URL, its launch token and the record's identity ("" for what is not
/// there).
fn remote_state(t: &Target, m: &Machine) -> Result<(String, String, String), String> {
    let hab = habitat_dir(m);
    let said = t.run(&format!(
        "cat {u} 2>/dev/null; echo '--'; cat {k} 2>/dev/null; echo '--'; cat {g} 2>/dev/null; true",
        u = sq(&format!("{hab}/head.url")),
        k = sq(&format!("{hab}/face-state/head.token")),
        g = sq(&format!("{hab}/genome/hale.toml")),
    ))?;
    let mut parts = said.splitn(3, "--\n");
    let url = parts.next().unwrap_or("").trim().to_string();
    let token = parts.next().unwrap_or("").trim().to_string();
    let identity = manifest_pin_in_text(parts.next().unwrap_or("")).unwrap_or_default();
    Ok((url, token, identity))
}

/// The habitat's CA certificate on its machine (`<habitat>/tls/ca.pem`,
/// "" when it has none): what the pointer keeps (`remote-ca.pem`) and every
/// verb here verifies the habitat's head and face against.
fn remote_ca(t: &Target, m: &Machine) -> Result<String, String> {
    let ca = t.run(&format!("cat {} 2>/dev/null; true", sq(&format!("{}/tls/ca.pem", habitat_dir(m)))))?;
    Ok(if ca.contains("-----BEGIN CERTIFICATE-----") { ca } else { String::new() })
}

/// The CA kept beside the pointer, written as the habitat's machine holds
/// it; one there before is removed when the habitat has none.
fn write_remote_ca(ca: &str) -> Result<(), String> {
    let path = PathBuf::from(local_habitat_dir()).join(super::tls::REMOTE_CA);
    if ca.is_empty() {
        let _ = std::fs::remove_file(&path);
        return Ok(());
    }
    std::fs::create_dir_all(local_habitat_dir()).map_err(|e| format!("create {}: {e}", local_habitat_dir()))?;
    std::fs::write(&path, ca).map_err(|e| format!("write {}: {e}", path.display()))
}

/// The head's launch token kept beside the pointer (`face-state/head.token`,
/// mode 0600): the bearer every verb here presents to the head.
fn write_head_token(token: &str) -> Result<(), String> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let state = face_state_dir();
    std::fs::create_dir_all(&state).map_err(|e| format!("create {}: {e}", state.display()))?;
    let path = state.join("head.token");
    let mut f = std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(&path).map_err(|e| format!("write {}: {e}", path.display()))?;
    f.write_all(format!("{token}\n").as_bytes()).map_err(|e| format!("write {}: {e}", path.display()))
}
/// What a refresh of the pointer's launch token decides (GH #2393, and its
/// review): the machine's token is written here only when the record there
/// is the one this pointer names, since a habitat recreated on the same
/// host answers with its own record and its own token, and that token
/// would sign this pointer in to the wrong habitat.
#[derive(Debug, PartialEq)]
pub(super) enum Refresh {
    /// the token the machine holds is the copy here already
    Unchanged,
    /// the machine's token differs and the record is this pointer's: written
    Refreshed,
    /// not written, and why: the record there is not this pointer's, or the
    /// machine could not be read
    Skipped(String),
}

/// The decision alone, from what the machine said: testable without SSH.
pub(super) fn refresh_decision(host: &str, expected_identity: &str, found_identity: &str, kept_token: &str, found_token: &str) -> Refresh {
    if let Some(why) = pointer_refusal(host, expected_identity, found_identity) {
        return Refresh::Skipped(why);
    }
    if found_token.is_empty() || found_token == kept_token {
        return Refresh::Unchanged;
    }
    Refresh::Refreshed
}

/// GH #2393: the head mints a new launch token at every start, so a
/// restart of the habitat's head (a `docker restart`, an image update, a
/// crash) leaves every pointer's copy refused as unauthenticated. A verb
/// that reads the habitat's machine anyway refreshes the copy from there
/// first: the token the machine holds now, written here when it differs
/// and the record there is this pointer's. A machine that cannot be
/// reached changes nothing (the verb goes on with the copy it has, and the
/// head's refusal names the fix).
pub(super) fn refresh_head_token(p: &serde_json::Value) -> Refresh {
    let t = Target::of(p);
    let m = match probe(&t) {
        Ok(m) => m,
        Err(why) => return Refresh::Skipped(format!("the habitat's machine could not be read: {why}")),
    };
    let (_, token, identity) = match remote_state(&t, &m) {
        Ok(state) => state,
        Err(why) => return Refresh::Skipped(format!("the habitat's state could not be read: {why}")),
    };
    let expected = p["identity"].as_str().unwrap_or("");
    let decision = refresh_decision(&t.host, expected, &identity, &super::head_token(), &token);
    if decision == Refresh::Refreshed && write_head_token(&token).is_err() {
        return Refresh::Skipped("the pointer's copy could not be written".to_string());
    }
    decision
}
fn write_pointer(p: &serde_json::Value, token: &str) -> Result<(), String> {
    std::fs::create_dir_all(local_habitat_dir()).map_err(|e| format!("create {}: {e}", local_habitat_dir()))?;
    std::fs::write(head_url_file(), format!("{}\n", p["head"].as_str().unwrap_or(""))).map_err(|e| format!("write {}: {e}", head_url_file().display()))?;
    if !token.is_empty() {
        write_head_token(token)?;
    }
    std::fs::write(pointer_path(), format!("{}\n", serde_json::to_string_pretty(p).unwrap_or_default())).map_err(|e| format!("write {}: {e}", pointer_path().display()))
}

/// The pointer removed, last of what a forget does.
fn remove_pointer() {
    let _ = std::fs::remove_file(face_state_dir().join("head.token"));
    let _ = std::fs::remove_dir(face_state_dir());
    let _ = std::fs::remove_file(head_url_file());
    let _ = std::fs::remove_file(PathBuf::from(local_habitat_dir()).join(super::tls::REMOTE_CA));
    let _ = std::fs::remove_file(pointer_path());
    let dir = PathBuf::from(local_habitat_dir());
    // and the `habitat` directory holding it, when that leaves it empty
    if std::fs::remove_dir(&dir).is_ok() {
        if let Some(parent) = dir.parent().filter(|p| p.file_name().is_some_and(|n| n == "habitat")) {
            let _ = std::fs::remove_dir(parent);
        }
    }
}

/// Whether `given` names the machine the pointer records as `kept`: the same
/// name in any case, a bare name that is the other's first label (`rack-a` for
/// `rack-a.example.net`), or two names that resolve to an address in common.
fn same_machine(kept: &str, given: &str) -> bool {
    let norm = |h: &str| h.trim().trim_end_matches('.').to_ascii_lowercase();
    let (k, g) = (norm(kept), norm(given));
    if k.is_empty() || g.is_empty() {
        return false;
    }
    if k == g || (!g.contains('.') && k.split('.').next() == Some(g.as_str())) || (!k.contains('.') && g.split('.').next() == Some(k.as_str())) {
        return true;
    }
    let addrs = |h: &str| -> Vec<std::net::IpAddr> {
        use std::net::ToSocketAddrs;
        (h, 22).to_socket_addrs().map(|a| a.map(|s| s.ip()).collect()).unwrap_or_default()
    };
    let ka = addrs(&k);
    !ka.is_empty() && addrs(&g).iter().any(|a| ka.contains(a))
}

/// Whether something accepts a connection at `url`'s host and port.
pub(super) fn answers(url: &str) -> bool {
    use std::net::ToSocketAddrs;
    let rest = url.split("://").nth(1).unwrap_or(url);
    let hostport = rest.split('/').next().unwrap_or("");
    let Ok(addrs) = hostport.to_socket_addrs() else { return false };
    addrs.into_iter().any(|a| std::net::TcpStream::connect_timeout(&a, std::time::Duration::from_millis(500)).is_ok())
}

/// The face's URL beside the head's: the block's base, the port before it.
fn face_of(head: &str) -> String {
    match head.rsplit_once(':') {
        Some((h, p)) => match p.trim_end_matches('/').parse::<u16>() {
            Ok(port) if port > 0 => format!("{h}:{}", port - 1),
            _ => String::new(),
        },
        None => String::new(),
    }
}

/// `hale habitat up --host <name> [--user <u>] [--port <n>]`, with `up`'s
/// own flags (`rest`) passed on to the `up` run on the machine.
pub(super) fn up(host: &str, user: Option<&str>, port: Option<u16>, name: &str, image: Option<&str>, attach: bool, rest: &[String]) -> ExitCode {
    match up_lines(host, user, port, name, image, attach, rest) {
        Ok(lines) => {
            for l in lines {
                println!("{l}");
            }
            ExitCode::SUCCESS
        }
        Err(why) => {
            eprintln!("hale habitat up --host {host}: {why}");
            ExitCode::from(1)
        }
    }
}

fn up_lines(host: &str, user: Option<&str>, port: Option<u16>, name: &str, image: Option<&str>, attach: bool, rest: &[String]) -> Result<Vec<String>, String> {
    let kept = pointer();
    // the host as the pointer records it, when `host` names that machine
    // another way (`rack-a` for `rack-a.example.net`): the pointer keeps one
    // spelling, and a second `up` is the same upgrade in place
    let recorded = kept.as_ref().and_then(|k| k["host"].as_str()).filter(|k| same_machine(k, host)).map(str::to_string);
    let host = recorded.as_deref().unwrap_or(host);
    if let Some(k) = &kept {
        let (kname, khost) = (k["name"].as_str().unwrap_or(""), k["host"].as_str().unwrap_or(""));
        if khost != host || kname != name {
            return Err(format!(
                "this machine points at the habitat `{kname}` on {khost} already: `hale habitat up --name {kname} --host {khost}` upgrades it in place; to point at another habitat instead, `hale habitat down --forget` removes this one first, and everything it holds"
            ));
        }
    } else if PathBuf::from(local_habitat_dir()).join("genome").exists() {
        return Err(format!("this machine runs a habitat of its own ({}): a machine points at one habitat, here or on another host", local_habitat_dir()));
    }
    let t = Target { host: host.to_string(), user: user.map(str::to_string), port };
    super::progress(&format!("reaching {host} over SSH"));
    let m = probe(&t)?;
    let listen = listen_on(&m.os, || listen_address(host))?;
    let tag = image.map(str::to_string).or_else(|| std::env::var("HALE_HABITAT_IMAGE").ok().map(|v| v.trim().to_string()).filter(|v| !v.is_empty())).unwrap_or_else(|| default_habitat_image_tag(HABITAT_PIN.trim()));
    // a second `up` reconnects: the habitat there must be the one the
    // pointer names, by its record's identity
    let (_, _, before) = remote_state(&t, &m)?;
    // a habitat already running there, and no pointer here: pointing a second
    // directory at it is a choice, never what a shell that names another
    // habitat's directory (XDG_DATA_HOME) does by itself
    if let Some(why) = attach_refusal(host, kept.is_some(), &before, attach) {
        return Err(why);
    }
    if let Some(k) = &kept {
        let recorded = k["identity"].as_str().unwrap_or("");
        if !recorded.is_empty() && before != recorded {
            return Err(format!(
                "the habitat on {host} is not the one this machine points at (its record is {}, the pointer's {}); nothing was changed",
                if before.is_empty() { "gone".to_string() } else { format!("{}…", &before[..12.min(before.len())]) },
                &recorded[..12.min(recorded.len())]
            ));
        }
    }
    let mut out = vec![format!("habitat {name} on {host} ({}, its user {})", habitat_dir(&m), m.user)];
    out.push(ensure_image(&t, &tag)?);
    let mut p = serde_json::json!({
        "name": name,
        "host": host,
        "user": user.unwrap_or(""),
        "ssh_port": port.unwrap_or(0),
        "listen": listen,
        "image": tag,
        "dir": habitat_dir(&m),
    });
    let mut args: Vec<&str> = vec!["up", "--name", name];
    args.extend(rest.iter().map(String::as_str));
    super::progress(&format!("bringing the habitat up on {host}"));
    let ran = t.ssh(false).arg(posix(&in_image(&m, &p, &args, false))).stdin(Stdio::null()).status().map_err(|e| format!("ssh: {e}"))?;
    if !ran.success() {
        return Err(format!("`hale habitat up` on {host} failed (exit {}); nothing here points at it", ran.code().unwrap_or(-1)));
    }
    let (url, token, identity) = remote_state(&t, &m)?;
    if url.is_empty() || identity.is_empty() {
        return Err(format!("the habitat on {host} came up without a head URL or a record identity; nothing here points at it"));
    }
    if !before.is_empty() && before != identity {
        return Err(format!("the habitat on {host} changed its record identity while it came up; nothing here points at it"));
    }
    // the same readiness a local `up` waits on, over the recorded URL
    let face = face_of(&url);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(180);
    while !(answers(&url) && answers(&face)) {
        if std::time::Instant::now() > deadline {
            return Err(format!("the habitat's head and face did not answer here on {url} and {face} within 180s"));
        }
        std::thread::sleep(std::time::Duration::from_millis(250));
    }
    p["head"] = serde_json::json!(url);
    p["face"] = serde_json::json!(face);
    p["identity"] = serde_json::json!(identity);
    // the habitat's CA, which its head and face are verified against here
    write_remote_ca(&remote_ca(&t, &m)?)?;
    write_pointer(&p, &token)?;
    out.push(format!("{:<8}{face}/", "face"));
    out.push(format!("{:<8}{url} (recorded here in {})", "head", head_url_file().display()));
    let link = super::sign_in_link(&face);
    if !link.is_empty() {
        out.push(format!("{:<8}{link}", "sign in"));
    }
    out.push(format!("{:<8}{}… ({})", "record", &identity[..12.min(identity.len())], if kept.is_some() { "reconnected; the pointer is the same habitat's" } else if attach { "attached: this machine points at it" } else { "pointed at from this machine" }));
    out.push(format!("{:<8}{}{}", "pointer", pointer_path().display(), super::habitat_dir_named_by()));
    if !super::readings::grafana_off() {
        out.push(format!("{:<8}{face}{}", "grafana", super::readings::GRAFANA_PATH));
    }
    if !super::readings::node_exporter_off() {
        super::progress(&format!("installing the node, container and GPU exporters on {host}, over your SSH login"));
        out.extend(super::readings::install_over(host, user, port, &format!("`hale habitat up --host {host}` again retries it")));
    }
    Ok(out)
}

/// Why `up --host` stops before it changes anything, when a habitat already
/// runs on `host` (its record `before`) and this machine has no pointer to
/// it: without `--attach` that is refused, saying where the pointer would
/// go; `--attach` with nothing running there is refused too.
fn attach_refusal(host: &str, pointed: bool, before: &str, attach: bool) -> Option<String> {
    if pointed {
        return None;
    }
    let here = format!("{}{}", pointer_path().display(), super::habitat_dir_named_by());
    if !before.is_empty() && !attach {
        return Some(format!(
            "a habitat already runs on {host} (its record {}…) and this machine has no pointer to it at {here}: `--attach` points this machine at it; nothing was changed",
            &before[..12.min(before.len())]
        ));
    }
    if before.is_empty() && attach {
        return Some(format!("no habitat runs on {host} to attach to: `hale habitat up --host {host}` without `--attach` brings one up; nothing was changed"));
    }
    None
}

/// `hale habitat status` of a habitat on another machine: the pointer, and
/// what its head answers (`Commands::index`, `Commands::allocations`).
pub(super) fn status(p: &serde_json::Value) -> ExitCode {
    let head = p["head"].as_str().unwrap_or("");
    println!("habitat {} on {} ({}; this machine holds its pointer, {}{})", p["name"].as_str().unwrap_or(""), p["host"].as_str().unwrap_or(""), p["dir"].as_str().unwrap_or(""), pointer_path().display(), super::habitat_dir_named_by());
    println!("{:<8}{}", "name", p["name"].as_str().unwrap_or(""));
    let identity = p["identity"].as_str().unwrap_or("");
    println!("{:<8}on {} (record {}…)", "genome", p["host"].as_str().unwrap_or(""), &identity[..12.min(identity.len())]);
    // GH #2393: the launch token this machine presents, refreshed from the
    // habitat's machine before the head is asked anything
    match refresh_head_token(p) {
        Refresh::Refreshed => println!("{:<8}the head's launch token changed since this machine was pointed at it (the head restarted); the pointer's copy is refreshed", "note"),
        Refresh::Skipped(why) => println!("{:<8}the pointer's launch token was not refreshed: {why}", "note"),
        Refresh::Unchanged => {}
    }
    let up = answers(head);
    let face_up = answers(p["face"].as_str().unwrap_or(""));
    println!("{:<8}{}/ ({})", "face", p["face"].as_str().unwrap_or(""), if face_up { "up" } else { "down: `hale habitat up --host` starts it" });
    let link = super::sign_in_link(p["face"].as_str().unwrap_or(""));
    if face_up && !link.is_empty() {
        println!("{:<8}{link}", "sign in");
    }
    if face_up && !super::readings::grafana_off() {
        println!("{:<8}{}{}", "grafana", p["face"].as_str().unwrap_or(""), super::readings::GRAFANA_PATH);
    }
    println!("{:<8}{head} ({})", "head", if up { "up" } else { "down" });
    if !up {
        return ExitCode::SUCCESS;
    }
    // the organisms by their names: the habitat's own by the pointer's, each
    // grafted one by the index's (an allocation names its record's identity)
    let mut names: BTreeMap<String, String> = BTreeMap::new();
    // each organism's revision, by its name, as the index says it: a
    // placement at another says its own
    let mut revisions: BTreeMap<String, (String, String)> = BTreeMap::new();
    names.insert(identity[..12.min(identity.len())].to_string(), p["name"].as_str().unwrap_or("").to_string());
    match http_surface_call(head, "Commands::index", &serde_json::json!({ "limit": 200 })) {
        Ok(v) => {
            if v["ok"] == serde_json::json!(true) && v["name"].as_str().is_some_and(|n| n != p["name"].as_str().unwrap_or("")) {
                println!("{:<8}the head answers as the habitat `{}`, not this pointer's", "note", v["name"].as_str().unwrap_or(""));
            }
            let organisms: Vec<serde_json::Value> = v["organisms"].as_str().and_then(|t| serde_json::from_str(t).ok()).unwrap_or_default();
            for o in organisms {
                if let (Some(k), Some(n)) = (o["key"].as_str(), o["name"].as_str()) {
                    names.insert(k[..12.min(k.len())].to_string(), n.to_string());
                    if let Some(r) = o["revision"].as_str().filter(|r| !r.is_empty()) {
                        revisions.insert(n.to_string(), (r.to_string(), o["digest"].as_str().unwrap_or("").to_string()));
                    }
                }
            }
        }
        Err(e) => println!("{:<8}{e}", "note"),
    }
    // the services placed on its hosts, under their hosts
    if let Ok(v) = http_surface_call(head, "Commands::placements", &serde_json::json!({ "limit": 200 })) {
        if v["ok"] == serde_json::json!(true) {
            for l in super::placements::status_lines(&super::placements::parse_rows(&v).0, &revisions) {
                println!("{l}");
            }
        }
    }
    match http_surface_call(head, "Commands::allocations", &serde_json::json!({ "limit": 200 })) {
        Ok(v) if v["ok"] == serde_json::json!(true) => {
            let rows: Vec<serde_json::Value> = v["allocations"].as_str().and_then(|t| serde_json::from_str(t).ok()).unwrap_or_default();
            println!("allocations, as the head answers:");
            if rows.is_empty() {
                println!("allocations: none");
            }
            for r in rows {
                let f = |k: &str| r[k].as_str().unwrap_or("").to_string();
                // the habitat's own machine is the host `local` in its rows; here it is the machine's name
                let on = if f("applied").is_empty() { f("host") } else { f("applied") };
                let on = if on == "local" { p["host"].as_str().unwrap_or("local").to_string() } else { on };
                let org = f("organism");
                let org = names.get(&org[..12.min(org.len())]).cloned().unwrap_or(org);
                // how it runs, and what fills it when that is another thing
                let by = if f("runs_by").is_empty() || f("runs_by") == f("provider") { f("provider") } else { format!("{} ({})", f("runs_by"), f("provider")) };
                println!("  {:<24} {:<8} {} on {}{}: {}{}", f("allocation"), f("role"), by, on, if org.is_empty() { String::new() } else { format!(", {org}") }, f("state"), if f("detail").is_empty() { String::new() } else { format!(" ({})", f("detail")) });
            }
            // the faces it keeps, each with the link that hands the person
            // signed in to the habitat into it (`Commands::uis`' `hand_in`)
            if face_up {
                if let Ok(v) = http_surface_call(head, "Commands::uis", &serde_json::json!({ "limit": 200 })) {
                    for l in kept_face_lines(p["face"].as_str().unwrap_or(""), &v) {
                        println!("{l}");
                    }
                }
            }
            ExitCode::SUCCESS
        }
        Ok(v) => {
            eprintln!("hale habitat status: the head answered no allocations ({})", v["why"].as_str().unwrap_or(""));
            ExitCode::from(1)
        }
        Err(e) => {
            eprintln!("hale habitat status: {e}");
            ExitCode::from(1)
        }
    }
}

/// `status`' lines for the organisms' faces the habitat keeps, from the
/// head's `Commands::uis` answer `uis`: each face that carries a hand-in
/// (`/organisms/<name>/face?key=<key>`), at its own address, with that path
/// on the pointer's `face` origin, the link that hands a person signed in
/// to the habitat into it. A face with no hand-in (one the habitat does not
/// keep) or a path that is not a hand-in is left out; nothing is said when
/// the head lists none.
fn kept_face_lines(face: &str, uis: &serde_json::Value) -> Vec<String> {
    if uis["ok"] != serde_json::json!(true) || face.is_empty() {
        return Vec::new();
    }
    let rows: Vec<serde_json::Value> = uis["uis"].as_str().and_then(|t| serde_json::from_str(t).ok()).unwrap_or_default();
    rows.iter()
        .filter(|u| u["kind"] == "face")
        .filter_map(|u| {
            let hand_in = u["hand_in"].as_str().filter(|h| h.starts_with("/organisms/") && !h.contains("//") && !h.contains(char::is_whitespace))?;
            let organism = u["organism"].as_str().unwrap_or("");
            let at = u["url"].as_str().filter(|a| !a.is_empty()).map(|a| format!(" at {}/", a.trim_end_matches('/'))).unwrap_or_default();
            Some(format!("  {:<7} {organism} face{at}; through the habitat's sign-in: {}{hand_in}", "face", face.trim_end_matches('/')))
        })
        .collect()
}

/// `hale habitat down [--forget [--plan]]` of a habitat on another machine:
/// run there over SSH. `--forget` is planned and confirmed there, by the
/// habitat's name typed at the person's terminal (SSH carries it); the
/// pointer here is removed last, once the habitat there is forgotten.
pub(super) fn down(p: &serde_json::Value, args: &[String]) -> ExitCode {
    let forget = args.iter().any(|a| a == "--forget");
    let plan = args.iter().any(|a| a == "--plan");
    let valid = matches!(args.len(), 0) || (forget && args.len() <= 2 && args.iter().all(|a| a == "--forget" || a == "--plan"));
    if !valid {
        eprintln!("usage: hale habitat down [--forget [--plan]]");
        return ExitCode::from(2);
    }
    let confirm = forget && !plan;
    if confirm && !std::io::IsTerminal::is_terminal(&std::io::stdin()) {
        eprintln!("hale habitat down --forget: stdin is not a terminal; forgetting the habitat removes its record, its organisms and their data, and is confirmed only by typing the habitat's name at a terminal (`--plan` prints the plan)");
        return ExitCode::from(2);
    }
    let t = Target::of(p);
    let m = match probe(&t) {
        Ok(m) => m,
        Err(why) => {
            eprintln!("hale habitat down: {why}");
            return ExitCode::from(1);
        }
    };
    // the habitat there must be the one this pointer names, by its
    // record's identity, before anything there is stopped or removed; the
    // run there checks it again (`HALE_DNA_HABITAT_EXPECT`), so a habitat
    // made there in between is never what it acts on
    let expected = p["identity"].as_str().unwrap_or("").to_string();
    let found = match remote_state(&t, &m) {
        Ok((_, _, identity)) => identity,
        Err(why) => {
            eprintln!("hale habitat down: {why}");
            return ExitCode::from(1);
        }
    };
    if let Some(why) = pointer_refusal(&t.host, &expected, &found) {
        eprintln!("hale habitat down: {why}");
        return ExitCode::from(1);
    }
    // the hosts the habitat placed on, read before it is forgotten: its key
    // comes off each over the person's own login once the forget is done
    let hosts: Vec<serde_json::Value> = if forget {
        http_surface_call(p["head"].as_str().unwrap_or(""), "Commands::hosts", &serde_json::json!({ "limit": 200 }))
            .ok()
            .and_then(|v| v["hosts"].as_str().and_then(|t| serde_json::from_str::<Vec<serde_json::Value>>(t).ok()))
            .unwrap_or_default()
            .into_iter()
            .filter(|h| h["name"].as_str().is_some_and(|n| !n.is_empty() && n != "local") && h["state"] != "removed")
            .collect()
    } else {
        Vec::new()
    };
    // the machines that joined from themselves: nothing logs in there, so
    // only this one, when it is one, is tidied (its exporters, its
    // placements); the others keep what runs there
    let joined: Vec<String> = hosts.iter().filter(|h| h["provider"] == "joined").filter_map(|h| h["name"].as_str().map(str::to_string)).collect();
    let joined_here: Option<String> = joined.iter().find(|n| super::hosted::is_this_machine(n)).cloned();
    let hosts: Vec<serde_json::Value> = hosts.into_iter().filter(|h| h["provider"] != "joined").collect();
    // the services the habitat placed on its hosts: taken off from this
    // machine, over the person's own login, before the habitat there (and
    // the organisms their commands answer to) is gone
    let (placed, history) = if forget {
        http_surface_call(p["head"].as_str().unwrap_or(""), "Commands::placements", &serde_json::json!({ "limit": 200 }))
            .ok()
            .filter(|v| v["ok"] == serde_json::json!(true))
            .map(|v| super::placements::parse_rows(&v))
            .unwrap_or_default()
    } else {
        (Vec::new(), Vec::new())
    };
    let placed: Vec<super::placements::Placement> = placed.into_iter().filter(|pl| !joined.contains(&pl.host) || joined_here.as_deref() == Some(pl.host.as_str())).collect();
    if confirm && !placed.is_empty() {
        let name = p["name"].as_str().unwrap_or("");
        println!("first, from this machine, over your SSH login (the habitat there then plans the rest and asks for its name again):");
        for l in super::placements::plan_lines(&placed) {
            println!("  - {l}");
        }
        print!("\ntype the habitat's name ({name}) to take them off and go on: ");
        let _ = std::io::Write::flush(&mut std::io::stdout());
        let mut typed = String::new();
        let _ = std::io::BufRead::read_line(&mut std::io::stdin().lock(), &mut typed);
        if typed.trim() != name {
            eprintln!("hale habitat down --forget: `{}` is not the habitat's name; nothing was removed", typed.trim());
            return ExitCode::from(1);
        }
        for l in super::placements::take_off(&placed, &history) {
            println!("{l}");
        }
    }
    let comment = key_comment(&expected);
    let mut a: Vec<&str> = vec!["down"];
    a.extend(args.iter().map(String::as_str));
    let mut cmd = t.ssh(confirm);
    cmd.arg(posix(&in_image(&m, p, &a, confirm)));
    if !confirm {
        cmd.stdin(Stdio::null());
    }
    let ran = match cmd.status() {
        Ok(s) => s,
        Err(e) => {
            eprintln!("hale habitat down: ssh: {e}");
            return ExitCode::from(1);
        }
    };
    if !ran.success() {
        return ExitCode::from(ran.code().and_then(|c| u8::try_from(c).ok()).unwrap_or(1));
    }
    if plan {
        for l in super::placements::plan_lines(&placed) {
            println!("  - and first, from this machine, over your SSH login: {l}");
        }
        if !super::readings::node_exporter_off() {
            println!("  - and from this machine, over your SSH login: the habitat's node exporter off {} and off each host below, where it installed one", t.host);
        }
        for n in &joined {
            if joined_here.as_deref() == Some(n.as_str()) {
                println!("  - and here, on {n} (joined from itself): the habitat's exporters off this machine");
            } else {
                println!("  - {n} joined from itself, and nothing logs in there: what runs there stays (`hale habitat organism unplace` and `hale habitat host remove {n}` run there take it off first)");
            }
        }
        for h in &hosts {
            let user = h["user"].as_str().unwrap_or("");
            if is_habitat_user(user) {
                println!("  - and from this machine, over your SSH login: the habitat's account {user} and its home off {}", h["name"].as_str().unwrap_or(""));
            } else {
                println!("  - and from this machine, over your SSH login: the habitat's key (`{comment}`) out of {user}@{}:~/.ssh/authorized_keys", h["name"].as_str().unwrap_or(""));
            }
        }
    }
    if confirm {
        // gone there whole: the pointer goes last
        match remote_state(&t, &m) {
            Ok((_, _, identity)) if identity.is_empty() => {
                // this machine, when it joined from itself: its exporters off
                if joined_here.is_some() {
                    for l in super::readings::remove_here() {
                        println!("{l}");
                    }
                }
                // the hosts whose note this machine acted on
                let mut done: Vec<String> = Vec::new();
                for h in &hosts {
                    let (name, user) = (h["name"].as_str().unwrap_or(""), h["user"].as_str().unwrap_or(""));
                    let port = h["port"].as_u64().and_then(|n| u16::try_from(n).ok()).filter(|n| *n > 0);
                    // the habitat's directories left empty there
                    let tidied = super::placements::tidy_host(name, port, &[], &[]);
                    if !tidied.is_empty() {
                        println!("{tidied}");
                    }
                    // the habitat's own account (never another's), or its
                    // key's line out of the account `--user` named
                    match take_off_login(name, port, user, &own_user_of(&comment), &comment) {
                        Ok(said) => {
                            println!("{said}");
                            done.push(name.to_string());
                        }
                        Err(said) => println!("{said}"),
                    }
                }
                // the notes the forget there kept of those lines: the ones
                // acted on here are done, and the file (with the habitat's
                // emptied directory) goes with the last
                match prune_notes(&t, &m, &done) {
                    Ok(0) => {}
                    Ok(n) => println!("{n} note(s) of what is left are kept on {} ({}/forgotten-notes.jsonl)", t.host, habitat_dir(&m)),
                    Err(why) => println!("the forget's notes on {} are left ({why})", t.host),
                }
                if !super::readings::node_exporter_off() {
                    let machines = std::iter::once((t.host.clone(), t.user.clone(), t.port)).chain(hosts.iter().map(|h| {
                        (h["name"].as_str().unwrap_or("").to_string(), None, h["port"].as_u64().and_then(|n| u16::try_from(n).ok()).filter(|n| *n > 0))
                    }));
                    for (name, user, port) in machines {
                        for l in super::readings::remove_over(&name, user.as_deref(), port) {
                            println!("{l}");
                        }
                    }
                }
                remove_pointer();
                println!("the pointer to the habitat on {} is removed from this machine", t.host);
            }
            Ok(_) => {
                eprintln!("hale habitat down --forget: the habitat on {} still holds its record; this machine's pointer is kept", t.host);
                return ExitCode::from(1);
            }
            Err(why) => {
                eprintln!("hale habitat down --forget: {why}; this machine's pointer is kept");
                return ExitCode::from(1);
            }
        }
    }
    ExitCode::SUCCESS
}

/// The notes the forget on the habitat's machine kept (`forgotten-notes.jsonl`
/// in its directory), less those of the hosts in `done`: written back when
/// any is left, else removed, and the habitat's directories there with
/// them when they are left empty. How many are left.
fn prune_notes(t: &Target, m: &Machine, done: &[String]) -> Result<usize, String> {
    let hab = habitat_dir(m);
    let file = format!("{hab}/forgotten-notes.jsonl");
    let text = t.run(&format!("cat {} 2>/dev/null; true", sq(&file)))?;
    let left = super::forget::notes_left(&text, done);
    let script = if left.is_empty() {
        format!("rm -f {f}; rmdir {d} 2>/dev/null; rmdir {p} 2>/dev/null; true", f = sq(&file), d = sq(&hab), p = sq(&format!("{}/habitat", data_dir(m))))
    } else {
        format!("printf '%s' {} > {}", sq(&left), sq(&file))
    };
    t.run(&script)?;
    Ok(left.lines().count())
}

/// Why the habitat on `host` must not be stopped or removed through a
/// pointer to the record `expected` when the record there is `found`
/// ("" for none): another record there, or none.
fn pointer_refusal(host: &str, expected: &str, found: &str) -> Option<String> {
    let short = |id: &str| format!("{}…", &id[..12.min(id.len())]);
    if expected.is_empty() {
        return Some(format!("this machine's pointer names no record of the habitat on {host}; nothing there is touched (`hale habitat up --host {host}` reconnects it)"));
    }
    if found.is_empty() {
        return Some(format!("the habitat on {host} holds no record (the pointer's is {}): nothing there is touched; remove {} to forget the pointer", short(expected), pointer_path().display()));
    }
    if found != expected {
        return Some(format!("the habitat on {host} is not the one this machine points at (its record is {}, the pointer's {}); nothing there is touched", short(found), short(expected)));
    }
    None
}

/// The machine and its record checked against the pointer before an act
/// there: the probe, or why the act is refused (the exit code beside it).
fn checked_machine(p: &serde_json::Value, verb: &str) -> Result<(Target, Machine), ExitCode> {
    let t = Target::of(p);
    let m = probe(&t).map_err(|why| {
        eprintln!("hale habitat {verb}: {why}");
        ExitCode::from(1)
    })?;
    let expected = p["identity"].as_str().unwrap_or("").to_string();
    let found = remote_state(&t, &m).map(|(_, _, id)| id).map_err(|why| {
        eprintln!("hale habitat {verb}: {why}");
        ExitCode::from(1)
    })?;
    if let Some(why) = pointer_refusal(&t.host, &expected, &found) {
        eprintln!("hale habitat {verb}: {why}");
        return Err(ExitCode::from(1));
    }
    Ok((t, m))
}

/// Where a directory grafted through a pointer lives on the habitat's
/// machine: the habitat's own copy, `<habitat>/grafted/<name>`, which the
/// organism's removal and the habitat's forget delete.
fn grafted_dir(m: &Machine, name: &str) -> String {
    format!("{}/grafted/{name}", habitat_dir(m))
}

/// `hale habitat graft <dir> [flags]` through a pointer: the graft runs on
/// the habitat's machine, as `up` and `down` do. A directory that exists
/// here is shipped there whole (`tar | ssh`) as the habitat's copy and
/// becomes the organism's home; a path that does not exist is a new
/// application made there. Every flag is passed through, and the output
/// streams back. A graft that fails leaves no copy it shipped.
pub(super) fn graft(p: &serde_json::Value, args: &[String]) -> ExitCode {
    let Some(given) = args.first() else {
        eprintln!("usage: hale habitat graft <dir> [flags]");
        return ExitCode::from(2);
    };
    let local = PathBuf::from(given);
    let name = match std::fs::canonicalize(&local).ok().as_deref().unwrap_or(&local).file_name().and_then(|n| n.to_str()) {
        Some(n) if !n.is_empty() && n != "." && n != ".." => n.to_string(),
        _ => {
            eprintln!("hale habitat graft: `{given}` names no directory");
            return ExitCode::from(2);
        }
    };
    let (t, m) = match checked_machine(p, "graft") {
        Ok(tm) => tm,
        Err(code) => return code,
    };
    // a directory of its own for this graft, made fresh there: `mkdir`
    // (never `-p`) is the gate, so nothing is ever unpacked over another
    // organism's home, and the organism's directory keeps its name inside it
    let gate = grafted_dir(&m, &format!("{name}-{}", fresh_suffix()));
    let there = format!("{gate}/{name}");
    let made = t.run(&format!("mkdir -p {g} && mkdir {d} && echo made || true", g = sq(&format!("{}/grafted", habitat_dir(&m))), d = sq(&gate)));
    if made.as_deref().map(str::trim) != Ok("made") {
        eprintln!("hale habitat graft: {gate} could not be made fresh on {}; nothing was shipped", t.host);
        return ExitCode::from(1);
    }
    let shipped = local.is_dir();
    if shipped {
        super::progress(&format!("shipping {} to {}:{there}", local.display(), t.host));
        let Some(parent) = std::fs::canonicalize(&local).ok().and_then(|c| c.parent().map(|p| p.to_path_buf())) else {
            eprintln!("hale habitat graft: `{given}` has no parent directory");
            let _ = t.run(&format!("rmdir {}", sq(&gate)));
            return ExitCode::from(2);
        };
        let mut tar = match Command::new("tar").arg("-C").arg(&parent).args(["-cf", "-", &name]).stdout(Stdio::piped()).spawn() {
            Ok(c) => c,
            Err(e) => {
                eprintln!("hale habitat graft: tar: {e}");
                let _ = t.run(&format!("rmdir {}", sq(&gate)));
                return ExitCode::from(1);
            }
        };
        let Some(out) = tar.stdout.take() else { return ExitCode::from(1) };
        let unpacked = t.ssh(false).arg(posix(&format!("tar -C {} -xf -", sq(&gate)))).stdin(out).status();
        let packed = tar.wait();
        if !unpacked.is_ok_and(|s| s.success()) || !packed.is_ok_and(|s| s.success()) {
            // nothing grafted from it yet: the fresh directory goes whole
            eprintln!("hale habitat graft: {} could not be shipped to {}; nothing was grafted", local.display(), t.host);
            let _ = t.run(&format!("rm -rf {}", sq(&gate)));
            return ExitCode::from(1);
        }
        println!("{:<8}{} shipped to {}:{there}, the habitat's copy", "shipped", local.display(), t.host);
    }
    // what the directory held before the graft: a pin or DNA state it
    // brought makes it never removable here
    let before = graft_state(&t, &there);
    let mut a: Vec<&str> = vec!["graft", there.as_str()];
    a.extend(args[1..].iter().map(String::as_str));
    let ran = t.ssh(false).arg(posix(&in_image(&m, p, &a, false))).stdin(Stdio::null()).status();
    if ran.as_ref().is_ok_and(|s| s.success()) {
        return ExitCode::SUCCESS;
    }
    // a refusal that committed nothing leaves no copy; anything else (a
    // pin or DNA state the graft wrote, a result SSH lost) keeps it, since
    // the graft resumes from it
    let code = ran.as_ref().ok().and_then(|s| s.code());
    let after = graft_state(&t, &there);
    if keep_after_failure(code, before.as_deref(), after.as_deref()) {
        eprintln!("hale habitat graft: the graft on {} did not finish; its directory is kept at {there}; go on from it with:\n  {}", t.host, resume_command(&there, &args[1..]));
    } else {
        let _ = t.run(&format!("rm -rf {}", sq(&gate)));
        eprintln!("hale habitat graft: the graft on {} was refused before it committed anything; the copy made for it there is removed", t.host);
    }
    ExitCode::from(code.and_then(|c| u8::try_from(c).ok()).unwrap_or(1))
}

/// The command that goes on with a graft whose directory is kept at
/// `there` on the habitat's machine, with the same flags.
fn resume_command(there: &str, flags: &[String]) -> String {
    let mut line = format!("hale habitat graft --resume {}", sq(there));
    for f in flags {
        line.push(' ');
        line.push_str(&if f.chars().all(|c| c.is_ascii_alphanumeric() || "-_=./:@,".contains(c)) { f.clone() } else { sq(f) });
    }
    line
}

/// The flags a resumed graft runs with: always attached to the kept
/// directory, which a graft that stopped already holds (a creation graft's
/// new application among them, whose pin it goes on from), and the rest as
/// given.
fn resume_flags(flags: &[String]) -> Vec<String> {
    let mut out = vec!["--attach".to_string()];
    out.extend(flags.iter().filter(|f| f.as_str() != "--attach").cloned());
    out
}

/// Why `path` is not a graft's directory kept on the habitat's machine
/// whose habitat lives at `habitat`: one under `<habitat>/grafted/`, named
/// without `.` or `..`.
fn resume_refusal(habitat: &str, path: &str) -> Option<String> {
    let base = format!("{}/grafted/", habitat.trim_end_matches('/'));
    let Some(rest) = path.strip_prefix(&base) else {
        return Some(format!("`{path}` is not a graft's directory on the habitat's machine (those are under {base})"));
    };
    let parts: Vec<&str> = rest.trim_end_matches('/').split('/').collect();
    if parts.is_empty() || parts.iter().any(|c| c.is_empty() || *c == "." || *c == "..") {
        return Some(format!("`{path}` names no directory under {base}"));
    }
    None
}

/// `hale habitat graft --resume <path> [flags]` through a pointer: the
/// graft goes on in a directory a graft through the pointer made and kept
/// on the habitat's machine, with nothing shipped: the path must be under
/// `<habitat>/grafted/` and exist there, after the pointer's record is
/// checked.
pub(super) fn graft_resume(p: &serde_json::Value, args: &[String]) -> ExitCode {
    let Some(path) = args.first().filter(|a| !a.starts_with('-')) else {
        eprintln!("usage: hale habitat graft --resume <path on the habitat's machine> [flags]");
        return ExitCode::from(2);
    };
    let (t, m) = match checked_machine(p, "graft") {
        Ok(tm) => tm,
        Err(code) => return code,
    };
    if let Some(why) = resume_refusal(&habitat_dir(&m), path) {
        eprintln!("hale habitat graft --resume: {why}");
        return ExitCode::from(2);
    }
    if t.run(&format!("test -d {} && echo yes || true", sq(path))).map(|o| o.trim() == "yes") != Ok(true) {
        eprintln!("hale habitat graft --resume: {path} does not exist on {}", t.host);
        return ExitCode::from(1);
    }
    let flags = resume_flags(&args[1..]);
    let mut a: Vec<&str> = vec!["graft", path.as_str()];
    a.extend(flags.iter().map(String::as_str));
    let ran = t.ssh(false).arg(posix(&in_image(&m, p, &a, false))).stdin(Stdio::null()).status();
    if ran.as_ref().is_ok_and(|s| s.success()) {
        return ExitCode::SUCCESS;
    }
    eprintln!("hale habitat graft: the graft on {} did not finish; its directory is kept at {path}; go on from it with:\n  {}", t.host, resume_command(path, &args[1..]));
    ExitCode::from(ran.ok().and_then(|s| s.code()).and_then(|c| u8::try_from(c).ok()).unwrap_or(1))
}

/// 12 hex digits drawn fresh: the suffix of a graft's own directory.
fn fresh_suffix() -> String {
    let mut b = [0u8; 6];
    let _ = openssl::rand::rand_bytes(&mut b);
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// What a graft has committed in the directory `there` on the machine: a
/// line naming each mark present (`pin`: its hale.toml pins a record;
/// `dna`: `.hale/dna` exists), `None` when the machine did not answer.
fn graft_state(t: &Target, there: &str) -> Option<String> {
    t.run(&format!(
        "d={}; s=''; grep -qs '^record *=' \"$d/hale.toml\" && s=\"$s pin\"; [ -e \"$d/.hale/dna\" ] && s=\"$s dna\"; echo \"state:$s\"",
        sq(there)
    ))
    .ok()
    .and_then(|o| o.lines().find_map(|l| l.strip_prefix("state:").map(|s| s.trim().to_string())))
}

/// Whether a failed graft's directory must be kept: unless the graft
/// answered (a code SSH carried back, not 255) and the directory holds no
/// mark of a graft, now or before it ran.
fn keep_after_failure(code: Option<i32>, before: Option<&str>, after: Option<&str>) -> bool {
    match (code, before, after) {
        (Some(c), Some(b), Some(a)) if c != 255 => !b.is_empty() || !a.is_empty(),
        _ => true,
    }
}

/// The habitat's vault on its machine, asked over the person's own login
/// after the pointer's record is checked there: `script` (made for the
/// vault's directory there, `hosted::vault_script`) run by the login's
/// shell, and what it printed. A value it prints is held in this process's
/// memory alone, never written here.
pub(super) fn vault_on_machine(p: &serde_json::Value, script: impl Fn(&str) -> String) -> Result<String, String> {
    on_checked_machine(p, |m| script(&format!("{}/vault", data_dir(m))))
}

/// The habitat's directory on its machine, read over the person's own
/// login after the pointer's record is checked there: `script` (made for
/// that directory, `reserved::files_script`) run by the login's shell, and
/// what it printed.
pub(super) fn habitat_on_machine(p: &serde_json::Value, script: impl Fn(&str) -> String) -> Result<String, String> {
    on_checked_machine(p, |m| script(&habitat_dir(m)))
}

/// `script` (made for what the machine is) run on the habitat's machine
/// over the pointer's login, once its record is the one the pointer names.
fn on_checked_machine(p: &serde_json::Value, script: impl Fn(&Machine) -> String) -> Result<String, String> {
    let (t, m) = checked(p)?;
    t.run(&script(&m))
}

/// The pointer's machine, once its record is the one the pointer names.
fn checked(p: &serde_json::Value) -> Result<(Target, Machine), String> {
    let t = Target::of(p);
    let m = probe(&t)?;
    let expected = p["identity"].as_str().unwrap_or("").to_string();
    let found = remote_state(&t, &m).map(|(_, _, id)| id)?;
    if let Some(why) = pointer_refusal(&t.host, &expected, &found) {
        return Err(why);
    }
    Ok((t, m))
}

/// What this machine staged of a nursery read from a directory here
/// (`pack::staged_for_shipping`: `nurseries/<key>` and
/// `nurseries/repos/<key>`, relative to the habitat's directory) shipped to
/// the habitat's machine through the pointer, under the same paths in the
/// habitat's directory there (`<home>/.local/share/hale/habitat/local`, the
/// `HALE_DNA_HABITAT` every run there is given). The keys hash the source as
/// named, so the habitat there reads the nursery (`pack::nursery`) and
/// fetches its saplings (graft, `organism upgrade`) from what was shipped,
/// as a habitat here reads what it staged. Shipped as the person's login
/// there, the uid every run there and the habitat's face run as, so the
/// copy is theirs to read. Each path replaces the one there whole. What it
/// shipped, a line.
pub(super) fn ship_staged(p: &serde_json::Value, rels: &[String]) -> Result<String, String> {
    let (t, m) = checked(p)?;
    let there = habitat_dir(&m);
    super::progress(&format!("shipping the staged nursery to {}:{there}/nurseries", t.host));
    ship_into(&PathBuf::from(local_habitat_dir()), rels, t.ssh(false), &there)?;
    Ok(format!("{:<8}{} shipped to {}:{there}/nurseries, the habitat's copy", "shipped", rels.join(", "), t.host))
}

/// `rels` under `here` packed (`tar`) into `via`, a command that runs the
/// shell line it is handed last on the habitat's machine (`ssh`), which
/// unpacks them under `there`.
pub(in crate::dna) fn ship_into(here: &std::path::Path, rels: &[String], mut via: Command, there: &str) -> Result<(), String> {
    if rels.is_empty() {
        return Ok(());
    }
    if let Some(r) = rels.iter().find(|r| !r.starts_with("nurseries/") || r.split('/').any(|c| c.is_empty() || c == "." || c == "..")) {
        return Err(format!("`{r}` is not a path under the habitat's nurseries"));
    }
    let mut tar = Command::new("tar");
    // a Mac's tar writes its extended attributes (as AppleDouble `._`
    // files without COPYFILE_DISABLE), which a mirror there would take
    // for refs
    tar.env("COPYFILE_DISABLE", "1");
    if cfg!(target_os = "macos") {
        tar.arg("--no-xattrs");
    }
    let mut tar = tar.arg("-C").arg(here).arg("-cf").arg("-").args(rels).stdout(Stdio::piped()).spawn().map_err(|e| format!("tar: {e}"))?;
    let Some(out) = tar.stdout.take() else { return Err("tar: no output".to_string()) };
    let unpacked = via.arg(posix(&ship_script(there, rels))).stdin(out).output();
    let packed = tar.wait();
    // the far side's refusal first: a packer whose reader went away fails
    // for that alone
    match unpacked {
        Err(e) => Err(format!("the staged nursery was not shipped: {e}")),
        Ok(o) if !o.status.success() => Err(format!("the staged nursery was not unpacked under {there}: {}", String::from_utf8_lossy(&o.stderr).trim())),
        Ok(_) if !packed.is_ok_and(|s| s.success()) => Err(format!("tar could not pack {} under {}", rels.join(", "), here.display())),
        Ok(_) => Ok(()),
    }
}

/// The script that unpacks a shipment on the habitat's machine: into a
/// directory of its own beside the copies, then each path moved over the
/// one there, so a copy is the one shipped whole or the one before.
fn ship_script(there: &str, rels: &[String]) -> String {
    let words: Vec<String> = rels.iter().map(|r| sq(r)).collect();
    format!(
        "umask 022; h={h}; mkdir -p \"$h/nurseries/repos\" && t=$(mktemp -d \"$h/nurseries/.shipping.XXXXXX\") || exit 1; trap 'rm -rf \"$t\"' EXIT; tar -C \"$t\" -xf - || exit 1; for r in {w}; do rm -rf \"$h/$r\" && mv \"$t/$r\" \"$h/$r\" || exit 1; done",
        h = sq(there),
        w = words.join(" "),
    )
}

/// `hale habitat organism <name> dna <verb> [args…]` through a pointer:
/// the organism's own verbs (`review`, `task create`, `work run`, …) run in
/// its directory on the habitat's machine, at this terminal when there is
/// one. Stdin is forwarded either way, so a verb that reads it (`secret
/// set`, its value piped in) gets what was piped here; off a terminal no
/// terminal is allocated, there or on the ssh connection.
pub(super) fn organism_dna(p: &serde_json::Value, args: &[String]) -> ExitCode {
    let (t, m) = match checked_machine(p, "organism") {
        Ok(tm) => tm,
        Err(code) => return code,
    };
    let tty = std::io::IsTerminal::is_terminal(&std::io::stdin());
    let mut a: Vec<&str> = vec!["organism"];
    a.extend(args.iter().map(String::as_str));
    let mut cmd = t.ssh(tty);
    cmd.arg(posix(&in_image_io(&m, p, &a, organism_io(tty))));
    match cmd.status() {
        Ok(s) => ExitCode::from(s.code().and_then(|c| u8::try_from(c).ok()).unwrap_or(1)),
        Err(e) => {
            eprintln!("hale habitat organism: ssh: {e}");
            ExitCode::from(1)
        }
    }
}

/// A habitat verb run on the habitat's machine, in its toolchain image, as
/// `organism … dna` is: for the verbs that act on the genome there
/// (`nursery refresh`).
pub(super) fn run_there(p: &serde_json::Value, verb: &str, args: &[&str]) -> ExitCode {
    run_there_with(p, verb, args, false)
}

/// `run_there` for a verb that dials what the habitat publishes on its
/// machine's loopback (`forge publish`, its Forgejo): on a Mac, the run is
/// told that loopback is `host.docker.internal`.
pub(super) fn run_there_reaching_loopback(p: &serde_json::Value, verb: &str, args: &[&str]) -> ExitCode {
    run_there_with(p, verb, args, true)
}

fn run_there_with(p: &serde_json::Value, verb: &str, args: &[&str], loopback: bool) -> ExitCode {
    let (t, m) = match checked_machine(p, verb) {
        Ok(tm) => tm,
        Err(code) => return code,
    };
    let mut cmd = t.ssh(false);
    cmd.arg(posix(&in_image_with(&m, p, args, ImageIo::None, loopback))).stdin(Stdio::null());
    match cmd.status() {
        Ok(s) => ExitCode::from(s.code().and_then(|c| u8::try_from(c).ok()).unwrap_or(1)),
        Err(e) => {
            eprintln!("hale habitat {verb}: ssh: {e}");
            ExitCode::from(1)
        }
    }
}

/// `hale habitat graft <sapling> [flags]` through a pointer: the graft run on
/// the habitat's machine in its toolchain image, as `graft <dir>` is, with
/// every flag passed on (`--host`, `--own`, `--reuse`, `--plan`, …): its plan
/// and its progress print here as they happen, and at a terminal the person
/// confirms the plan there. `--no-head`: it acts itself, never through the
/// head, which would take the plan as it stands and ask no one.
/// A graft's `--host <h>` and `--own <part>=<h>` as the habitat's machine
/// reads them (`hosted::host_key` here, then the habitat's own machine
/// said as `local` there); the rest as given.
fn graft_hosts_said_there(p: &serde_json::Value, args: &[String]) -> Result<Vec<String>, String> {
    let mut hosts: Option<Vec<serde_json::Value>> = None;
    let mut said = |h: &str| -> Result<String, String> {
        super::hosted::host_key(h, Some(p), || {
            if hosts.is_none() {
                let v = super::sapling::head_call("Commands::hosts", serde_json::json!({ "limit": 500 }))?;
                hosts = Some(v["hosts"].as_str().and_then(|t| serde_json::from_str(t).ok()).unwrap_or_default());
            }
            Ok(hosts.clone().unwrap_or_default())
        })
    };
    let mut out = Vec::with_capacity(args.len());
    let mut i = 0;
    while i < args.len() {
        let a = &args[i];
        if a == "--host" && i + 1 < args.len() {
            out.push(a.clone());
            out.push(said(&args[i + 1])?);
            i += 2;
            continue;
        }
        if a == "--own" && i + 1 < args.len() {
            out.push(a.clone());
            out.push(match args[i + 1].split_once('=') {
                Some((part, h)) => format!("{part}={}", said(h)?),
                None => args[i + 1].clone(),
            });
            i += 2;
            continue;
        }
        out.push(a.clone());
        i += 1;
    }
    Ok(out)
}

pub(super) fn graft_sapling(p: &serde_json::Value, args: &[String]) -> ExitCode {
    let (t, m) = match checked_machine(p, "graft") {
        Ok(tm) => tm,
        Err(code) => return code,
    };
    let tty = std::io::IsTerminal::is_terminal(&std::io::stdin());
    // a placement said here means what it means here: `local` is this
    // machine, the habitat's own machine is `local` there
    let args = match graft_hosts_said_there(p, args) {
        Ok(a) => a,
        Err(why) => {
            eprintln!("hale habitat graft: {why}");
            return ExitCode::from(1);
        }
    };
    let mut a: Vec<&str> = vec!["graft"];
    a.extend(args.iter().map(String::as_str));
    a.push("--no-head");
    let mut cmd = t.ssh(tty);
    cmd.arg(posix(&in_image(&m, p, &a, tty)));
    if !tty {
        cmd.stdin(Stdio::null());
    }
    match cmd.status() {
        Ok(s) => ExitCode::from(s.code().and_then(|c| u8::try_from(c).ok()).unwrap_or(1)),
        Err(e) => {
            eprintln!("hale habitat graft: ssh: {e}");
            ExitCode::from(1)
        }
    }
}

/// What an organism's verb through the pointer is given of stdin: a
/// terminal at one, the stream as it is otherwise (never none: a value piped
/// to `secret set` has to arrive).
fn organism_io(tty: bool) -> ImageIo {
    if tty {
        ImageIo::Terminal
    } else {
        ImageIo::Stdin
    }
}

/// `up` asked without `--host` of a machine that points at a habitat on
/// another.
pub(super) fn refuse_local_up(p: &serde_json::Value) -> ExitCode {
    eprintln!(
        "hale habitat up: this machine points at the habitat `{}` on {}: `hale habitat up --host {}` reconnects it\n{}",
        p["name"].as_str().unwrap_or(""),
        p["host"].as_str().unwrap_or(""),
        p["host"].as_str().unwrap_or(""),
        usage_text().lines().next().unwrap_or("")
    );
    ExitCode::from(2)
}

#[cfg(test)]
mod tests {
    /// GH #2393 review: the machine's token is taken only when the record
    /// there is this pointer's; a habitat recreated on the same host (another
    /// record) keeps the copy here and says why, and a token already held is
    /// no change.
    #[test]
    fn a_refresh_takes_the_token_of_the_pointers_record_alone() {
        use super::{refresh_decision, Refresh};
        let same = "a26a9a5f4d03b1c2";
        assert_eq!(refresh_decision("rack-a.lan", same, same, "old-token", "new-token"), Refresh::Refreshed);
        assert_eq!(refresh_decision("rack-a.lan", same, same, "same-token", "same-token"), Refresh::Unchanged);
        assert_eq!(refresh_decision("rack-a.lan", same, same, "old-token", ""), Refresh::Unchanged);
        match refresh_decision("rack-a.lan", same, "ffffffffffffffff", "old-token", "new-token") {
            Refresh::Skipped(why) => assert!(why.contains("not the one this machine points at"), "{why}"),
            other => panic!("a replacement habitat's token is not taken: {other:?}"),
        }
        match refresh_decision("rack-a.lan", same, "", "old-token", "new-token") {
            Refresh::Skipped(_) => {}
            other => panic!("a machine with no record is not a source: {other:?}"),
        }
    }

    /// GH #2393: an unauthenticated refusal through a pointer names the
    /// stale launch token and the verbs that refresh it; the same refusal
    /// with no pointer, or any other status, is left as the head said it.
    #[test]
    fn a_refusal_through_a_pointer_names_the_stale_token() {
        let p = serde_json::json!({ "host": "rack-a.lan" });
        let through = crate::dna::habitat::refusal_message("Commands::index", "sign in at /auth/login", 401, Some(&p));
        assert!(through.starts_with("the habitat's head refused Commands::index: sign in at /auth/login; the head's launch token may have changed"), "{through}");
        assert!(through.contains("`hale habitat status` refreshes the pointer's copy, `hale habitat up --host rack-a.lan --attach` re-points this machine"), "{through}");
        let local = crate::dna::habitat::refusal_message("Commands::index", "sign in at /auth/login", 401, None);
        assert_eq!(local, "the habitat's head refused Commands::index: sign in at /auth/login");
        let other = crate::dna::habitat::refusal_message("Commands::index", "no such organism", 404, Some(&p));
        assert_eq!(other, "the habitat's head refused Commands::index: no such organism");
    }
    /// Every SSH connection the habitat makes pins post-quantum key
    /// exchange: the exchanges this ssh knows, in order, and the whole
    /// list (for ssh to refuse) when it knows neither, never a classical one.
    #[test]
    fn the_operator_login_pins_post_quantum_key_exchange() {
        let ml = "mlkem768x25519-sha256";
        let sn = "sntrup761x25519-sha512@openssh.com";
        assert_eq!(super::pq_kex_of(&format!("curve25519-sha256\n{sn}\n{ml}\n")), format!("{ml},{sn}"));
        assert_eq!(super::pq_kex_of(&format!("curve25519-sha256\n{sn}\necdh-sha2-nistp256\n")), sn);
        assert_eq!(super::pq_kex_of("curve25519-sha256\ndiffie-hellman-group14-sha256\n"), format!("{ml},{sn}"));
        let t = super::Target { host: "rack-a.lan".into(), user: Some("op".into()), port: None };
        let args: Vec<String> = t.ssh(false).get_args().map(|a| a.to_string_lossy().into_owned()).collect();
        let kex = args.iter().find_map(|a| a.strip_prefix("KexAlgorithms=")).expect("a KexAlgorithms option");
        assert!(!kex.is_empty() && kex.split(',').all(|k| super::PQ_KEX.contains(&k)), "{args:?}");
        // and never over an existing master connection, which keeps the
        // exchange it negotiated whatever this one pins
        assert!(args.iter().any(|a| a == "ControlPath=none"), "{args:?}");
    }

    #[test]
    fn a_host_named_another_way_is_the_machine_the_pointer_records() {
        assert!(same_machine("rack-a.example.net", "rack-a"));
        assert!(same_machine("rack-a", "rack-a.example.net"));
        assert!(same_machine("Rack-A.Example.Net.", "rack-a.example.net"));
        assert!(!same_machine("rack-a.example.net", "rack-b"));
        assert!(!same_machine("rack-a.example.net", "rack-a.other.invalid"));
        assert!(!same_machine("", "rack-a"));
    }

    use super::*;

    // a habitat already running on the host and no pointer here is refused
    // without `--attach`, saying where the pointer would be; `--attach` with
    // nothing there is refused too; a pointer here is never in question
    #[test]
    fn an_up_with_no_pointer_never_attaches_by_itself() {
        let refused = attach_refusal("box", false, "af14d5fbe788aaaa", false).unwrap();
        assert!(refused.starts_with("a habitat already runs on box (its record af14d5fbe788…) and this machine has no pointer to it at "), "{refused}");
        assert!(refused.contains(&pointer_path().display().to_string()) && refused.ends_with("`--attach` points this machine at it; nothing was changed"), "{refused}");
        assert_eq!(attach_refusal("box", false, "af14d5fbe788aaaa", true), None);
        assert_eq!(attach_refusal("box", false, "", false), None, "a new habitat there is brought up and pointed at");
        assert!(attach_refusal("box", false, "", true).unwrap().starts_with("no habitat runs on box to attach to"));
        assert_eq!(attach_refusal("box", true, "af14d5fbe788aaaa", false), None);
    }

    // a script for `sh` reaches `sh` whatever the login shell: zsh, which
    // refuses a glob that matches nothing, runs the vault's family scan
    // through it (a placement once failed on a habitat's machine whose
    // login shell was zsh)
    #[test]
    fn a_remote_script_runs_under_sh_whatever_the_login_shell() {
        let d = std::env::temp_dir().join(format!("hale-posix-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let script = format!("for m in {}/nothing--*; do [ -f \"$m\" ] && echo \"$m\"; done; echo 'it'\\''s done'", d.display());
        for shell in ["/bin/sh", "/bin/zsh", "/usr/bin/zsh", "/bin/bash"] {
            if !std::path::Path::new(shell).exists() {
                continue;
            }
            let out = Command::new(shell).arg("-c").arg(posix(&script)).output().unwrap();
            assert!(out.status.success(), "{shell}: {}", String::from_utf8_lossy(&out.stderr));
            assert_eq!(String::from_utf8_lossy(&out.stdout), "it's done\n", "{shell}");
        }
        std::fs::remove_dir_all(&d).ok();
    }

    #[test]
    fn an_image_of_another_platform_is_never_used_or_sent() {
        assert_eq!(image_route("linux/amd64", "linux/amd64", "", false), ImageRoute::There);
        assert_eq!(image_route("linux/amd64", "", "linux/amd64", false), ImageRoute::Send);
        assert_eq!(image_route("linux/amd64", "", "linux/arm64", true), ImageRoute::Pull { mismatch: Some("linux/arm64".into()) });
        assert_eq!(image_route("linux/amd64", "linux/arm64", "linux/amd64", true), ImageRoute::Send);
        assert_eq!(image_route("linux/arm64", "", "", true), ImageRoute::Pull { mismatch: None });
        assert_eq!(platform("linux", "x86_64"), "linux/amd64");
        assert_eq!(platform("linux", "aarch64"), "linux/arm64");
    }

    #[test]
    fn a_build_from_another_commit_builds_its_image_there_and_never_pulls_the_release() {
        assert_eq!(image_route("linux/arm64", "", "", false), ImageRoute::Build { mismatch: None });
        assert_eq!(image_route("linux/arm64", "", "linux/amd64", false), ImageRoute::Build { mismatch: Some("linux/amd64".into()) });
        assert_eq!(image_route("linux/arm64", "linux/arm64", "", false), ImageRoute::There);
    }

    #[test]
    fn a_release_is_the_commit_its_tag_names() {
        let annotated = "1111111111111111111111111111111111111111\trefs/tags/v0.29.0\n2222222222222222222222222222222222222222\trefs/tags/v0.29.0^{}\n";
        assert_eq!(tag_commit(annotated, "v0.29.0").as_deref(), Some("2222222222222222222222222222222222222222"));
        let light = "3333333333333333333333333333333333333333\trefs/tags/v0.29.0\n";
        assert_eq!(tag_commit(light, "v0.29.0").as_deref(), Some("3333333333333333333333333333333333333333"));
        assert_eq!(tag_commit("", "v0.29.0"), None);
        assert_eq!(tag_commit("4444\trefs/tags/v0.29.1\n", "v0.29.0"), None);
    }

    #[test]
    fn a_habitat_is_torn_down_only_through_its_own_pointer() {
        let a = "a".repeat(64);
        let b = "b".repeat(64);
        assert_eq!(pointer_refusal("rack-a.lan", &a, &a), None);
        assert!(pointer_refusal("rack-a.lan", &a, &b).is_some_and(|w| w.contains("is not the one this machine points at")));
        assert!(pointer_refusal("rack-a.lan", &a, "").is_some_and(|w| w.contains("holds no record")));
        assert!(pointer_refusal("rack-a.lan", "", &b).is_some());
    }

    #[test]
    fn a_resumed_graft_attaches_to_the_kept_directory() {
        let s = |v: &[&str]| -> Vec<String> { v.iter().map(|x| x.to_string()).collect() };
        // a creation graft's flags: attached on resume
        assert_eq!(resume_flags(&s(&["--no-library", "--no-pack"])), s(&["--attach", "--no-library", "--no-pack"]));
        // an attach graft's: once, not twice
        assert_eq!(resume_flags(&s(&["--attach", "--with", "founder"])), s(&["--attach", "--with", "founder"]));
        assert_eq!(resume_flags(&[]), s(&["--attach"]));
    }

    #[test]
    fn a_graft_resumes_only_in_a_kept_directory_of_its_habitat() {
        let h = "/home/h/.local/share/hale/habitat/local";
        assert_eq!(resume_refusal(h, &format!("{h}/grafted/shipme-0123456789ab/shipme")), None);
        assert!(resume_refusal(h, "/home/h/elsewhere/shipme").is_some());
        assert!(resume_refusal(h, &format!("{h}/grafted/")).is_some());
        assert!(resume_refusal(h, &format!("{h}/grafted/../genome")).is_some());
        assert!(resume_refusal(h, &format!("{h}/grafted/shipme-x/./shipme")).is_some());
        assert!(resume_refusal(h, &format!("{h}/genome")).is_some());
        assert_eq!(
            resume_command(&format!("{h}/grafted/a-1/a"), &["--attach".to_string(), "--set".to_string(), "who=a b".to_string()]),
            format!("hale habitat graft --resume '{h}/grafted/a-1/a' --attach --set 'who=a b'")
        );
    }

    #[test]
    fn a_failed_grafts_directory_goes_only_when_nothing_was_committed() {
        assert!(!keep_after_failure(Some(1), Some(""), Some("")));
        assert!(keep_after_failure(Some(1), Some(""), Some("pin dna")));
        assert!(keep_after_failure(Some(1), Some("pin"), Some("pin")));
        assert!(keep_after_failure(Some(255), Some(""), Some("")));
        assert!(keep_after_failure(None, Some(""), Some("")));
        assert!(keep_after_failure(Some(1), Some(""), None));
    }

    #[test]
    fn a_vm_docker_listens_on_the_vm_and_a_linux_docker_on_the_address() {
        assert_eq!(listen_on("Darwin", || Err("unused".into())).unwrap(), "0.0.0.0");
        assert_eq!(listen_on("Linux", || Ok("192.168.1.20".into())).unwrap(), "192.168.1.20");
        assert!(listen_on("Linux", || Err("rack-a.lan does not resolve here".into())).is_err());
    }

    /// Taking a habitat's login off a host removes its own account (named
    /// for its record id) and nothing else: another habitat's account on the
    /// same host is refused before anything runs, an account `--user` named
    /// loses only the key line, and off a terminal nothing runs and the
    /// command to run there is said.
    #[test]
    fn a_habitat_takes_off_its_own_account_and_never_anothers() {
        let own = habitat_user("0123456789abcdef");
        let comment = key_comment("0123456789abcdef");
        assert_eq!(own_user_of(&comment), own);
        assert_eq!(own_user_of("person@laptop"), "");
        assert_eq!(login_removal(&own, &own, "").unwrap(), Login::Account);
        assert_eq!(login_removal("ops", &own, &comment).unwrap(), Login::KeyLine);
        assert!(login_removal("ops", &own, "").is_err(), "no key comment, no line to take");
        fn never(_: Login) -> Result<(), String> {
            panic!("nothing runs")
        }
        for tty in [true, false] {
            let other = take_off_login_with("box-1", "hale-fedcba987654", &own, &comment, tty, &mut never).unwrap_err();
            assert!(other.contains("another habitat's account") && other.contains("is kept"), "{other}");
        }
        // off a terminal: the command, nothing run
        let off = take_off_login_with("box-1", &own, &own, "", false, &mut never).unwrap_err();
        assert!(off.contains("is left on box-1") && off.contains("`sudo userdel -r hale-0123456789ab`") && off.contains("not at a terminal"), "{off}");
        let off_key = take_off_login_with("box-1", "ops", &own, &comment, false, &mut never).unwrap_err();
        assert!(off_key.contains("ops@box-1:~/.ssh/authorized_keys") && off_key.contains("awk -v c='habitat-0123456789ab'"), "{off_key}");
        // at a terminal: what ran, or what is left and the command
        let mut asked = Vec::new();
        let done = take_off_login_with("box-1", &own, &own, "", true, &mut |l| {
            asked.push(l);
            Ok(())
        })
        .unwrap();
        assert!(done.contains("account hale-0123456789ab is removed from box-1"), "{done}");
        assert_eq!(asked, vec![Login::Account]);
        let left = take_off_login_with("box-1", &own, &own, "", true, &mut |_| Err("ssh: box-1 does not answer".into())).unwrap_err();
        assert!(left.contains("(ssh: box-1 does not answer): run there `sudo userdel -r hale-0123456789ab`"), "{left}");
        let key = take_off_login_with("box-1", "ops", &own, &comment, true, &mut |l| {
            assert_eq!(l, Login::KeyLine);
            Ok(())
        })
        .unwrap();
        assert!(key.contains("key is out of ops@box-1"), "{key}");
    }

    /// The removal script, run under a fake `sudo` and `userdel` (never the
    /// machine's accounts), deletes the habitat's account with its home, and
    /// does nothing for an account that is not there.
    #[test]
    fn the_removal_runs_userdel_on_the_habitats_account_with_its_home() {
        let dir = std::env::temp_dir().join(format!("hale_userdel_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let bin = dir.join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        let log = dir.join("calls");
        for (tool, body) in [
            ("sudo", "exec \"$@\""),
            ("userdel", "echo \"userdel $*\" >> \"$LOG\""),
            ("loginctl", "echo \"loginctl $*\" >> \"$LOG\""),
            ("pkill", "exit 1"),
            ("uname", "echo Linux"),
            ("id", "[ \"$1\" = hale-0123456789ab ]"),
        ] {
            let path = bin.join(tool);
            std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
            std::fs::set_permissions(&path, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
        }
        let path = format!("{}:/usr/bin:/bin", bin.display());
        let run = |user: &str| Command::new("sh").arg("-c").arg(remove_user_script(user, "sudo")).env("PATH", &path).env("LOG", &log).status().unwrap();
        assert!(run("hale-0123456789ab").success());
        assert_eq!(
            std::fs::read_to_string(&log).unwrap(),
            "loginctl terminate-user hale-0123456789ab\nuserdel -r hale-0123456789ab\n",
            "its sessions ended, then the account removed with its home"
        );
        std::fs::remove_file(&log).unwrap();
        assert!(run("hale-fedcba987654").success(), "an account not there is nothing to do");
        assert!(!log.exists(), "and nothing ran");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// An image is gone from a host only once docker there removed it or
    /// says there is no such image: one a container uses, or a docker that
    /// does not answer, is kept and said (run under a fake docker).
    #[test]
    fn a_host_image_is_gone_only_when_docker_says_so() {
        let dir = std::env::temp_dir().join(format!("hale_image_over_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let run = |docker: &str| {
            let fake = dir.join("docker");
            std::fs::write(&fake, format!("#!/bin/sh\n{docker}\n")).unwrap();
            std::fs::set_permissions(&fake, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
            Command::new("sh").arg("-c").arg(remove_image_script("ghcr.io/x/app:r1")).env("PATH", format!("{}:/usr/bin:/bin", dir.display())).output().unwrap()
        };
        assert!(run("exit 0").status.success(), "removed");
        assert!(run("[ \"$2\" = rm ] && exit 1; echo 'Error: No such image: ghcr.io/x/app:r1' >&2; exit 1").status.success(), "already gone");
        let used = run("[ \"$2\" = rm ] && exit 1; exit 0");
        assert!(!used.status.success() && String::from_utf8_lossy(&used.stderr).contains("hale-image-kept: a container there still uses it"));
        let down = run("echo 'Cannot connect to the Docker daemon' >&2; exit 1");
        assert!(!down.status.success() && String::from_utf8_lossy(&down.stderr).contains("hale-image-kept: docker there did not answer"), "a docker that does not answer keeps it");
        let _ = std::fs::remove_dir_all(&dir);
        // the retry goes only where the host's record said, never by its
        // name: with no address recorded, nothing is tried
        let none = remove_image_over("box-1", "", "ops", Some(2222), "ghcr.io/x/app:r1").unwrap_err();
        assert!(none.contains("address box-1 was reached at is not known"), "{none}");
    }

    /// The habitat's key goes into a host's authorized_keys once, and comes
    /// out by its comment alone: every other line stays as it was.
    #[test]
    fn the_habitats_key_is_put_on_a_host_once_and_taken_off_alone() {
        let home = std::env::temp_dir().join(format!("hale_authorize_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        std::fs::create_dir_all(home.join(".ssh")).unwrap();
        let keys = home.join(".ssh/authorized_keys");
        std::fs::write(&keys, "ssh-ed25519 AAAAperson person@laptop\n").unwrap();
        let run = |script: &str| assert!(Command::new("sh").arg("-c").arg(script).env("HOME", &home).status().unwrap().success(), "{script}");
        let comment = key_comment("0123456789abcdef");
        assert_eq!(comment, "habitat-0123456789ab");
        let line = format!("ssh-ed25519 AAAAhabitat {comment}");
        run(&authorize_script(&line));
        run(&authorize_script(&line));
        assert_eq!(std::fs::read_to_string(&keys).unwrap(), format!("ssh-ed25519 AAAAperson person@laptop\n{line}\n"), "appended once");
        run(&unauthorize_script(&comment));
        assert_eq!(std::fs::read_to_string(&keys).unwrap(), "ssh-ed25519 AAAAperson person@laptop\n", "the habitat's line alone removed");
        let _ = std::fs::remove_dir_all(&home);
    }

    /// A habitat's own account is named from its record and is the only
    /// account teardown deletes: any other name, the person's included, is
    /// never one.
    #[test]
    fn only_the_habitats_own_account_is_ever_removed() {
        let u = habitat_user("0123456789abcdef0123");
        assert_eq!(u, "hale-0123456789ab");
        assert!(is_habitat_user(&u));
        for other in ["person", "hale", "hale-", "hale-0123456789a", "hale-0123456789abc", "hale-0123456789ag", "root"] {
            assert!(!is_habitat_user(other), "{other}");
        }
        assert!(remove_user("box-1", None, "person").is_err(), "refused before any connection");
        let removal = remove_user_script(&u, "sudo -n");
        assert!(removal.contains("loginctl terminate-user") && removal.contains("pkill -KILL -u") && removal.contains("userdel -r"), "{removal}");
        assert!(Command::new("sh").arg("-n").arg("-c").arg(&removal).status().unwrap().success(), "the removal parses as sh");
        let script = provision_script(&u, "ssh-ed25519 AAAA habitat-0123456789ab", false);
        assert!(script.contains("u='hale-0123456789ab'") && script.contains("'ssh-ed25519 AAAA habitat-0123456789ab'") && script.contains("S=\"sudo -n\"") && script.contains("$S useradd --system"), "{script}");
        // a Mac's account: hidden, below uid 500, no password, admitted to Remote Login
        assert!(script.contains("dscl . -create \"/Users/$u\" IsHidden 1") && script.contains("Password '*'") && script.contains("com.apple.access_ssh"), "{script}");
        assert!(removal.contains("dscl . -delete \"/Users/$u\""), "{removal}");
        for tty in [false, true] {
            let parsed = Command::new("sh").arg("-n").arg("-c").arg(provision_script(&u, "ssh-ed25519 AAAA it's habitat-0123456789ab", tty)).status().unwrap();
            assert!(parsed.success(), "the account script parses as sh");
        }
    }

    #[test]
    fn a_remote_word_is_quoted_whole() {
        assert_eq!(sq("a b"), "'a b'");
        assert_eq!(sq("it's"), "'it'\\''s'");
    }

    /// A shipment is unpacked under the habitat's nurseries there and
    /// nowhere else: a path outside them is refused before anything is
    /// packed, and the script that unpacks one is `sh`'s.
    #[test]
    fn a_shipment_lands_under_the_habitats_nurseries_alone() {
        let here = std::env::temp_dir();
        for bad in ["genome", "nurseries/../genome", "nurseries//x", "/etc/x", "nurseries/./x"] {
            let why = ship_into(&here, &[bad.to_string()], Command::new("false"), "/h").unwrap_err();
            assert!(why.contains("is not a path under the habitat's nurseries"), "{bad}: {why}");
        }
        assert!(ship_into(&here, &[], Command::new("false"), "/h").is_ok(), "nothing to ship runs nothing");
        let script = ship_script("/home/it's/habitat", &["nurseries/0123456789abcdef".to_string(), "nurseries/repos/0123456789abcdef".to_string()]);
        assert!(script.contains("h='/home/it'\\''s/habitat'") && script.contains("for r in 'nurseries/0123456789abcdef' 'nurseries/repos/0123456789abcdef'; do"), "{script}");
        assert!(Command::new("sh").arg("-n").arg("-c").arg(&script).status().unwrap().success());
    }

    #[test]
    fn status_through_a_pointer_lists_each_kept_face_with_its_hand_in() {
        let uis = serde_json::json!({
            "ok": true,
            "uis": serde_json::json!([
                { "organism": "sprout", "kind": "face", "label": "sprout face", "url": "https://rack-a.lan:10232", "hand_in": "/organisms/sprout/face?key=0a1b2c3d4e5f" },
                { "organism": "sprout", "kind": "face", "label": "sprout face", "url": "https://rack-a.lan:10240", "hand_in": "" },
                { "organism": "sprout", "kind": "declared", "label": "console", "url": "http://rack-a.lan:8080/", "hand_in": "" },
                { "organism": "odd", "kind": "face", "url": "https://rack-a.lan:10300", "hand_in": "https://elsewhere.example/x" }
            ]).to_string(),
        });
        assert_eq!(
            super::kept_face_lines("https://rack-a.lan:9024/", &uis),
            vec!["  face    sprout face at https://rack-a.lan:10232/; through the habitat's sign-in: https://rack-a.lan:9024/organisms/sprout/face?key=0a1b2c3d4e5f".to_string()],
            "the kept face alone, its hand-in on the pointer's face; a checkout's face, a declared UI and a path that is no hand-in are not listed"
        );
        assert!(super::kept_face_lines("https://rack-a.lan:9024", &serde_json::json!({ "ok": false, "why": "forbidden" })).is_empty());
        assert!(super::kept_face_lines("", &uis).is_empty(), "no face origin, no link");
    }

    #[test]
    fn the_face_is_the_port_before_the_head() {
        assert_eq!(face_of("http://rack-a.lan:8801"), "http://rack-a.lan:8800");
        assert_eq!(face_of("http://rack-a.lan"), "");
    }

    #[test]
    fn an_organisms_verb_gets_stdin_and_a_terminal_only_at_one() {
        let m = Machine { home: "/home/h".into(), uid: "1000".into(), gid: "1000".into(), user: "h".into(), os: "Linux".into() };
        let p = serde_json::json!({ "image": "hale-habitat:abc" });
        let piped = in_image_io(&m, &p, &["organism", "x", "dna", "secret", "set", "K"], organism_io(false));
        assert!(piped.contains("docker run --rm -i --network host"), "{piped}");
        let at_terminal = in_image_io(&m, &p, &["organism", "x", "dna", "status"], organism_io(true));
        assert!(at_terminal.contains("docker run --rm -i -t --network host"), "{at_terminal}");
        assert!(!in_image(&m, &p, &["up"], false).contains(" -i "));
    }

    #[test]
    fn the_run_there_carries_its_address_and_its_data() {
        let m = Machine { home: "/home/h".into(), uid: "1000".into(), gid: "1000".into(), user: "h".into(), os: "Linux".into() };
        let p = serde_json::json!({ "image": "hale-habitat:abc", "listen": "192.168.1.20", "host": "rack-a.lan" });
        let line = in_image(&m, &p, &["up", "--name", "x"], false);
        assert!(line.starts_with("mkdir -p '/home/h/.local/share/hale' && sg=$(docker run --rm --entrypoint stat -v /var/run/docker.sock:/var/run/docker.sock 'hale-habitat:abc' -c %g /var/run/docker.sock) && exec docker run --rm --network host --label 'hale.habitat.dir=/home/h/.local/share/hale/habitat/local' --user '1000':'1000' --group-add \"$sg\""), "{line}");
        assert!(line.contains("-e 'HALE_DNA_HABITAT_LISTEN=192.168.1.20'") && line.contains("-e 'HALE_DNA_HABITAT_ADDRESS=rack-a.lan'"), "{line}");
        assert!(line.contains("-e 'HALE_VAULT_DIR=/home/h/.local/share/hale/vault'"), "{line}");
        assert!(line.contains("-e 'HALE_DNA_HABITAT_EXPECT='"), "{line}");
        assert!(line.ends_with("'hale-habitat:abc' habitat 'up' '--name' 'x'"), "{line}");
    }

    /// A run that dials the habitat machine's loopback is told where it is
    /// on a Mac (docker's VM is not the Mac), and nothing on Linux, where
    /// `--network host` is the machine's own network; a run that does not
    /// ask is told nothing either way.
    #[test]
    fn a_run_reaching_the_loopback_is_told_where_it_is_on_a_mac() {
        let p = serde_json::json!({ "image": "hale-habitat:abc" });
        let mac = Machine { home: "/Users/h".into(), uid: "501".into(), gid: "20".into(), user: "h".into(), os: "Darwin".into() };
        let line = in_image_with(&mac, &p, &["forge", "publish", "shop"], ImageIo::None, true);
        assert!(line.contains("--network host") && line.contains(" --add-host 'host.docker.internal:host-gateway'"), "{line}");
        assert!(line.contains("-e 'HALE_DNA_LOOPBACK_HOST=host.docker.internal'"), "{line}");
        assert!(!in_image_with(&mac, &p, &["forge", "publish", "shop"], ImageIo::None, false).contains("LOOPBACK"));
        let linux = Machine { os: "Linux".into(), ..mac };
        let line = in_image_with(&linux, &p, &["forge", "publish", "shop"], ImageIo::None, true);
        assert!(!line.contains("LOOPBACK") && !line.contains("--add-host"), "{line}");
    }
}
