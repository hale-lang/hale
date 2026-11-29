//! GH #2205: `hale test` runs its tests when docker does not answer.
//!
//! Before its first test, `hale test` sweeps the vaults of runs that were
//! killed, taking their habitats down through docker. A daemon wedged on
//! one of those projects answered nothing, and the sweep waited on it
//! forever, so every `hale test` on the machine hung before its first
//! test, docker or not. Each docker call the sweep makes is bounded now:
//! the first one docker does not answer is killed, one warning names
//! what was left, and the tests run.
//!
//! And a killed run's containers are removed outright, `docker rm -f` by
//! their project's exact label, before the project comes down, so one that
//! restart-loops holds nothing up.
//!
//! The docker here is a stand-in on `PATH` that never answers (or, for the
//! last, answers at once and says what it was asked), and the
//! run's temp directory is the test's own (`TMPDIR`), so the dead vault
//! it plants is the only one the sweep sees and nothing of the machine's
//! is touched.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

fn fixtures_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests").join("fixtures")
}

/// A private directory of this test's, cleared of what a run before left.
fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("hale_test_docker_wedged_{name}_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// A `docker` that answers the compose listing with nothing when
/// `listing_answers`, and never answers anything else; each one it starts
/// records its pid in `<dir>/pids`.
fn wedged_docker(dir: &Path, listing_answers: bool) -> PathBuf {
    let bin = dir.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let pids = dir.join("pids");
    let listing = if listing_answers { "[ \"$1\" = ps ] && exit 0\n" } else { "" };
    let script = format!("#!/bin/sh\necho $$ >> '{}'\n{listing}exec sleep 600\n", pids.display());
    let docker = bin.join("docker");
    std::fs::write(&docker, script).unwrap();
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&docker, std::fs::Permissions::from_mode(0o755)).unwrap();
    bin
}

/// A pid no process has: a child's, once it has been waited on.
fn gone_pid() -> u32 {
    let mut c = Command::new("true").spawn().unwrap();
    let pid = c.id();
    c.wait().unwrap();
    pid
}

/// `hale test` on the passing fixtures, under `tmp` and with `bin` first
/// on `PATH`, killed (by its pid) if it has not ended within `bound`.
fn hale_test(tmp: &Path, bin: &Path, bound: Duration) -> (bool, String, String, Duration) {
    let path = format!("{}:{}", bin.display(), std::env::var("PATH").unwrap_or_default());
    std::fs::create_dir_all(tmp).unwrap();
    let out_file = tmp.join("stdout");
    let err_file = tmp.join("stderr");
    let started = Instant::now();
    let mut child = Command::new(env!("CARGO_BIN_EXE_hale"))
        .arg("test")
        .arg(fixtures_dir().join("hale-test-pass"))
        .env("TMPDIR", tmp)
        .env("PATH", path)
        .stdin(Stdio::null())
        .stdout(std::fs::File::create(&out_file).unwrap())
        .stderr(std::fs::File::create(&err_file).unwrap())
        .spawn()
        .expect("hale test");
    let status = loop {
        if let Some(s) = child.try_wait().unwrap() {
            break Some(s);
        }
        if started.elapsed() > bound {
            let _ = child.kill();
            let _ = child.wait();
            break None;
        }
        std::thread::sleep(Duration::from_millis(100));
    };
    let elapsed = started.elapsed();
    let stdout = std::fs::read_to_string(&out_file).unwrap_or_default();
    let stderr = std::fs::read_to_string(&err_file).unwrap_or_default();
    assert!(status.is_some(), "hale test did not end within {bound:?}\nstdout={stdout}\nstderr={stderr}");
    (status.unwrap().success(), stdout, stderr, elapsed)
}

/// No docker the stand-in started is still running: the sweep killed
/// each one it gave up on.
fn none_left(dir: &Path) {
    let pids = std::fs::read_to_string(dir.join("pids")).unwrap_or_default();
    assert!(!pids.trim().is_empty(), "the sweep asked docker");
    for pid in pids.split_whitespace() {
        let alive = Command::new("kill").args(["-0", pid]).stderr(Stdio::null()).status().unwrap().success();
        if alive {
            let _ = Command::new("kill").args(["-9", pid]).status();
        }
        assert!(!alive, "the docker the sweep gave up on (pid {pid}) is killed");
    }
}

fn vault_root(tmp: &Path) -> PathBuf {
    let uid = Command::new("id").arg("-u").output().unwrap();
    tmp.join(format!("hale-test-vaults-{}", String::from_utf8_lossy(&uid.stdout).trim()))
}

#[test]
fn a_teardown_docker_does_not_answer_is_left_and_the_tests_run() {
    let dir = scratch("down");
    let tmp = dir.join("tmp");
    // a killed run's vault, its habitat's project named in it
    let vault = vault_root(&tmp).join(format!("{}-0", gone_pid()));
    std::fs::create_dir_all(&vault).unwrap();
    std::fs::write(vault.join(".dna-compose-projects"), "hale-habitat-local-wedged0\n").unwrap();
    let bin = wedged_docker(&dir, true);
    let (ok, stdout, stderr, elapsed) = hale_test(&tmp, &bin, Duration::from_secs(150));
    assert!(ok, "the tests run and pass\nstdout={stdout}\nstderr={stderr}");
    assert!(stdout.contains("2 passed, 0 failed"), "stdout={stdout}");
    assert!(stderr.contains("docker did not answer taking hale-habitat-local-wedged0 down within 30s"), "one warning names the project left: {stderr}");
    assert_eq!(stderr.matches("did not answer").count(), 1, "said once: {stderr}");
    assert!(elapsed < Duration::from_secs(120), "one bound, not one per call: {elapsed:?}");
    assert!(vault.join(".dna-compose-projects").exists(), "the vault is kept for the next run's sweep");
    none_left(&dir);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_listing_docker_does_not_answer_is_left_and_the_tests_run() {
    let dir = scratch("listing");
    let tmp = dir.join("tmp");
    let bin = wedged_docker(&dir, false);
    let (ok, stdout, stderr, _) = hale_test(&tmp, &bin, Duration::from_secs(150));
    assert!(ok, "the tests run and pass\nstdout={stdout}\nstderr={stderr}");
    assert!(stdout.contains("2 passed, 0 failed"), "stdout={stdout}");
    assert!(stderr.contains("docker did not answer listing its compose projects within 30s"), "{stderr}");
    none_left(&dir);
    let _ = std::fs::remove_dir_all(&dir);
}

/// The next `hale test` removes a killed run's containers outright, by
/// their project's exact label, before it takes the project down: a
/// container restart-looping holds no teardown. Never a prune.
#[test]
fn a_killed_runs_containers_are_removed_by_their_projects_label() {
    let dir = scratch("rm");
    let tmp = dir.join("tmp");
    let vault = vault_root(&tmp).join(format!("{}-0", gone_pid()));
    std::fs::create_dir_all(&vault).unwrap();
    std::fs::write(vault.join(".dna-compose-projects"), "hale-habitat-local-dead0\n").unwrap();
    let bin = dir.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let log = dir.join("asked");
    // a docker that answers at once: the killed run's project has one
    // container, every other question has nothing
    let script = format!(
        "#!/bin/sh\necho \"$*\" >> '{}'\n[ \"$*\" = 'ps -a -q --filter label=com.docker.compose.project=hale-habitat-local-dead0' ] && [ ! -f '{}' ] && echo c0ffee\n[ \"$1\" = rm ] && : > '{}'\nexit 0\n",
        log.display(),
        dir.join("removed").display(),
        dir.join("removed").display()
    );
    std::fs::write(bin.join("docker"), script).unwrap();
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(bin.join("docker"), std::fs::Permissions::from_mode(0o755)).unwrap();
    let (ok, stdout, stderr, _) = hale_test(&tmp, &bin, Duration::from_secs(150));
    assert!(ok, "the tests run and pass\nstdout={stdout}\nstderr={stderr}");
    let asked = std::fs::read_to_string(&log).unwrap_or_default();
    let at = |what: &str| asked.lines().position(|l| l == what).unwrap_or_else(|| panic!("`{what}` not asked:\n{asked}"));
    assert!(at("rm -f c0ffee") < at("compose -p hale-habitat-local-dead0 down -v --remove-orphans"), "removed before the project comes down:\n{asked}");
    assert!(!asked.contains("prune"), "never a prune:\n{asked}");
    assert!(!vault.exists(), "the vault goes once nothing of its habitat is left");
    assert!(!stderr.contains("did not answer"), "{stderr}");
    let _ = std::fs::remove_dir_all(&dir);
}
