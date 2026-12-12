//! Runs the DNA Phase 0 domain proof (`dna/tests/`, GH #526) through
//! `hale test`, and `hale verify` over its core, so a compiler change
//! that breaks the domain shapes fails the build here rather than in
//! a friction log. `dna/core` is a library seed (imported by the
//! tests); every fixture is an ordinary Hale program that exits 0.

#[path = "support/reap.rs"]
#[allow(dead_code)]
mod reap;

use std::path::PathBuf;
use std::process::Command;

fn repo_root() -> PathBuf {
    let mut p = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    p.pop();
    p.pop();
    p
}

/// The DNA fixtures, run in slices so CI's hash partition can spread
/// them: one test over the whole `dna/tests` directory took eleven
/// minutes on one partition while the others' test phases took three
/// (2026-09-19), and every workflow card adds a fixture. Each slice
/// takes every SLICES-th fixture of the sorted listing and runs them in
/// turn, as `hale test <dir>` did.
///
/// The slices that land on one job run beside each other, four at a
/// time (the `dna-fixtures` test group in `.config/nextest.toml`):
/// ports are already picked free per fixture, and the knowledge
/// database a slice hands its fixtures is now the slice's own
/// (`SliceMemoryDb`), so nothing but the runner is shared. Four
/// because the suite has CI jobs of its own (`dna` in tests.yml) on
/// 4-core runners, and every fixture builds and boots an organism, so
/// one per core is where a fixture's bounded waits stop paying for
/// contention (GH #795). Twenty-four slices of ~7 fixtures, so the
/// round-robin (`count:`) partition over the test list spreads them
/// evenly across six jobs
/// and no slice carries two of the heaviest organism fixtures: every
/// Board decision and every concern is an execution now (GH #995), and
/// books_slice_test with graph_holes_test in one slice ran past the
/// fifteen minutes a slice had then, when graph_holes ran on the git
/// record. One wedged fixture still ends in a named failure within the
/// group's timeout.
const SLICES: usize = 24;

/// The fixtures that take minutes of a slice on CI's runners: an
/// organization run through dozens of Board decisions (GH #995:
/// graph_holes_test and graph_holds_test, the two halves of what ran 523
/// to 1500 s as one fixture on a git-backed record; each now runs its
/// organization on the adopted ledger, GH #1150, locally ~54 s and ~295 s,
/// and each still leads a slice for the minutes a loaded runner adds;
/// books_slice_test ~280 s; receipt_retention_test ~110 s), the body
/// fixtures that build the host
/// cold in a cache of their own (body_claim_expired_test ~425 s,
/// body_lease_blocked_test ~380 s, body_lease_start_test), legs_test
/// and dogfood_voice_test, which build a head, and senses_reflex_test,
/// which runs an organism, a node and the seed compose's store (GH #988).
/// The sorted listing's
/// modulo paired them by accident — adding or removing any fixture
/// reshuffled which shared a
/// slice, and two of them ran past the fifteen minutes a slice had then — so they
/// lead the order: each opens a slice of its own, and the rest follow
/// round-robin.
///
/// The ORDER of this list is the deal. Slice `i` is the test
/// `dna_fixtures_slice_<ii>` (zero-padded, so nextest's alphabetical
/// listing is slice order), and CI's `--partition count:N/6` deals that
/// listing round-robin over six jobs, each of which starts its slices
/// in listing order, two at a time. Three of the suite's other tests
/// sort before the slices, so slice `i` runs in job `(i + 3) % 6 + 1`
/// with every sixth slice from it: each job gets two of the heavy slices
/// 0-11 and two of the light slices 12-23. GH #1653 added
/// `habitat_up_test`, which births a habitat on its own backends, stops
/// it, drains it and brings it back, and the sixth job with it: the job
/// count and HEAVY move together. It then added `first_run_test`, which
/// grafts voice onto a habitat of its own and serves it, in the last
/// heavy slot (slice 11), in job 3, the lightest. So a heavy fixture's
/// position picks its job and how early it starts there. They are
/// placed so the jobs' slice minutes come out level (from the slice
/// times of CI's merge-queue runs on 2026-10-19: 600-1220 s of slices a
/// job, run two at a time), each job starts its two longest slices
/// first (a job used to start `legs_test`, its longest, last and leave
/// its other worker idle behind that tail), and the two graph fixtures,
/// which need the host's bound to themselves, sit in different jobs
/// (slices 0 and 7: jobs 4 and 5; with six jobs, slice 6 is job 4
/// again, so `graph_holds_test` moved to 7). Move one only with a look
/// at those runs' per-slice times.
const HEAVY: [&str; 12] = [
    "graph_holes_test.hl",
    "dogfood_voice_test.hl",
    "legs_test.hl",
    "books_slice_test.hl",
    "body_lease_start_test.hl",
    "body_claim_expired_test.hl",
    "body_lease_blocked_test.hl",
    "graph_holds_test.hl",
    "senses_reflex_test.hl",
    "receipt_retention_test.hl",
    "habitat_up_test.hl",
    "first_run_test.hl",
];

/// The heavy fixtures that run alone in their slice, and every other
/// fixture's measured time, by which the rest are dealt. Each slice runs
/// 1500 s at most (`slow-timeout` in .config/nextest.toml). Before this,
/// light fixtures went round-robin and `dogfood_voice_test`'s slice ran
/// 1097-1449 s (main and three merge-queue runs, 2026-12-04/05), and
/// spreading them evenly by count put three that are not light in one
/// slice (1112 s). The slices print each fixture's time (`slice N: <fixture>
/// passed after Ns`, shown for a passing slice too), so the table below is
/// one run's (2026-12-05, #2282): every fixture of 45 s or more, and each
/// heavy fixture; any other counts `LIGHT_SECS`. Measure again when a
/// slice runs past 1050 s (70%).
const SOLO: [&str; 3] = ["dogfood_voice_test.hl", "legs_test.hl", "first_run_test.hl"];

/// A fixture the table does not name: the median of those under 45 s.
const LIGHT_SECS: u32 = 15;

/// The fixtures' measured seconds on CI (one run, 2026-12-05).
const MEASURED: &[(&str, u32)] = &[
    ("legs_test.hl", 747),
    ("dogfood_voice_test.hl", 514),
    ("first_run_test.hl", 445),
    ("head_amendment_test.hl", 409),
    ("solo_no_model_test.hl", 401),
    ("head_roles_test.hl", 391),
    ("hosted_hat_test.hl", 376),
    ("habitat_pairing_test.hl", 350),
    ("oidc_head_test.hl", 297),
    ("head_structure_test.hl", 261),
    ("head_surface_durable_test.hl", 247),
    ("habitat_up_test.hl", 195),
    ("habitat_saplings_test.hl", 173),
    ("acceptance_homelab_test.hl", 159),
    ("books_slice_test.hl", 156),
    ("habitat_placement_test.hl", 133),
    ("body_lease_blocked_test.hl", 130),
    ("body_lease_start_test.hl", 124),
    ("structure_test.hl", 124),
    ("habitat_forget_test.hl", 116),
    ("integration_task_test.hl", 114),
    ("senses_reflex_test.hl", 108),
    ("habitat_up_host_test.hl", 108),
    ("body_claim_expired_test.hl", 103),
    ("attempt_commands_test.hl", 95),
    ("receipt_retention_test.hl", 94),
    ("graph_holes_test.hl", 94),
    ("habitat_operator_face_test.hl", 92),
    ("repository_sense_test.hl", 91),
    ("graph_holds_test.hl", 90),
    ("sdlc_exit_test.hl", 83),
    ("relay_repeated_request_test.hl", 78),
    ("grant_resources_test.hl", 72),
    ("two_owners_test.hl", 72),
    ("organization_source_request_test.hl", 69),
    ("nerves_loss_test.hl", 68),
    ("forge_forgejo_test.hl", 67),
    ("nerves_compose_test.hl", 66),
    ("habitat_face_test.hl", 64),
    ("habitat_hosts_test.hl", 62),
    ("faces_named_start_test.hl", 61),
    ("workflow_catalog_test.hl", 58),
    ("heart_reading_test.hl", 54),
    ("lease_epoch_test.hl", 54),
    ("graph_ingest_test.hl", 48),
    ("workflow_edit_outcomes_test.hl", 48),
    ("init_with_test.hl", 47),
];

fn measured_secs(name: &str) -> u32 {
    MEASURED.iter().find(|(n, _)| *n == name).map_or(LIGHT_SECS, |(_, s)| *s)
}

/// Every slice's fixtures: heavy fixture `k` opens slice `k` (`HEAVY`, which
/// picks its job), a solo one (`SOLO`) alone; the rest, the slowest first,
/// each go to the slice that has the least measured time so far (ties to
/// the lower slice), among those that take them.
fn slices() -> Vec<Vec<PathBuf>> {
    let files = fixture_files();
    let name = |p: &PathBuf| p.file_name().and_then(|f| f.to_str()).unwrap_or("").to_string();
    let mut out: Vec<Vec<PathBuf>> = vec![Vec::new(); SLICES];
    let mut load = vec![0u32; SLICES];
    for (k, f) in files.iter().take(HEAVY.len()).enumerate() {
        out[k].push(f.clone());
        load[k] += measured_secs(&name(f));
    }
    let open: Vec<usize> = (0..SLICES).filter(|k| *k >= HEAVY.len() || !SOLO.contains(&HEAVY[*k])).collect();
    let mut rest: Vec<&PathBuf> = files.iter().skip(HEAVY.len()).collect();
    rest.sort_by(|a, b| measured_secs(&name(b)).cmp(&measured_secs(&name(a))).then_with(|| name(a).cmp(&name(b))));
    for f in rest {
        let k = *open.iter().min_by_key(|k| (load[**k], **k)).expect("a slice that takes fixtures");
        load[k] += measured_secs(&name(f));
        out[k].push(f.clone());
    }
    out
}

fn fixture_files() -> Vec<PathBuf> {
    let dir = repo_root().join("dna/tests");
    let mut files: Vec<PathBuf> = std::fs::read_dir(&dir)
        .expect("dna/tests")
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.file_name().and_then(|n| n.to_str()).map_or(false, |n| n.ends_with("_test.hl")))
        .collect();
    files.sort();
    let named = |p: &PathBuf, n: &str| p.file_name().and_then(|f| f.to_str()) == Some(n);
    let mut ordered: Vec<PathBuf> = Vec::with_capacity(files.len());
    for heavy in HEAVY {
        let at = files.iter().position(|p| named(p, heavy)).unwrap_or_else(|| panic!("HEAVY names {heavy}, which is no fixture under dna/tests"));
        ordered.push(files.remove(at));
    }
    ordered.extend(files);
    ordered
}

/// The environment variable a slice stamps on every process its own
/// fixtures start (GH #872). `hale test` runs a fixture as a child of
/// this process, and the fixture spawns its organism, bodies and
/// services with `execvp`, which carries the environment through every
/// generation — so anything one of THIS slice's fixtures leaves running
/// still holds THIS slice's value, while the slice running beside it in
/// the same `cargo test` process (the slices run in parallel by
/// default) and another checkout's DNA run on the same box hold a
/// different value or none at all.
const SLICE_TAG: &str = "HALE_DNA_SUITE_TAG";

/// A value no other slice and no other run on this box can hold: this
/// process, this slice, this moment.
fn slice_tag(slice: usize) -> String {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    format!("{}-slice{}-{}", std::process::id(), slice, now)
}

/// The DNA scratch root a command line or a working directory names, if
/// it names one: the fixtures build their roots as
/// `/tmp/dna-<what>-<pid>` and run their organisms from inside them, so
/// the root is what attributes a leaked process to a fixture.
fn dna_scratch_root(text: &str) -> Option<String> {
    let at = text.find("/tmp/dna-")?;
    let rest = &text[at..];
    let after_tmp = "/tmp/".len();
    let end = rest[after_tmp..].find('/').map_or(rest.len(), |i| after_tmp + i);
    // A command line arrives here as one string, and a removed
    // directory reads back from `cwd` as `<path> (deleted)`: either
    // way the root ends at the first blank.
    Some(rest[..end].split_whitespace().next()?.to_string())
}

/// The processes THIS slice's fixtures started that are still running,
/// one line each, named by the scratch root that owns them so a real
/// leak is attributable to the fixture that leaked it.
///
/// A process is this slice's when it carries this slice's stamp; it is
/// a leaked organism when a DNA scratch root is in its command line or
/// is its working directory. Both conditions, so that the slice's own
/// `hale test` children on their way out are not blamed, and so that
/// the scope is exactly what it was before #872 minus the neighbours.
fn leftover_processes(tag: &str) -> Vec<String> {
    let Ok(procfs) = std::fs::read_dir("/proc") else {
        return ledger_leftover_processes(tag);
    };
    let stamp = format!("{SLICE_TAG}={tag}");
    let mut left = Vec::new();
    for entry in procfs.flatten() {
        let name = entry.file_name();
        let Some(pid) = name.to_str().filter(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit())) else {
            continue;
        };
        let dir = entry.path();
        // Unreadable is not this slice's: either another user's
        // process, or one that ended between the listing and here.
        let Ok(environ) = std::fs::read(dir.join("environ")) else { continue };
        if !environ.split(|b| *b == 0).any(|v| v == stamp.as_bytes()) {
            continue;
        }
        let cmdline = std::fs::read(dir.join("cmdline")).unwrap_or_default();
        let cmdline = String::from_utf8_lossy(&cmdline).replace('\0', " ").trim().to_string();
        let cwd = std::fs::read_link(dir.join("cwd")).map(|p| p.display().to_string()).unwrap_or_default();
        let Some(root) = dna_scratch_root(&cmdline).or_else(|| dna_scratch_root(&cwd)) else { continue };
        left.push(format!("  {root}: pid {pid}: {cmdline}"));
    }
    left.sort();
    left
}

/// The guard where no process's environment can be read — macOS,
/// which returns another process's arguments and never its
/// environment, `ps -E` and `sysctl(KERN_PROCARGS2)` alike (GH #970).
/// It used to fall back to blaming every process under any
/// `/tmp/dna-` root, which blamed the slices running beside it for
/// their live organisms and every fixture's reaper on its way out.
///
/// The slice's own roots stand in for its stamp: `dna::scratch_register`
/// records each in the slice's ledger ([`roots_ledger`]), and a
/// process is this slice's leak when its command line or its working
/// directory (`lsof -d cwd`, readable for the same user) names one of
/// them.
fn ledger_leftover_processes(tag: &str) -> Vec<String> {
    let roots = ledger_roots(tag);
    if roots.is_empty() {
        return Vec::new();
    }
    // A root may appear as itself or through the /private/tmp symlink.
    let names = |text: &str| -> Option<&String> {
        roots.iter().find(|r| {
            [r.to_string(), format!("/private{r}")].iter().any(|p| {
                text.match_indices(p.as_str()).any(|(i, _)| {
                    matches!(text[i + p.len()..].chars().next(), None | Some('/') | Some(' '))
                })
            })
        })
    };
    let mut cwd_of: std::collections::HashMap<String, String> = Default::default();
    if let Ok(out) = Command::new("lsof").args(["-a", "-d", "cwd", "-Fpn"]).output() {
        let mut pid = String::new();
        for l in String::from_utf8_lossy(&out.stdout).lines() {
            if let Some(p) = l.strip_prefix('p') {
                pid = p.to_string();
            } else if let Some(n) = l.strip_prefix('n') {
                cwd_of.insert(pid.clone(), n.to_string());
            }
        }
    }
    let ps = Command::new("ps").args(["-eo", "pid=,args="]).output().expect("ps");
    let me = std::process::id().to_string();
    let mut left = Vec::new();
    for l in String::from_utf8_lossy(&ps.stdout).lines() {
        let l = l.trim();
        let pid = l.split_whitespace().next().unwrap_or("").to_string();
        if pid == me {
            continue;
        }
        let root = names(l).or_else(|| cwd_of.get(&pid).and_then(|c| names(c)));
        if let Some(root) = root {
            left.push(format!("  {root}: pid {l}"));
        }
    }
    left.sort();
    left
}

/// Every scratch root a slice's fixtures made, kept when a fixture
/// passes (unlike [`scratch_registry`], whose entry goes with it):
/// `/tmp/dna-suite-<tag>.all`, one file per root holding its path.
fn roots_ledger(tag: &str) -> PathBuf {
    PathBuf::from(format!("/tmp/dna-suite-{tag}.all"))
}

fn ledger_roots(tag: &str) -> Vec<String> {
    let Ok(entries) = std::fs::read_dir(roots_ledger(tag)) else { return Vec::new() };
    entries
        .flatten()
        .filter_map(|e| std::fs::read_to_string(e.path()).ok())
        .map(|r| r.trim().to_string())
        .filter(|r| r.starts_with("/tmp/dna-") && !r.contains(".."))
        .collect()
}

/// Where a fixture of this slice records the scratch root it made (GH
/// #909): `/tmp/dna-suite-<tag>`, one file per root, holding that
/// root's path. `dna::scratch_root` writes the entry and
/// `dna::scratch_done` drops it, so what is still here when the slice
/// ends is exactly the roots of fixtures that never reached their end
/// — a failed assertion, a kill, a crash.
///
/// A literal `/tmp`, as the fixtures' own roots are and as
/// [`dna_scratch_root`] above reads them out of a command line.
fn scratch_registry(tag: &str) -> PathBuf {
    PathBuf::from(format!("/tmp/dna-suite-{tag}"))
}

/// Whether a scratch root is kept for inspection instead of removed —
/// `dna::keep_scratch()` on the fixture's side, one value deciding
/// both, since a suite that swept up behind the fixture that honoured
/// the knob would be no knob at all.
fn keep_scratch() -> bool {
    std::env::var("HALE_DNA_KEEP_SCRATCH").map_or(false, |v| !v.is_empty() && v != "0")
}

/// Remove the scratch roots THIS slice's fixtures recorded, and the
/// registry with them; the roots removed, for the report.
///
/// Never a root this slice did not stamp: a neighbouring slice's
/// registry carries a different tag, another checkout's DNA run on
/// this box carries a different tag, and a directory a developer left
/// under `/tmp/dna-` is in no registry at all. And never a path that
/// is not shaped like a fixture's root — an entry is a path read off
/// disk driving a recursive remove, so `/tmp/dna-<name>` directly
/// under `/tmp`, with no `..` in it, is the whole of what is acted on.
///
/// `keep` is passed rather than read here so the regression below can
/// exercise both answers without mutating this process's environment
/// (GH #843).
fn sweep_scratch_roots(tag: &str, keep: bool) -> Result<Vec<String>, String> {
    if keep {
        return Ok(Vec::new());
    }
    // what compose runs from under any root the slice made goes first: a
    // fixture killed before `dna::scratch_done` left its compose project up.
    // A teardown that did not finish removes nothing — not a root, not the
    // registry, not the ledger — so the projects stay found for another
    // attempt, and the slice fails saying so
    let roots: Vec<PathBuf> = ledger_roots(tag).into_iter().map(PathBuf::from).collect();
    reap::compose_down_all(&roots)?;
    let reg = scratch_registry(tag);
    let Ok(entries) = std::fs::read_dir(&reg) else { return Ok(Vec::new()) };
    let mut swept = Vec::new();
    for e in entries.flatten() {
        let Ok(root) = std::fs::read_to_string(e.path()) else { continue };
        let root = root.trim().to_string();
        if !root.starts_with("/tmp/dna-") || root.contains("..") || root.matches('/').count() != 2 {
            continue;
        }
        if std::fs::remove_dir_all(&root).is_ok() {
            swept.push(root);
        }
    }
    let _ = std::fs::remove_dir_all(&reg);
    let _ = std::fs::remove_dir_all(roots_ledger(tag));
    swept.sort();
    Ok(swept)
}

/// The slice's scratch roots, swept when the slice ends however it
/// ends (GH #909). A `Drop`, like [`SliceMemoryDb`], so a fixture's
/// failed assertion — which unwinds out of the slice — leaves the box
/// as the slice found it too. Developer boxes are not ephemeral: the
/// fixtures had left 953 directories totalling 2.2 GB on one.
///
/// It runs after the leftover-process guard on the way out, so a
/// leaked process is still attributed to the root that owns it; a
/// process whose root has gone reads its `cwd` back as `<path>
/// (deleted)`, which [`dna_scratch_root`] already takes.
struct SliceScratch {
    tag: String,
}

impl Drop for SliceScratch {
    fn drop(&mut self) {
        sweep_dead_test_vaults();
        let swept = match sweep_scratch_roots(&self.tag, keep_scratch()) {
            Ok(swept) => swept,
            Err(why) => {
                let said = format!("dna slice: the compose projects under its scratch roots did not come down; the roots, the registry and the ledger are kept for another attempt:\n{why}");
                if std::thread::panicking() {
                    eprintln!("{said}");
                } else {
                    panic!("{said}");
                }
                return;
            }
        };
        if !swept.is_empty() {
            eprintln!(
                "dna slice: swept {} scratch root(s) no fixture reclaimed (HALE_DNA_KEEP_SCRATCH=1 keeps them):\n  {}",
                swept.len(),
                swept.join("\n  ")
            );
        }
    }
}

/// The test vaults of `hale test` runs that are gone, swept as the next
/// `hale test` sweeps them (`hale habitat sweep --test-vaults`): a fixture's
/// `hale test` that was killed, or died, left its vault and its
/// habitat, and the habitat's containers are removed outright, by their
/// project's label, each docker call bounded. A vault of a run still going
/// is never touched, so a neighbouring slice's or another checkout's is
/// safe; what is left is said, never failed on, since it need not be this
/// slice's. `HALE_DNA_KEEP_SCRATCH` and `HALE_TEST_KEEP_VAULT` keep them.
fn sweep_dead_test_vaults() {
    if keep_scratch() || std::env::var("HALE_TEST_KEEP_VAULT").is_ok_and(|v| !v.is_empty() && v != "0") {
        return;
    }
    match Command::new(env!("CARGO_BIN_EXE_hale")).args(["habitat", "sweep", "--test-vaults"]).output() {
        Ok(o) if o.status.success() => {}
        Ok(o) => eprintln!("dna slice: the dead test vaults are left for the next sweep:\n{}", String::from_utf8_lossy(&o.stderr).trim()),
        Err(e) => eprintln!("dna slice: hale habitat sweep --test-vaults: {e}"),
    }
}

/// The DSN `dsn` with its database path replaced by `name`, query
/// string and all: `postgres://dna:dna@host:5480/dna?sslmode=disable`
/// with `dna_1234_s2_…` becomes
/// `postgres://dna:dna@host:5480/dna_1234_s2_…?sslmode=disable`.
/// `None` when the DSN has no `scheme://host/database` shape to edit.
fn dsn_with_database(dsn: &str, name: &str) -> Option<String> {
    let authority = dsn.find("://")? + "://".len();
    let path = authority + dsn[authority..].find('/')?;
    let tail = dsn[path + 1..].find(['?', '#']).map_or(dsn.len(), |i| path + 1 + i);
    Some(format!("{}/{}{}", &dsn[..path], name, &dsn[tail..]))
}

/// A memory database of this slice's own, so that the slices of one
/// partition can run beside each other. CI's `test` job sets one
/// `HALE_DNA_MEMORY_DSN_OWNER` for the whole job and every memory fixture
/// write to it; sharing it is the reason the slices used to be
/// serialized. The slice creates a database named after itself, hands
/// its fixtures a DSN pointing at that one, and drops it on the way out
/// (including when a fixture fails: the drop runs while the assertion
/// unwinds).
///
/// Only for a `postgres` DSN. An unset DSN, or a box with no `psql`,
/// leaves the fixtures with what the environment gave them —
/// nothing about the suite requires the isolation, it only lets the
/// slices overlap.
struct SliceMemoryDb {
    /// The DSN the database was created from, and will be dropped from.
    admin: String,
    name: String,
    /// The DSN this slice's fixtures get: `admin` with its database
    /// replaced by `name`.
    dsn: String,
}

impl SliceMemoryDb {
    fn create(slice: usize) -> Option<SliceMemoryDb> {
        let admin = std::env::var("HALE_DNA_MEMORY_DSN_OWNER").ok()?;
        if !admin.starts_with("postgres") {
            return None;
        }
        // Lowercase, unqualified, well under Postgres's 63-byte
        // identifier limit, and unique per process, slice and moment
        // for the same reason the slice tag is: another checkout may be
        // running its own DNA suite against this same server.
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos() % 1_000_000_000)
            .unwrap_or(0);
        let name = format!("dna_{}_s{}_{}", std::process::id(), slice, now);
        // Rewritten before it is created: a DSN this cannot edit is one
        // the fixtures could not be pointed at anyway, and an
        // unreachable database is not worth creating.
        let dsn = dsn_with_database(&admin, &name)?;
        match Command::new("psql").arg(&admin).args(["-v", "ON_ERROR_STOP=1", "-c", &format!("CREATE DATABASE {name}")]).output() {
            Ok(out) if out.status.success() => Some(SliceMemoryDb { admin, name, dsn }),
            Ok(out) => {
                eprintln!(
                    "dna slice {slice}: could not create its own memory database ({name}); \
                     falling back to the shared HALE_DNA_MEMORY_DSN_OWNER:\n{}",
                    String::from_utf8_lossy(&out.stderr).trim()
                );
                None
            }
            Err(e) => {
                eprintln!(
                    "dna slice {slice}: no usable `psql` ({e}), so it cannot take a memory database of its own; \
                     falling back to the shared HALE_DNA_MEMORY_DSN_OWNER. The slices of one partition then write to \
                     one database while they run beside each other."
                );
                None
            }
        }
    }
}

impl Drop for SliceMemoryDb {
    fn drop(&mut self) {
        // Best effort: a database left behind costs a CI runner that is
        // thrown away in minutes nothing, and failing the slice over
        // the cleanup would bury the failure that got us here.
        //
        // The streams first, while the database still names whose they
        // are (the stream of an organization is its schema, uppercased).
        drop_slice_streams(&self.dsn);
        let sql = format!("DROP DATABASE IF EXISTS {} WITH (FORCE)", self.name);
        let out = Command::new("psql").arg(&self.admin).args(["-v", "ON_ERROR_STOP=1", "-c", &sql]).output();
        if !matches!(&out, Ok(o) if o.status.success()) {
            eprintln!("dna slice: could not drop its memory database {} (harmless; it is a scratch database)", self.name);
        }
    }
}

/// The streams of every organization this slice's fixtures made, deleted
/// from the operator's NATS (`HALE_DNA_NATS_URL_OWNER`) as the slice ends.
/// The slice's knowledge database is its own and goes with it, but the
/// nerves' server is shared by every slice of the run, and a fixture that
/// migrates nerves there and does not drop them left its organization's
/// stream and its exchange's inbox behind. JetStream reserves each inbox's
/// bound from the server's file store (spec/dna.md, The bounded inbox), so
/// what a part's slices left added up until a Mac runner's store, three
/// quarters of its free disk, could reserve no 256 MiB more (2026-11-03).
/// Only the organizations whose schemas are in this slice's database are
/// touched: a stream another slice, or another checkout, is using never is.
/// A server this cannot reach or speak to unauthenticated is left alone.
fn drop_slice_streams(dsn: &str) {
    use std::io::{BufRead, BufReader, Write};
    let Ok(url) = std::env::var("HALE_DNA_NATS_URL_OWNER") else { return };
    let Some(addr) = url.strip_prefix("nats://").map(|a| a.rsplit('@').next().unwrap_or(a).trim_end_matches('/').to_string()) else { return };
    let Ok(out) = Command::new("psql")
        .arg(dsn)
        .args(["-At", "-c", r"SELECT nspname FROM pg_namespace WHERE nspname LIKE 'dna\_%'"])
        .output()
    else {
        return;
    };
    let streams: Vec<String> = String::from_utf8_lossy(&out.stdout)
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && l.chars().all(|c| c.is_ascii_alphanumeric() || c == '_'))
        .flat_map(|schema| {
            let s = schema.to_ascii_uppercase();
            [format!("{s}_EXCHANGE"), s]
        })
        .collect();
    if streams.is_empty() {
        return;
    }
    let Some(sock) = std::net::ToSocketAddrs::to_socket_addrs(&addr.as_str()).ok().and_then(|mut a| a.next()) else { return };
    let Ok(mut conn) = std::net::TcpStream::connect_timeout(&sock, std::time::Duration::from_secs(2)) else { return };
    let _ = conn.set_read_timeout(Some(std::time::Duration::from_secs(5)));
    let Ok(read) = conn.try_clone() else { return };
    let mut lines = BufReader::new(read);
    let mut line = String::new();
    // INFO first; a server that wants credentials says so to the CONNECT
    if lines.read_line(&mut line).is_err() || !line.starts_with("INFO") {
        return;
    }
    let mut ask = String::from("CONNECT {\"verbose\":false,\"pedantic\":false}\r\nSUB _INBOX.dna_slice_sweep 1\r\n");
    for s in &streams {
        ask.push_str(&format!("PUB $JS.API.STREAM.DELETE.{s} _INBOX.dna_slice_sweep 0\r\n\r\n"));
    }
    ask.push_str("PING\r\n");
    if conn.write_all(ask.as_bytes()).is_err() {
        return;
    }
    // every delete answered (gone, or not found), or the wait over
    let mut answered = 0;
    while answered < streams.len() {
        line.clear();
        match lines.read_line(&mut line) {
            Ok(0) | Err(_) => break,
            Ok(_) if line.starts_with("MSG ") => answered += 1,
            Ok(_) if line.starts_with("-ERR") => break,
            Ok(_) if line.starts_with("PING") => {
                let _ = conn.write_all(b"PONG\r\n");
            }
            Ok(_) => {}
        }
    }
}

/// What one fixture cost, for the slice's timing table.
struct FixtureTiming {
    fixture: String,
    seconds: f64,
}

/// The slice's fixtures, slowest first, on stdout and — under GitHub
/// Actions — in the job summary. Which fixture a slice's minutes went
/// to is otherwise invisible: the slices were sized by hashing, and the
/// spread between them (59s to 196s on the 2026-09-20 run) is a
/// property of their contents that nothing reported.
fn report_timings(slice: usize, timings: &mut Vec<FixtureTiming>) {
    if timings.is_empty() {
        return;
    }
    timings.sort_by(|a, b| b.seconds.total_cmp(&a.seconds).then_with(|| a.fixture.cmp(&b.fixture)));
    let total: f64 = timings.iter().map(|t| t.seconds).sum();
    let width = timings.iter().map(|t| t.fixture.len()).max().unwrap_or(0);
    println!("DNA fixtures, slice {slice}: {} fixtures, {total:.1}s", timings.len());
    for t in timings.iter() {
        println!("  {:<width$}  {:>7.1}s", t.fixture, t.seconds, width = width);
    }
    let Some(summary) = std::env::var_os("GITHUB_STEP_SUMMARY") else { return };
    let mut md = format!("### DNA fixtures, slice {slice}\n\n| fixture | seconds |\n| --- | ---: |\n");
    for t in timings.iter() {
        md.push_str(&format!("| {} | {:.1} |\n", t.fixture, t.seconds));
    }
    md.push_str(&format!("| **total** | **{total:.1}** |\n\n"));
    // Best effort, like the drop above: a summary that cannot be
    // written is not a test failure.
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(&summary) {
        use std::io::Write;
        let _ = f.write_all(md.as_bytes());
    }
}

/// A directory holding a `timeout` for the fixtures, on a machine that has
/// none (a stock Mac: `timeout` is GNU coreutils), `None` where one is on
/// PATH. The fixtures cap every host they start in the background with
/// `timeout [--foreground] <secs> …`, sixteen sites in all; without it on PATH each one
/// failed to start its host at all (GH #970).
///
/// The stand-in has GNU's semantics, not merely its name, because the
/// fixtures lean on them: `timeout` puts itself and the command in a
/// process group of their own, and when it is signalled or its time runs
/// out, it signals that whole GROUP, so what the command started stops
/// with it; 124 on expiry, 128+n when the command died of signal n. A
/// first stand-in that merely exec'd the command under an alarm let a
/// host's children outlive it, and two fixtures read their record still
/// moving after "the organism is down". Perl, which every Mac ships. One
/// per process, made once.
///
/// `--foreground` too, which is how a fixture launches a program it
/// stops with a signal: the command stays in the caller's group, and a
/// signal — or the expiry's TERM — goes to the command alone, once. A
/// Hale program that reads `draining` ends at once on a SECOND TERM
/// (semantics.md, "Drain cascade"), and the group signal GNU sends after
/// the one to its child is that second TERM whenever the child has
/// already taken the first: a host ended so skipped its drain and left
/// its organization running (dna_fixtures_slice_08, 2026-10).
fn timeout_shim_dir() -> Option<PathBuf> {
    static DIR: std::sync::OnceLock<Option<PathBuf>> = std::sync::OnceLock::new();
    DIR.get_or_init(|| {
        let has = Command::new("sh")
            .args(["-c", "command -v timeout >/dev/null 2>&1"])
            .status()
            .map(|s| s.success())
            .unwrap_or(false);
        if has {
            return None;
        }
        let dir = std::env::temp_dir().join(format!("hale-dna-suite-bin-{}", std::process::id()));
        std::fs::create_dir_all(&dir).ok()?;
        let shim = dir.join("timeout");
        std::fs::write(&shim, TIMEOUT_SHIM).ok()?;
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&shim, std::fs::Permissions::from_mode(0o755)).ok()?;
        Some(dir)
    })
    .clone()
}

/// GNU `timeout <secs> <cmd…>`, in perl: see [`timeout_shim_dir`].
const TIMEOUT_SHIM: &str = r#"#!/usr/bin/env perl
# GNU timeout, for a machine without coreutils (dna_native_suite.rs).
use strict;
my $fg = 0;
if (@ARGV && $ARGV[0] eq '--foreground') { $fg = 1; shift @ARGV; }
my $secs = shift @ARGV;
setpgrp(0, 0) unless $fg;             # a group of our own, as GNU does
my $pid = fork();
die "timeout: fork: $!
" unless defined $pid;
if ($pid == 0) { exec { $ARGV[0] } @ARGV; exit 127; }
my $expired = 0;
# signal the whole group once, never ourselves again; under --foreground,
# the command alone
sub group { my ($sig) = @_; $SIG{$_} = 'IGNORE' for qw(TERM INT HUP QUIT); kill $sig, ($fg ? $pid : -$$); }
for my $s (qw(TERM INT HUP QUIT)) { $SIG{$s} = sub { group($s) }; }
$SIG{ALRM} = sub { $expired = 1; group('TERM') };
alarm $secs;
while (waitpid($pid, 0) < 0) { last unless $!{EINTR}; }
my $st = $?;
exit 124 if $expired;
exit(($st & 127) ? 128 + ($st & 127) : $st >> 8);
"#;

/// The habitat toolchain image built once from the local checkout (`hale
/// habitat image build`) and passed to every fixture through the child's
/// `Command::env` (`HALE_HABITAT_IMAGE`), so no fixture ever builds rustc
/// or LLVM inside docker.
fn habitat_image() -> Option<String> {
    static IMAGE: std::sync::OnceLock<Option<String>> = std::sync::OnceLock::new();
    IMAGE
        .get_or_init(|| {
            if let Ok(tag) = std::env::var("HALE_HABITAT_IMAGE") {
                let tag = tag.trim().to_string();
                if !tag.is_empty() {
                    return Some(tag);
                }
            }
            let has_compose = Command::new("docker")
                .args(["compose", "version"])
                .output()
                .map(|o| o.status.success())
                .unwrap_or(false);
            if !has_compose {
                return None;
            }
            if let Some(dir) = PathBuf::from(env!("CARGO_BIN_EXE_hale")).parent() {
                if let Ok(tag) = std::fs::read_to_string(dir.join("habitat-image.tag")) {
                    let tag = tag.trim().to_string();
                    if !tag.is_empty() {
                        let archive = dir.join("habitat-image.tar.zst");
                        let present = Command::new("docker")
                            .args(["image", "inspect", &tag])
                            .output()
                            .map(|o| o.status.success())
                            .unwrap_or(false);
                        if !present && archive.is_file() {
                            let _ = Command::new("sh")
                                .arg("-c")
                                .arg(format!("zstd -dc {:?} | docker load >/dev/null", archive.display()))
                                .status();
                        }
                        if Command::new("docker")
                            .args(["image", "inspect", &tag])
                            .output()
                            .map(|o| o.status.success())
                            .unwrap_or(false)
                        {
                            return Some(tag);
                        }
                    }
                }
            }
            let out = Command::new(env!("CARGO_BIN_EXE_hale"))
                .args(["habitat", "image", "build"])
                .arg(repo_root())
                .output()
                .ok()?;
            assert!(
                out.status.success(),
                "hale habitat image build failed:\n{}{}",
                String::from_utf8_lossy(&out.stdout),
                String::from_utf8_lossy(&out.stderr)
            );
            String::from_utf8_lossy(&out.stdout)
                .lines()
                .rev()
                .find(|l| !l.trim().is_empty())
                .map(|l| l.trim().to_string())
        })
        .clone()
}

/// Run one fixture, returning what it cost or why it failed. `hale test
/// --json` is what carries the cost: the text form reports only the
/// pass/fail summary, and the wall time of the child here would fold
/// the compile of every import into the first fixture that needed it.
fn run_one_fixture(f: &PathBuf, tag: &str, dsn: Option<&str>, habitat: Option<&SliceHabitat>) -> Result<FixtureTiming, String> {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_hale"));
    cmd.arg("test").arg("--json").arg(f).env("HALE_BIN", env!("CARGO_BIN_EXE_hale"));
    if let Some(img) = habitat_image() {
        cmd.env("HALE_HABITAT_IMAGE", img);
    }
    // GH #1653: the slice's habitat, born once, which a fixture grafts its
    // organisms into (`dna::test_habitat`, `dna::grafted`)
    if let Some(h) = habitat {
        cmd.env("HALE_DNA_TEST_HABITAT", &h.dir).env("HALE_DNA_TEST_HABITAT_VAULT", &h.vault);
    }
    cmd.env("HALE_DNA_SOURCE", repo_root());
    cmd.env(SLICE_TAG, tag);
    // every fixture runs under a vault of its own: `hale test` makes one per
    // test file (spec/testing.md)
    cmd.current_dir(std::env::temp_dir());
    if let Some(dsn) = dsn {
        cmd.env("HALE_DNA_MEMORY_DSN_OWNER", dsn);
    }
    // A repository body brings its compose services up (ruling 11): a
    // fixture's body must never build or pull a service's image or bind a
    // service's fixed port, so every body a fixture starts inherits
    // `off`. A fixture about compose (repository_sense_test) opts in on
    // its own body with `HALE_DNA_COMPOSE=on`; each fixture that runs a
    // repository body also says `off` itself, so a run by hand is as safe.
    cmd.env("HALE_DNA_COMPOSE", "off");
    // Nor does a fixture's habitat install the machine's node exporter or
    // run a Grafana (a machine-wide service; an image pull): each fixture
    // that runs a habitat says `off` itself too, and the one about them
    // (habitat_up_test) opts in on its own `up`.
    cmd.env("HALE_DNA_NODE_EXPORTER", "off");
    cmd.env("HALE_DNA_GRAFANA", "off");
    // Nor does a fixture's body serve its readings on the senses' fixed
    // ports (9464 to 9466, every interface): the slices run beside one
    // another, so two bodies would race for one port (GH #2118). A bind
    // that fails is absorbed and the part runs unread, but its "Address
    // already in use" lands in the fixture's log as if it mattered. The
    // fixture about readings (senses_reflex_test) unsets this and names a
    // port of its own on each body.
    cmd.env("HALE_DNA_SENSES_PORT", "0");
    // GH #795: a fixture's bounded waits are written for a quiet
    // machine, and here they are not on one — the slices run beside the
    // rest of the workspace's tests, and beside one another, with an
    // organism, its bodies and their builds inside each fixture.
    // `dna::wait_scale` widens every wait at once, and the suite asks
    // for double by default; a slower runner can ask for more from the
    // environment. Two, not more: the widest wait in a fixture is 300s,
    // and the slice's own `terminate-after` allowance is 25 minutes for
    // every fixture in it, so one stuck wait must not be able to eat
    // the whole slice. Running a fixture by hand keeps the
    // quiet-machine bounds, so a real hang is still reported in seconds
    // rather than minutes.
    if std::env::var_os("HALE_DNA_WAIT_SCALE").is_none() {
        cmd.env("HALE_DNA_WAIT_SCALE", "2");
    }
    if let Some(dir) = timeout_shim_dir() {
        let path = std::env::var_os("PATH").unwrap_or_default();
        let mut parts = vec![dir.clone()];
        parts.extend(std::env::split_paths(&path));
        cmd.env("PATH", std::env::join_paths(parts).expect("PATH"));
    }
    let out = cmd.output().expect("invoke hale test on a DNA fixture");
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    // The whole of both streams, as before: what the organism said on
    // its way down is most of the diagnosis.
    let failed = |why: &str| format!("the DNA fixture {} {why}\n\nstdout:\n{}\nstderr:\n{}", f.display(), stdout, stderr);
    if !out.status.success() {
        return Err(failed("failed."));
    }
    // `hale test --json` prints the outcome array as its last line.
    let line = stdout.lines().rev().find(|l| l.trim_start().starts_with('[')).ok_or_else(|| failed("printed no JSON outcome array."))?;
    let outcomes: Vec<serde_json::Value> =
        serde_json::from_str(line.trim()).map_err(|e| failed(&format!("printed an unreadable JSON outcome array ({e}).")))?;
    // A fixture that ran nothing passes vacuously: `hale test` exits 0
    // over an empty set, so the count is part of the contract, as the
    // `, 0 failed` summary this replaces made it.
    if outcomes.is_empty() {
        return Err(failed("ran no test."));
    }
    // The JSON escapes a failure's own output; unescaped here so the
    // assertion that failed reads as it would from `hale test`.
    let not_passed: Vec<String> = outcomes
        .iter()
        .filter(|o| o["status"] != "pass")
        .map(|o| format!("{}:\n{}", o["file"].as_str().unwrap_or("?"), o["message"].as_str().unwrap_or("(no message)")))
        .collect();
    if !not_passed.is_empty() {
        return Err(failed(&format!("did not pass:\n{}", not_passed.join("\n"))));
    }
    let ms: u64 = outcomes.iter().map(|o| o["elapsed_ms"].as_u64().unwrap_or(0)).sum();
    Ok(FixtureTiming {
        fixture: f.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| f.display().to_string()),
        seconds: ms as f64 / 1000.0,
    })
}

/// GH #1653: a slice's habitat, which its fixtures graft their organisms
/// into instead of birthing them free-standing: born once per slice, with
/// no body, under a scratch root of the slice's (so its sweep takes it
/// down), on the operator's backends when the slice has an owner's DSN and
/// NATS (CI's: no compose), else its own. Its secrets are in a vault of its
/// own, which a fixture's `dna::test_habitat` lends into the fixture's.
struct SliceHabitat {
    dir: PathBuf,
    vault: PathBuf,
}

fn slice_habitat(tag: &str, dsn: Option<&str>, mine: &[&PathBuf]) -> Option<SliceHabitat> {
    // only a slice with a fixture that grafts pays for a birth
    let grafts = mine.iter().any(|f| std::fs::read_to_string(f).is_ok_and(|t| t.contains("dna::grafted(") || t.contains("dna::test_habitat(") || t.contains("dna::in_habitat(")));
    if !grafts {
        return None;
    }
    let root = PathBuf::from(format!("/tmp/dna-slicehabitat-{}", tag.replace('/', "-")));
    let _ = std::fs::remove_dir_all(&root);
    // recorded as the slice's scratch root, so its sweep takes it down
    let name = root.file_name().unwrap().to_string_lossy().to_string();
    for reg in [scratch_registry(tag), roots_ledger(tag)] {
        let _ = std::fs::create_dir_all(&reg);
        let _ = std::fs::write(reg.join(&name), root.display().to_string());
    }
    let vault = root.join("vault");
    std::fs::create_dir_all(&vault).expect("the slice habitat's vault");
    use std::os::unix::fs::PermissionsExt;
    let _ = std::fs::set_permissions(&vault, std::fs::Permissions::from_mode(0o700));
    let dir = root.join("habitat");
    let operator = dsn.is_some() && std::env::var("HALE_DNA_NATS_URL_OWNER").is_ok_and(|v| !v.is_empty());
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_hale"));
    cmd.args(["habitat", "up", "--no-body", "--backends", if operator { "operator" } else { "own" }])
        .current_dir(&root)
        .env("HALE_BIN", env!("CARGO_BIN_EXE_hale"))
        .env("HALE_DNA_HABITAT", &dir)
        .env("HALE_VAULT_DIR", &vault)
        .env_remove("HALE_VAULT_ADDR")
        .env("HALE_DNA_DISCOVER", "off")
        .env(SLICE_TAG, tag);
    match dsn {
        Some(d) if operator => {
            cmd.env("HALE_DNA_MEMORY_DSN_OWNER", d);
        }
        _ => {
            cmd.env_remove("HALE_DNA_MEMORY_DSN_OWNER").env_remove("HALE_DNA_NATS_URL_OWNER");
        }
    }
    let out = cmd.output().expect("invoke hale for the slice's habitat");
    assert!(out.status.success(), "the slice's habitat was not born:
{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    Some(SliceHabitat { dir, vault })
}

fn run_fixture_slice(slice: usize) {
    let all = slices();
    assert!(all.iter().any(|s| !s.is_empty()), "no DNA fixtures under dna/tests");
    let mine: Vec<&PathBuf> = all[slice].iter().collect();
    let tag = slice_tag(slice);
    // Held to the end of the slice, and dropped on the way out of a
    // failure too (GH #909).
    let _scratch = SliceScratch { tag: tag.clone() };
    let db = SliceMemoryDb::create(slice);
    // Without one of its own — no postgres DSN, no `psql` — the
    // fixtures get exactly what this process was given.
    let dsn = match &db {
        Some(db) => Some(db.dsn.clone()),
        None => std::env::var("HALE_DNA_MEMORY_DSN_OWNER").ok(),
    };
    // GH #1590: the record is memory's, so a fixture without a Postgres has
    // no record at all; the suite says so rather than letting each one fail
    // on its own way
    assert!(
        dsn.as_deref().is_some_and(|d| d.starts_with("postgres")),
        "the DNA fixtures need memory: set HALE_DNA_MEMORY_DSN_OWNER to a Postgres 16 with pgvector \
         (`docker run -d -p 5480:5432 -e POSTGRES_USER=dna -e POSTGRES_PASSWORD=dna -e POSTGRES_DB=dna pgvector/pgvector:pg16`, \
         then postgres://dna:dna@127.0.0.1:5480/dna?sslmode=disable)"
    );

    let habitat = slice_habitat(&tag, dsn.as_deref(), &mine);
    let mut timings: Vec<FixtureTiming> = Vec::with_capacity(mine.len());
    let mut failure = None;
    for f in &mine {
        // Progress on stderr as it happens: a slice that nextest kills
        // at its deadline shows what it had captured, so the fixture
        // that ate the minutes is named rather than the slice alone.
        let name = f.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
        eprintln!("slice {slice}: {name} starting");
        let started = std::time::Instant::now();
        let outcome = run_one_fixture(f, &tag, dsn.as_deref(), habitat.as_ref());
        eprintln!(
            "slice {slice}: {name} {} after {:.1}s",
            if outcome.is_ok() { "passed" } else { "failed" },
            started.elapsed().as_secs_f64()
        );
        match outcome {
            // A fixture failure stops the slice, as it always has: the
            // fixtures after it would run against whatever the failing
            // one left behind.
            Err(why) => {
                failure = Some(why);
                break;
            }
            Ok(t) => timings.push(t),
        }
    }
    // Before the panic, so a slice that failed still says where its
    // minutes went.
    report_timings(slice, &mut timings);
    if let Some(why) = failure {
        panic!("{why}");
    }
    // Every process a fixture started must be gone once the fixture is:
    // a host, a body or a service left running is a leak the fixture
    // did not reclaim. The wait is for a child still tearing down; the
    // filter is scoped to the processes THIS slice started (GH #872),
    // because the slices of one `cargo test` run in parallel by default
    // and other checkouts run their own DNA fixtures on the same box —
    // unscoped, the slice that finished first was blamed for a
    // neighbour's live organism.
    std::thread::sleep(std::time::Duration::from_secs(5));
    let left = leftover_processes(&tag);
    assert!(
        left.is_empty(),
        "processes this slice's DNA fixtures started are still running ({SLICE_TAG}={tag}), by the scratch root that owns them:\n{}",
        left.join("\n")
    );
}

macro_rules! fixture_slices {
    ($($name:ident => $i:expr),* $(,)?) => { $( #[test] fn $name() { run_fixture_slice($i); } )* };
}
fixture_slices! {
    dna_fixtures_slice_00 => 0, dna_fixtures_slice_01 => 1, dna_fixtures_slice_02 => 2, dna_fixtures_slice_03 => 3,
    dna_fixtures_slice_04 => 4, dna_fixtures_slice_05 => 5, dna_fixtures_slice_06 => 6, dna_fixtures_slice_07 => 7,
    dna_fixtures_slice_08 => 8, dna_fixtures_slice_09 => 9, dna_fixtures_slice_10 => 10, dna_fixtures_slice_11 => 11,
    dna_fixtures_slice_12 => 12, dna_fixtures_slice_13 => 13, dna_fixtures_slice_14 => 14, dna_fixtures_slice_15 => 15,
    dna_fixtures_slice_16 => 16, dna_fixtures_slice_17 => 17, dna_fixtures_slice_18 => 18, dna_fixtures_slice_19 => 19,
    dna_fixtures_slice_20 => 20, dna_fixtures_slice_21 => 21, dna_fixtures_slice_22 => 22, dna_fixtures_slice_23 => 23,
}

/// The slice's own memory database is reached by editing exactly the
/// database of the job's DSN: the user, password, host, port and query
/// string are what let a fixture connect at all, and CI's DSN carries
/// `?sslmode=disable`.
#[test]
fn a_slice_database_edits_only_the_database_of_the_dsn() {
    assert_eq!(
        dsn_with_database("postgres://dna:dna@127.0.0.1:5480/dna?sslmode=disable", "dna_7_s2_9").as_deref(),
        Some("postgres://dna:dna@127.0.0.1:5480/dna_7_s2_9?sslmode=disable")
    );
    assert_eq!(dsn_with_database("postgresql://dna@host/dna", "s").as_deref(), Some("postgresql://dna@host/s"));
    // No database to replace: the caller keeps the DSN it was given.
    assert_eq!(dsn_with_database("postgres://dna@host", "s"), None);
    assert_eq!(dsn_with_database("memory", "s"), None);
}

#[test]
fn the_slices_cover_every_fixture_once() {
    let files = fixture_files();
    let all = slices();
    let mut seen: Vec<&PathBuf> = all.iter().flatten().collect();
    assert_eq!(seen.len(), files.len(), "every fixture belongs to exactly one slice");
    seen.sort();
    seen.dedup();
    assert_eq!(seen.len(), files.len(), "and to only one");
    let name = |p: &PathBuf| p.file_name().and_then(|f| f.to_str()).unwrap_or("").to_string();
    for (k, heavy) in HEAVY.iter().enumerate() {
        // each heavy fixture opens its slice, and no slice carries two
        assert_eq!(name(&all[k][0]), *heavy, "{heavy} opens slice {k}");
        assert_eq!(all[k].iter().filter(|p| HEAVY.contains(&name(p).as_str())).count(), 1, "slice {k} carries one heavy fixture");
        if SOLO.contains(heavy) {
            assert_eq!(all[k].len(), 1, "{heavy} runs alone in slice {k}");
        }
    }
    // by the measured times, every slice keeps 30% of its 1500 s
    let worst = all.iter().map(|s| s.iter().map(|p| measured_secs(&name(p))).sum::<u32>()).max().unwrap();
    assert!(worst <= 1050, "a slice measures {worst} s, past 70% of its 1500 s");
}

/// GH #872: the leftover-process guard blames only what its own slice
/// started. Two slice bodies' guards run here at the same moment in one
/// process: slice A has a process still running under its own scratch
/// root, slice B has left nothing, and a third process under a DNA root
/// of its own stands in for another checkout's run on the same box.
/// Only A is blamed, its message names A's root, and B passes.
///
/// Before the scoping every guard saw every `/tmp/dna-` process on the
/// box, so B failed for A's leak and both failed for the stranger's.
/// Cheap by construction: no fixture runs, the leak is a `sleep`.
///
/// On macOS the same scoping holds through the slice's roots ledger
/// rather than the environment stamp (GH #970), so it runs there too.
#[cfg(any(target_os = "linux", target_os = "macos"))]
#[test]
fn the_leftover_guard_blames_only_its_own_slice() {
    let pid = std::process::id();
    let tag_a = slice_tag(0);
    let tag_b = slice_tag(1);
    let tag_stranger = format!("another-checkouts-slice-{pid}");
    let root_a = format!("/tmp/dna-guard872-a-{pid}");
    let root_stranger = format!("/tmp/dna-guard872-stranger-{pid}");
    let mut running = Vec::new();
    for (root, tag) in [(&root_a, tag_a.as_str()), (&root_stranger, tag_stranger.as_str())] {
        std::fs::create_dir_all(root).expect("a scratch root for the guard's regression");
        // What `dna::scratch_register` records for a fixture's root; the
        // macOS guard attributes by it, having no stamp to read.
        let ledger = roots_ledger(tag);
        std::fs::create_dir_all(&ledger).expect("the slice's roots ledger");
        std::fs::write(ledger.join(root.trim_start_matches("/tmp/")), root).expect("record the root");
        running.push(
            Command::new("sleep")
                .arg("120")
                .current_dir(root)
                .env(SLICE_TAG, tag)
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .spawn()
                .expect("leave a process running under a DNA scratch root"),
        );
    }
    let leaked_pid = running[0].id();
    // The stamp reaches a process at exec, not at fork: wait for BOTH
    // to be visible before either guard looks, so what this pins is the
    // scoping and not a race — a stranger who had not exec'd yet would
    // pass the guard for having no environment rather than for holding
    // someone else's stamp.
    for tag in [tag_a.as_str(), tag_stranger.as_str()] {
        for _ in 0..100 {
            if !leftover_processes(tag).is_empty() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
    }

    let (a, b) = (tag_a.clone(), tag_b.clone());
    let guard_a = std::thread::spawn(move || leftover_processes(&a));
    let guard_b = std::thread::spawn(move || leftover_processes(&b));
    let left_a = guard_a.join().expect("slice A's guard");
    let left_b = guard_b.join().expect("slice B's guard");

    // Reclaim before asserting: this test must not itself leave a
    // process under a DNA root for the next slice to trip over.
    for mut child in running {
        let _ = child.kill();
        let _ = child.wait();
    }
    let _ = std::fs::remove_dir_all(&root_a);
    let _ = std::fs::remove_dir_all(&root_stranger);
    let _ = std::fs::remove_dir_all(roots_ledger(&tag_a));
    let _ = std::fs::remove_dir_all(roots_ledger(&tag_stranger));

    assert_eq!(left_a.len(), 1, "slice A is blamed for its own leak and for nothing else, got:\n{}", left_a.join("\n"));
    assert!(left_a[0].contains(&root_a), "slice A's message names the scratch root that owns the leak, got:\n{}", left_a[0]);
    assert!(
        left_a[0].contains(&format!("pid {leaked_pid}")),
        "slice A's message names the process that leaked, got:\n{}",
        left_a[0]
    );
    assert!(
        left_b.is_empty(),
        "slice B left nothing running: neither slice A's leak nor a stranger's process may fail it, got:\n{}",
        left_b.join("\n")
    );
}

/// GH #909: a slice sweeps the scratch roots its own fixtures recorded
/// and nothing else. Four cases stand side by side here — a root this
/// slice stamped, a root a stranger stamped (another checkout's DNA run
/// on this box), a root under the keep knob, and a registry entry
/// naming a path that is not a fixture's root at all, which a sweep
/// driven by a file on disk must refuse to act on.
///
/// Cheap by construction: no fixture runs, the roots are empty
/// directories, and the decoy is the test's own so a broken guard can
/// only destroy what this test made.
#[test]
fn the_slice_sweeps_only_the_scratch_roots_its_own_fixtures_stamped() {
    let pid = std::process::id();
    let (mine, stranger, kept) = (format!("sweep909-mine-{pid}"), format!("sweep909-stranger-{pid}"), format!("sweep909-kept-{pid}"));
    let root_of = |tag: &str| format!("/tmp/dna-{tag}");
    // A path that is not a fixture's scratch root, reached from an
    // entry in THIS slice's own registry: the guard, not the tag, is
    // what has to refuse it.
    let decoy = format!("/tmp/e1-909-decoy-{pid}");

    let stamp = |tag: &str, entry: &str, holds: &str| {
        let reg = scratch_registry(tag);
        std::fs::create_dir_all(&reg).expect("a slice's scratch registry");
        std::fs::write(reg.join(entry), holds).expect("a root's registry entry");
    };
    for tag in [&mine, &stranger, &kept] {
        std::fs::create_dir_all(root_of(tag)).expect("a scratch root");
        std::fs::write(format!("{}/what-the-fixture-built", root_of(tag)), "x").expect("something in it");
        stamp(tag, &format!("dna-{tag}"), &root_of(tag));
    }
    std::fs::create_dir_all(&decoy).expect("the decoy");
    stamp(&mine, "not-a-scratch-root", &decoy);
    stamp(&mine, "traversal", &format!("{}/../e1-909-decoy-{pid}", root_of(&mine)));

    let swept = sweep_scratch_roots(&mine, false).expect("the sweep");

    assert_eq!(swept, vec![root_of(&mine)], "the slice sweeps its own root, and only its own");
    assert!(!PathBuf::from(root_of(&mine)).exists(), "this slice's root is gone");
    assert!(PathBuf::from(root_of(&stranger)).exists(), "a root another run stamped is untouched: it is in no registry of ours");
    assert!(PathBuf::from(&decoy).exists(), "a registry entry naming something that is not a fixture's root is not acted on");
    assert!(!scratch_registry(&mine).exists(), "and the registry goes with the roots it held");

    // The keep knob, on the same registry shape: nothing removed, and
    // the registry left for the next sweep that is allowed to.
    assert!(sweep_scratch_roots(&kept, true).expect("the sweep").is_empty(), "HALE_DNA_KEEP_SCRATCH sweeps nothing");
    assert!(PathBuf::from(root_of(&kept)).exists(), "the kept root is still there to look at");
    assert!(scratch_registry(&kept).exists(), "with its registry entry");

    // The stranger's own slice does sweep it — which is also this
    // test's cleanup.
    assert_eq!(sweep_scratch_roots(&stranger, false).expect("the sweep"), vec![root_of(&stranger)], "the slice that stamped it is the one that sweeps it");
    assert_eq!(sweep_scratch_roots(&kept, false).expect("the sweep"), vec![root_of(&kept)]);
    let _ = std::fs::remove_dir_all(&decoy);
}

/// `hale verify` is a gate on DNA's source (GH #1490): the core, the
/// host's two programs (its body and its verb program), the operations
/// and the API report no finding, the memory-bound survey's advisories
/// included. A growth the survey reports is answered at its cause: fixed,
/// or marked `@bounded_by(<input>)` with what bounds it, or `@unbounded`
/// with an issue while it is not yet understood (docs/src/dna/standard.md).
///
/// One test, not one per target: CI's `--partition count:N/6` deals this
/// binary's alphabetical test list round-robin, and a test sorted before
/// `dna_fixtures_slice_00` moves every slice to another part.
#[test]
fn dna_core_host_operations_api_verify_clean() {
    let mut failed = Vec::new();
    for target in ["dna/core", "dna/host", "dna/host/verb", "dna/operations", "dna/api"] {
        let out = Command::new(env!("CARGO_BIN_EXE_hale"))
            .arg("verify")
            .arg(repo_root().join(target))
            .output()
            .unwrap_or_else(|e| panic!("invoke hale verify {target}: {e}"));
        let stdout = String::from_utf8_lossy(&out.stdout);
        let stderr = String::from_utf8_lossy(&out.stderr);
        let findings: Vec<&str> = stdout
            .lines()
            .chain(stderr.lines())
            .filter(|l| l.contains("warning:") || l.contains("error:"))
            .collect();
        // The one finding allowed, in the core: the reveal rule's warning
        // at a Postgres site that waits on `pq` taking a `Credential`
        // (spec/semantics.md § "`@sealed` and a revealed secret").
        let deferred = |l: &&&str| {
            target == "dna/core" && l.contains("warning:") && l.contains("Deferred: `pq` takes a `std::secret::Credential`")
        };
        let others: Vec<&&str> = findings.iter().filter(|l| !deferred(l)).collect();
        // `verify` exits 1 on any finding, the deferral too; with none it
        // must succeed.
        if !others.is_empty() || !(out.status.success() || !findings.is_empty()) {
            failed.push(format!("hale verify {target}:\nstdout:\n{stdout}\nstderr:\n{stderr}"));
        }
    }
    assert!(
        failed.is_empty(),
        "hale verify must report zero findings on dna/core (but the pq deferral), dna/host, dna/host/verb, dna/operations and dna/api.\n{}",
        failed.join("\n")
    );
}

/// A suite that quietly emptied would pass the check above by
/// running nothing. #526 names eight programs; seven are Hale-native,
/// #528 adds the hosted-model adapter's, #529 the gateways' and
/// the source-editing Attempt's, #583 the budget's and the Anthropic
/// adapter's.
#[test]
fn dna_fixture_set_is_complete() {
    let dir = repo_root().join("dna/tests");
    let mut names: Vec<String> = std::fs::read_dir(&dir)
        .expect("dna/tests exists")
        .flatten()
        .filter_map(|e| {
            let n = e.file_name().to_string_lossy().to_string();
            n.ends_with("_test.hl").then_some(n)
        })
        .collect();
    names.sort();
    assert_eq!(
        names,
        vec![

            "acceptance_binding_test.hl",

            "acceptance_homelab_test.hl",

            "amendment_rules_test.hl",

            "anthropic_messages_test.hl",

            "apply_test.hl",

            "assembly_test.hl",

            "attempt_commands_test.hl",

            "batch_apply_test.hl",

            "binding_store_test.hl",

            "body_claim_expired_test.hl",

            "body_lease_blocked_test.hl",

            "body_lease_start_test.hl",

            "body_provision_script_test.hl",

            "body_scan_test.hl",

            "books_slice_test.hl",

            "budget_test.hl",

            "build_fingerprint_location_test.hl",

            "build_seed_out_of_tree_test.hl",

            "claims_test.hl",

            "codebase_attach_test.hl",

            "codebase_go_test.hl",

            "command_relay_trust_test.hl",

            "compose_facets_test.hl",

            "compose_projects_test.hl",

            "concern_identity_test.hl",

            "concern_restart_test.hl",

            "declared_secrets_test.hl",

            "deployment_test.hl",

            "dogfood_voice_test.hl",

            "draft_plan_test.hl",

            "edge_projection_test.hl",

            "edge_unlink_test.hl",

            "editing_seed_test.hl",

            "editing_test.hl",

            "effect_outcomes_test.hl",

            "embedded_provenance_test.hl",

            "exchange_store_test.hl",

            "extensions_test.hl",

            "face_grafana_on_demand_test.hl",

            "faces_named_page_test.hl",

            "faces_named_start_test.hl",

            "faces_named_test.hl",

            "first_run_test.hl",

            "fleet_topology_test.hl",

            "forge_forgejo_test.hl",

            "forge_gates_test.hl",

            "genome_pull_test.hl",

            "go_units_test.hl",

            "grant_layering_test.hl",

            "grant_resources_test.hl",

            "graph_holds_test.hl",

            "graph_holes_edges_test.hl",

            "graph_holes_test.hl",

            "graph_ingest_refusals_test.hl",

            "graph_ingest_runs_shape_test.hl",

            "graph_ingest_test.hl",

            "graph_model_test.hl",

            "graph_route_test.hl",

            "graph_show_test.hl",

            "habitat_compose_block_test.hl",

            "habitat_face_test.hl",

            "habitat_forget_test.hl",

            "habitat_graft_test.hl",

            "habitat_hale_organism_test.hl",

            "habitat_hosts_test.hl",

            "habitat_named_test.hl",

            "habitat_operator_face_test.hl",

            "habitat_operator_test.hl",

            "habitat_organism_face_test.hl",

            "habitat_pairing_test.hl",

            "habitat_placement_test.hl",

            "habitat_pointer_ca_test.hl",

            "habitat_recovery_test.hl",

            "habitat_saplings_test.hl",

            "habitat_tls_test.hl",

            "habitat_up_host_test.hl",

            "habitat_up_test.hl",

            "handed_task_test.hl",

            "handoff_test.hl",

            "hands_test.hl",

            "harness_test.hl",

            "hat_layers_test.hl",

            "hat_persona_test.hl",

            "head_amendment_test.hl",

            "head_roles_test.hl",

            "head_structure_test.hl",

            "head_surface_durable_test.hl",

            "heart_reading_test.hl",

            "hosted_hat_test.hl",

            "idle_body_cpu_test.hl",

            "ingest_test.hl",

            "init_with_test.hl",

            "integration_task_test.hl",

            "journal_contention_test.hl",

            "journal_incremental_test.hl",

            "journal_test.hl",

            "k8s_workloads_test.hl",

            "knowledge_binding_recovery_test.hl",

            "knowledge_context_test.hl",

            "knowledge_document_test.hl",

            "knowledge_edge_review_test.hl",

            "knowledge_events_test.hl",

            "knowledge_node_recovery_test.hl",

            "knowledge_node_relay_test.hl",

            "knowledge_store_test.hl",

            "knowledge_test.hl",

            "law_in_force_test.hl",

            "lease_epoch_test.hl",

            "ledger_test.hl",

            "leg_candidate_test.hl",

            "legs_test.hl",

            "library_family_batch_test.hl",

            "library_family_test.hl",

            "model_map_cli_test.hl",

            "model_map_route_test.hl",

            "model_map_test.hl",

            "mutation_review_test.hl",

            "native_json_test.hl",

            "nats_connect_password_test.hl",

            "nats_pull_deadline_test.hl",

            "nerves_compose_test.hl",

            "nerves_fake_test.hl",

            "nerves_loss_test.hl",

            "nerves_spine_reach_test.hl",

            "node_document_test.hl",

            "oidc_head_test.hl",

            "oidc_verify_test.hl",

            "openai_chat_test.hl",

            "optimize_test.hl",

            "org_test.hl",

            "organism_face_test.hl",

            "organization_habitat_test.hl",

            "organization_list_test.hl",

            "organization_source_request_test.hl",

            "organization_source_review_test.hl",

            "owners_test.hl",

            "ownership_test.hl",

            "plan_routing_test.hl",

            "pq_pool_transaction_test.hl",

            "practice_command_recovery_test.hl",

            "practice_lifecycle_test.hl",

            "practice_test.hl",

            "practices_read_test.hl",

            "principal_test.hl",

            "projection_fence_test.hl",

            "projectors_test.hl",

            "prompt_receipt_test.hl",

            "provider_test.hl",

            "publication_guard_test.hl",

            "published_config_test.hl",

            "reap_test.hl",

            "receipt_retention_test.hl",

            "receipt_vault_test.hl",

            "record_batch_test.hl",

            "record_hybrid_test.hl",

            "record_identity_test.hl",

            "record_memory_test.hl",

            "record_roles_test.hl",

            "record_test.hl",

            "recorded_model_test.hl",

            "recovery_association_test.hl",

            "relay_repeated_request_test.hl",

            "repository_sense_test.hl",

            "retired_admission_test.hl",

            "review_authority_test.hl",

            "review_command_test.hl",

            "review_signers_test.hl",

            "routing_test.hl",

            "row_admission_test.hl",

            "scenario_test.hl",

            "schedule_cli_test.hl",

            "schedule_test.hl",

            "scratch_paths_test.hl",

            "sdlc_exit_test.hl",

            "senses_reflex_test.hl",

            "services_roles_test.hl",

            "solo_no_model_test.hl",

            "status_chain_race_test.hl",

            "structure_test.hl",

            "supersession_test.hl",

            "support_test.hl",

            "task_board_test.hl",

            "task_decide_test.hl",

            "task_evidence_test.hl",

            "todo_nerves_info_test.hl",

            "tool_loop_test.hl",

            "two_owners_test.hl",

            "ui_assets_test.hl",

            "upstream_watched_test.hl",

            "usage_test.hl",

            "verification_test.hl",

            "workflow_admission_contention_test.hl",

            "workflow_admission_test.hl",

            "workflow_attempt_test.hl",

            "workflow_case_completion_test.hl",

            "workflow_catalog_test.hl",

            "workflow_children_test.hl",

            "workflow_conformance_test.hl",

            "workflow_definition_test.hl",

            "workflow_edit_outcomes_test.hl",

            "workflow_events_test.hl",

            "workflow_human_cases_test.hl",

            "workflow_lifetime_test.hl",

            "workflow_projection_test.hl",

            "workflow_public_admission_test.hl",

            "workflow_reconcile_test.hl",

            "workflow_recovery_test.hl",

            "workflow_release_type_wide_test.hl",

            "workflow_restore_test.hl",

            "workflow_retry_test.hl",

            "workflow_run_test.hl",

            "workflow_step_test.hl",

            "workspace_test.hl",

        ]
    );
}

/// GH #646 stage 0 (#649): the record has an API of its own, and only its
/// implementation spells the tool. In the core and the host, `git` is
/// invoked from exactly the record's implementation and the genome's own
/// files (the Structure): a new call site anywhere else is a boundary
/// crossed, and this fails the build until it goes behind `dna::Record`
/// (or `genome.hl` in the host).
#[test]
fn only_the_record_and_the_genome_spell_git() {
    let root = repo_root();
    let allowed = ["dna/core/record.hl", "dna/core/memory_record.hl", "dna/core/workspace.hl", "dna/core/verification.hl", "dna/core/org.hl", "dna/host/genome.hl"];
    let mut offenders = Vec::new();
    for dir in ["dna/core", "dna/host"] {
        for e in std::fs::read_dir(root.join(dir)).expect("dna dir").flatten() {
            let p = e.path();
            if p.extension().map(|x| x != "hl").unwrap_or(true) {
                continue;
            }
            let rel = format!("{dir}/{}", p.file_name().unwrap().to_string_lossy());
            let text = std::fs::read_to_string(&p).unwrap();
            let spells = text.lines().enumerate().filter(|(_, l)| {
                let l = l.trim_start();
                !l.starts_with("//") && (l.contains("run_tool(\"git") || l.contains("\"git\\n") || l.contains("\\ngit\\n") || l.contains("process::run(\"git"))
            });
            for (i, l) in spells {
                if !allowed.contains(&rel.as_str()) {
                    offenders.push(format!("{rel}:{}: {}", i + 1, l.trim()));
                }
            }
        }
    }
    assert!(offenders.is_empty(), "git is spelled outside the record's implementation and the genome's files:\n{}", offenders.join("\n"));
}

/// GH #1590: the record is memory's, and nothing reads or writes the git
/// record an earlier toolchain kept: a clone that still holds one is
/// refused, and re-inits a fresh record. A `refs/dna/` ref or a git record
/// type anywhere in the organism's code, its fixtures, its acceptance
/// programs or the face's harnesses is a reader, and fails the build,
/// without exception (the driver's refusal of such a clone is Rust, outside
/// these trees).
#[test]
fn nothing_reads_the_git_record() {
    let root = repo_root();
    let mut offenders = Vec::new();
    for dir in ["dna/core", "dna/host", "dna/operations", "dna/organization_runtime", "dna/api", "dna/tests", "dna/acceptance", "dna/face/tests"] {
        let mut stack = vec![root.join(dir)];
        while let Some(d) = stack.pop() {
            for e in std::fs::read_dir(&d).into_iter().flatten().flatten() {
                let p = e.path();
                if p.is_dir() {
                    if p.file_name().map_or(false, |n| n != "pond" && n != "node_modules") {
                        stack.push(p);
                    }
                    continue;
                }
                if p.extension().map(|x| x != "hl" && x != "mjs").unwrap_or(true) {
                    continue;
                }
                let rel = p.strip_prefix(&root).unwrap().to_string_lossy().to_string();
                let text = std::fs::read_to_string(&p).unwrap();
                for (i, l) in text.lines().enumerate() {
                    let t = l.trim_start();
                    if t.starts_with("//") {
                        continue;
                    }
                    let code = t.split(" // ").next().unwrap_or(t);
                    let reads = ["GitRecord", "GitJournal", "GitReceipts", "GitLeases"].iter().any(|n| code.contains(&format!("{n} {{")) || code.contains(&format!("::{n}")));
                    // code may not spell the old refs or the journal's file
                    let spells = code.contains("refs/dna/") || code.contains("journal.jsonl");
                    if reads || spells {
                        offenders.push(format!("{rel}:{}: {}", i + 1, t));
                    }
                }
            }
        }
    }
    assert!(offenders.is_empty(), "the git record is read:\n{}", offenders.join("\n"));
}

/// C3, the assembly's split: each family carved out of `dna/core/assembly.hl`
/// is a child locus in a file of its own, and the families share nothing
/// mutable. A family's params are assigned in its own file alone: the
/// assembly lends it what it needs at birth through the family's own
/// `bind`, and nothing else in the organism's code writes into it, the
/// assembly included. What one family needs of another is a row or a
/// topic. A family is added here with the PR that carves it out.
const FAMILIES: &[(&str, &str)] = &[("evidence", "dna/core/evidence.hl"), ("scheduler", "dna/core/scheduler.hl"), ("knowledge_record", "dna/core/knowledge_record.hl"), ("org_source", "dna/core/org_source.hl"), ("practices", "dna/core/practices.hl"), ("concerns", "dna/core/concerns.hl"), ("spending", "dna/core/spending.hl"), ("positions", "dna/core/positions.hl"), ("steps", "dna/core/steps.hl"), ("cases", "dna/core/cases.hl"), ("attempts", "dna/core/attempts.hl"), ("reviews", "dna/core/reviews.hl")];

/// The params a family's file declares, by name: the lines of its first
/// `params { … }` block.
fn family_params(text: &str) -> Vec<String> {
    let Some(open) = text.find("params {") else { return vec![] };
    let body = &text[open + "params {".len()..];
    let close = body.find("\n    }").unwrap_or(body.len());
    body[..close]
        .lines()
        .filter_map(|l| {
            let l = l.trim();
            let name: String = l.chars().take_while(|c| c.is_ascii_alphanumeric() || *c == '_').collect();
            (!name.is_empty() && l[name.len()..].trim_start().starts_with(':')).then_some(name)
        })
        .collect()
}

/// Whether `line` assigns through `path` (`self.evidence`, or
/// `.evidence.vault`): `<path> =` or `<path>.<field> =`, the whole name,
/// never a comparison.
fn assigns_into(line: &str, path: &str) -> bool {
    let mut from = 0;
    while let Some(at) = line[from..].find(path) {
        let rest = &line[from + at + path.len()..];
        from += at + path.len();
        if rest.starts_with(|c: char| c.is_ascii_alphanumeric() || c == '_') {
            continue;
        }
        let target = rest.trim_start_matches(|c: char| c == '.' || c.is_ascii_alphanumeric() || c == '_');
        let t = target.trim_start();
        if t.starts_with('=') && !t.starts_with("==") {
            return true;
        }
    }
    false
}

#[test]
fn no_family_s_params_are_assigned_outside_it() {
    let root = repo_root();
    let mut offenders = Vec::new();
    let mut sources = Vec::new();
    for dir in ["dna/core", "dna/host", "dna/operations", "dna/organization_runtime", "dna/api"] {
        let mut stack = vec![root.join(dir)];
        while let Some(d) = stack.pop() {
            for e in std::fs::read_dir(&d).into_iter().flatten().flatten() {
                let p = e.path();
                if p.is_dir() {
                    if p.file_name().map_or(false, |n| n != "tests" && n != "pond") {
                        stack.push(p);
                    }
                } else if p.extension().map_or(false, |x| x == "hl") {
                    sources.push(p);
                }
            }
        }
    }
    for (param, home) in FAMILIES {
        let fields = family_params(&std::fs::read_to_string(root.join(home)).unwrap_or_else(|e| panic!("the family `{param}` lives in {home}: {e}")));
        assert!(!fields.is_empty(), "{home} declares the family's params");
        for p in &sources {
            let rel = p.strip_prefix(&root).unwrap().to_string_lossy().to_string();
            if rel == *home {
                continue;
            }
            // the assembly holds the family as `self.<param>`; anything else
            // reaches it through a Dna, and only its own params are its
            let paths: Vec<String> =
                if rel == "dna/core/assembly.hl" { vec![format!("self.{param}")] } else { fields.iter().map(|f| format!(".{param}.{f}")).collect() };
            let text = std::fs::read_to_string(p).unwrap();
            for (i, l) in text.lines().enumerate() {
                if !l.trim_start().starts_with("//") && paths.iter().any(|path| assigns_into(l, path)) {
                    offenders.push(format!("{rel}:{}: {}", i + 1, l.trim()));
                }
            }
        }
    }
    assert!(offenders.is_empty(), "a family's params are assigned outside its own file:\n{}", offenders.join("\n"));
}

#[test]
fn the_family_guard_sees_an_assignment_and_not_a_comparison() {
    assert!(assigns_into("        self.evidence.vault = MemoryVault { };", "self.evidence"));
    assert!(assigns_into("        self.evidence = EvidenceStore { };", "self.evidence"));
    assert!(assigns_into("self.core.evidence.journal=j;", ".evidence.journal"));
    assert!(!assigns_into("        if self.evidence.hold_of(d) == \"\" { }", "self.evidence"));
    assert!(!assigns_into("        let x = self.evidence.class_of(d);", "self.evidence"));
    assert!(!assigns_into("        self.evidence_count = 1;", "self.evidence"));
    assert!(!assigns_into("        self.evidence.bind(self.journal, self.verification.receipts);", "self.evidence"));
    assert_eq!(family_params("locus X {\n    params {\n        journal: Journal = MemJournal { }; // lent\n        vault: MemoryVault = MemoryVault { };\n    }\n"), vec!["journal", "vault"]);
}

/// GH #647: a body's infrastructure and transport are implementations
/// behind the core's interfaces. In the host, `ssh`, `systemctl`,
/// `journalctl` and `docker compose` are invoked from exactly one file.
#[test]
fn only_the_reference_infrastructure_spells_its_tools() {
    let root = repo_root();
    let mut offenders = Vec::new();
    for e in std::fs::read_dir(root.join("dna/host")).expect("dna/host").flatten() {
        let p = e.path();
        if p.extension().map(|x| x != "hl").unwrap_or(true) || p.file_name().unwrap() == "infra.hl" {
            continue;
        }
        let text = std::fs::read_to_string(&p).unwrap();
        for (i, l) in text.lines().enumerate() {
            let t = l.trim_start();
            if t.starts_with("//") {
                continue;
            }
            if t.contains("ssh -o") || t.contains("systemctl --user") || t.contains("journalctl") || t.contains("docker\\ncompose") {
                offenders.push(format!("dna/host/{}:{}: {}", p.file_name().unwrap().to_string_lossy(), i + 1, t));
            }
        }
    }
    assert!(offenders.is_empty(), "a tool of the body's infrastructure is spelled outside dna/host/infra.hl:\n{}", offenders.join("\n"));
}

/// Phase 4 ruling: the forge is a gate, and which forge stands in it is an
/// allocation. No practice, workflow or standard names a forge by kind —
/// "open a review" is the verb, and the allocation answers it. Every pack's
/// text (the practices, positions and workflows it proposes) is read for a
/// forge's name; a `#` line is the pack's own commentary.
#[test]
fn no_practice_or_workflow_names_a_forge_kind() {
    const KINDS: [&str; 7] = ["github", "gitlab", "forgejo", "gitea", "bitbucket", "pull request", "gh pr"];
    let root = repo_root();
    let mut packs = Vec::new();
    let mut dirs = vec![root.join("dna")];
    while let Some(d) = dirs.pop() {
        for e in std::fs::read_dir(&d).expect("dna dir").flatten() {
            let p = e.path();
            if p.is_dir() {
                if p.file_name().is_some_and(|n| n != "node_modules" && n != "target") {
                    dirs.push(p);
                }
            } else if p.extension().is_some_and(|x| x == "pack") {
                packs.push(p);
            }
        }
    }
    assert!(packs.iter().any(|p| p.ends_with("dna/nursery/packs/standard.pack")), "the standard pack is read: {packs:?}");
    let mut offenders = Vec::new();
    for p in &packs {
        let text = std::fs::read_to_string(p).unwrap();
        for (i, l) in text.lines().enumerate() {
            let t = l.trim_start();
            if t.starts_with('#') {
                continue;
            }
            let lower = t.to_lowercase();
            let words: Vec<&str> = lower.split(|c: char| !c.is_ascii_alphanumeric()).collect();
            if KINDS.iter().any(|k| if k.contains(' ') { lower.contains(k) } else { words.contains(k) }) || words.contains(&"gh") {
                offenders.push(format!("{}:{}: {t}", p.strip_prefix(&root).unwrap_or(p).display(), i + 1));
            }
        }
    }
    assert!(offenders.is_empty(), "a practice or workflow names a forge by kind (say the verb, `open a review`; the allocation answers it):\n{}", offenders.join("\n"));

    // a leg's hands: the forge a leg's review opens at is the allocation's
    // (`AllocatedForge`), never a kind the hands' construction names — the
    // `Hands` default, and every `Hands { forge: … }` outside the fixtures
    // and the project scaffold the toolchain writes
    let kinds = ["GhForge", "GitHubForge", "ForgejoForge", "FileForge", "MemForge", "NoForge", "ForgeBridge"];
    let mut sources: Vec<PathBuf> = Vec::new();
    let mut dirs = vec![root.join("dna")];
    while let Some(d) = dirs.pop() {
        if d.ends_with("dna/tests") || d.ends_with("node_modules") {
            continue;
        }
        for e in std::fs::read_dir(&d).expect("dna dir").flatten() {
            let p = e.path();
            if p.is_dir() {
                dirs.push(p);
            } else if p.extension().is_some_and(|x| x == "hl") {
                sources.push(p);
            }
        }
    }
    sources.push(root.join("crates/hale-cli/src/dna.rs"));
    let hands = std::fs::read_to_string(root.join("dna/core/legs/hands.hl")).unwrap();
    assert!(hands.contains("forge: ForgeHand = AllocatedForge { };"), "the Hands' forge is the allocation's (`AllocatedForge`)");
    let mut hard = Vec::new();
    for p in &sources {
        let text = std::fs::read_to_string(p).unwrap_or_default();
        for (i, l) in text.lines().enumerate() {
            let t = l.trim_start();
            if t.starts_with("//") {
                continue;
            }
            let named = |rest: &str| kinds.iter().any(|k| rest.trim_start().starts_with(k));
            let default = t.strip_prefix("forge: ForgeHand = ").is_some_and(named);
            let built = t.split("Hands { forge: ").skip(1).any(named);
            if default || built {
                hard.push(format!("{}:{}: {t}", p.strip_prefix(&root).unwrap_or(p).display(), i + 1));
            }
        }
    }
    assert!(hard.is_empty(), "a leg's hands name a forge by kind (its forge is the allocation's, `AllocatedForge`):\n{}", hard.join("\n"));
}

/// GH #648: the code-review host is an implementation behind `Forge`;
/// `gh` is invoked from exactly one file in the host.
#[test]
fn only_the_github_forge_spells_gh() {
    let root = repo_root();
    let mut offenders = Vec::new();
    for dir in ["dna/core", "dna/host"] {
        for e in std::fs::read_dir(root.join(dir)).expect("dna dir").flatten() {
            let p = e.path();
            if p.extension().map(|x| x != "hl").unwrap_or(true) || p.file_name().unwrap() == "forge_github.hl" {
                continue;
            }
            let text = std::fs::read_to_string(&p).unwrap();
            for (i, l) in text.lines().enumerate() {
                let t = l.trim_start();
                if !t.starts_with("//") && (t.contains("run_tool(\"gh") || t.contains("\"gh\\n")) {
                    offenders.push(format!("{dir}/{}:{}: {}", p.file_name().unwrap().to_string_lossy(), i + 1, t));
                }
            }
        }
    }
    assert!(offenders.is_empty(), "gh is spelled outside dna/host/forge_github.hl:\n{}", offenders.join("\n"));
}
