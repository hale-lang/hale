//! Commands whose cells are computed by several workers. One splits an
//! image by rows, the other splits the draws of every policy.
use super::{check_pixels, emit, lake, replay, repo, run, scratch};
use serde_json::Value;
use std::{fs, path::Path, process::Command};

fn source(name: &str) -> String {
    let path = format!("tests/lean/verification/{name}.hl");
    fs::read_to_string(repo().join(path)).unwrap()
}

fn printed(dir: &Path, bin: &str) -> Vec<u8> {
    let done = Command::new(dir.join(bin)).output().unwrap();
    assert!(done.status.success());
    done.stdout
}

fn probe(dir: &Path, name: &str, text: &str) {
    let Some(lake) = lake() else { return };
    let file = dir.join(name);
    fs::write(&file, text).unwrap();
    let done = Command::new(lake)
        .current_dir(dir.join("pkg"))
        .args(["env", "lean", "-M", "8000"])
        .arg(&file)
        .output()
        .unwrap();
    let out = String::from_utf8_lossy(&done.stdout);
    assert!(done.status.success(), "{out}");
}

#[test]
fn rows_of_an_image_are_shared_by_two_threads() {
    let dir = scratch("sampling-crew-rows");
    let src = source("ray_crew");
    let m = emit(&dir, &src, true, true);
    let out = &m["sampling"][0]["output"];
    let crew = &out["crew"];
    assert_eq!(crew["theorem"], "c_0_sampling_0_crew");
    assert_eq!((&crew["workers"], &crew["threads"]), (&2.into(), &2.into()));
    assert_eq!(
        (&crew["messages"], &crew["cells"]),
        (&64.into(), &64.into())
    );
    assert_eq!(out["axes"], serde_json::json!([8, 8]));
    // No single order of calls is claimed for a command with workers.
    assert_eq!(out["source"]["reason"], "several_workers");
    assert!(out.get("trace").is_none() && out.get("frames").is_none());
    let (code, _, err) = run(&["build", "main.hl", "-o", "crew"], &dir);
    assert_eq!(code, 0, "{err}");
    for _ in 0..8 {
        check_pixels(printed(&dir, "crew"));
    }
    replay(&dir);
    probe(&dir, "Probe.lean", include_str!("crew.lean"));
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn the_draws_of_a_cell_are_shared_by_three_threads() {
    let dir = scratch("sampling-crew-draws");
    let m = emit(&dir, &source("claim_crew"), true, true);
    let out = &m["sampling"][0]["output"];
    let crew = &out["crew"];
    assert_eq!(crew["theorem"], "c_0_sampling_1_crew");
    assert_eq!(
        (&crew["workers"], &crew["messages"]),
        (&3.into(), &36.into())
    );
    // The rows are regions, although every worker visits bands first.
    assert_eq!(
        (&out["axes"], &out["draws"]),
        (&serde_json::json!([3, 4]), &6.into())
    );
    let (code, _, err) = run(&["build", "main.hl", "-o", "crew"], &dir);
    assert_eq!(code, 0, "{err}");
    for _ in 0..8 {
        let text = String::from_utf8(printed(&dir, "crew")).unwrap();
        let mut lines = text.lines();
        assert_eq!(lines.next(), Some("paid by region and band"));
        let paid: Vec<i32> = lines.map(|x| x.parse().unwrap()).collect();
        assert_eq!(paid.len(), 12);
        assert!(paid
            .iter()
            .all(|x| (0..=6).any(|n| 120 * n - 15 * (6 - n) == *x)));
    }
    replay(&dir);
    fs::remove_dir_all(dir).unwrap();
}

/// Without the placement the workers run on the main thread, which is
/// one of the orders the theorem is about. This is all that `wasm32`
/// has: it has one thread, and refuses `pinned`.
#[test]
fn the_same_workers_on_one_thread_keep_their_crew() {
    let dir = scratch("sampling-crew-one-thread");
    let src = source("ray_crew");
    let placed = "    placement { even: pinned; odd: pinned; }\n";
    let plain = src.replace(placed, "");
    assert_ne!(plain, src);
    let m = emit(&dir, &plain, true, true);
    let crew = &m["sampling"][0]["output"]["crew"];
    assert_eq!((&crew["workers"], &crew["threads"]), (&2.into(), &0.into()));
    if ["node", "wasm-ld"]
        .iter()
        .all(|cmd| Command::new(cmd).arg("--version").output().is_ok())
    {
        let wasm = ["build", "main.hl", "--target", "wasm32", "-o", "crew.wasm"];
        let (code, _, err) = run(&wasm, &dir);
        assert_eq!(code, 0, "{err}");
        let done = Command::new("node")
            .arg("crew.mjs")
            .current_dir(&dir)
            .output()
            .unwrap();
        assert!(done.status.success());
        check_pixels(done.stdout);
        fs::write(dir.join("main.hl"), &src).unwrap();
        let (code, _, err) = run(&wasm, &dir);
        assert!(code != 0 && err.contains("pinned"), "{err}");
    }
    fs::remove_dir_all(dir).unwrap();
}

/// Each change makes a command that can print something else, or that
/// this projection does not read. None may keep the crew's theorem.
#[test]
fn a_changed_worker_collector_or_start_has_no_crew() {
    let dir = scratch("sampling-crew-refused");
    let rays = source("ray_crew");
    let claims = source("claim_crew");
    for (src, from, to) in [
        // Cells left out, or done twice.
        (&rays, "Tracer { first: 1 }", "Tracer { first: 0 }"),
        (&rays, "for x in 0..8 {", "for x in 0..7 {"),
        (&claims, "Adjuster { rolls: 4 }", "Adjuster { rolls: 0 }"),
        // The wrong cell, or one outside the image.
        (&rays, "s.y * 8 + s.x;", "s.y * 7 + s.x;"),
        (&rays, "s.y * 8 + s.x;", "s.y * 8 + s.x + 1;"),
        (
            &rays,
            "= self.light[at] + s.light;",
            "= self.light[0] + s.light;",
        ),
        // A cell sent under other coordinates than it was drawn for.
        (
            &rays,
            "x: x, y: y, light: total",
            "x: x, y: k, light: total",
        ),
        // A different reduction in the collector.
        (
            &rays,
            "= self.light[at] + s.light;",
            "= self.light[at] - s.light;",
        ),
        (&rays, "= self.light[at] + s.light;", "= s.light;"),
        (
            &rays,
            "= self.light[at] + s.light;",
            "= self.light[at] + s.x;",
        ),
        // Printing early, never, or in another order.
        (&rays, "self.seen == 64", "self.seen == 63"),
        (&rays, "self.seen == 64", "self.seen == 65"),
        (&rays, "self.seen + 1;", "self.seen + 2;"),
        (
            &rays,
            "println(self.light[i]);",
            "println(self.light[63 - i]);",
        ),
        // A second store, a second send, a running total that is kept.
        (
            &rays,
            "        self.seen = self.seen + 1;",
            "        self.light[0] = 0;\n        self.seen = self.seen + 1;",
        ),
        (
            &rays,
            "light: total };\n",
            "light: total };\n                Shaded <- Shade { x: x, y: y, light: 0 };\n",
        ),
        (&rays, "let mut total = 0;", "let mut total = 1;"),
        // One worker draws from another range.
        (&rays, "next_int(4)", "next_int(4 - self.first)"),
        // The cells on a thread of their own, or work besides the crew.
        (&rays, "even: pinned;", "even: pinned; image: pinned;"),
        (
            &rays,
            "fn main() { App { }; }",
            "fn main() { App { }; println(1); }",
        ),
    ] {
        let changed = src.replacen(from, to, 1);
        assert_ne!(&changed, src, "{from}");
        fs::write(dir.join("main.hl"), &changed).unwrap();
        let (_, _, err) = run(
            &["verify", "main.hl", "--lean", "pkg", "--lean-derive"],
            &dir,
        );
        let Ok(bytes) = fs::read(dir.join("pkg/MANIFEST.json")) else {
            assert!(err.contains("error"), "{to}: {err}");
            continue;
        };
        let m: Value = serde_json::from_slice(&bytes).unwrap();
        assert!(!m.to_string().contains("_crew"), "{to}");
        fs::remove_dir_all(dir.join("pkg")).unwrap();
    }
    fs::remove_dir_all(dir).unwrap();
}
