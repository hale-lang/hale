//! `hale dna head` — the head as a toolchain verb.
//!
//! The head (the standard face serving the browser, the project service
//! behind it, its
//! per-project API child, the stub OpenID provider and the reflexes) is
//! launched by `dna/face/start.sh`, which builds its four seeds from a
//! checkout. A person with an installed toolchain has none, so the
//! toolchain carries what the head is built from (`hale_dna::HEAD_FILES`:
//! the seeds, the face's assets and the launcher itself) the way it
//! carries the host. This verb materializes that tree into the toolchain
//! cache (`hale_iris::materialize`, keyed by `toolchain_hash`, which
//! covers the head's files), builds the seeds there once — side by side,
//! under the cache's build lock — and execs the materialized launcher
//! with every binary handed in, so the launcher builds nothing and its
//! `checkout` is the cache. A second `hale dna head` finds the binaries
//! built and only launches.
//!
//! With a project and no `HALE_DNA_MEMORY_DSN_HEAD`, the head's memory
//! DSN is derived from the organism's memory when it is up and migrated
//! (GH #1653: derived, never migrated, and nothing brought up), handed to
//! the launcher on its environment and never printed. Memory that is not
//! up is said plainly, with `hale habitat migrate` as the way to bring it
//! up; the head starts anyway, with Knowledge unsupported.

use std::ffi::OsString;
use std::path::Path;
use std::process::{Command, ExitCode};

use super::{memory_derive, MemoryPlan};

/// The verb's help: stdout and exit 0 for `--help`, stderr and exit 2
/// for a usage error (GH #817).
pub(crate) fn usage_text() -> &'static str {
    "usage: hale dna head [project] [--port P] [--head-port P] [--api-port P] [--oidc-port P] [--commands-port P] [--source-drafts]\n\
     \n\
     Start the head: the standard face serving the browser at\n\
     http://127.0.0.1:<port>/ (8792), the project service behind it (--head-port,\n\
     8796; it serves surfaces only), its per-project API child (--api-port,\n\
     8793; its commands on --commands-port, 8795), the stub OpenID provider you\n\
     sign in through (--oidc-port, 8794) and, with a project, the reflexes.\n\
     Without a project the browser opens on Projects, where one is created,\n\
     initialized or attached. --source-drafts enables Organization source\n\
     preparation.\n\
     \n\
     A project the habitat grafted is served over HTTPS (the face, the project\n\
     service and the stub provider) with the habitat's head leaf, verified\n\
     against the habitat's CA (`hale habitat tls` names it); HALE_DNA_TLS_CERT\n\
     and HALE_DNA_TLS_KEY hand any head a leaf of its own. The API child and\n\
     its commands stay plain HTTP on the loopback.\n\
     \n\
     Needs no checkout: the head's sources, the face's assets and its launcher\n\
     are part of the toolchain, built once into the toolchain cache\n\
     (`hale iris --where` names it) and reused until the toolchain changes.\n\
     From a hale checkout, dna/face/start.sh starts the same head.\n\
     \n\
     With a project and no HALE_DNA_MEMORY_DSN_HEAD, the head's memory DSN is\n\
     derived from the organism's memory (never printed); the head migrates and\n\
     brings up nothing. When it is not up, `hale habitat migrate <project>`\n\
     brings it and the nerves up, and until then Knowledge is unsupported. The rest of the\n\
     launcher's environment (HALE_DNA_HEAD_STATE, HALE_DNA_NATS_URL_HEAD, …)\n\
     is inherited as dna/face/start.sh --help describes.\n\
     \n\
     Ctrl-C stops the head; the API child, a local body and every run it\n\
     started keep running and are re-adopted by the next head.\n"
}

pub(crate) fn head_cmd(args: &[String]) -> ExitCode {
    let mut project: Option<String> = None;
    let mut passed: Vec<String> = Vec::new();
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--help" | "-h" => {
                print!("{}", usage_text());
                return ExitCode::SUCCESS;
            }
            "--port" | "--head-port" | "--api-port" | "--oidc-port" | "--commands-port" => match it.next() {
                Some(v) => {
                    passed.push(a.clone());
                    passed.push(v.clone());
                }
                None => {
                    eprintln!("hale dna head: {a} needs a value");
                    return ExitCode::from(2);
                }
            },
            "--source-drafts" => passed.push(a.clone()),
            f if f.starts_with('-') => {
                eprintln!("hale dna head: `{f}` is not a flag of head\n{}", usage_text());
                return ExitCode::from(2);
            }
            p => {
                if project.is_some() {
                    eprintln!("hale dna head: one project at most\n{}", usage_text());
                    return ExitCode::from(2);
                }
                project = Some(p.to_string());
            }
        }
    }
    // an organism grafted by the habitat has its block of ports on record
    // (`dna.head.url`, GH #1653): the head serves where the habitat says
    if let Some(p) = project.as_deref() {
        if let Some(base) = super::habitat::head_url_at(Path::new(p)).as_deref().and_then(super::habitat::loopback_port) {
            for (flag, offset) in [("--port", 0), ("--head-port", 1), ("--api-port", 2), ("--oidc-port", 3), ("--commands-port", 4)] {
                if !passed.iter().any(|a| a == flag) {
                    passed.push(flag.to_string());
                    passed.push((base + offset).to_string());
                }
            }
        }
    }
    match launch(project.as_deref(), &passed) {
        // `launch` execs; it returns only when it could not
        Ok(never) => match never {},
        Err(e) => {
            eprintln!("hale dna head: {e}");
            ExitCode::from(1)
        }
    }
}

/// The listen address and declared address a head launched under a habitat
/// on another machine binds and answers as (`HALE_DNA_LISTEN_HOST`,
/// `HALE_DNA_HABITAT_ADDRESS`), from the habitat's own
/// (`HALE_DNA_HABITAT_LISTEN`, `HALE_DNA_HABITAT_ADDRESS`), and the state
/// directory of the organism's own head there (`HALE_DNA_HEAD_STATE`,
/// `$XDG_STATE_HOME/organisms/<record>`): every run there shares one
/// `XDG_STATE_HOME`, so without it two organisms' heads would share their
/// pid, URL, registry and journal files. None for a local habitat.
fn head_listen_env(project: Option<&str>) -> Vec<(&'static str, String)> {
    let record = project.and_then(|p| super::manifest_pin(&Path::new(p).join("hale.toml")).ok().flatten());
    head_listen_env_of(std::env::var("HALE_DNA_HABITAT_LISTEN").ok(), std::env::var("HALE_DNA_HABITAT_ADDRESS").ok(), std::env::var("XDG_STATE_HOME").ok(), record)
}

fn head_listen_env_of(listen: Option<String>, address: Option<String>, state_home: Option<String>, record: Option<String>) -> Vec<(&'static str, String)> {
    let some = |v: Option<String>| v.map(|v| v.trim().to_string()).filter(|v| !v.is_empty());
    let (listen, address, state_home, record) = (some(listen), some(address), some(state_home), some(record));
    let mut out = Vec::new();
    if let Some(l) = listen {
        out.push(("HALE_DNA_LISTEN_HOST", l));
        if let Some(a) = address {
            out.push(("HALE_DNA_HABITAT_ADDRESS", a));
        }
        if let (Some(base), Some(id)) = (state_home, record) {
            let key: String = id.chars().take(12).collect();
            out.push(("HALE_DNA_HEAD_STATE", format!("{}/organisms/{key}", base.trim_end_matches('/'))));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_head_under_a_remote_habitat_binds_its_listen_address() {
        assert!(head_listen_env_of(None, None, None, None).is_empty());
        assert!(head_listen_env_of(None, Some("rack-a.lan".into()), Some("/d/state".into()), Some("ab".repeat(32))).is_empty());
        assert_eq!(
            head_listen_env_of(Some("192.0.2.7".into()), Some("rack-a.lan".into()), None, None),
            vec![("HALE_DNA_LISTEN_HOST", "192.0.2.7".to_string()), ("HALE_DNA_HABITAT_ADDRESS", "rack-a.lan".to_string())]
        );
    }

    #[test]
    fn two_organisms_heads_under_a_remote_habitat_keep_distinct_state() {
        let state = |record: &str| {
            head_listen_env_of(Some("192.0.2.7".into()), Some("rack-a.lan".into()), Some("/d/state/".into()), Some(record.into()))
                .into_iter()
                .find(|(k, _)| *k == "HALE_DNA_HEAD_STATE")
                .map(|(_, v)| v)
        };
        let one = state(&"1".repeat(64)).unwrap();
        let two = state(&"2".repeat(64)).unwrap();
        assert_eq!(one, "/d/state/organisms/111111111111");
        assert_eq!(two, "/d/state/organisms/222222222222");
        assert_ne!(one, two);
    }
}

fn set(name: &str) -> bool {
    std::env::var_os(name).is_some_and(|v| !v.is_empty())
}

enum Never {}

fn launch(project: Option<&str>, passed: &[String]) -> Result<Never, String> {
    let cache = hale_iris::materialize(&crate::build_env::host_cache_options()).map_err(|e| format!("cannot materialize the toolchain cache: {e}"))?;
    // The seeds the launcher would build: a binary handed in is the
    // launcher's to use (HALE_API_BIN …), and a fixture's trusted-local
    // session starts neither the provider nor the reflexes.
    let trusted_local = std::env::var("HALE_DNA_TRUSTED_LOCAL").is_ok_and(|v| v == "1");
    let mut wanted: Vec<(&str, &hale_dna::HeadSeed)> = Vec::new();
    if !set("HALE_API_BIN") {
        wanted.push(("HALE_API_BIN", &hale_dna::HEAD_API));
    }
    if !set("HALE_HEAD_BIN") {
        wanted.push(("HALE_HEAD_BIN", &hale_dna::HEAD_SERVICE));
    }
    if !set("HALE_FACE_BIN") {
        wanted.push(("HALE_FACE_BIN", &hale_dna::HEAD_FACE));
    }
    if !trusted_local && !set("HALE_OIDC_BIN") {
        wanted.push(("HALE_OIDC_BIN", &hale_dna::HEAD_OIDC));
    }
    if !trusted_local && project.is_some() && !set("HALE_REFLEXES_BIN") {
        wanted.push(("HALE_REFLEXES_BIN", &hale_dna::HEAD_REFLEXES));
    }
    let mut seeds: Vec<(&str, &str)> = wanted.iter().map(|(_, s)| (s.seed, s.bin)).collect();
    // with a project, the host answers memory's migration here and the
    // launcher's `senses up` and `nerves migrate` (its verb program): its
    // two programs built beside the head, as any host verb builds both
    if project.is_some() {
        seeds.push((hale_dna::HOST_SEED, hale_dna::HOST_BIN));
        seeds.push((hale_dna::HOST_VERB_SEED, hale_dna::HOST_VERB_BIN));
    }
    let built = crate::iris::ensure_all_built_in(&cache, &seeds, "the head")?;
    let me = std::env::current_exe().map_err(|e| format!("cannot locate the hale binary: {e}"))?;
    let mut cmd = Command::new("bash");
    cmd.arg(cache.join(hale_dna::HEAD_LAUNCHER));
    if let Some(p) = project {
        cmd.arg(p);
    }
    cmd.args(passed).env("HALE_BIN", &me);
    for ((var, _), bin) in wanted.iter().zip(&built) {
        cmd.env(var, bin);
    }
    if let Some(p) = project {
        if !set("HALE_DNA_MEMORY_DSN_HEAD") {
            if let Some(dsn) = head_dsn(Path::new(p)) {
                cmd.env("HALE_DNA_MEMORY_DSN_HEAD", dsn);
            }
        }
    }
    // under a habitat on another machine (`up --host` hands the containers
    // it runs there the habitat's declared address), an organism's face,
    // head and identity stub bind the habitat's listen address and answer
    // under its name, as the habitat's own face does, so the URLs its
    // graft recorded answer from the admin machine, and keep their state in
    // a directory of the organism's own; nothing changes for a local habitat
    for (var, value) in head_listen_env(project) {
        if !set(var) {
            cmd.env(var, value);
        }
    }
    // an organism the habitat grafted (its block of ports on record) is
    // served over HTTPS with the habitat's head leaf, as the habitat's own
    // face is, and its record names its head at https from then on
    if !set("HALE_DNA_TLS_CERT") && !set("HALE_DNA_TLS_KEY") {
        for (var, value) in grafted_head_tls(project) {
            cmd.env(var, value);
        }
    }
    // exec in place: the pid that ran `hale dna head` is the launcher, so
    // a Ctrl-C or a signal to it runs the launcher's cleanup
    use std::os::unix::process::CommandExt;
    let e = cmd.exec();
    Err(format!("cannot run {}: {e}", cache.join(hale_dna::HEAD_LAUNCHER).display()))
}

/// The head leaf a head of `project` serves with (`HALE_DNA_TLS_CERT`,
/// `HALE_DNA_TLS_KEY`), when `project` holds a head block of this machine's
/// habitat (`dna.head.url`) and the habitat its head leaf; its
/// `dna.head.url` recorded as https when it was recorded before. Nothing
/// otherwise: a head no habitat grafted serves plain HTTP.
fn grafted_head_tls(project: Option<&str>) -> Vec<(String, String)> {
    let Some(root) = project.map(Path::new) else { return Vec::new() };
    let Some(recorded) = super::habitat::head_url_at(root) else { return Vec::new() };
    let Some(port) = super::habitat::loopback_port(&recorded) else { return Vec::new() };
    let env = super::habitat::tls::head_tls_env(Path::new(&crate::dna::local_habitat_dir()));
    if !env.is_empty() && recorded.starts_with("http://") {
        let _ = Command::new("git").arg("-C").arg(root).args(["config", "--local", "dna.head.url", &format!("https://127.0.0.1:{port}")]).status();
    }
    env
}

/// The head's memory DSN for `project`, derived from the organism's
/// memory as `hale habitat migrate` keeps it (`HALE_DNA_MEMORY_DSN_HEAD`).
/// GH #1653: derived only, from memory that is up: nothing is brought up
/// and no schema is applied here, and a schema that is behind is the
/// store's refusal, naming `hale habitat migrate`. The DSN carries the
/// head role's password, so it travels on the launcher's environment
/// alone. `None`, said plainly with the fix, when there is no memory to
/// reach.
fn head_dsn(project: &Path) -> Option<OsString> {
    let why = match memory_derive(project) {
        Ok(MemoryPlan::Roles { head, .. }) => {
            eprintln!("hale dna head: the head reads Knowledge from memory (its DSN derived from the organism's memory)");
            return Some(OsString::from(head));
        }
        Ok(MemoryPlan::NoDatabase(why)) => why,
        Err(e) => e,
    };
    eprintln!("hale dna head: memory is not up: {why}");
    eprintln!(
        "hale dna head: `hale habitat migrate {}` brings the organism's memory and nerves up and migrates them; until then the head runs with Knowledge unsupported",
        project.display()
    );
    None
}

/// The head's memory DSN for `project`, derived as [`head_dsn`] derives it,
/// for a verb that reads memory as the head (`hale dna show`): `None`,
/// quietly, when memory is not up, for that verb to say so its own way.
pub(super) fn derived_head_dsn(project: &Path) -> Option<OsString> {
    match memory_derive(project) {
        Ok(MemoryPlan::Roles { head, .. }) => Some(OsString::from(head)),
        _ => None,
    }
}
