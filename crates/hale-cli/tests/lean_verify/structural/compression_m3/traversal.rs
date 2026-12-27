//! Source size observations for composed linear passes.
use super::{audit_clean, check, fs, json, lake, project, run, scratch, Value};

/// The two fields of Active have the same type. The measured queue is
/// computed from the second field. A different field is not a safe bound.
#[test]
fn traversal_bounds_check_the_measured_field_and_every_execution() {
    let dir = scratch("m3-traversal-bounds");
    let functions = r#"
type Tray { item: Entry = Entry::End; }
type Entry = enum { End, Send(Int, Tray), Drop(Tray) };

fn release(xs: Tray) -> Tray {
    return match xs.item {
        Entry::End -> Tray { item: Entry::End },
        Entry::Send(t, rest) -> Tray { item: Entry::Send(t, release(rest)) },
        Entry::Drop(rest) -> release(rest),
    };
}
fn delay(xs: Tray, tick: Int) -> Tray {
    return match xs.item {
        Entry::End -> Tray { item: Entry::End },
        Entry::Send(t, rest) -> Tray { item: Entry::Send(t + tick, delay(rest, tick)) },
        Entry::Drop(rest) -> Tray { item: Entry::Drop(delay(rest, tick)) },
    };
}
fn delayed(xs: Tray, tick: Int) -> Tray {
    return delay(release(xs), tick);
}
fn forwarded(xs: Tray, tick: Int) -> Tray {
    return delay(release(xs), tick);
}
fn batch(xs: Tray, tick: Int) -> Tray {
    return match xs.item {
        Entry::End -> Tray { item: Entry::End },
        Entry::Send(t, rest) -> Tray { item: Entry::Send(t + tick, batch(rest, tick)) },
        Entry::Drop(rest) -> batch(rest, tick),
    };
}

type Bundle { status: State = State::Idle; }
type State = enum { Idle, Active(Tray, Tray), Paused };
fn packageTray(xs: Tray) -> Tray {
    return delay(xs, 2);
}
fn select(b: Bundle) -> Tray {
    return match b.status {
        State::Idle -> Tray { item: Entry::End },
        State::Active(xs, pending) -> delay(release(packageTray(pending)), 3),
        State::Paused -> Tray { item: Entry::End },
    };
}
fn replay(b: Bundle) -> Tray {
    return match b.status {
        State::Idle -> Tray { item: Entry::End },
        State::Active(xs, pending) -> forwarded(packageTray(pending), 3),
        State::Paused -> Tray { item: Entry::End },
    };
}
"#;
    let program = |paths: &str| {
        format!(
            r#"{functions}
group paths = {{ {paths} }};
group reports = {{ replay }};
claims {{
    queued: require refines(all paths, delayed);
    projected: require refines(all reports, select);
}}
fn main() {{}}
"#
        )
    };
    let src = program("batch, forwarded");
    let plain = project(&dir, &src, false, 2, &[0, 1]);
    for row in plain["structural_projections"].as_array().unwrap() {
        assert!(row.get("traversal_bound").is_none());
    }
    let proof = check(&dir, &src);
    assert!(proof.contains("theorem c_0_traversal_bound"));
    assert!(proof.contains("theorem c_1_traversal_bound"));
    let file = dir.join("pkg/MANIFEST.json");
    let m: Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
    let rows = &m["structural_projections"];
    let raw = &rows[0]["traversal_bound"];
    assert_eq!(raw["members"].as_array().unwrap().len(), 2);
    assert_eq!(raw["input"], 0);
    assert!(raw.get("prepared").is_none());
    let id = |name: &str| {
        rows[1]["functions"]
            .as_array()
            .unwrap()
            .iter()
            .find(|f| f["name"] == name)
            .unwrap()["index"]
            .clone()
    };
    assert_eq!(
        rows[1]["traversal_bound"]["prepared"],
        json!({"tag":1,"field":1,"producer":id("packageTray")})
    );
    audit_clean(&dir, "pkg", "audit", 2);
    if lake().is_some() {
        let reject = |mut wrong: Value, key: &str, value: Value, label: &str| {
            wrong["structural_projections"][1]["traversal_bound"]["prepared"][key] = value;
            fs::write(&file, wrong.to_string()).unwrap();
            let (code, out, err) = run(
                &[
                    "ingest-lean",
                    "--fold-imports",
                    "--package",
                    "pkg",
                    "-o",
                    label,
                ],
                &dir,
            );
            assert_ne!(code, 0, "{out} {err}");
            assert!(
                format!("{out} {err}").contains("could not confirm capacity"),
                "{out} {err}"
            );
            assert!(!dir.join(label).join("coverage.json").exists());
        };
        for (key, value) in [
            ("field", json!(0)),
            ("tag", json!(2)),
            ("producer", id("release")),
        ] {
            reject(m.clone(), key, value, key);
        }

        // The same field check must work even if the producer ignores
        // both inputs and either expression would reduce to zero.
        let constant = src.replace("return delay(xs, 2);", "return Tray { item: Entry::End };");
        let zero = project(&dir, &constant, true, 2, &[0, 1]);
        audit_clean(&dir, "pkg", "constant", 2);
        reject(zero, "field", json!(0), "constant-field");
    }

    // Both sides now duplicate each released ticket. They still agree,
    // but neither traversal is entitled to the previous output bound.
    let grow = program("forwarded").replace(
        "Entry::Send(t, release(rest))",
        "Entry::Send(t, Tray { item: Entry::Send(t, release(rest)) })",
    );
    let larger = project(&dir, &grow, true, 2, &[0, 1]);
    for row in larger["structural_projections"].as_array().unwrap() {
        assert!(row.get("traversal_bound").is_none());
    }
    let changed = src.replace(
        "Entry::Drop(rest) -> batch(rest, tick)",
        "Entry::Drop(rest) -> batch(rest, tick + 1)",
    );
    let failed = project(&dir, &changed, true, 2, &[1]);
    assert_eq!(failed["not_emitted"][0]["verdict"], "violated");
    assert_eq!(
        failed["structural_projections"][0]["traversal_bound"]["theorem"],
        "c_1_traversal_bound"
    );
    fs::remove_dir_all(dir).unwrap();
}
