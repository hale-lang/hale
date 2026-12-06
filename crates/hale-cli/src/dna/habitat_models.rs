//! The habitat's models: the one organism it grafted that provides
//! `models` (`[dna.provides.models]`, `dna::provides`) is every organism's
//! model backend, with no person minting a key.
//!
//! For each tenant (every organism the habitat grafted, the provider
//! itself among them, and the habitat's own genome) once the provider's
//! services are applied:
//!
//! - a member of the provider's `key` family is drawn in its vault,
//!   labelled by the tenant's name (the genome's `habitat`, a name no
//!   graft takes), and the provider's reader vault is
//!   restaged in place where its services run (`reader-vault-restage`), so
//!   its running api reads the new member;
//! - the member's value is copied into the tenant's slot
//!   `model-HABITAT_<KEY>` (its key upper-cased: the habitat's organisms
//!   share one vault, so the slot is named for the tenant);
//! - the provider is asked what it serves (`GET <its link><models_path>`,
//!   the tenant's key as a bearer token), from this machine, where the
//!   tenant's DNA runs;
//! - the tenant's model map is seeded in the name `hale habitat`
//!   (`provides::seed_rows`): never over a row in any other name.
//!
//! The graft does it for the organism it grafts (for every organism when
//! it grafts the provider); `hale habitat models <organism>|--all [--plan]`
//! does it again, for an organism grafted before the provider or a model
//! placed since.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};

use super::{genome_dir, host_run, local_habitat_dir, rows_of};
use crate::dna::provides;
use crate::dna::secrets;

/// An organism the habitat grafted, live, or the habitat's own genome.
#[derive(Debug, Clone)]
pub(super) struct Organism {
    /// its allocations' key: the record's first 12 characters
    pub(super) key: String,
    pub(super) name: String,
    /// its record's identity
    record: String,
    pub(super) root: PathBuf,
    /// the habitat's own genome, a tenant like any grafted organism
    genome: bool,
}

/// The label of the habitat's own genome's key at its models, and so a
/// name no grafted organism takes: a provider names what it keeps for a
/// tenant by its label (voice: the project `<habitat>-<label>`), so two
/// tenants never share one.
pub(super) const HABITAT_LABEL: &str = "habitat";

/// The label a tenant's key at the habitat's models is drawn under: the
/// genome's `habitat`, a grafted organism's its name (`provides::tenant_label`).
fn label_for(name: &str, genome: bool) -> Result<String, String> {
    if genome {
        Ok(HABITAT_LABEL.to_string())
    } else {
        provides::tenant_label(name)
    }
}

/// A graft of an organism called `name`, refused when the name is the one
/// the habitat's own genome's key is labelled by.
pub(super) fn refuse_reserved_name(name: &str) -> Result<(), String> {
    if name == HABITAT_LABEL {
        return Err(format!("an organism is never called `{HABITAT_LABEL}`: the habitat's own key at its models is labelled so, and a provider names what it keeps for each tenant by its label; graft it from a directory of another name"));
    }
    Ok(())
}

/// The habitat's own genome as a tenant of its models: its record's key,
/// labelled `habitat`; none before the habitat is born.
fn genome_tenant() -> Option<Organism> {
    let root = genome_dir();
    let record = super::manifest_pin(&root.join("hale.toml")).ok().flatten().filter(|r| r.len() >= 12)?;
    Some(Organism { key: record[..12].to_string(), name: HABITAT_LABEL.to_string(), record, root, genome: true })
}

/// Every tenant of the habitat's models: the organisms it grafted, in the
/// order it grafted them, then its own genome.
fn tenants() -> Vec<Organism> {
    let mut out = grafted();
    out.extend(genome_tenant());
    out
}

/// The habitat's models provider: the organism, and what it declares.
struct Provider {
    org: Organism,
    decl: provides::Models,
}

/// The organisms the habitat holds grafted, in the order it grafted them:
/// each entity's latest `habitat.grafted` row, one removed left out, its
/// directory from its allocation's cache.
pub(super) fn grafted() -> Vec<Organism> {
    let mut order: Vec<String> = Vec::new();
    let mut latest: BTreeMap<String, serde_json::Value> = BTreeMap::new();
    for r in rows_of(&genome_dir()).iter().filter(|r| r["kind"] == "habitat.grafted") {
        let Some(e) = r["entity"].as_str() else { continue };
        let body = r["body"].as_str().and_then(|b| serde_json::from_str::<serde_json::Value>(b).ok()).unwrap_or_default();
        if !latest.contains_key(e) {
            order.push(e.to_string());
        }
        latest.insert(e.to_string(), body);
    }
    order
        .into_iter()
        .filter_map(|key| {
            let body = latest.remove(&key)?;
            if body["state"].as_str() == Some("removed") {
                return None;
            }
            let cache = PathBuf::from(local_habitat_dir()).join("allocations").join(&key).join("allocation.json");
            let root = std::fs::read_to_string(&cache).ok().and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok()).and_then(|v| v["root"].as_str().map(PathBuf::from))?;
            Some(Organism { name: body["name"].as_str().unwrap_or("").to_string(), record: body["child"].as_str().unwrap_or("").to_string(), key, root, genome: false })
        })
        .collect()
}

/// What the organism at `root` provides, read from its manifest (a refused
/// declaration provides nothing).
fn provides_of(root: &Path) -> Option<provides::Models> {
    let text = std::fs::read_to_string(root.join("hale.toml")).ok()?;
    provides::declared(&text).ok().flatten()
}

/// The habitat's models provider among `orgs`: the first that provides
/// `models`.
fn provider_among(orgs: &[Organism]) -> Option<Provider> {
    orgs.iter().find_map(|o| provides_of(&o.root).map(|decl| Provider { org: o.clone(), decl }))
}

/// A graft of the organism whose manifest is `manifest` (pinning `pinned`
/// when its graft goes on), refused when it provides models and the
/// habitat holds another provider already, naming it: a habitat holds one.
/// A `[dna.provides]` its toolchain refuses refuses the graft, saying why.
pub(super) fn refuse_second_provider(manifest: &str, pinned: Option<&str>) -> Result<(), String> {
    let Some(_) = provides::declared(manifest).map_err(|why| format!("hale.toml: {why}"))? else { return Ok(()) };
    if let Some(p) = provider_among(&grafted()) {
        if Some(p.org.record.as_str()) != pinned {
            return Err(format!(
                "the habitat holds one models provider, and `{}` ({}…) provides its models already: `hale habitat organism remove {}` before grafting another",
                p.org.name, p.org.key, p.org.name
            ));
        }
    }
    Ok(())
}

/// The vault's entry `entry` holds a value.
fn held(dir: &Path, entry: &str) -> Option<String> {
    std::fs::read_to_string(dir.join(entry)).ok().filter(|v| !v.is_empty())
}

/// `value` into the vault's entry `entry`, mode 600 (the directory 700
/// when it is made).
fn vault_put(dir: &Path, entry: &str, value: &str) -> Result<(), String> {
    use std::io::Write;
    use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
    if !dir.is_dir() {
        std::fs::DirBuilder::new().recursive(true).mode(0o700).create(dir).map_err(|e| format!("create {}: {e}", dir.display()))?;
    }
    let path = dir.join(entry);
    let mut f = std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(&path).map_err(|e| format!("write {}: {e}", path.display()))?;
    f.write_all(value.as_bytes()).map_err(|e| format!("write {}: {e}", path.display()))?;
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).map_err(|e| format!("chmod {}: {e}", path.display()))
}

/// `entry` recorded as drawn by the toolchain in the vault's ledger
/// (`.minted` in its directory, `dna::vault_minted_add`): what a forget
/// tells a drawn secret from one a person set by.
fn minted(dir: &Path, entry: &str) -> Result<(), String> {
    let ledger = dir.join(".minted");
    // one that is there and cannot be read is never written over
    let had = match std::fs::read_to_string(&ledger) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(format!("the vault's ledger of drawn slots ({}) cannot be read: {e}", ledger.display())),
    };
    if had.lines().any(|l| l == entry) {
        return Ok(());
    }
    super::forget::replace_whole(&ledger, &format!("{had}{entry}\n"))
}

/// A value drawn from urandom: 32 bytes (64 hex characters), as the
/// habitat draws every secret it owns.
fn draw() -> Result<String, String> {
    use std::io::Read;
    let mut b = [0u8; 32];
    std::fs::File::open("/dev/urandom").and_then(|mut f| f.read_exact(&mut b)).map_err(|e| format!("no randomness: {e}"))?;
    Ok(b.iter().map(|x| format!("{x:02x}")).collect())
}

/// The tenant's slot its key at the habitat's models is copied into.
pub(super) fn tenant_slot(key: &str) -> String {
    format!("model-HABITAT_{}", key.to_ascii_uppercase())
}

/// Where the provider's service is reached from this machine, as the
/// head's `Commands::allocations` links it: its URL, or why there is none
/// to point a tenant at.
fn provider_url(p: &Provider) -> Result<String, String> {
    let v = super::sapling::head_call("Commands::allocations", serde_json::json!({ "limit": 1000 })).map_err(|e| format!("the habitat's head did not say where {} runs ({e})", p.org.name))?;
    let rows: Vec<serde_json::Value> = v["allocations"].as_str().and_then(|t| serde_json::from_str(t).ok()).unwrap_or_default();
    let allocation = format!("{}/services", p.org.key);
    let row = rows.iter().find(|r| r["allocation"] == allocation.as_str()).ok_or_else(|| format!("{}'s services are not placed ({allocation}): nothing serves the habitat's models yet", p.org.name))?;
    let links = row["links"].as_array().cloned().unwrap_or_default();
    let link = links.iter().find(|l| l["service"] == p.decl.service.as_str()).ok_or_else(|| format!("{}'s `{}` publishes no port (its services are {}): nothing serves the habitat's models yet", p.org.name, p.decl.service, row["state"].as_str().filter(|s| !s.is_empty()).unwrap_or("not applied")))?;
    match link["url"].as_str().filter(|u| !u.is_empty()) {
        Some(u) => Ok(u.trim_end_matches('/').to_string()),
        None => Err(format!("{}'s `{}` is {}: the habitat's organisms do not reach it, and no map is pointed at it", p.org.name, p.decl.service, link["note"].as_str().filter(|n| !n.is_empty()).unwrap_or("published nowhere they reach"))),
    }
}

/// What the provider serves, asked at `url` with the key `key` as a bearer
/// token (handed to curl on its stdin, never its arguments), waiting at
/// most `secs` seconds.
fn served_at(url: &str, key: &str, extension: Option<&str>, secs: u32) -> Result<Vec<provides::Served>, String> {
    use std::io::Write;
    let secs = secs.to_string();
    let mut child = Command::new("curl")
        .args(["-s", "-m", &secs, "-w", "\n%{http_code}", "-H", "@-", url])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("curl: {e}"))?;
    if let Some(mut w) = child.stdin.take() {
        w.write_all(format!("Authorization: Bearer {key}\n").as_bytes()).map_err(|e| format!("curl: {e}"))?;
    }
    let out = child.wait_with_output().map_err(|e| format!("curl: {e}"))?;
    let text = String::from_utf8_lossy(&out.stdout).to_string();
    let (body, code) = text.rsplit_once('\n').unwrap_or((&text, "0"));
    match code.trim() {
        "200" => provides::served(body, extension),
        "000" | "0" | "" => Err(format!("{url} did not answer")),
        c => Err(format!("{url} answered {c}")),
    }
}

/// The tenant's latest row of each `(kind, entity)` of its model map.
fn map_rows(root: &Path) -> BTreeMap<(String, String), serde_json::Value> {
    let mut out = BTreeMap::new();
    for r in rows_of(root) {
        let kind = r["kind"].as_str().unwrap_or("");
        if kind != "model.rule" && kind != "model.category" {
            continue;
        }
        let body = r["body"].as_str().and_then(|b| serde_json::from_str::<serde_json::Value>(b).ok()).unwrap_or_default();
        out.insert((kind.to_string(), r["entity"].as_str().unwrap_or("").to_string()), body);
    }
    out
}

/// How long `url` took to answer at all (any status), asked again until it
/// does or `secs` seconds passed: a provider's api just applied is often
/// still starting (a first start compiles it), and what it serves is asked
/// once it answers. None when it never did.
fn wait_answers(url: &str, secs: u64) -> Option<u64> {
    let begun = std::time::Instant::now();
    loop {
        let code = Command::new("curl").args(["-s", "-o", "/dev/null", "-m", "3", "-w", "%{http_code}", url]).stdin(Stdio::null()).output().map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string()).unwrap_or_default();
        if !code.is_empty() && code != "000" {
            return Some(begun.elapsed().as_secs());
        }
        if begun.elapsed() >= std::time::Duration::from_secs(secs) {
            return None;
        }
        std::thread::sleep(std::time::Duration::from_secs(2));
    }
}

/// What a tenant is served by the habitat's models, as `wire` found it.
#[derive(Debug, Clone, PartialEq)]
enum Fed {
    /// served (or a plan, which asks nothing)
    Served,
    /// the provider answered, and serves the tenant no model
    Nothing,
    /// the provider did not say what it serves (why)
    Unanswered(String),
}

/// The `next` lines after `fed` (each tenant's name and what it is
/// served) from the provider `p` answering at `url`, in the habitat called
/// `habitat`: its grant for the tenants it serves nothing
/// (`provides::grant_next`), and what to run once it answers for those it
/// did not say. `then` maps them after.
fn next_lines(p: &Provider, url: &str, habitat: &str, fed: &[(String, Fed)], then: &str) -> Vec<String> {
    let starved: Vec<String> = fed.iter().filter(|(_, f)| *f == Fed::Nothing).map(|(n, _)| n.clone()).collect();
    let mut out: Vec<String> = provides::grant_next(&p.org.name, url, habitat, p.decl.grant.as_deref(), &starved, then).into_iter().collect();
    let unanswered: Vec<&str> = fed.iter().filter(|(_, f)| matches!(f, Fed::Unanswered(_))).map(|(n, _)| n.as_str()).collect();
    if let Some(why) = fed.iter().find_map(|(_, f)| if let Fed::Unanswered(w) = f { Some(w) } else { None }) {
        out.push(format!("{:<8}{} did not say what it serves {} ({why}): `{then}` asks it again and maps them", "next", p.org.name, unanswered.join(", ")));
    }
    out
}

/// The habitat's models wired for the tenant `t` from the provider `p`:
/// what was done (or, with `plan`, what would be), a line each, and what
/// the tenant is served. An error is what stopped it, said by the caller
/// as a note: a graft never fails on it.
fn wire(t: &Organism, p: &Provider, plan: bool) -> Result<(Vec<String>, Fed), String> {
    let mut out = Vec::new();
    let tag = format!("{:<8}", "models");
    let url = provider_url(p).map_err(|why| format!("{why}: `hale habitat models {}` maps them once it is", t.name))?;
    let label = label_for(&t.name, t.genome)?;
    let vault = crate::dna::vault_local_dir().ok_or("the vault is served over HTTP (HALE_VAULT_ADDR): the habitat draws its models' keys into a local vault alone")?;
    let member = secrets::member_entry(&p.org.record, &p.decl.key, &label);
    let slot = tenant_slot(&t.key);
    let models_url = format!("{url}{}", p.decl.models_path);
    let endpoint = format!("{url}{}", p.decl.path);
    let key = match held(&vault, &member) {
        Some(k) => {
            out.push(format!("{tag}{}'s key at {} ({member}) is held", t.name, p.org.name));
            k
        }
        None if plan => {
            out.push(format!("{tag}would draw {}'s key at {}: the member `{label}` of `{}` ({member}), and restage {}'s reader vault where its services run", t.name, p.org.name, p.decl.key, p.org.name));
            out.push(format!("{tag}would copy it into {}'s slot {slot}, ask {models_url} what it serves, and map {}'s models there ({endpoint}) in the name `{}`", t.name, t.name, provides::SEEDED_BY));
            return Ok((out, Fed::Served));
        }
        None => {
            let k = draw()?;
            // recorded as drawn first: a drawn member the ledger does not
            // name would be kept by a forget as a person's
            minted(&vault, &member)?;
            vault_put(&vault, &member, &k)?;
            out.push(format!("{tag}{}'s key at {} drawn ({member})", t.name, p.org.name));
            match host_run("reader-vault-restage", &genome_dir(), &[p.org.key.clone()]) {
                Ok(_) => out.push(format!("{tag}{}'s reader vault restaged where its services run: its api reads the new member", p.org.name)),
                Err(e) => out.push(format!("{:<8}{}'s reader vault was not restaged ({e}): its api reads the new member once its services are next applied", "note", p.org.name)),
            }
            k
        }
    };
    if plan {
        out.push(format!("{tag}would copy it into {}'s slot {slot}", t.name));
    } else if held(&vault, &slot).as_deref() != Some(key.as_str()) {
        vault_put(&vault, &slot, &key)?;
        out.push(format!("{tag}copied into {}'s slot {slot}", t.name));
    }
    let served = match served_at(&models_url, &key, p.decl.extension.as_deref(), 15) {
        Ok(s) if !s.is_empty() => s,
        Ok(_) => {
            out.push(format!("{tag}{} serves no model to {} yet: its map is not pointed at the habitat's models", p.org.name, t.name));
            return Ok((out, Fed::Nothing));
        }
        Err(why) => {
            out.push(format!("{tag}{} did not say what it serves {} ({why}): its map is not pointed at the habitat's models", p.org.name, t.name));
            return Ok((out, Fed::Unanswered(why)));
        }
    };
    let rows = provides::seed_rows(&served, &map_rows(&t.root), &endpoint, &slot);
    let think = served[0].id.clone();
    let tools = served.iter().find(|m| m.tools).map(|m| m.id.clone());
    let said = format!("think = {think}; tools, do = {}", tools.as_deref().unwrap_or("none (no served model returns tool calls)"));
    if rows.is_empty() {
        out.push(format!("{tag}{}'s map already says the habitat's models ({said}), or a person's rows hold it", t.name));
        return Ok((out, Fed::Served));
    }
    if plan {
        out.push(format!("{tag}would map {} row(s) of {}'s model map at {endpoint} ({said}) in the name `{}`", rows.len(), t.name, provides::SEEDED_BY));
        return Ok((out, Fed::Served));
    }
    let text: String = rows.iter().map(|(kind, entity, body)| serde_json::json!({ "kind": kind, "entity": entity, "body": body.to_string() }).to_string() + "\n").collect();
    let dna_dir = t.root.join(".hale/dna");
    std::fs::create_dir_all(&dna_dir).map_err(|e| format!("create {}: {e}", dna_dir.display()))?;
    let file = dna_dir.join(format!("habitat-models-rows.{}.jsonl", std::process::id()));
    std::fs::write(&file, &text).map_err(|e| format!("write {}: {e}", file.display()))?;
    let seeded = host_run("record-seed", &t.root, &[file.to_string_lossy().to_string()]);
    let _ = std::fs::remove_file(&file);
    let n: usize = seeded?.trim().parse().map_err(|e| format!("record-seed answered oddly: {e}"))?;
    out.push(format!("{tag}{}'s model map points at the habitat's models ({}, {endpoint}): {said}; {n} row(s) in the name `{}`", t.name, p.org.name, provides::SEEDED_BY));
    Ok((out, Fed::Served))
}

/// `wire` for each of `targets`, each refusal a note, and the `next` lines
/// after them (`next_lines`, `then` mapping them after).
fn wire_all(targets: &[&Organism], p: &Provider, then: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut fed = Vec::new();
    for t in targets {
        match wire(t, p, false) {
            Ok((lines, f)) => {
                out.extend(lines);
                fed.push((t.name.clone(), f));
            }
            Err(why) => out.push(format!("{:<8}{}'s map is not pointed at the habitat's models: {why}", "note", t.name)),
        }
    }
    if let Ok(url) = provider_url(p) {
        out.extend(next_lines(p, &url, &super::habitat_label(), &fed, then));
    }
    out
}

/// Every tenant wired from the provider `p` once its services were applied
/// (by its graft, or by an apply): its api asked until it answers (five
/// minutes at most: a first start migrates and pulls images), then every
/// tenant, and what a person does next.
fn wire_every_tenant(p: &Provider) -> Vec<String> {
    if let Ok(url) = provider_url(p) {
        let models_url = format!("{url}{}", p.decl.models_path);
        super::progress(&format!("waiting for {}'s `{}` to answer on {url}", p.org.name, p.decl.service));
        match wait_answers(&models_url, 300) {
            Some(s) => super::progress(&format!("{}'s `{}` answered after {s}s", p.org.name, p.decl.service)),
            None => super::progress(&format!("{}'s `{}` did not answer within 300s", p.org.name, p.decl.service)),
        }
    }
    let all = tenants();
    wire_all(&all.iter().collect::<Vec<_>>(), p, "hale habitat models --all")
}

/// After a graft of the organism at `root`: its map pointed at the
/// habitat's models, or, when it is the provider, every organism's and
/// the habitat's own. A line each; nothing fails the graft.
pub(super) fn after_graft(root: &Path) -> Vec<String> {
    let Some(record) = super::manifest_pin(&root.join("hale.toml")).ok().flatten() else { return Vec::new() };
    let orgs = grafted();
    let Some(t) = orgs.iter().find(|o| o.record == record) else { return Vec::new() };
    let Some(p) = provider_among(&orgs) else {
        return vec![format!("{:<8}the habitat has no models provider: graft one (voice), and its models are every organism's (`hale habitat models {}`)", "models", t.name)];
    };
    if p.org.record == t.record {
        // the provider itself: every organism it holds, the provider among
        // them, and the habitat's own genome
        return wire_every_tenant(&p);
    }
    wire_all(&[t], &p, &format!("hale habitat models {}", t.name))
}

/// After `hale habitat apply` on this machine's habitat, whose lines are
/// `applied`: when it applied the models provider's services, every
/// tenant wired again and what a person does next (`wire_every_tenant`),
/// so the provider's grant is said where its services came up. Nothing
/// otherwise.
pub(super) fn after_apply(applied: &[String]) -> Vec<String> {
    let Some(p) = provider_among(&grafted()) else { return Vec::new() };
    if !applied_services(applied, &p.org.key) {
        return Vec::new();
    }
    wire_every_tenant(&p)
}

/// Whether an apply's lines (`sapling::applied_lines`) say the services of
/// the organism `key` applied.
fn applied_services(applied: &[String], key: &str) -> bool {
    let mine = format!("{:<8}{key}/services ", "applied");
    applied.iter().any(|l| l.starts_with(&mine))
}

/// `hale habitat status`'s lines of the habitat's models: its provider,
/// where it answers, and what it serves the habitat's own genome (asked
/// with the habitat's key, never drawing one), with the provider's grant
/// as the `next` line when it serves nothing. None without a provider.
pub(super) fn status_lines() -> Vec<String> {
    let Some(p) = provider_among(&grafted()) else { return Vec::new() };
    let tag = format!("{:<8}", "models");
    let url = match provider_url(&p) {
        Ok(u) => u,
        Err(why) => return vec![format!("{tag}{} provides them: {why}", p.org.name)],
    };
    let member = secrets::member_entry(&p.org.record, &p.decl.key, HABITAT_LABEL);
    let Some(key) = crate::dna::vault_local_dir().and_then(|v| held(&v, &member)) else {
        return vec![format!("{tag}{} at {url}/ provides them; the habitat's key there is not drawn yet: `hale habitat models --all` draws it and maps them", p.org.name)];
    };
    let fed = match served_at(&format!("{url}{}", p.decl.models_path), &key, p.decl.extension.as_deref(), 5) {
        Ok(s) if !s.is_empty() => {
            let ids: Vec<&str> = s.iter().map(|m| m.id.as_str()).take(3).collect();
            let more = if s.len() > ids.len() { ", …" } else { "" };
            return vec![format!("{tag}{} at {url}/ serves the habitat {} model(s) ({}{more})", p.org.name, s.len(), ids.join(", "))];
        }
        Ok(_) => Fed::Nothing,
        Err(why) => Fed::Unanswered(why),
    };
    let first = match &fed {
        Fed::Nothing => format!("{tag}{} at {url}/ serves the habitat no model yet", p.org.name),
        _ => format!("{tag}{} at {url}/ did not say what it serves the habitat", p.org.name),
    };
    let mut out = vec![first];
    out.extend(next_lines(&p, &url, &super::habitat_label(), &[(HABITAT_LABEL.to_string(), fed)], "hale habitat models --all"));
    out
}

/// After `hale dna secret rotate <family> --member <label>` in the
/// provider's directory `root`: the tenant `label`'s copy updated and the
/// provider's reader vault restaged. A line each.
pub(super) fn after_rotate(root: &Path, family: &str, label: &str) -> Vec<String> {
    let orgs = tenants();
    let Some(p) = provider_among(&grafted()) else { return Vec::new() };
    let same = |a: &Path, b: &Path| a.canonicalize().ok() == b.canonicalize().ok();
    if !same(&p.org.root, root) || p.decl.key != family {
        return Vec::new();
    }
    let mut out = Vec::new();
    match host_run("reader-vault-restage", &genome_dir(), &[p.org.key.clone()]) {
        Ok(_) => out.push(format!("{:<8}{}'s reader vault restaged where its services run", "models", p.org.name)),
        Err(e) => out.push(format!("{:<8}{}'s reader vault was not restaged ({e}): its api reads the member once its services are next applied", "note", p.org.name)),
    }
    let Some(t) = orgs.iter().find(|o| label_for(&o.name, o.genome).as_deref() == Ok(label)) else {
        out.push(format!("{:<8}no organism `{label}` is grafted: no tenant's copy to update", "note"));
        return out;
    };
    let Some(vault) = crate::dna::vault_local_dir() else { return out };
    let member = secrets::member_entry(&p.org.record, &p.decl.key, label);
    match held(&vault, &member).map(|k| vault_put(&vault, &tenant_slot(&t.key), &k)) {
        Some(Ok(())) => out.push(format!("{:<8}{}'s copy updated ({})", "models", t.name, tenant_slot(&t.key))),
        Some(Err(e)) => out.push(format!("{:<8}{}'s copy was not updated: {e}", "note", t.name)),
        None => out.push(format!("{:<8}the vault holds no {member}", "note")),
    }
    out
}

pub(super) const USAGE: &str = "usage: hale habitat models <organism>|--all [--plan]";

/// `hale habitat models <organism>|--all [--plan]`.
pub(super) fn cmd(args: &[String]) -> ExitCode {
    let plan = args.iter().any(|a| a == "--plan");
    let rest: Vec<&String> = args.iter().filter(|a| a.as_str() != "--plan").collect();
    let (all, name) = match rest.as_slice() {
        [a] if a.as_str() == "--all" => (true, String::new()),
        [n] if !n.starts_with('-') => (false, n.to_string()),
        _ => {
            eprintln!("{USAGE}");
            return ExitCode::from(2);
        }
    };
    if let Some(p) = super::remote::pointer() {
        let mut a: Vec<&str> = vec!["models"];
        a.extend(args.iter().map(String::as_str));
        return super::remote::run_there(&p, "models", &a);
    }
    let orgs = tenants();
    let Some(p) = provider_among(&grafted()) else {
        eprintln!("hale habitat models: the habitat has no models provider: graft an organism whose hale.toml declares [dna.provides.models] (voice)");
        return ExitCode::from(1);
    };
    let targets: Vec<&Organism> = if all { orgs.iter().collect() } else { orgs.iter().filter(|o| o.name == name || o.key == name).collect() };
    match targets.as_slice() {
        [] => {
            eprintln!("hale habitat models: the habitat grafted no organism `{name}`");
            return ExitCode::from(1);
        }
        [_, _, ..] if !all => {
            eprintln!("hale habitat models: the habitat grafted more than one organism named `{name}`: name it by its key");
            return ExitCode::from(1);
        }
        _ => {}
    }
    let mut failed = false;
    let mut fed = Vec::new();
    for t in targets {
        match wire(t, &p, plan) {
            Ok((lines, f)) => {
                lines.iter().for_each(|l| println!("{l}"));
                fed.push((t.name.clone(), f));
            }
            Err(why) => {
                failed = true;
                eprintln!("hale habitat models {}: {why}", t.name);
            }
        }
    }
    let then = if all { "hale habitat models --all".to_string() } else { format!("hale habitat models {name}") };
    if let Ok(url) = provider_url(&p) {
        next_lines(&p, &url, &super::habitat_label(), &fed, &then).iter().for_each(|l| println!("{l}"));
    }
    if failed {
        ExitCode::from(1)
    } else {
        ExitCode::SUCCESS
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tenants_slot_is_a_model_key_named_for_it() {
        assert_eq!(tenant_slot("0a1b2c3d4e5f"), "model-HABITAT_0A1B2C3D4E5F");
        // `hale dna secret set|rotate <NAME>` takes it: A-Z, 0-9, _
        let name = tenant_slot("0a1b2c3d4e5f")[6..].to_string();
        assert!(name.chars().all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_'), "{name}");
    }

    #[test]
    fn the_habitats_own_key_is_labelled_habitat_and_no_organism_is_called_so() {
        // the genome's label is `habitat`, whatever its directory is called
        assert_eq!(label_for("genome", true).unwrap(), HABITAT_LABEL);
        assert_eq!(label_for("", true).unwrap(), "habitat");
        // a grafted organism's is its name, as before
        assert_eq!(label_for("voice", false).unwrap(), "voice");
        assert_eq!(label_for("todo-2", false).unwrap(), "todo-2");
        assert!(label_for("Todo", false).is_err());
        // so no graft takes the name: its key would be the habitat's
        let why = refuse_reserved_name("habitat").unwrap_err();
        assert!(why.contains("never called `habitat`") && why.contains("another name"), "{why}");
        for ok in ["voice", "habitats", "my-habitat", "todo"] {
            assert!(refuse_reserved_name(ok).is_ok(), "{ok}");
        }
    }

    fn voice() -> Provider {
        let decl = provides::Models { service: "api".into(), path: provides::DEFAULT_PATH.into(), models_path: provides::DEFAULT_MODELS_PATH.into(), key: "tenant-key".into(), extension: Some("voice".into()), grant: Some("grant {habitat}-habitat's project accounts in voice's admin UI (Projects)".into()) };
        Provider { org: Organism { key: "0a1b2c3d4e5f".into(), name: "voice".into(), record: "0a1b2c3d4e5f".repeat(5), root: PathBuf::from("/nowhere"), genome: false }, decl }
    }

    #[test]
    fn a_provider_serving_nothing_says_its_grant_once_as_the_next_line() {
        let p = voice();
        let at = "http://127.0.0.1:18080";
        // the first run: voice serves no tenant, the habitat's own among them
        let fed = vec![("voice".to_string(), Fed::Nothing), ("habitat".to_string(), Fed::Nothing)];
        assert_eq!(
            next_lines(&p, at, "home", &fed, "hale habitat models --all"),
            vec![format!("{:<8}voice serves no model to voice and habitat yet, and who pays is yours to decide: grant home-habitat's project accounts in voice's admin UI (Projects) (voice answers at http://127.0.0.1:18080/), then `hale habitat models --all`", "next")]
        );
        // granted: nothing next
        assert!(next_lines(&p, at, "home", &[("voice".to_string(), Fed::Served), ("habitat".to_string(), Fed::Served)], "hale habitat models --all").is_empty());
        // a provider still starting: asked again, never a grant it may not need
        let fed = vec![("voice".to_string(), Fed::Unanswered("http://127.0.0.1:18080/v1/models did not answer".into())), ("habitat".to_string(), Fed::Served)];
        assert_eq!(
            next_lines(&p, at, "home", &fed, "hale habitat models --all"),
            vec![format!("{:<8}voice did not say what it serves voice (http://127.0.0.1:18080/v1/models did not answer): `hale habitat models --all` asks it again and maps them", "next")]
        );
    }

    #[test]
    fn an_apply_rewires_the_tenants_only_when_it_applied_the_providers_services() {
        let lines = vec![format!("{:<8}0a1b2c3d4e5f/services on local (compose): up", "applied"), format!("{:<8}ffffffffffff/services on local (compose): up", "applied")];
        assert!(applied_services(&lines, "0a1b2c3d4e5f"));
        assert!(!applied_services(&lines, "0a1b2c3d4e5e"));
        assert!(!applied_services(&[format!("{:<8}0a1b2c3d4e5f/services on local: no port", "refused")], "0a1b2c3d4e5f"), "a refused apply serves nothing to ask");
    }

    #[test]
    fn a_drawn_key_is_32_bytes_64_hex_characters() {
        let k = draw().unwrap();
        assert_eq!(k.len(), 64);
        assert!(k.chars().all(|c| c.is_ascii_hexdigit()), "{k}");
        assert_ne!(k, draw().unwrap());
    }
}
