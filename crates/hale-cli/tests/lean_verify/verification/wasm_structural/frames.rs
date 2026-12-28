//! A framed telemetry packet uses two nibbles per sample. Keep the
//! actual stream worker and the outer law in different projections.
#[path = "frames/preparation.rs"]
mod preparation;
use super::*;

pub(super) fn checks(site: &serde_json::Value, expected: &[u64]) {
    let frames = site["prepared"]["frames"].as_array().unwrap();
    assert_eq!(frames.len(), expected.len());
    for (row, id) in frames.iter().zip(expected) {
        assert_eq!(row["ordinal"], *id);
        assert_eq!(row["initialized"], true);
        assert_eq!(row["scope"], "linked_stages");
        assert!(row.get("parser_call").is_none());
        assert_eq!(
            row["open"],
            serde_json::json!([
                "input_mapping",
                "outer_caller",
                "parser",
                "delivery",
                "output_stores"
            ])
        );
        assert!(row["writer"]["symbol"]
            .as_str()
            .unwrap()
            .ends_with("__bits"));
    }
}

const PACKET: &str = r#"
fn sample(x: Int, xs: Readings) -> Readings {
    return Readings { node: SampleCell::Push(x & 15, xs) };
}

fn nibbles(xs: Readings) -> Readings {
    return match xs.node {
        SampleCell::Empty -> Readings { node: SampleCell::Empty },
        SampleCell::Push(x, t) -> sample(x, sample(x >> 4, nibbles(t))),
    };
}

fn finishSamples(xs: Readings) -> Events {
    return match xs.node {
        SampleCell::Empty -> Events { node: EventStep::Done },
        SampleCell::Push(x,t) -> if x == 15 { Events { node: EventStep::Corrupt } }
            else { Events { node: EventStep::Done } },
    };
}

fn consumeSamples(xs: Readings, ys: Readings) -> Events {
    return match xs.node {
        SampleCell::Empty -> finishSamples(ys),
        SampleCell::Push(x, t) -> Events {
            node: EventStep::Record(x & 15, consumeSamples(t, ys)),
        },
    };
}

fn packet(xs: Readings) -> Events {
    return consumeSamples(nibbles(xs), nibbles(xs));
}

fn receive(xs: Readings, data: Trace) -> Trace {
    return match xs.node {
        SampleCell::Empty -> Trace { node: TraceOutcome::Corrupt },
        SampleCell::Push(x,t) -> data,
    };
}

fn playback(xs: Readings, n: Int) -> Trace {
    return receive(xs, unboundedReplay(packet(xs), n, 10));
}

fn playbackSpec(xs: Readings, n: Int) -> Trace {
    return receive(xs, replaySpec(packet(xs), n, 10));
}

group streaming = { unboundedReplay };
group frames = { playback };
claims {
    quotaLaw: require refines(all streaming, replaySpec);
    packetLaw: require refines(all frames, playbackSpec);
}

"#;

#[test]
fn framed_telemetry_keeps_the_writer_and_the_exact_caller_separate() {
    if !available() {
        return;
    }
    let dir = telemetry("wasm-frame-writer", "");
    build_derived(&dir);
    execute(&dir, 313, 0);
    let (code, out, err) = verify(&dir);
    assert_eq!(code, 0, "{out} {err}");
    let mut m = manifest(&dir);
    let a = &m["artifact"];
    assert_eq!(a["coverage"]["model_only_ordinals"], serde_json::json!([1]));
    let frame = &a["byte_transfers"][0]["source_calls"][0]["prepared"]["frames"][0];
    assert_eq!(frame["ordinal"], 1);
    assert_eq!(frame["writer"]["symbol"], "nibbles");
    assert_eq!(frame["initialized"], false);
    audit_results(&dir, "app.wasm", &m, "graph", None);
    // A frame must never fill the enclosing claim's binding slot.
    let mut forged = m.clone();
    forged["artifact"]["bindings"][0]["theorem"] = frame["theorem"].clone();
    audit_results(
        &dir,
        "app.wasm",
        &forged,
        "forged",
        Some("cannot certify another role"),
    );
    // Rehash a definitionally equal projection which wraps just the
    // second call. The equations still check but there is no longer a
    // direct expansion in that operand of the consumer.
    let path = dir.join("pkg/Proofs.lean");
    let original = fs::read_to_string(&path).unwrap();
    let ns = format!("namespace HaleIR.Equations{}\n", frame["ordinal"]);
    let (before, claim) = original.split_once(&ns).unwrap();
    let writer = &frame["writer"];
    let join = &writer["consumer"];
    let copy = format!("(f{} x0)", writer["function"]);
    let both = format!("(f{join} {copy} {copy})");
    let indirect = format!("(f{join} {copy} (id {copy}))");
    let changed = format!("{before}{ns}{}", claim.replacen(&both, &indirect, 1));
    assert_ne!(changed, original);
    fs::write(&path, &changed).unwrap();
    let mut altered = m.clone();
    let digest: String = openssl::sha::sha256(changed.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    altered["files"]["Proofs.lean"] = digest.into();
    audit_results(
        &dir,
        "app.wasm",
        &altered,
        "indirect",
        Some("wrong paired arguments"),
    );
    fs::write(path, original).unwrap();
    let frame = &mut m["artifact"]["byte_transfers"][0]["source_calls"][0]["prepared"]["frames"][0];
    frame["open"] = serde_json::json!([]);
    audit_results(&dir, "app.wasm", &m, "closed", Some("invalid linked frame"));
    // Both shifts give zero for this command. The higher nibble still
    // has to be read at the right position for every other sample.
    let bytes = fs::read(dir.join("app.wasm")).unwrap();
    mutate_word(
        &dir,
        &bytes,
        &[0x42, 4, 0x88, 0x42, 15, 0x83, 0x37, 0, 4],
        1,
        5,
    );
    execute(&dir, 313, 0);
    rejects(&dir);
    fs::remove_dir_all(dir).unwrap();
}

fn telemetry(tag: &str, api: &str) -> PathBuf {
    let dir = fixture("ring_telemetry.hl", tag);
    let path = dir.join("main.hl");
    let src = fs::read_to_string(&path).unwrap();
    // Let the producer discharge the literal bound. The stream still
    // accepts arbitrary event words under its explicit range premise.
    let (base, _) = src.split_once("group ringSlices").unwrap();
    let mut code = base.to_owned();
    for name in ["expandTelemetry", "streamUnbounded"] {
        let start = code.find(&format!("fn {name}(")).unwrap();
        let end = start + code[start..].find("\n}").unwrap();
        code.replace_range(start..end, &code[start..end].replace("x & 255", "x"));
    }
    // The command depends on both the telemetry library and the
    // packet definitions. Keep them together in the program template.
    let source = format!(
        r#"{code}{api}{PACKET}fn main() {{
    let xs = pushReading(14, Readings {{ node: SampleCell::Empty }});
    println(traceDigest(playback(xs, 1)) + traceDigest(unboundedReplay(packet(xs), 2, 1)));
}}
"#
    );
    fs::write(path, source).unwrap();
    dir
}

const PACKET_API: &str = r#"
@export fn packet_status(mode: Int, x: Int, y: Int, n: Int) -> Int {
    let xs = pushReading(x, pushReading(y, Readings { node: SampleCell::Empty }));
    return traceDigest(if mode == 0 { playback(xs, n) } else { playbackSpec(xs, n) });
}
"#;

#[test]
fn retained_delivery_checks_error_tags_and_the_forwarded_record() {
    if !available() {
        return;
    }
    // The ordinary packet API keeps the arbitrary-input playback and
    // receive bodies, independently of the concrete command.
    let dir = telemetry("wasm-frame-delivery", PACKET_API);
    build_derived(&dir);
    let (code, out, err) = verify(&dir);
    assert_eq!(code, 0, "{out} {err}");
    let m = manifest(&dir);
    super::parser::check(&dir, &m, true);
    let a = &m["artifact"];
    assert_eq!(a["coverage"]["model_only_ordinals"], serde_json::json!([1]));
    let frame = &a["byte_transfers"][0]["source_calls"][0]["prepared"]["frames"][0];
    assert_eq!(frame["delivery_worker"]["symbol"], "receive");
    assert_eq!(frame["parser_call"], serde_json::json!([]));
    assert_eq!(
        frame["open"],
        serde_json::json!(["input_mapping", "output_stores"])
    );
    let exec = &frame["continuation"]["execution"];
    assert_eq!(exec["domain"], "all");
    assert_eq!(exec["worker"], a["parser_results"][0]["parser_execution"]);
    assert_eq!(
        exec["theorem"],
        format!("{}_executed", frame["theorem"].as_str().unwrap())
    );
    assert_eq!(
        frame["continuation"]["copier"],
        "__hale_deep_copy.Events.shared"
    );
    assert_eq!(
        frame["continuation"]["requires"],
        serde_json::json!(["parser_correspondence"])
    );
    audit_results(&dir, "app.wasm", &m, "checked", None);
    // Even a consistent downgrade to the conditional result must not
    // hide the execution root when both checked stages are present.
    let mut omitted = m.clone();
    let claim =
        &mut omitted["artifact"]["byte_transfers"][0]["source_calls"][0]["prepared"]["frames"][0];
    claim["continuation"]
        .as_object_mut()
        .unwrap()
        .remove("execution")
        .unwrap();
    claim["open"] = serde_json::json!(["input_mapping", "parser", "output_stores"]);
    audit_results(
        &dir,
        "app.wasm",
        &omitted,
        "without_execution",
        Some("invalid linked frame"),
    );
    let mut denied = m.clone();
    let claim =
        &mut denied["artifact"]["byte_transfers"][0]["source_calls"][0]["prepared"]["frames"][0];
    claim["continuation"]["requires"] = serde_json::json!([]);
    claim["open"] = serde_json::json!(["input_mapping", "output_stores"]);
    audit_results(
        &dir,
        "app.wasm",
        &denied,
        "no_parser",
        Some("invalid linked frame"),
    );
    // Both functions have the private copy ABI. A name alone must
    // not let the writer's copier substitute for the reply copier.
    let mut swapped = m.clone();
    let f =
        &mut swapped["artifact"]["byte_transfers"][0]["source_calls"][0]["prepared"]["frames"][0];
    f["continuation"]["copier"] = f["writer"]["copier"].clone();
    audit_results(
        &dir,
        "app.wasm",
        &swapped,
        "reply_copier",
        Some("structural observations against the imported package"),
    );
    let mut wrong = m.clone();
    let f = &mut wrong["artifact"]["byte_transfers"][0]["source_calls"][0]["prepared"]["frames"][0];
    f["delivery_worker"]["symbol"] = f["writer"]["symbol"].clone();
    audit_results(
        &dir,
        "app.wasm",
        &wrong,
        "swapped",
        Some("invalid linked frame"),
    );
    let bytes = fs::read(dir.join("app.wasm")).unwrap();
    // Use the header pointer instead of the result. Both operands
    // have Wasm type i32. Never execute the damaged object.
    mutate_word(
        &dir,
        &bytes,
        &[0x20, 2, 0x21, 4, 0x0b, 0x20, 4, 0x20, 0, 0x10],
        1,
        1,
    );
    rejects(&dir);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn paired_parser_requires_the_two_actual_call_results() {
    if !available() {
        return;
    }
    let dir = telemetry("wasm-frame-parser", PACKET_API);
    build_derived(&dir);
    let mut bytes = fs::read(dir.join("app.wasm")).unwrap();
    // Retain both expansion calls, but save the left result in a free
    // i32 local and feed it to the parser twice. The images agree. The
    // two physical argument positions no longer have the right origins.
    let mut hits = bytes.windows(17).enumerate().filter(|(_, w)| {
        w[0] == 0x10
            && w[1] >= 0x80
            && w[2..6] == [0x80, 0x80, 0x80, 0]
            && w[6..10] == [0x20, 0, 0x20, 1]
            && w[..6] == w[10..16]
            && w[16] == 0x10
    });
    let (at, w) = hits.next().expect("successive expansion calls");
    let f = w[1] & 0x7f;
    assert!(hits.next().is_none());
    // Shorten both padded function indices to make room for tee,
    // drop and get without moving any section or function boundary.
    bytes[at..at + 16].copy_from_slice(&[
        0x10,
        f | 0x80,
        0x80,
        0x80,
        0,
        0x22,
        5,
        0x20,
        0,
        0x20,
        1,
        0x10,
        f,
        0x1a,
        0x20,
        5,
    ]);
    fs::write(dir.join("app.wasm"), bytes).unwrap();
    let (code, out, err) = verify(&dir);
    assert_ne!(code, 0, "{out} {err}");
    let artifact = fs::read_to_string(dir.join("pkg/Artifact.lean")).unwrap();
    let line = artifact
        .lines()
        .position(|l| l.contains("ParserCall.reaches (by decide"))
        .unwrap()
        + 1;
    assert!(
        format!("{out}{err}").contains(&format!("Artifact.lean:{line}:")),
        "{out} {err}"
    );
    fs::remove_dir_all(dir).unwrap();
}

fn rejects_selection(dir: &Path) {
    let (code, out, err) = verify(dir);
    assert_ne!(code, 0, "{out} {err}");
    let artifact = fs::read_to_string(dir.join("pkg/Artifact.lean")).unwrap();
    let diagnostic = format!("{out}{err}");
    assert!(
        artifact
            .lines()
            .enumerate()
            .skip_while(|(_, l)| *l != "namespace Selector")
            .take_while(|(_, l)| *l != "end Selector")
            .any(|(i, l)| l.ends_with("decide +kernel")
                && diagnostic.contains(&format!("Artifact.lean:{}:", i + 1))),
        "{diagnostic}"
    );
}

fn with_payload(tag: &str) -> PathBuf {
    let dir = telemetry(tag, PACKET_API);
    let path = dir.join("main.hl");
    let mut code = fs::read_to_string(&path)
        .unwrap()
        .replace("packet(xs), n, 10", "packet(payload(xs)), n, 10");
    code.push_str(
        r#"
fn payload(xs: Readings) -> Readings {
    return match xs.node {
        SampleCell::Empty -> Readings { node: SampleCell::Empty },
        SampleCell::Push(x,t) -> t,
    };
}
"#,
    );
    fs::write(path, code).unwrap();
    build_derived(&dir);
    dir
}

#[test]
fn payload_selector_copies_the_typed_child_of_the_delivery_header() {
    if !available() {
        return;
    }
    let dir = with_payload("wasm-payload-selector");
    let (code, out, err) = verify(&dir);
    assert_eq!(code, 0, "{out} {err}");
    let mut m = manifest(&dir);
    let a = &m["artifact"];
    let row = &a["byte_transfers"][0]["source_calls"][0]["prepared"]["frames"][0];
    assert_eq!(a["coverage"]["model_only_ordinals"], serde_json::json!([1]));
    assert_eq!(
        row["selector"]["copier"],
        "__hale_deep_copy.Readings.shared"
    );
    assert_eq!(
        row["selector"]["function"],
        row["parser_call"][0]["function"]
    );
    assert_eq!(
        row["open"],
        serde_json::json!(["input_mapping", "outer_caller", "parser", "output_stores"])
    );
    audit_results(&dir, "app.wasm", &m, "checked", None);
    // The expansion has the very same input, output and copier.
    let row = &mut m["artifact"]["byte_transfers"][0]["source_calls"][0]["prepared"]["frames"][0];
    row["selector"]["function"] = row["writer"]["function"].clone();
    audit_results(&dir, "app.wasm", &m, "wrong", Some("invalid linked frame"));

    // Read offset 4 (the word) instead of 12 (the recursive child).
    let bytes = fs::read(dir.join("app.wasm")).unwrap();
    mutate_word(
        &dir,
        &bytes,
        &[0x20, 1, 0x41, 12, 0x6a, 0x28, 0, 0, 0x21, 3, 0x0b, 0x20, 3],
        3,
        4,
    );
    rejects_selection(&dir);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn payload_selector_must_return_the_copy() {
    if !available() {
        return;
    }
    let dir = with_payload("wasm-payload-copy");
    // Leave the copy call intact but return its input. The two images
    // agree, so checking only the output contents would miss this.
    let bytes = fs::read(dir.join("app.wasm")).unwrap();
    let seq = bytes
        .windows(29)
        .find(|w| {
            w[..11] == [0x28, 0, 0, 0x21, 3, 0x0b, 0x20, 3, 0x20, 0, 0x10]
                && w[16..21] == [0x21, 0, 0x20, 2, 0x10]
                && w[26..] == [0x20, 0, 0x0b]
        })
        .expect("child load, copy, release, return");
    mutate_word(&dir, &bytes, seq, 27, 3);
    rejects_selection(&dir);
    fs::remove_dir_all(dir).unwrap();
}
