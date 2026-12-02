//! `hale habitat down --forget`: the habitat removed whole, planned first
//! (phase 4 ruling: destroy is plan-then-confirm, like terraform).
//!
//! One auditor computes the plan and the destroy step executes exactly its
//! items, one by one: what is printed is what is done. The auditor is the
//! habitat's record side (`habitat-forget-plan`, dna/host/forget.hl: its
//! record and memory, its organisms, the vault slots, its Forgejo, its
//! hosts and what it runs on each over SSH) and this machine's side here
//! (the body and face to stop, the compose projects and the volumes no
//! record item names, the habitat's directory, and the
//! notes an earlier forget kept). Nothing is touched until the person types
//! the habitat's name back at a terminal; there is no other way to confirm.
//! An execution that fails stops at that item and says which were done and
//! which were not; run again, the plan is made again from what remains.
//!
//! The one thing the habitat cannot remove is the line each host's
//! `~/.ssh/authorized_keys` took: the forget keeps a note of it beside the
//! habitat's directory, and the next plan shows it until a forget clears it.

use std::collections::BTreeMap;
use std::io::{BufRead, IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

use serde_json::{json, Value};

use super::{
    body_state, docker, face_running, genome_dir, local_habitat_dir, local_habitat_project,
    memory_volume_exists, name_file, release_network, service_status, stop_processes, Docker,
    DEFAULT_HABITAT_NAME,
};
use crate::dna::{host_run, manifest_pin};

/// The notes a forget keeps of what it could not remove (the authorized key
/// lines), a JSON object a line: `name`, `host`, `line`, `what`.
const NOTES: &str = "forgotten-notes.jsonl";

/// The groups of a plan, in the order they are printed, and their headings.
const GROUPS: [(&str, &str); 7] = [
    ("habitat", "the habitat's record and memory"),
    ("organism", "the grafted organisms"),
    ("compose", "the compose projects and their volumes"),
    ("vault", "the vault (slot names only)"),
    ("forge", "the habitat's Forgejo and its accounts"),
    ("hosts", "the hosts"),
    ("remote", "on the hosts, over SSH"),
];

/// The actions the habitat's record side executes (a host verb), and the
/// ones executed here.
const REMOTE_ACTIONS: [&str; 3] = ["remote-withdraw", "remote-project-down", "remote-dir-rm"];

fn item(
    group: &str,
    subject: &str,
    what: String,
    measure: String,
    recoverable: &str,
    action: &str,
    args: String,
    step: i64,
) -> Value {
    json!({ "group": group, "subject": subject, "what": what, "measure": measure, "recoverable": recoverable, "action": action, "host": "", "args": args, "step": step })
}

fn s<'a>(v: &'a Value, k: &str) -> &'a str {
    v[k].as_str().unwrap_or("")
}

fn notes_path() -> PathBuf {
    PathBuf::from(local_habitat_dir()).join(NOTES)
}

fn notes() -> Vec<Value> {
    std::fs::read_to_string(notes_path())
        .unwrap_or_default()
        .lines()
        .filter_map(|l| serde_json::from_str(l).ok())
        .collect()
}

/// The notes of `text` (`NOTES`, a JSON object a line) that are not of a
/// host in `done`, a line each: what is left to do once this machine acted
/// on those hosts ("" when nothing is). Acting on a host takes off the
/// habitat's login there, never an image a container there still uses: a
/// note of an image (`image`) stays until a forget removes the image.
pub(super) fn notes_left(text: &str, done: &[String]) -> String {
    text.lines()
        .filter(|l| !l.trim().is_empty())
        .filter(|l| serde_json::from_str::<Value>(l).map(|n| !s(&n, "image").is_empty() || !done.iter().any(|d| d == s(&n, "host"))).unwrap_or(true))
        .map(|l| format!("{l}\n"))
        .collect()
}

/// The habitat's directory once a forget is done: its notes file when it
/// keeps no note, and the directory (and the `habitat` one holding it) when
/// that leaves them empty.
fn tidy_dir() {
    if notes().is_empty() {
        let _ = std::fs::remove_file(notes_path());
    }
    let dir = PathBuf::from(local_habitat_dir());
    if std::fs::remove_dir(&dir).is_ok() {
        if let Some(parent) = dir.parent().filter(|p| p.file_name().is_some_and(|n| n == "habitat")) {
            let _ = std::fs::remove_dir(parent);
        }
    }
}

/// The services the habitat placed on its hosts, as its record holds them:
/// each taken off by its own uninstall over the person's SSH login (on the
/// habitat's own machine, `local`, here), first
/// of all (the head that answers for them is still up), and then what
/// placing installed on each host. Through a pointer (`up --host`) the
/// person's machine takes them off before the forget runs here; one still
/// recorded is noted.
fn placement_items() -> Vec<Value> {
    if manifest_pin(&genome_dir().join("hale.toml")).ok().flatten().is_none() {
        return Vec::new();
    }
    let (current, history) = super::placements::fold(&super::rows_of(&genome_dir()));
    let through = std::env::var(super::remote::EXPECT_ENV).is_ok_and(|v| !v.trim().is_empty());
    let mut out = Vec::new();
    for p in &current {
        if through {
            out.push(item(
                "remote",
                &p.host,
                format!("{}: still placed, and left there (the person's machine takes placements off over its own SSH login, before this forget): `{}` takes it off", p.line(), p.unplace_command()),
                "1 service".into(),
                "-",
                "note",
                String::new(),
                85,
            ));
        } else {
            out.push(item(
                "remote",
                &p.host,
                format!("{}: taken off by its own uninstall, {}", p.line(), super::placements::how(&p.host)),
                "1 service".into(),
                "yes: `hale habitat organism place` places it again",
                "placement-uninstall",
                [p.organism.as_str(), p.command.as_str(), p.host.as_str(), p.id.as_str()].join("\n"),
                5,
            ));
        }
    }
    if through {
        return out;
    }
    let hosts: std::collections::BTreeSet<&str> = history.iter().map(|p| p.host.as_str()).collect();
    for h in hosts {
        let (orgs, tags) = super::placements::leftovers(h, &history, &[]);
        if orgs.is_empty() && tags.is_empty() {
            continue;
        }
        let named: Vec<String> = orgs.iter().map(|o| format!("~/.local/share/hale/hosted/{o}")).chain(tags.iter().map(|t| format!("~/.local/share/hale/toolchains/{t}"))).collect();
        out.push(item(
            "remote",
            h,
            format!("what placing installed on {h}, where no placement left uses it: {}, {}", named.join(", "), super::placements::how(h)),
            format!("{} checkout(s), {} toolchain(s)", orgs.len(), tags.len()),
            "yes: placing again installs them",
            "placement-leftovers",
            std::iter::once(h.to_string()).chain(orgs.iter().map(|o| format!("o|{o}"))).chain(tags.iter().map(|t| format!("t|{t}"))).collect::<Vec<_>>().join("\n"),
            6,
        ));
    }
    out
}

/// A placement's item executed: what it did, or why it was left (never a
/// failure of the forget: what is left is said, and the rest goes on).
fn execute_placement(i: &Value) -> Result<Option<String>, String> {
    let args: Vec<&str> = s(i, "args").lines().collect();
    let (current, _) = super::placements::fold(&super::rows_of(&genome_dir()));
    match s(i, "action") {
        "placement-uninstall" => {
            let key = args.join("/");
            let Some(p) = current.iter().find(|p| p.key() == key) else { return Ok(Some("no longer placed".into())) };
            super::placements::uninstall(p).map(|()| None).map_err(|why| format!("{why}; its service is left on {}: `{}` takes it off while the habitat is there", p.host, p.unplace_command()))
        }
        _ => {
            let host = args.first().copied().unwrap_or("");
            let used: Vec<&super::placements::Placement> = current.iter().filter(|p| p.host == host).collect();
            let orgs: Vec<String> = args.iter().filter_map(|l| l.strip_prefix("o|")).filter(|o| !used.iter().any(|p| p.organism == *o)).map(str::to_string).collect();
            let tags: Vec<String> = args.iter().filter_map(|l| l.strip_prefix("t|")).filter(|t| !used.iter().any(|p| p.toolchain == *t)).map(str::to_string).collect();
            let said = super::placements::tidy_host(host, super::placements::port_of(host), &orgs, &tags);
            if said.starts_with("left") { Err(said.trim_start_matches("left").trim().to_string()) } else { Ok(None) }
        }
    }
}

/// The habitat's name: the one it was born with, else the one its notes
/// keep, else `local`.
fn habitat_name() -> String {
    std::fs::read_to_string(name_file())
        .ok()
        .map(|t| t.trim().to_string())
        .filter(|t| !t.is_empty())
        .or_else(|| {
            notes()
                .first()
                .map(|n| s(n, "name").to_string())
                .filter(|n| !n.is_empty())
        })
        .unwrap_or_else(|| DEFAULT_HABITAT_NAME.to_string())
}

/// What this machine's docker holds of the habitat's projects: per project,
/// its containers and networks, and every compose volume with its size.
#[derive(Default)]
struct Held {
    // per project, its containers' and networks' listing lines, sorted
    containers: BTreeMap<String, Vec<String>>,
    networks: BTreeMap<String, Vec<String>>,
    volumes: BTreeMap<String, (String, String)>, // name -> (project, size)
}

fn listed(args: &[&str]) -> Result<String, String> {
    match docker(args) {
        Docker::Answered(out) => Ok(out),
        Docker::Absent => Ok(String::new()),
        Docker::Failed(why) => Err(why),
    }
}

fn held() -> Result<Held, String> {
    let mut h = Held::default();
    for line in listed(&[
        "ps",
        "-a",
        "--filter",
        "label=com.docker.compose.project",
        "--format",
        "{{.Label \"com.docker.compose.project\"}}|{{.Label \"com.docker.compose.service\"}}|{{.Names}}",
    ])?
    .lines()
    .filter(|l| !l.is_empty())
    {
        let mut w = line.splitn(3, '|');
        let (Some(project), Some(service), Some(name)) = (w.next(), w.next(), w.next()) else { continue };
        h.containers.entry(project.to_string()).or_default().push(format!("c|{project}|{service}|{name}"));
    }
    for line in listed(&[
        "network",
        "ls",
        "--filter",
        "label=com.docker.compose.project",
        "--format",
        "{{.Label \"com.docker.compose.project\"}}|{{.Name}}",
    ])?
    .lines()
    .filter(|l| !l.is_empty())
    {
        let Some((project, name)) = line.split_once('|') else {
            continue;
        };
        h.networks
            .entry(project.to_string())
            .or_default()
            .push(format!("n|{project}|{name}"));
    }
    for v in h.containers.values_mut().chain(h.networks.values_mut()) {
        v.sort();
    }
    let sizes = listed(&["system", "df", "-v", "--format", "{{json .Volumes}}"])?;
    let vols: Vec<Value> = serde_json::from_str(sizes.trim()).unwrap_or_default();
    for v in vols {
        let labels = s(&v, "Labels");
        let Some(project) = labels
            .split(',')
            .find_map(|l| l.strip_prefix("com.docker.compose.project="))
        else {
            continue;
        };
        h.volumes.insert(
            s(&v, "Name").to_string(),
            (project.to_string(), s(&v, "Size").to_string()),
        );
    }
    Ok(h)
}

/// The size of the files under `path`, in bytes, and how many entries.
fn du(path: &Path) -> (u64, u64) {
    let Ok(meta) = std::fs::symlink_metadata(path) else {
        return (0, 0);
    };
    if !meta.is_dir() {
        return (meta.len(), 1);
    }
    let mut total = (0, 1);
    if let Ok(es) = std::fs::read_dir(path) {
        for e in es.flatten() {
            let (b, n) = du(&e.path());
            total.0 += b;
            total.1 += n;
        }
    }
    total
}

fn bytes(n: u64) -> String {
    match n {
        n if n >= 1 << 30 => format!("{:.1} GB", n as f64 / (1u64 << 30) as f64),
        n if n >= 1 << 20 => format!("{:.1} MB", n as f64 / (1u64 << 20) as f64),
        n if n >= 1 << 10 => format!("{:.1} kB", n as f64 / (1u64 << 10) as f64),
        n => format!("{n} B"),
    }
}

/// Whether `project` is one of this machine's habitat projects: the
/// habitat's own, or one named after it (an organism's services), never one
/// a host's items name (an `ssh` host's projects, which a host on this
/// machine's own docker would otherwise list twice).
fn ours(project: &str, remote: &[String]) -> bool {
    let base = local_habitat_project();
    (project == base || project.starts_with(&format!("{base}-")))
        && !remote
            .iter()
            .any(|r| project == r || project.starts_with(&format!("{r}-")))
}

enum Started {
    Stopped(String),
    CreatedContainer(String),
    CreatedNetwork(String),
}

/// The plan, and the memories started to read it.
struct Plan {
    items: Vec<Value>,
    started: Vec<Started>,
}

/// The memories of the habitat's project that are not running (a `down`
/// stops or removes them): the habitat's and each organism's on this
/// machine, started so their records can be read for the plan, and waited
/// for. Nothing else is touched; they are stopped or removed again when
/// nothing is removed.
fn start_memories() -> Vec<Started> {
    let project = local_habitat_project();
    let out = listed(&[
        "ps",
        "-a",
        "--filter",
        &format!("label=com.docker.compose.project={project}"),
        "--format",
        "{{.ID}} {{.State}} {{.Label \"com.docker.compose.service\"}}",
    ])
    .unwrap_or_default();
    let mut running = Vec::new();
    let mut stopped = Vec::new();
    for l in out.lines() {
        let mut w = l.split(' ');
        let (Some(id), Some(state), Some(service)) = (w.next(), w.next(), w.next()) else {
            continue;
        };
        if !service.starts_with("memory-") {
            continue;
        }
        // a crash-looping memory (`restarting`) is docker's to start again,
        // never this plan's: waiting on it would wait out the deadline
        if state == "running" || state == "restarting" {
            running.push(service.to_string());
        } else {
            stopped.push((id.to_string(), service.to_string()));
        }
    }
    let mut started = Vec::new();
    let mut wait_ids = Vec::new();
    for (id, service) in stopped {
        if let Docker::Answered(_) = docker(&["start", &id]) {
            running.push(service);
            wait_ids.push(id.clone());
            started.push(Started::Stopped(id));
        }
    }
    if let Ok(es) = std::fs::read_dir(PathBuf::from(local_habitat_dir()).join("allocations")) {
        let prior_nets: Vec<String> = listed(&[
            "network",
            "ls",
            "--filter",
            &format!("label=com.docker.compose.project={project}"),
            "--format",
            "{{.Name}}",
        ])
        .unwrap_or_default()
        .lines()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect();
        for e in es.flatten() {
            let dir = e.path();
            let Some(key) = dir.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            let service = format!("memory-{key}");
            if running.contains(&service)
                || !dir.join("compose.yaml").is_file()
                || !dir.join("ports.yaml").is_file()
                || !memory_volume_exists(key)
            {
                continue;
            }
            if Command::new("env")
                .args([
                    "COMPOSE_IGNORE_ORPHANS=1",
                    "docker",
                    "compose",
                    "-p",
                    &project,
                    "--project-directory",
                ])
                .arg(&dir)
                .arg("-f")
                .arg(dir.join("compose.yaml"))
                .arg("-f")
                .arg(dir.join("ports.yaml"))
                .args(["up", "-d", "--wait", &service])
                .output()
                .is_ok_and(|o| o.status.success())
            {
                let ids = listed(&[
                    "ps",
                    "-a",
                    "--filter",
                    &format!("label=com.docker.compose.project={project}"),
                    "--filter",
                    &format!("label=com.docker.compose.service={service}"),
                    "--format",
                    "{{.ID}}",
                ])
                .unwrap_or_default();
                for id in ids.lines().map(str::trim).filter(|s| !s.is_empty()) {
                    started.push(Started::CreatedContainer(id.to_string()));
                }
            }
        }
        if started
            .iter()
            .any(|s| matches!(s, Started::CreatedContainer(_)))
        {
            let now_nets = listed(&[
                "network",
                "ls",
                "--filter",
                &format!("label=com.docker.compose.project={project}"),
                "--format",
                "{{.Name}}",
            ])
            .unwrap_or_default();
            for net in now_nets.lines().map(str::trim).filter(|s| !s.is_empty()) {
                if !prior_nets.iter().any(|p| p == net) {
                    started.push(Started::CreatedNetwork(net.to_string()));
                }
            }
        }
    }
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(90);
    for id in &wait_ids {
        while std::time::Instant::now() < deadline {
            let health = listed(&[
                "inspect",
                "--format",
                "{{if .State.Health}}{{.State.Health.Status}}{{else}}{{.State.Status}}{{end}}",
                id,
            ])
            .unwrap_or_default();
            if matches!(health.trim(), "healthy" | "running") {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(500));
        }
    }
    if !started.is_empty() {
        let genome = genome_dir();
        if genome.join("hale.toml").is_file() {
            let _ = super::super::memory_derive(&genome);
        }
        if let Ok(es) = std::fs::read_dir(PathBuf::from(local_habitat_dir()).join("allocations")) {
            for e in es.flatten() {
                if let Ok(text) = std::fs::read_to_string(e.path().join("allocation.json")) {
                    if let Ok(v) = serde_json::from_str::<Value>(&text) {
                        if let Some(root) = v["root"].as_str().map(Path::new) {
                            if root != genome && root.join("hale.toml").is_file() {
                                let _ = super::super::memory_derive(root);
                            }
                        }
                    }
                }
            }
        }
    }
    started
}

/// The record side of the plan, asked of the habitat's genome. A record
/// that cannot be read (a first `up` whose memory never came up, so it was
/// never born, or a memory that does not run) leaves a plan made from what
/// this machine holds: the vault slots named for the habitat's identity,
/// asked of the genome (`habitat-forget-plan --unrecorded`), and, from
/// `audit`, its compose projects, containers and volumes by their label and
/// its directory; the plan's first item says so.
fn record_items() -> Result<Vec<Value>, String> {
    let genome = genome_dir();
    let Some(id) = manifest_pin(&genome.join("hale.toml")).ok().flatten() else {
        return Ok(Vec::new());
    };
    let key = &id[..12.min(id.len())];
    let parsed = |text: String| serde_json::from_str::<Vec<Value>>(text.trim()).map_err(|e| format!("the habitat's plan did not parse: {e}"));
    // a memory just started for the plan may not answer at once; one that
    // does not run never will
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
    let mut asked = host_run("habitat-forget-plan", &genome, &[]);
    while asked.is_err() && std::time::Instant::now() < deadline && service_status(&format!("memory-{key}")).is_some() {
        std::thread::sleep(std::time::Duration::from_millis(1000));
        asked = host_run("habitat-forget-plan", &genome, &[]);
    }
    let why = match asked {
        Ok(text) => return parsed(text),
        Err(why) => why,
    };
    let text = host_run("habitat-forget-plan", &genome, &["--unrecorded".to_string()]).map_err(|e| format!("the habitat's record cannot be read ({why}), nor what is named for its identity: {e}"))?;
    let mut items = parsed(text)?;
    items.insert(0, unrecorded_note(key, &why));
    Ok(items)
}

/// The plan's note that the record `key` could not be read, and what the
/// plan was made from instead.
fn unrecorded_note(key: &str, why: &str) -> Value {
    item(
        "habitat",
        "",
        format!(
            "the habitat's record {key}… cannot be read ({}): this plan is made from what this machine holds, the habitat's directory, the compose projects, containers and volumes labelled with its project, and the vault slots named for its record; an organism, a host or a placement only its record names is not in it",
            redact(why.lines().next().unwrap_or(""))
        ),
        "-".into(),
        "-",
        "note",
        String::new(),
        85,
    )
}

fn audit() -> Result<Plan, String> {
    let started = if manifest_pin(&genome_dir().join("hale.toml"))
        .ok()
        .flatten()
        .is_some()
    {
        start_memories()
    } else {
        Vec::new()
    };
    let mut items = match record_items() {
        Ok(items) => items,
        Err(why) => {
            settle(&started);
            return Err(why);
        }
    };
    items.extend(placement_items());
    let held = match held() {
        Ok(h) => h,
        Err(why) => {
            settle(&started);
            return Err(why);
        }
    };
    // the projects the hosts' items name are theirs
    let remote: Vec<String> = items
        .iter()
        .filter(|i| s(i, "group") == "remote" || s(i, "group") == "hosts")
        .map(|i| s(i, "subject"))
        .filter(|h| !h.is_empty() && *h != "local")
        .map(|h| format!("{}-{}", local_habitat_project(), h.replace('.', "-")))
        .chain(
            items
                .iter()
                .filter(|i| REMOTE_ACTIONS.contains(&s(i, "action")))
                .filter_map(|i| s(i, "args").lines().next().map(str::to_string)),
        )
        .collect();

    // the body and the face, stopped first
    let body = body_state();
    let face = face_running();
    let organisms = super::bodies::running_ids();
    if body.is_some() || face.is_some() || !organisms.is_empty() {
        let what = [
            body.map(|b| format!("its body, {b}")),
            face.map(|f| format!("its face, {f}")),
            (!organisms.is_empty()).then(|| format!("its organisms' bodies ({})", organisms.iter().map(|(_, s)| s.as_str()).collect::<Vec<_>>().join(", "))),
        ]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join("; ");
        items.push(item(
            "habitat",
            "",
            format!("the habitat's processes stopped: {what}"),
            "processes".into(),
            "yes: `hale habitat up` starts them",
            "stop",
            String::new(),
            10,
        ));
    }

    // the volumes the record's items name, measured; the rest of the
    // habitat's projects here, theirs
    let mut claimed: Vec<String> = Vec::new();
    for i in items.iter_mut() {
        match s(i, "action") {
            "volume-rm" => {
                let names: Vec<String> = s(i, "args").lines().map(str::to_string).collect();
                let sizes: Vec<String> = names
                    .iter()
                    .map(|n| {
                        held.volumes
                            .get(n)
                            .map(|(_, size)| size.clone())
                            .unwrap_or_else(|| "none here".into())
                    })
                    .collect();
                let measure = format!("{} ({})", s(i, "measure"), sizes.join(", "));
                i["measure"] = json!(measure);
                claimed.extend(names);
            }
            // a project's item names its resources: its volumes are its
            "project-rm" => claimed.extend(
                s(i, "args")
                    .lines()
                    .filter_map(|l| l.strip_prefix("v|"))
                    .filter_map(|l| l.split_once('|').map(|(_, n)| n.to_string())),
            ),
            _ => {}
        }
    }
    let covered: Vec<String> = items
        .iter()
        .filter(|i| s(i, "action") == "project-rm")
        .filter_map(|i| s(i, "args").lines().next().map(str::to_string))
        .collect();
    let mut projects: Vec<&String> = held
        .containers
        .keys()
        .chain(held.networks.keys())
        .filter(|p| ours(p, &remote) && !covered.contains(p))
        .collect();
    projects.sort();
    projects.dedup();
    for p in projects {
        // its containers and networks by name: exactly what is removed
        let c = held.containers.get(p).cloned().unwrap_or_default();
        let n = held.networks.get(p).cloned().unwrap_or_default();
        items.push(item(
            "compose",
            "",
            format!("compose project {p}: its containers and networks removed"),
            format!("{} container(s), {} network(s)", c.len(), n.len()),
            "yes: `hale habitat up` makes them again",
            "containers-rm",
            std::iter::once(p.clone())
                .chain(c)
                .chain(n)
                .collect::<Vec<_>>()
                .join("\n"),
            40,
        ));
    }
    for (name, (project, size)) in held
        .volumes
        .iter()
        .filter(|(n, (p, _))| ours(p, &remote) && !claimed.contains(n))
    {
        items.push(item(
            "compose",
            "",
            format!("volume {name} of {project}, deleted"),
            format!("1 volume ({size})"),
            "no: its data is deleted",
            "volume-rm",
            name.clone(),
            50,
        ));
    }

    // the images the habitat pulled or built here (`images`): its own
    // toolchain's and its organisms' services', removed by their exact
    // reference once its containers are gone; one another habitat here
    // names is left to it
    let dir = PathBuf::from(local_habitat_dir());
    let others = super::images::others_of(&dir);
    let refs: Vec<String> = super::images::all_of(&dir).into_iter().filter(|r| !others.contains(r)).collect();
    if !refs.is_empty() {
        items.push(item(
            "compose",
            "",
            format!("the images the habitat pulled or built here, removed (one a container still uses is kept): {}", refs.join(", ")),
            format!("{} image(s)", refs.len()),
            "yes: `hale habitat up` pulls or builds them again",
            "images-rm",
            refs.join("\n"),
            55,
        ));
    }

    // this machine's files: the habitat's directory and its units
    let entries: Vec<PathBuf> = std::fs::read_dir(&dir)
        .map(|es| {
            es.flatten()
                .map(|e| e.path())
                .filter(|p| p.file_name().is_some_and(|n| n != NOTES))
                .collect()
        })
        .unwrap_or_default();
    if !entries.is_empty() {
        let (b, n) = entries
            .iter()
            .map(|p| du(p))
            .fold((0, 0), |a, x| (a.0 + x.0, a.1 + x.1));
        items.push(item(
            "habitat",
            "",
            format!("the habitat's directory {}: its genome repository, the allocations' files and secrets files, its saplings, logs and state", dir.display()),
            format!("{} in {n} entries", bytes(b)),
            "no: `hale habitat up` births a new habitat, with a new record",
            "dir-clear",
            dir.display().to_string(),
            70,
        ));
    }

    // the notes an earlier forget kept: an image it could not remove is
    // removed now
    items.extend(note_items(&notes()));
    Ok(Plan { items, started })
}

/// The plan's items for the notes an earlier forget kept: an image it could
/// not remove, removed now (`image-note`); any other note shown and cleared.
fn note_items(notes: &[Value]) -> Vec<Value> {
    let mut items = Vec::new();
    for n in notes {
        if !s(n, "image").is_empty() {
            items.push(item(
                "compose",
                "",
                format!("noted when the habitat was forgotten: {}; removed now, and the note cleared once it is", s(n, "what")),
                "1 image".into(),
                "yes: `hale habitat up` pulls or builds it again",
                "image-note",
                serde_json::to_string(n).unwrap_or_default(),
                55,
            ));
            if let Some(last) = items.last_mut() {
                last["subject"] = json!(s(n, "host"));
                last["host"] = json!(s(n, "host"));
            }
            continue;
        }
        items.push(item(
            "hosts",
            s(n, "host"),
            format!(
                "noted when the habitat was forgotten: {}; taken off over your SSH login, and the note cleared once it is",
                s(n, "what")
            ),
            "1 note".into(),
            "-",
            "note-clear",
            serde_json::to_string(n).unwrap_or_default(),
            85,
        ));
    }
    items
}

/// The plan, printed in its groups.
fn print_plan(items: &[Value], name: &str) {
    println!("the plan to forget the habitat `{name}` (nothing is touched until its name is typed back):");
    for (group, heading) in GROUPS {
        let of: Vec<&Value> = items.iter().filter(|i| s(i, "group") == group).collect();
        if of.is_empty() {
            continue;
        }
        println!();
        println!("{heading}");
        let mut subject = None;
        for i in of {
            let sub = s(i, "subject");
            if (group == "organism" || group == "remote") && subject != Some(sub) {
                println!("  {}{sub}", if group == "remote" { "on " } else { "" });
                subject = Some(sub);
            }
            let indent = if group == "organism" || group == "remote" {
                "    "
            } else {
                "  "
            };
            println!("{indent}- {}", line_of(i));
        }
    }
    let acts = items
        .iter()
        .filter(|i| !matches!(s(i, "action"), "note" | "covered"))
        .count();
    println!();
    println!(
        "{} item(s): {acts} to stop or remove, {} noted or removed with another",
        items.len(),
        items.len() - acts
    );
}

fn line_of(i: &Value) -> String {
    let rec = s(i, "recoverable");
    let measure = s(i, "measure");
    let tail = match (measure, rec) {
        ("" | "-", "" | "-") => String::new(),
        ("" | "-", r) => format!(" (recoverable: {r})"),
        (m, "" | "-") => format!(" ({m})"),
        (m, r) => format!(" ({m}; recoverable: {r})"),
    };
    format!("{}{tail}", s(i, "what"))
}

/// One item executed here: Ok once done, Err why not.
fn execute_local(i: &Value, name: &str) -> Result<(), String> {
    let args: Vec<&str> = s(i, "args").lines().collect();
    let gone = |a: &[&str]| match docker(a) {
        Docker::Failed(why) => Err(why),
        _ => Ok(()),
    };
    match s(i, "action") {
        "note" | "covered" => Ok(()),
        "stop" => stop_processes(&mut Vec::new()),
        "containers-rm" | "project-rm" => {
            // exactly the resources the plan audited, by name: containers,
            // then volumes, then networks; one already gone is no failure
            for kind in ["c|", "v|", "n|"] {
                for line in args.iter().skip(1).filter(|l| l.starts_with(kind)) {
                    let name = line.rsplit('|').next().unwrap_or("");
                    if name.is_empty() || name.starts_with('-') {
                        return Err(format!("`{name}` is no resource's name"));
                    }
                    let (remove, inspect): (Vec<&str>, Vec<&str>) = match kind {
                        "c|" => (vec!["rm", "-f", name], vec!["container", "inspect", name]),
                        "v|" => (
                            vec!["volume", "rm", "-f", name],
                            vec!["volume", "inspect", name],
                        ),
                        _ => (
                            vec!["network", "rm", name],
                            vec!["network", "inspect", name],
                        ),
                    };
                    // a network: what is still joined to it (the habitat's
                    // servers, on an organism's roles network) taken off it
                    // first
                    if kind == "n|" {
                        release_network(name);
                    }
                    if let Err(why) = gone(&remove) {
                        if matches!(docker(&inspect), Docker::Answered(_)) {
                            return Err(why);
                        }
                    }
                }
            }
            Ok(())
        }
        "volume-rm" => {
            for v in args {
                gone(&["volume", "rm", "-f", v])?;
            }
            Ok(())
        }
        "images-rm" => {
            // by exact reference, never forced: one a container of anyone's
            // still uses is kept, said, and noted beside the habitat's
            // directory (its ledger goes with the directory), so the next
            // forget removes it once nothing uses it
            for r in &args {
                if !super::images::is_reference(r) {
                    return Err(format!("`{r}` is no image's reference"));
                }
            }
            for r in args {
                if let super::images::Removed::Kept(why) = super::remove_image(r) {
                    println!("{:<10}the image {r} ({why}): noted, and removed by the next forget once nothing uses it", "kept");
                    keep_image_note(name, "", None, r)?;
                }
            }
            Ok(())
        }
        "image-note" => {
            // an image an earlier forget kept: removed now, and its note
            // cleared, or kept again, the note with it
            let n: Value = serde_json::from_str(s(i, "args")).unwrap_or_default();
            let r = s(&n, "image");
            if !super::images::is_reference(r) {
                return Err(format!("`{r}` is no image's reference"));
            }
            let host = s(&n, "host");
            if !host.is_empty() {
                // on a host, over the person's own login: the habitat's
                // record and key went with the forget that noted it
                let port = n["port"].as_u64().and_then(|p| u16::try_from(p).ok()).filter(|p| *p > 0);
                return match super::remote::remove_image_over(host, s(&n, "address"), s(&n, "user"), port, r) {
                    Ok(()) => clear_note(s(i, "args")),
                    Err(why) => {
                        println!("{:<10}the image {r} on {host} ({why}): still noted; remove it there once nothing uses it (`docker image rm {r}`)", "kept");
                        Ok(())
                    }
                };
            }
            match super::remove_image(r) {
                super::images::Removed::Gone => clear_note(s(i, "args")),
                super::images::Removed::Kept(why) => {
                    println!("{:<10}the image {r} ({why}): still noted", "kept");
                    Ok(())
                }
            }
        }
        "vault-rm" => {
            let dir = super::super::vault_local_dir()
                .ok_or("the vault is at HALE_VAULT_ADDR, provisioned out of band")?;
            for slot in &args {
                if slot.is_empty() || slot.contains('/') || slot.starts_with('.') {
                    return Err(format!("`{slot}` is no vault slot's name"));
                }
                match std::fs::remove_file(dir.join(slot)) {
                    Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                        return Err(format!("remove the vault slot {slot}: {e}"))
                    }
                    _ => {}
                }
            }
            // and out of the ledger of the slots the toolchain drew
            // (`dna::vault_minted`)
            let ledger = dir.join(".minted");
            if let Ok(had) = std::fs::read_to_string(&ledger) {
                let kept: String = had.lines().filter(|l| !args.contains(l)).map(|l| format!("{l}\n")).collect();
                if kept.is_empty() {
                    let _ = std::fs::remove_file(&ledger);
                } else if kept != had {
                    let _ = replace_whole(&ledger, &kept);
                }
            }
            Ok(())
        }
        "dir-rm" => {
            let path = PathBuf::from(args.first().copied().unwrap_or(""));
            if !path.starts_with(local_habitat_dir()) || path == PathBuf::from(local_habitat_dir())
            {
                return Err(format!("{} is not the habitat's to remove", path.display()));
            }
            remove_all(&path)
        }
        "dir-clear" => {
            let dir = PathBuf::from(local_habitat_dir());
            for e in std::fs::read_dir(&dir)
                .map_err(|e| format!("read {}: {e}", dir.display()))?
                .flatten()
            {
                if e.file_name() != NOTES {
                    remove_all(&e.path())?;
                }
            }
            Ok(())
        }
        "note-keep" | "unreachable" => append_note(&json!({ "name": name, "host": s(i, "host"), "line": s(i, "args"), "what": s(i, "what") })),
        "note-clear" => clear_note(s(i, "args")),
        other => Err(format!("`{other}` is no action of this machine's")),
    }
}

/// The note `note` (as a plan's item names it) cleared from the notes, the
/// file and the habitat's emptied directory with the last.
fn clear_note(note: &str) -> Result<(), String> {
    let keep: Vec<String> = notes().iter().map(|n| n.to_string()).filter(|n| n != note).collect();
    let path = notes_path();
    if keep.is_empty() {
        let _ = std::fs::remove_file(&path);
        let _ = std::fs::remove_dir(local_habitat_dir());
        Ok(())
    } else {
        std::fs::write(&path, keep.join("\n") + "\n").map_err(|e| format!("write {}: {e}", path.display()))
    }
}

/// The image `image`, which a forget could not remove (a container uses
/// it), noted beside the habitat's directory once: on this machine (`host`
/// ""), or on the `ssh` host `host` (reached at `port`, over the person's
/// own login once the habitat's record and key are gone, by its name, else
/// at the address and as the user its record held, `reach`). The next
/// forget's plan removes it (`image-note`).
fn keep_image_note(name: &str, host: &str, reach: Option<&HostReach>, image: &str) -> Result<(), String> {
    if notes().iter().any(|n| s(n, "image") == image && s(n, "host") == host) {
        return Ok(());
    }
    let path = notes_path();
    std::fs::create_dir_all(PathBuf::from(local_habitat_dir())).map_err(|e| format!("create {}: {e}", local_habitat_dir()))?;
    let what = if host.is_empty() { format!("the image {image}, which a container still used") } else { format!("the image {image} on {host}, which a container there still used") };
    let (user, address, port) = reach.map(|r| (r.user.as_str(), r.address.as_str(), r.port.unwrap_or(0))).unwrap_or(("", "", 0));
    let note = json!({ "name": name, "host": host, "address": address, "user": user, "port": port, "image": image, "what": what });
    let mut f = std::fs::OpenOptions::new().create(true).append(true).open(&path).map_err(|e| format!("write {}: {e}", path.display()))?;
    writeln!(f, "{note}").map_err(|e| format!("write {}: {e}", path.display()))
}

/// The images of a host's `kept-image|<project>|<image>` lines, each a
/// reference.
fn kept_images(kept: &str) -> Vec<String> {
    kept.lines()
        .filter_map(|l| l.strip_prefix("kept-image|"))
        .filter_map(|l| l.rsplit('|').next())
        .filter(|r| super::images::is_reference(r))
        .map(str::to_string)
        .collect()
}

/// How the `ssh` host `host` was reached, as its plan's `covered` item
/// records it (`user@address:port state key`).
#[derive(Debug, PartialEq, Eq)]
struct HostReach {
    user: String,
    address: String,
    port: Option<u16>,
}

fn host_reach(items: &[Value], host: &str) -> Option<HostReach> {
    let said = items
        .iter()
        .find(|i| s(i, "group") == "hosts" && s(i, "action") == "covered" && s(i, "subject") == host)
        .map(|i| s(i, "args"))?;
    let (user, at) = said.split_whitespace().next()?.split_once('@')?;
    let (address, port) = match at.rsplit_once(':') {
        Some((a, p)) => (a, p.parse::<u16>().ok().filter(|p| *p > 0)),
        None => (at, None),
    };
    Some(HostReach { user: user.to_string(), address: address.to_string(), port })
}

/// `note` appended to the habitat's notes (`NOTES`).
fn append_note(note: &Value) -> Result<(), String> {
    let path = notes_path();
    std::fs::create_dir_all(PathBuf::from(local_habitat_dir()))
        .map_err(|e| format!("create {}: {e}", local_habitat_dir()))?;
    let mut f = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
        .map_err(|e| format!("write {}: {e}", path.display()))?;
    writeln!(f, "{note}").map_err(|e| format!("write {}: {e}", path.display()))
}

/// The login of the `ssh` host `name` its plan's `covered` item names
/// (`user@address:port state key`, `dna::teardown_host_said`): its user and
/// its port.
fn host_login(items: &[Value], name: &str) -> Option<(String, Option<u16>)> {
    let said = items
        .iter()
        .find(|i| s(i, "group") == "hosts" && s(i, "action") == "covered" && s(i, "subject") == name)
        .map(|i| s(i, "args"))?;
    let (user, at) = said.split_whitespace().next()?.split_once('@')?;
    let port = at.rsplit_once(':').and_then(|(_, p)| p.parse::<u16>().ok()).filter(|p| *p > 0);
    (!user.is_empty()).then(|| (user.to_string(), port))
}

/// The login a note names: the one it keeps (`user`, `port`), else the
/// account its wording names (`... in <user>@<host>:~/.ssh/authorized_keys`,
/// a note an earlier release kept).
fn note_login(n: &Value) -> Option<(String, Option<u16>)> {
    if !s(n, "user").is_empty() {
        let port = n["port"].as_u64().and_then(|p| u16::try_from(p).ok()).filter(|p| *p > 0);
        return Some((s(n, "user").to_string(), port));
    }
    let what = s(n, "what");
    let at = what.find(&format!("@{}:~/.ssh/authorized_keys", s(n, "host")))?;
    let user = &what[what[..at].rfind(' ')? + 1..at];
    (!user.is_empty()).then(|| user.to_string()).map(|u| (u, None))
}

/// The habitat's login on a host taken off over the person's own SSH login
/// (`remote::take_off_login`): `line` is the habitat's key line there, its
/// comment naming the habitat's own account (`own` when the line names
/// none). What was done, or (Err) what is left and what to run there.
fn take_off(host: &str, login: Option<&(String, Option<u16>)>, line: &str, own: &str) -> Result<String, String> {
    let Some((user, port)) = login else {
        return Err(format!("the habitat's login on {host} is not known: remove its account or key line there by hand"));
    };
    let comment = line.rsplit(' ').next().filter(|c| c.starts_with("habitat-")).unwrap_or("");
    let own = Some(super::remote::own_user_of(comment)).filter(|o| !o.is_empty()).unwrap_or_else(|| own.to_string());
    super::remote::take_off_login(host, *port, user, &own, comment)
}

/// A host's note item (`note-keep`, a forget's own; `note-clear`, an earlier
/// one's) executed: the habitat's account there, or its key's line, taken
/// off over the person's login first, and the note kept only while that is
/// undone. Through a pointer the person's machine does it, after the forget
/// here, so the note is kept for it. Whether the item failed.
fn execute_note(i: &Value, items: &[Value], name: &str, own: &str, through: bool) -> bool {
    let (host, keep) = (s(i, "host"), s(i, "action") == "note-keep");
    if through {
        return report(i, execute_local(i, name));
    }
    let note: Value = if keep {
        let login = host_login(items, s(i, "subject"));
        let mut n = json!({ "name": name, "host": host, "line": s(i, "args"), "what": s(i, "what") });
        if let Some((user, port)) = &login {
            n["user"] = json!(user);
            n["port"] = json!(port.unwrap_or(0));
        }
        n
    } else {
        serde_json::from_str(s(i, "args")).unwrap_or_default()
    };
    match take_off(s(&note, "host"), note_login(&note).as_ref(), s(&note, "line"), own) {
        Ok(said) => {
            println!("{:<10}{said}", "done");
            if keep {
                false
            } else {
                report(i, execute_local(i, name))
            }
        }
        Err(said) => {
            println!("{:<10}{said}", "left");
            if keep {
                report(i, append_note(&note))
            } else {
                println!("{:<10}{}", "kept", s(i, "what"));
                false
            }
        }
    }
}

/// An item's outcome printed; whether it failed.
fn report(i: &Value, done: Result<(), String>) -> bool {
    match done {
        Ok(()) => {
            println!("{:<10}{}", "done", s(i, "what"));
            false
        }
        Err(why) => {
            println!("{:<10}{}: {}", "FAILED", s(i, "what"), redact(&why));
            true
        }
    }
}

/// `path` replaced by `text` whole: written beside it and renamed over it,
/// so a write that fails leaves the file as it was, never cut short.
pub(super) fn replace_whole(path: &Path, text: &str) -> Result<(), String> {
    let staged = path.with_extension("next");
    if let Err(e) = std::fs::write(&staged, text) {
        let _ = std::fs::remove_file(&staged);
        return Err(format!("write {}: {e}", staged.display()));
    }
    std::fs::rename(&staged, path).map_err(|e| {
        let _ = std::fs::remove_file(&staged);
        format!("rename {} over {}: {e}", staged.display(), path.display())
    })
}

/// `path` removed, a directory with everything in it; gone already is done.
fn remove_all(path: &Path) -> Result<(), String> {
    let r = if std::fs::symlink_metadata(path).is_ok_and(|m| m.is_dir()) {
        std::fs::remove_dir_all(path)
    } else {
        std::fs::remove_file(path)
    };
    match r {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
            Err(format!("remove {}: {e}", path.display()))
        }
        _ => Ok(()),
    }
}

/// The items that run on the hosts, executed by the habitat's record side
/// in one go: each one's outcome, in order.
/// Each item's state, why it failed, and what it kept on its host
/// (`kept-image|<project>|<image>` lines).
fn execute_remote(batch: &[&Value]) -> Vec<(String, Option<String>, String)> {
    let file = PathBuf::from(local_habitat_dir()).join(".forget-plan.json");
    let plan = Value::Array(batch.iter().map(|v| (*v).clone()).collect());
    let ran = std::fs::write(&file, plan.to_string())
        .map_err(|e| format!("write {}: {e}", file.display()))
        .and_then(|()| {
            host_run(
                "habitat-teardown-run",
                &genome_dir(),
                &[file.display().to_string()],
            )
        });
    let _ = std::fs::remove_file(&file);
    let report: Vec<Value> = match ran.and_then(|t| {
        serde_json::from_str(t.trim()).map_err(|e| format!("the report did not parse: {e}"))
    }) {
        Ok(r) => r,
        Err(why) => {
            return batch
                .iter()
                .enumerate()
                .map(|(n, _)| ("failed".to_string(), (n == 0).then(|| why.clone()), String::new()))
                .collect()
        }
    };
    report
        .iter()
        .map(|r| {
            (
                s(r, "state").to_string(),
                Some(s(r, "why").to_string()).filter(|w| !w.is_empty()),
                s(r, "kept").to_string(),
            )
        })
        .collect()
}

/// The plan executed item by item, in its steps' order, stopping at the
/// first that fails. Whether all of it was done.
/// `own` is the habitat's own account on its hosts (`remote::habitat_user`,
/// "" when its record has no identity), and `through` whether the forget
/// runs through a pointer (`up --host`), whose machine acts on the hosts.
fn execute(items: &[Value], name: &str, own: &str, through: bool) -> bool {
    let mut order: Vec<&Value> = items.iter().collect();
    order.sort_by_key(|i| i["step"].as_i64().unwrap_or(0));
    let mut failed = false;
    let mut k = 0;
    while k < order.len() {
        if failed {
            println!("{:<10}{}", "not done", s(order[k], "what"));
            k += 1;
            continue;
        }
        if matches!(s(order[k], "action"), "placement-uninstall" | "placement-leftovers") {
            match execute_placement(order[k]) {
                Ok(None) => println!("{:<10}{}", "done", s(order[k], "what")),
                Ok(Some(why)) => println!("{:<10}{}: {why}", "done", s(order[k], "what")),
                Err(why) => println!("{:<10}{}: {}", "left", s(order[k], "what"), redact(&why)),
            }
            k += 1;
            continue;
        }
        if REMOTE_ACTIONS.contains(&s(order[k], "action")) {
            let mut end = k;
            while end < order.len() && REMOTE_ACTIONS.contains(&s(order[end], "action")) {
                end += 1;
            }
            let outcomes = execute_remote(&order[k..end]);
            for (n, i) in order[k..end].iter().enumerate() {
                match outcomes.get(n) {
                    Some((state, _, kept)) if state == "done" => {
                        println!("{:<10}{}", "done", s(i, "what"));
                        // an image a container there still uses: kept, and
                        // noted here, where the next forget looks
                        for image in kept_images(kept) {
                            println!("{:<10}the image {image} on {} (a container there still uses it): noted, and removed by the next forget once nothing uses it", "kept", s(i, "host"));
                            if let Err(why) = keep_image_note(name, s(i, "host"), host_reach(items, s(i, "host")).as_ref(), &image) {
                                println!("{:<10}the note of it: {why}", "FAILED");
                                failed = true;
                            }
                        }
                    }
                    Some((state, Some(why), _)) if state == "failed" => {
                        println!("{:<10}{}: {}", "FAILED", s(i, "what"), redact(why));
                        failed = true;
                    }
                    _ => {
                        println!("{:<10}{}", "not done", s(i, "what"));
                        failed = true;
                    }
                }
            }
            k = end;
            continue;
        }
        if s(order[k], "group") == "hosts" && matches!(s(order[k], "action"), "note-keep" | "note-clear") {
            failed = execute_note(order[k], items, name, own, through);
            k += 1;
            continue;
        }
        failed = report(order[k], execute_local(order[k], name));
        k += 1;
    }
    !failed
}

/// `text` with every word that looks like a secret (24 or more of letters,
/// digits and `+/=`, a digit among them, no `-` or `_` joining it)
/// replaced by `[redacted]`, as
/// `dna::teardown_redact` does a host's.
fn redact(text: &str) -> String {
    let part = |c: char| c.is_ascii_alphanumeric() || "+/=_-".contains(c);
    let mut out = String::new();
    let mut word = String::new();
    for c in text.chars().chain(std::iter::once('\0')) {
        if part(c) {
            word.push(c);
            continue;
        }
        if word.len() >= 24
            && word.chars().any(|d| d.is_ascii_digit())
            && !word.contains(['-', '_'])
        {
            out.push_str("[redacted]");
        } else {
            out.push_str(&word);
        }
        word.clear();
        if c != '\0' {
            out.push(c);
        }
    }
    out
}

/// What a confirmation binds a plan by: each item's group, subject,
/// action, host, arguments and recoverability, in order (its sizes, counts
/// and wording left out: a volume grows while the person reads), as the
/// rows' `dna::teardown_digest` binds theirs.
fn bound(items: &[Value]) -> Vec<[String; 6]> {
    items
        .iter()
        .map(|i| {
            ["group", "subject", "action", "host", "args", "recoverable"]
                .map(|k| s(i, k).to_string())
        })
        .collect()
}

/// The memories started only to read the records, stopped or removed again.
fn settle(started: &[Started]) {
    for s in started {
        match s {
            Started::Stopped(id) => {
                let _ = docker(&["stop", id]);
            }
            Started::CreatedContainer(id) => {
                let _ = docker(&["rm", "-f", id]);
            }
            Started::CreatedNetwork(net) => {
                let _ = docker(&["network", "rm", net]);
            }
        }
    }
}

pub(super) fn forget(plan_only: bool) -> ExitCode {
    if !plan_only && !std::io::stdin().is_terminal() {
        eprintln!("hale habitat down --forget: stdin is not a terminal; forgetting the habitat removes its record, its organisms and their data, and is confirmed only by typing the habitat's name at a terminal (`--plan` prints the plan)");
        return ExitCode::from(2);
    }
    let name = habitat_name();
    let plan = match audit() {
        Ok(p) => p,
        Err(why) => {
            eprintln!("hale habitat down --forget: {why}");
            return ExitCode::from(1);
        }
    };
    if plan.items.is_empty() {
        settle(&plan.started);
        println!("nothing to forget: the habitat `{name}` holds nothing on this machine");
        return ExitCode::SUCCESS;
    }
    print_plan(&plan.items, &name);
    if !super::readings::node_exporter_off() {
        println!("  - and the habitat's node, container and GPU exporters off this machine, where it installed them (an exporter it found is left)");
    }
    if !plan.started.is_empty() {
        println!("(the habitat's memories were stopped, and were started to read the records)");
    }
    if plan_only {
        settle(&plan.started);
        return ExitCode::SUCCESS;
    }
    print!("\ntype the habitat's name ({name}) to remove all of the above: ");
    let _ = std::io::stdout().flush();
    let mut typed = String::new();
    let _ = std::io::stdin().lock().read_line(&mut typed);
    if typed.trim() != name {
        settle(&plan.started);
        eprintln!(
            "hale habitat down --forget: `{}` is not the habitat's name; nothing was removed",
            typed.trim()
        );
        return ExitCode::from(1);
    }
    // the plan executed is the plan the person saw: audited again, and
    // refused when what it would remove changed while they read it
    match audit() {
        Ok(now) if bound(&now.items) == bound(&plan.items) => {}
        Ok(now) => {
            settle(&now.started);
            settle(&plan.started);
            eprintln!("hale habitat down --forget: what forgetting the habitat would remove changed since its plan was printed (plan_changed); nothing was removed: run it again to plan from what is there now");
            return ExitCode::from(1);
        }
        Err(why) => {
            settle(&plan.started);
            eprintln!("hale habitat down --forget: {why}; nothing was removed");
            return ExitCode::from(1);
        }
    }
    println!();
    // the habitat's own account on its hosts, named before its genome goes
    let own = manifest_pin(&genome_dir().join("hale.toml"))
        .ok()
        .flatten()
        .filter(|id| id.len() >= 12)
        .map(|id| super::remote::habitat_user(&id))
        .unwrap_or_default();
    let through = std::env::var(super::remote::EXPECT_ENV).is_ok_and(|v| !v.trim().is_empty());
    if execute(&plan.items, &name, &own, through) {
        for l in super::readings::remove_here() {
            println!("{l}");
        }
        tidy_dir();
        println!("the habitat `{name}` is forgotten");
        ExitCode::SUCCESS
    } else {
        eprintln!("hale habitat down --forget: the forget stopped at an item that failed; the items after it were left, and `hale habitat down --forget` plans again from what remains");
        ExitCode::from(1)
    }
}

#[cfg(test)]
mod tests {
    use super::{host_login, host_reach, kept_images, note_items, note_login, notes_left, redact, s, take_off, unrecorded_note, HostReach};
    use serde_json::json;

    /// An image a forget could not remove (a container still used it) is a
    /// note that outlives the habitat's directory, and the next forget's
    /// plan removes it, clearing the note once it is gone; any other note
    /// is shown and cleared as before.
    #[test]
    fn an_image_a_forget_kept_is_removed_by_the_next() {
        let image = serde_json::json!({ "name": "lab", "host": "", "image": "hale-habitat:aaaaaaaaaaaa", "what": "the image hale-habitat:aaaaaaaaaaaa, which a container still used" });
        let key = serde_json::json!({ "name": "lab", "host": "box-1", "line": "ssh-ed25519 AAAA habitat-0123456789ab", "what": "the line" });
        let items = note_items(&[image.clone(), key.clone()]);
        assert_eq!(items.len(), 2);
        assert_eq!((s(&items[0], "group"), s(&items[0], "action")), ("compose", "image-note"));
        assert_eq!(serde_json::from_str::<serde_json::Value>(s(&items[0], "args")).unwrap(), image, "the note itself, which the item clears once the image is gone");
        assert!(s(&items[0], "what").contains("hale-habitat:aaaaaaaaaaaa") && s(&items[0], "what").contains("removed now"));
        assert!(items[0]["step"].as_i64().unwrap() < 70, "before the habitat's directory goes");
        assert_eq!((s(&items[1], "group"), s(&items[1], "action")), ("hosts", "note-clear"));
        // one kept on a host is retried there, by its host and port
        let there = serde_json::json!({ "name": "lab", "host": "box-1", "port": 2222, "image": "ghcr.io/x/app:b", "what": "the image ghcr.io/x/app:b on box-1" });
        let items = note_items(&[there]);
        assert_eq!((s(&items[0], "action"), s(&items[0], "host"), s(&items[0], "subject")), ("image-note", "box-1", "box-1"));
    }

    /// What a host kept is read from its run's report (its `kept-image`
    /// lines, a reference each, nothing else), and its port from the plan's
    /// host item, so the note can reach it once the record is gone.
    #[test]
    fn what_a_host_kept_is_noted_with_how_to_reach_it() {
        assert_eq!(kept_images("kept-image|p|ghcr.io/x/app:b\nkept-image|q|a;b\nnoise\n"), vec!["ghcr.io/x/app:b".to_string()]);
        assert!(kept_images("").is_empty());
        let items = vec![
            serde_json::json!({ "group": "hosts", "subject": "box-1", "action": "covered", "host": "box-1", "args": "ops@10.0.0.5:2222 ready ssh-ed25519 AAAA" }),
            serde_json::json!({ "group": "hosts", "subject": "box-2", "action": "covered", "host": "box-2", "args": "ops@box-2.lan:22 ready ssh-ed25519 AAAA" }),
        ];
        assert_eq!(host_reach(&items, "box-1"), Some(HostReach { user: "ops".into(), address: "10.0.0.5".into(), port: Some(2222) }));
        assert_eq!(host_reach(&items, "box-2"), Some(HostReach { user: "ops".into(), address: "box-2.lan".into(), port: Some(22) }));
        assert_eq!(host_reach(&items, "box-3"), None);
    }


    /// A forget takes each `ssh` host's login off by the account its plan
    /// names: the user and port its host item records, or, for a note an
    /// earlier forget kept, the ones the note keeps or its wording names.
    /// A login it cannot name is left, and so is another habitat's account.
    #[test]
    fn a_forget_finds_the_login_it_takes_off_each_host() {
        let items = vec![
            json!({ "group": "hosts", "subject": "box-1", "action": "covered", "host": "box-1", "args": "hale-0123456789ab@10.0.0.5:2222 ready ssh-ed25519 AAAA" }),
            json!({ "group": "hosts", "subject": "box-2", "action": "covered", "host": "box-2", "args": "ops@box-2.lan:22 ready ssh-ed25519 AAAA" }),
            json!({ "group": "hosts", "subject": "box-1", "action": "note-keep", "host": "box-1", "args": "ssh-ed25519 AAAA habitat-0123456789ab" }),
        ];
        assert_eq!(host_login(&items, "box-1"), Some(("hale-0123456789ab".into(), Some(2222))));
        assert_eq!(host_login(&items, "box-2"), Some(("ops".into(), Some(22))));
        assert_eq!(host_login(&items, "box-3"), None);
        let kept = json!({ "host": "box-2", "user": "ops", "port": 0, "what": "anything" });
        assert_eq!(note_login(&kept), Some(("ops".into(), None)));
        let older = json!({ "host": "rack-c.lan", "what": "the line `ssh-ed25519 AAAA habitat-0123456789ab` in ops@rack-c.lan:~/.ssh/authorized_keys: the habitat cannot remove it" });
        assert_eq!(note_login(&older), Some(("ops".into(), None)));
        assert_eq!(note_login(&json!({ "host": "x", "what": "nothing named" })), None);
        let unknown = take_off("box-9", None, "ssh-ed25519 AAAA habitat-0123456789ab", "hale-0123456789ab").unwrap_err();
        assert!(unknown.contains("is not known"), "{unknown}");
        // the account the key's comment names is the only one ever removed
        let other = take_off("box-1", Some(&("hale-fedcba987654".into(), None)), "ssh-ed25519 AAAA habitat-0123456789ab", "").unwrap_err();
        assert!(other.contains("another habitat's account (this habitat's is hale-0123456789ab)"), "{other}");
        let fallback = take_off("box-1", Some(&("hale-fedcba987654".into(), None)), "", "hale-0123456789ab").unwrap_err();
        assert!(fallback.contains("another habitat's account (this habitat's is hale-0123456789ab)"), "{fallback}");
    }

    #[test]
    fn a_plan_made_without_the_record_says_so_and_does_nothing_itself() {
        let n = unrecorded_note("b7db12d6d180", "habitat-forget-plan: HALE_DNA_MEMORY_DSN_HEAD is not set: the record is memory's, and there is none\nsecond line");
        assert_eq!((s(&n, "group"), s(&n, "action")), ("habitat", "note"));
        let what = s(&n, "what");
        assert!(what.starts_with("the habitat's record b7db12d6d180… cannot be read (habitat-forget-plan: HALE_DNA_MEMORY_DSN_HEAD is not set"), "{what}");
        assert!(what.contains("made from what this machine holds") && !what.contains("second line"), "{what}");
    }

    #[test]
    fn a_note_acted_on_is_done_and_the_rest_are_kept() {
        let text = "{\"name\":\"home\",\"host\":\"gpu-1\",\"line\":\"ssh-ed25519 AAAA habitat-x\",\"what\":\"a\"}\n{\"name\":\"home\",\"host\":\"mac-1\",\"line\":\"l\",\"what\":\"b\"}\n";
        // every host acted on: nothing is left, and the file goes
        assert_eq!(notes_left(text, &["gpu-1".to_string(), "mac-1".to_string()]), "");
        // one left undone: its note alone is kept, whole
        let left = notes_left(text, &["gpu-1".to_string()]);
        assert_eq!(left.lines().count(), 1);
        assert!(left.contains("\"host\":\"mac-1\"") && left.ends_with('\n'), "{left}");
        // none acted on: all of them; no file: nothing
        assert_eq!(notes_left(text, &[]), text);
        assert_eq!(notes_left("", &["gpu-1".to_string()]), "");
        // a line that is not a note is never dropped
        assert_eq!(notes_left("not json\n", &["gpu-1".to_string()]), "not json\n");
        // an image a container on a host acted on still uses is no login:
        // its note stays for the forget that removes it
        let image = "{\"name\":\"home\",\"host\":\"gpu-1\",\"port\":0,\"image\":\"ghcr.io/x/app:r1\",\"what\":\"c\"}\n";
        assert_eq!(notes_left(&format!("{text}{image}"), &["gpu-1".to_string(), "mac-1".to_string()]), image);
    }

    #[test]
    fn a_failure_reason_keeps_names_and_hides_secrets() {
        let said = "network hale-habitat-local-9d76b848-e73f4da39bb8_default: token 0123456789abcdef0123456789abcdef01234567 refused (exit 1)";
        assert_eq!(redact(said), "network hale-habitat-local-9d76b848-e73f4da39bb8_default: token [redacted] refused (exit 1)");
    }
}
