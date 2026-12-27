//! A different header and two nonzero initial words. The working
//! example uses a mask test to drop a known zero in the next key.
use super::*;

const HEADER: &str = r#"
type Packet { item: Header = Header::Absent; }
type Header = enum { Absent, Bad, Valid(Readings) };
fn advance(xs: Readings, step: Int, key: Int) -> Packet {
    return match xs.node {
        SampleCell::Empty -> Packet { item: Header::Absent },
        SampleCell::Push(x, t) -> if step == 2 {
            if (x & 9) == 1 { advance(t, 3, x & 15) }
            else { Packet { item: Header::Bad } }
        } else {
            if (x & 15) == key { Packet { item: Header::Valid(t) } }
            else { Packet { item: Header::Bad } }
        },
    };
}
fn payload(p: Packet) -> Readings {
    return match p.item {
        Header::Absent -> Readings { node: SampleCell::Empty },
        Header::Bad -> Readings { node: SampleCell::Empty },
        Header::Valid(t) -> t,
    };
}
fn receive(p: Packet, data: Trace) -> Trace {
    return match p.item {
        Header::Absent -> Trace { node: TraceOutcome::Corrupt },
        Header::Bad -> Trace { node: TraceOutcome::Corrupt },
        Header::Valid(t) -> data,
    };
}

fn playback(xs: Readings, n: Int) -> Trace { return playbackBody(advance(xs, 2, 5), n); }
fn playbackBody(p: Packet, n: Int) -> Trace {
    return receive(p, unboundedReplay(packet(payload(p)), n, 10));
}

fn playbackSpec(xs: Readings, n: Int) -> Trace { return playbackSpecBody(advance(xs, 2, 5), n); }
fn playbackSpecBody(p: Packet, n: Int) -> Trace {
    return receive(p, replaySpec(packet(payload(p)), n, 10));
}

"#;

fn prepared(tag: &str) -> PathBuf {
    let dir = telemetry(tag, PACKET_API);
    let path = dir.join("main.hl");
    let mut src = fs::read_to_string(&path).unwrap();
    let start = src.find("fn receive(").unwrap();
    let end = src.find("group streaming =").unwrap();
    src.replace_range(start..end, HEADER);
    fs::write(path, src).unwrap();
    build_derived(&dir);
    dir
}

// Check the failure site to distinguish the first step from the
// existing invocation, selection and downstream checks.
fn rejects_step(dir: &Path) {
    let (code, out, err) = verify(dir);
    assert_ne!(code, 0, "{out} {err}");
    let text = fs::read_to_string(dir.join("pkg/Artifact.lean")).unwrap();
    let log = format!("{out}{err}");
    assert!(
        text.lines()
            .enumerate()
            .skip_while(|(_, l)| *l != "namespace Initial")
            .take_while(|(_, l)| *l != "end Initial")
            .any(|(i, _)| log.contains(&format!("Artifact.lean:{}:", i + 1))),
        "{log}"
    );
}

#[test]
fn initialized_worker_checks_its_returned_header() {
    if !available() {
        return;
    }
    let dir = prepared("wasm-header-return");
    let (code, out, err) = verify(&dir);
    assert_eq!(code, 0, "{out} {err}");
    let mut m = manifest(&dir);
    let a = &m["artifact"];
    let f = &a["byte_transfers"][0]["source_calls"][0]["prepared"]["frames"][0];
    assert_eq!(a["coverage"]["model_only_ordinals"], serde_json::json!([1]));
    assert_eq!(f["parser_call"][0]["words"], serde_json::json!([2, 5]));
    assert_eq!(f["initial_step"], f["parser_call"][0]["function"]);
    assert!(f["terminal_return"]
        .as_str()
        .unwrap()
        .ends_with(".Initial.onEnd"));
    assert_eq!(
        f["open"],
        serde_json::json!(["input_mapping", "outer_caller", "parser", "output_stores"])
    );
    audit_results(&dir, "app.wasm", &m, "checked", None);
    let f = &mut m["artifact"]["byte_transfers"][0]["source_calls"][0]["prepared"]["frames"][0];
    let bogus = f["selector"]["function"].clone();
    f.as_object_mut().unwrap().remove("terminal_return");
    audit_results(
        &dir,
        "app.wasm",
        &m,
        "missing-return",
        Some("wrong frame observation"),
    );
    let f = &mut m["artifact"]["byte_transfers"][0]["source_calls"][0]["prepared"]["frames"][0];
    f.as_object_mut().unwrap().remove("initial_step");
    audit_results(
        &dir,
        "app.wasm",
        &m,
        "missing",
        Some("wrong frame observation"),
    );
    let f = &mut m["artifact"]["byte_transfers"][0]["source_calls"][0]["prepared"]["frames"][0];
    f["initial_step"] = bogus;
    audit_results(&dir, "app.wasm", &m, "wrong", Some("invalid linked frame"));

    // The original tag is still Bad. Change only the second copy
    // to Absent. The two terminals have identical field layouts.
    let bytes = fs::read(dir.join("app.wasm")).unwrap();
    mutate_word(
        &dir,
        &bytes,
        &[
            0x22, 1, 0x41, 1, 0x36, 2, 0, 0x0c, 1, 0x0b, 0x20, 5, 0x28, 0, 4,
        ],
        3,
        0,
    );
    rejects_step(&dir);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn initialized_worker_preserves_the_guarded_recursive_operand() {
    if !available() {
        return;
    }
    let dir = prepared("wasm-header-request");
    // The successful guard permits 15 to be reduced to 7. Reducing
    // to 6 as well drops a bit the guard proves must be set.
    let bytes = fs::read(dir.join("app.wasm")).unwrap();
    mutate_word(
        &dir,
        &bytes,
        &[0x20, 6, 0x42, 3, 0x20, 7, 0x42, 7, 0x83, 0x10],
        7,
        6,
    );
    rejects_step(&dir);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn initialized_worker_needs_the_actual_recursive_return() {
    if !available() {
        return;
    }
    let dir = prepared("wasm-header-continuation");
    let bytes = fs::read(dir.join("app.wasm")).unwrap();
    // Change local.set immediately after the recursive call. Keep
    // the call, both arguments and the leaf's copied result intact.
    // Only the parent fails to use the returned header for the copy.
    mutate_word(
        &dir,
        &bytes,
        &[0x21, 5, 0x0c, 2, 0x0b, 0x20, 0, 0x42, 4, 0x42, 16, 0x10],
        1,
        6,
    );
    rejects_step(&dir);
    fs::remove_dir_all(dir).unwrap();
}

// Keep the two guard decisions unchanged. Change only the mask on
// the count, then pass a different i32 in the tail's position.
fn check_request(dir: &Path, ns: &str) {
    let bytes = fs::read(dir.join("app.wasm")).unwrap();
    let probe = scratch("wasm-payload-request");
    let before_call = [
        0x20, 6, 0x42, 0x80, 2, 0x20, 3, 0x42, 4, 0x88, 0x42, 7, 0x83, 0x86, 0x10,
    ];
    mutate_word(&probe, &bytes, &before_call, 11, 3);
    fs::rename(probe.join("app.wasm"), probe.join("count.wasm")).unwrap();
    mutate_word(&probe, &bytes, &before_call, 1, 0);
    fs::rename(probe.join("app.wasm"), probe.join("tail.wasm")).unwrap();
    // Keep the callee and both arguments but discard its return.
    mutate_word(
        &probe,
        &bytes,
        &[0x21, 5, 0x0b, 0x20, 0, 0x42, 4, 0x42, 16],
        1,
        6,
    );
    let check = probe.join("Request.lean");
    fs::write(
        &check,
        format!(
            r#"import Artifact
open HaleWasm.Heap.Spine {ns}

def main (args : List String) : IO Unit := do
  let [count, tail, copy] := args | throw (IO.userError "expected three mutations")
  let read := fun path => do
    let data ← IO.FS.readBinFile path
    pure (⟨data.size, data.data.foldr (fun x n => n * 256 + x.toNat) 1⟩ : HaleWasm.Bytes)
  let request := fun b => act [156,120]
    (Preparation.toward b Selector.entry Initial.symbol Initial.callee 1 1)
  unless request artifactBytes == some (.resume [32768] none) do
    throw (IO.userError "lost the original request")
  unless request (← read count) == some (.resume [2048] none) do
    throw (IO.userError "did not read the changed shift count")
  unless (request (← read tail)).isNone do
    throw (IO.userError "accepted the arena in place of the input tail")
  let reply := fun b => act [156,120]
    (Preparation.toward b Selector.entry Initial.symbol Initial.callee 1 1 (some 0))
  let altered ← read copy
  unless request altered == request artifactBytes &&
      reply artifactBytes == some (.resume [32768] (some ⟨0,[]⟩)) && (reply altered).isNone do
    throw (IO.userError "the request alone must not certify the returned copy")
"#
        ),
    )
    .unwrap();
    let result = std::process::Command::new(lake().unwrap())
        .current_dir(dir.join("pkg"))
        .args(["env", "lean", "--run"])
        .arg(check)
        .arg(probe.join("count.wasm"))
        .arg(probe.join("tail.wasm"))
        .arg(probe.join("app.wasm"))
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}{}",
        String::from_utf8_lossy(&result.stdout),
        String::from_utf8_lossy(&result.stderr)
    );
    fs::remove_dir_all(probe).unwrap();
}

// Keep the same zlib definitions and claims. A public caller retains
// both workers. The closed invalid-header command reaches neither
// second-word outcome and supplies no premise for this observation.
#[test]
fn header_return_defers_only_the_reached_payload_request() {
    if !available() {
        return;
    }
    let dir = zlib_frame("wasm-header-remainder");
    let path = dir.join("main.hl");
    let src = fs::read_to_string(&path)
        .unwrap()
        .replacen("    Octets,", "    Octets,\n    Output,", 1)
        .replacen(
            "fn main()",
            r#"@export fn packet_status(mode: Int, x: Int, y: Int, n: Int) -> Int {
    let xs = put(x, put(y, Octets { node: Item::End }));
    return status(if mode == 0 { inflate(xs, n) } else { baseline(xs, n) });
}

fn main()"#,
            1,
        );
    fs::write(path, src).unwrap();
    build_derived(&dir);
    let (code, out, err) = verify(&dir);
    assert_eq!(code, 0, "{out} {err}");
    let mut m = manifest(&dir);
    let a = &m["artifact"];
    assert!(a["coverage"]["model_only_ordinals"]
        .as_array()
        .unwrap()
        .contains(&serde_json::json!(8)));
    let f = &a["byte_transfers"][1]["source_calls"][0]["prepared"]["frames"][0];
    assert_eq!(f["ordinal"], 8);
    assert_eq!(
        f["open"],
        serde_json::json!(["input_mapping", "outer_caller", "parser", "output_stores"])
    );
    assert!(f["guarded_return"]["theorem"]
        .as_str()
        .unwrap()
        .ends_with(".Initial.checked"));
    let namespace = f["guarded_return"]["request"]
        .as_str()
        .unwrap()
        .strip_suffix(".Initial.send")
        .unwrap();
    check_request(&dir, namespace);
    audit_results(&dir, "app.wasm", &m, "audited", None);

    // Substituting the header worker for the deferred call would let
    // every input defer to the initial request itself.
    let f = &mut m["artifact"]["byte_transfers"][1]["source_calls"][0]["prepared"]["frames"][0];
    f["guarded_return"]["deferred"] = f["initial_step"].clone();
    audit_results(
        &dir,
        "app.wasm",
        &m,
        "recursive",
        Some("invalid linked frame"),
    );
    fs::remove_dir_all(dir).unwrap();
}
