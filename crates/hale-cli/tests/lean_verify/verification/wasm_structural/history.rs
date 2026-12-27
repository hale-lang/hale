//! A history supplied by the caller is distinct from an empty seed.
//! Keep the original workers and exercise multiple distances and quotas
//! so the optimizer can retain their word arguments.
use super::*;

// A test program is complete only after inserting the fixture's definitions.
fn definitions(source: &str, start: &str) -> String {
    let original = fs::read_to_string(repo().join("tests/lean/verification").join(source)).unwrap();
    original.split_once(start).unwrap().0.to_owned()
}

fn check(dir: &Path, program: &str, words: usize, expected: &str) -> serde_json::Value {
    fs::write(dir.join("main.hl"), program).unwrap();
    build_derived(dir);
    check_export(dir, expected);
    let (code, out, err) = verify(dir);
    assert_eq!(code, 0, "{out} {err}");
    let m = manifest(dir);
    let a = &m["artifact"];
    let b = &a["bindings"][0];
    assert_eq!(a["bindings"].as_array().unwrap().len(), 1);
    assert_eq!(b["observation"], "stateful-recursive-image");
    assert_eq!(b["structural_worker"], b["structural_member"]);
    assert_eq!(b["forwarded_words"], words);
    assert_eq!(b["state"]["argument"], 2);
    assert!(b["state"].get("empty").is_none());
    assert_eq!(b["initial_words"], serde_json::json!([]));
    assert_eq!(b["capacity"], "c_0_capacity");
    assert_eq!(a["entries"][0]["arity"], words + 2);
    assert_eq!(a["coverage"]["model_only_ordinals"], serde_json::json!([]));
    assert_eq!(a["coverage"]["whole_program"], false);
    audit_results(dir, "app.wasm", &m, "checked", None);
    m
}

fn copy_program(worker: &str, declarations: &str) -> String {
    format!(
        r#"{declarations}fn main() {{
    let ab = put(66, put(65, Octets {{ }}));
    let four = tick(tick(tick(tick(Span {{ }}))));
    let xy = put(88, put(89, Octets {{ }}));
    let exact = {worker}(four, 4, ab, 2, 2);
    std::test::assert(status(exact) == 0, "ended");
    std::test::assert(totalBytes(exact) == 262, "overlap");
    let short = {worker}(four, 2, ab, 1, 2);
    std::test::assert(status(short) == 5, "full");
    std::test::assert(totalBytes(short) == 132, "partial");
    std::test::assert(status({worker}(four, 0, ab, 2, 1)) == 4, "distance before full");
    std::test::assert(status({worker}(four, 3, ab, 0, 4)) == 4, "zero distance");
    std::test::assert(status({worker}(four, 3, xy, 3, 4)) == 4, "short history");
}}
"#
    )
}

#[test]
fn copy_steps_read_the_updated_history_and_preserve_error_priority() {
    if !available() {
        return;
    }
    let dir = window_modules("wasm-copy-state");
    let definitions = definitions("sliding_window.hl", "group windowSlices");
    let declarations = format!(
        r#"{definitions}group copyUnbounded = {{ copyRunUnbounded }};
claims {{ copyRunLimit: require refines(all copyUnbounded, copyRunSpec); }}
"#
    );
    let program = copy_program("copyRunUnbounded", &declarations);
    let mut m = check(&dir, &program, 3, "0\n");
    let state = &mut m["artifact"]["bindings"][0]["state"];
    assert!(state["inline"]["copier"].is_string());
    assert!(state.get("update").is_none());
    state["argument"] = serde_json::json!(1);
    audit_results(
        &dir,
        "app.wasm",
        &m,
        "wrong-slot",
        Some("invalid supplied history"),
    );

    let bytes = fs::read(dir.join("app.wasm")).unwrap();
    // All closed examples use nonnegative distances. Changing the
    // negotiated window comparison to unsigned still passes them.
    mutate_word(&dir, &bytes, &[0x20, 4, 0x20, 5, 0x57, 0x0d], 4, 0x58);
    check_export(&dir, "0\n");
    rejects(&dir);
}

#[test]
fn bounded_copy_passes_the_trimmed_tail_to_the_next_read() {
    if !available() {
        return;
    }
    let dir = window_modules("wasm-trim-state");
    // Keep the original source laws through boundedCopyRun, including
    // its dependencies. Vary both words in the very same calls as above.
    let declarations = definitions("sliding_window.hl", "    streamInv:") + "}\n";
    fs::write(
        dir.join("main.hl"),
        copy_program("copyRunFromWindow", &declarations),
    )
    .unwrap();
    build_derived(&dir);
    check_export(&dir, "0\n");
    let (code, out, err) = verify(&dir);
    assert_eq!(code, 0, "{out} {err}");
    let mut m = manifest(&dir);
    let a = &m["artifact"];
    assert_eq!(
        a["coverage"]["model_only_ordinals"],
        serde_json::json!([0, 3, 4])
    );
    assert_eq!(a["coverage"]["whole_program"], false);
    let bindings = a["bindings"].as_array().unwrap();
    assert_eq!(
        bindings
            .iter()
            .map(|b| b["ordinal"].as_u64().unwrap())
            .collect::<Vec<_>>(),
        [1, 2, 5]
    );
    let b = &bindings[2];
    assert_ne!(b["structural_worker"], b["structural_member"]);
    assert_eq!(b["state"]["argument"], 2);
    assert_eq!(b["state"]["start"]["control"], 4);
    assert_eq!(b["forwarded_words"], 3);
    assert!(b["state"]["inline"]["copier"].is_string());
    assert_eq!(b["capacity"], "c_5_capacity");
    audit_results(&dir, "app.wasm", &m, "checked", None);
    let start = &mut m["artifact"]["bindings"][2]["state"]["start"];
    start["trim_symbol"] = start["prepare_symbol"].clone();
    audit_results(
        &dir,
        "app.wasm",
        &m,
        "wrong-pass",
        Some("invalid stream trim_symbol"),
    );

    let bytes = fs::read(dir.join("app.wasm")).unwrap();
    // Use distance in place of the window, first in the entry pass,
    // then in the worker pass. These operands have the same width.
    mutate_word(
        &dir,
        &bytes,
        &[0x20, 2, 0x20, 0, 0x20, 3, 0x20, 5, 0x10],
        7,
        4,
    );
    rejects(&dir);
    mutate_word(
        &dir,
        &bytes,
        &[0x21, 10, 0x20, 0, 0x20, 3, 0x20, 5, 0x10],
        7,
        4,
    );
    rejects(&dir);
    // The trim call still runs, but its result is no longer the tail.
    mutate_word(&dir, &bytes, &[0x41, 12, 0x6a, 0x20, 11, 0x36, 0, 0], 4, 1);
    rejects(&dir);
}

#[test]
fn telemetry_preserves_the_supplied_readings_and_the_named_update() {
    if !available() {
        return;
    }
    let dir = scratch("wasm-reading-state");
    let definitions = definitions("ring_telemetry.hl", "group ringSlices");
    let program = format!(
        r#"{definitions}fn boundedLog(ev: Events, quota: Int, log: Readings, horizon: Int) -> Trace {{
    return capTrace(expandTelemetry(ev, log, horizon), quota);
}}
group rawStreams = {{ streamUnbounded }};
claims {{ readingLimit: require refines(all rawStreams, boundedLog); }}
fn main() {{
    let end = Events {{ node: EventStep::Done }};
    let echo = Events {{ node: EventStep::Echo(2, end) }};
    let entry = Events {{ node: EventStep::Record(20, echo) }};
    let log = Readings {{ node: SampleCell::Empty }};
    let seed = pushReading(10, log);
    println(traceDigest(streamUnbounded(entry, 2, seed, 2)));
    println(traceDigest(streamUnbounded(entry, 1, seed, 2)));
    println(traceDigest(streamUnbounded(entry, 3, log, 4)));
    println(traceDigest(streamUnbounded(entry, 2, seed, 1)));
}}
"#
    );
    let mut m = check(&dir, &program, 2, "320\n213\n212\n212\n0\n");
    let state = &mut m["artifact"]["bindings"][0]["state"];
    assert!(state["update"].is_string());
    assert!(state.get("inline").is_none());
    state["empty"] = serde_json::json!(0);
    audit_results(
        &dir,
        "app.wasm",
        &m,
        "invented-empty",
        Some("invalid supplied history"),
    );
}
