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
    assert!(f.get("guarded_return").is_none());
    assert!(f["terminal_return"]
        .as_str()
        .unwrap()
        .ends_with(".Initial.onEnd"));
    // A terminal-only preparation leaves the recursive reply open.
    assert!(f.get("continuation").is_none());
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

// Apply the emitted caller theorems to complete inputs. The first
// payload takes the reserved tag. The second reaches the folded exit
// and passes the six remaining bits to the suffix worker.
fn caller_witnesses(m: &serde_json::Value, ns: &str) -> String {
    let a = &m["artifact"];
    let frame = &a["byte_transfers"][1]["source_calls"][0]["prepared"]["frames"][0];
    let exec = &frame["continuation"]["execution"];
    let paths = exec["prefixes"].as_array().unwrap();
    let workers = a["parser_results"][0]["prefixes"].as_array().unwrap();
    assert_eq!(paths.len(), 2);
    let spine = |xs: &[u8]| {
        xs.iter()
            .rev()
            .fold(".c0".to_string(), |tail, x| format!("(.c1 {x} {tail})"))
    };
    let input = |first: u8, body: &[u8]| spine(&[&[first, 1][..], body, &[0, 0, 0, 1]].concat());
    let reference = format!(
        "HaleIR.Equations{}.f{}",
        frame["ordinal"], frame["reference"]
    );
    let mut text = String::from("section\nvariable (room : BitVec 64)\n");
    for (payload, count) in [(&[7u8][..], 3usize), (&[3, 0], 10)] {
        let worker = workers.iter().find(|w| w["cells"] == count).unwrap();
        assert_eq!(worker["closed"], false);
        let path = paths
            .iter()
            .find(|p| p["worker"] == worker["parser_execution"])
            .unwrap();
        let proof = path["theorem"].as_str().unwrap();
        let guards =
            worker["guards"].as_array().unwrap().len() + usize::from(worker.get("fold").is_some());
        let apply = |first: u8, body: &[u8]| {
            let bits = body
                .iter()
                .flat_map(|x| (0..8).map(move |i| (x >> i) & 1))
                .collect::<Vec<_>>();
            let words = bits[..count]
                .iter()
                .map(u8::to_string)
                .collect::<Vec<_>>()
                .join(" ");
            format!(
                "{proof} {} room {words} {} {}rfl",
                input(first, body),
                spine(&bits[count..]),
                "(by decide) ".repeat(guards)
            )
        };
        // Keep the proposed tape but invalidate the outer header.
        // Then match the exact tape while violating its guard or fold.
        let mut wrong = payload.to_vec();
        if count == 3 {
            wrong[0] ^= 2;
        } else {
            wrong[1] ^= 1;
        }
        let xs = input(120, payload);
        text.push_str(&format!(
            "example : Continuation.Executes artifactBytes {ns}.Return.site {ns}.Return.parser
    ({ns}.Pair.Input.image {xs}) room ({ns}.Output.image ({reference} {xs} room)) := {}
#check_failure {}
#check_failure {}
",
            apply(120, payload),
            apply(136, payload),
            apply(120, &wrong)
        ));
    }
    // The derived callers need only byte tests. Use a different valid
    // header, an arbitrary payload suffix and an independent trailer.
    let base = exec["theorem"].as_str().unwrap();
    let input = frame["ordinal"].as_u64().unwrap();
    text.push_str(&format!(
        r#"open HaleIR.Equations{input}
variable (tail : D1)
#check {base}_prefix0_excluded tail 1 0
"#,
    ));
    for (index, body, wrong) in [(1, "254", "253"), (2, "3 252", "3 254")] {
        let args = format!("17 33 1 99 {body} tail room");
        let proof = format!("{base}_prefix{index}_bytes");
        let tests = "(by decide) ".repeat(index + 3);
        text.push_str(&format!(
            r#"example := ({proof} 8 29 {args} {tests}).1
example := ({proof} 8 29 {args} {tests}).2
#check_failure {proof} 8 30 {args} {tests}
#check_failure {proof} 8 60 {args} {tests}
#check_failure {proof} 8 29 17 33 1 99 {wrong} tail room {tests}
"#,
        ));
    }
    text.push_str(&format!(
        "#check_failure {base}_prefix2_bytes 8 29 17 33 1 99 11 0 tail room {}\n",
        "(by decide) ".repeat(5)
    ));
    // Empty and mixed-width literal sequences, including both sides
    // of the code boundary. The final unused bits are nonzero.
    let literals = format!("{base}_prefix2_literals 8 29 17 33 1 99");
    let data = spine(&[99, 232, 159, 240, 31, 240]);
    let changed = spine(&[99, 232, 159, 240, 31, 241]);
    text.push_str(&format!(
        r#"#check {literals} (.c1 3 (.c1 252 .c0)) [] [1,1,1,1,1,1] rfl rfl rfl rfl
#check {literals} {data} [0,143,144,255] [1,1,1,1] rfl rfl rfl rfl
#check_failure {literals} {data} [0,144,143,255] [1,1,1,1] rfl rfl rfl rfl
#check_failure {literals} {changed} [0,143,144,255] [1,1,1,1] rfl rfl rfl rfl
#check_failure {literals} (.c1 3 .c0) [] [1,1,1,1,1,1] rfl rfl rfl rfl
"#,
    ));
    // Two blocks sharing an octet. The first produces a literal and
    // three copies at distance one. The second produces 255.
    let src = format!("{base}_prefix2_tokens 8 29 17 33 1 99");
    let run = format!("{base}_prefix2_stream 8 29 17 33 1 99");
    let codes = "[.literal 65, .backref 0 0 0 0]";
    let copy = spine(&[115, 4, 2, 0]);
    let pair = spine(&[114, 4, 2, 192, 254, 3, 0]);
    let padding = "[0,0,0,0,0,0,0]";
    let mixed = spine(&[155, 128, 77, 172, 31, 0]);
    let high = spine(&[27, 189, 255, 31, 0]);
    let short = spine(&[27, 189, 5]);
    let reserved = spine(&[115, 4, 62, 0]);
    text.push_str(&format!(
        r#"#check {src} {copy} [] {codes} [0,0] rfl rfl rfl rfl
#check {run} {copy} [] {codes} [0,0] rfl rfl rfl rfl room
#check {run} {pair} [{codes}] [.literal 255] {padding} rfl rfl rfl rfl room
#check {run} {mixed} [] [.literal 144,.backref 12 1 8 3,.literal 143] [0,0,0,0] rfl rfl rfl rfl room
#check {run} {high} [] [.backref 28 0 29 8191] [0,0,0,0] rfl rfl rfl rfl room
#check_failure {run} {mixed} [] [.literal 144,.backref 12 1 8 6,.literal 143] [0,0,0,0] rfl rfl rfl rfl room
#check_failure {run} {short} [] [.backref 28 0 29 5] [] rfl rfl rfl rfl room
#check_failure {run} {reserved} [] {codes} [0,0] rfl rfl rfl rfl room
#check_failure {run} {pair} [{codes}, []] [.literal 255] {padding} rfl rfl rfl rfl room
#check_failure {run} {pair} [{codes}] [.literal 255] [0,0] rfl rfl rfl rfl room
#check_failure {run} {copy} [] [.literal 65, .backref 0 0 1 0] [0,0] rfl rfl rfl rfl room
"#,
    ));
    text.push_str("end\n");
    text
}

// Keep the two guard decisions unchanged. Change only the mask on
// the count, then pass a different i32 in the tail's position.
fn check_request(dir: &Path, ns: &str, witnesses: &str) {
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
    fs::rename(probe.join("app.wasm"), probe.join("copy.wasm")).unwrap();
    // The recursive worker must receive the original register, assemble
    // the returned fields, and pass the actual previous child to its copier.
    for (name, pattern, index, value) in [
        (
            "window",
            &[0x20, 1, 0x41, 12, 0x6a, 0x28, 0, 0, 0x20, 2, 0x10][..],
            9,
            5,
        ),
        (
            "state",
            &[
                0x22, 1, 0x42, 1, 0x37, 0, 4, 0x20, 1, 0x41, 1, 0x36, 2, 0, 0x20, 7,
            ],
            3,
            2,
        ),
        (
            "link",
            &[
                0x20, 1, 0x41, 12, 0x6a, 0x20, 10, 0x36, 0, 0, 0x20, 4, 0x20, 0, 0x10,
            ],
            6,
            1,
        ),
    ] {
        mutate_word(&probe, &bytes, pattern, index, value);
        fs::rename(probe.join("app.wasm"), probe.join(format!("{name}.wasm"))).unwrap();
    }
    // Read the first word twice. Damage each of the two fold copies
    // and then the caller, leaving all nullary returns unchanged.
    for (name, src, dst) in [("inner", 7, 5), ("outer", 4, 5), ("caller", 5, 7)] {
        let fields = [
            0x20, src, 0x41, 12, 0x6a, 0x29, 0, 0, 0x21, 2, 0x20, src, 0x29, 0, 4, 0x21, dst,
        ];
        mutate_word(&probe, &bytes, &fields, 3, 4);
        fs::rename(probe.join("app.wasm"), probe.join(format!("{name}.wasm"))).unwrap();
    }
    // All these variants still reach the original parser call. Change
    // the return path only, preserving the Wasm types of its operands.
    let reader = [0x20, 0, 0x20, 8, 0x20, 2, 0x20, 10, 0x20, 9, 0x10];
    let pass = [0x20, 1, 0x20, 0, 0x20, 8, 0x20, 4, 0x42, 1, 0x42, 0, 0x10];
    // Locate both releases and the final copy without assuming symbol
    // indices. Returning local 1 would retain the penultimate copy.
    let returned = bytes
        .windows(33)
        .find(|w| {
            w[..5] == [0x21, 1, 0x20, 5, 0x10]
                && w[10..15] == [0x20, 1, 0x20, 0, 0x10]
                && w[20..25] == [0x21, 0, 0x20, 3, 0x10]
                && w[30..] == [0x20, 0, 0x0b]
        })
        .expect("last caller copy");
    for (name, pattern, index, value) in [
        ("stale", returned, 31, 1),
        ("reply", &reader[..], 3, 1),
        ("room", &reader, 5, 9),
        ("history", &reader, 7, 11),
        ("inspection", &pass, 5, 1),
        ("delivery", &pass, 1, 8),
        (
            "limit",
            &[0x20, 6, 0x41, 20, 0x6a, 0x29, 0, 0, 0x21, 9],
            3,
            12,
        ),
        ("nested", &[0x20, 0, 0x28, 0, 4, 0x20, 1, 0x10], 4, 0),
    ] {
        mutate_word(&probe, &bytes, pattern, index, value);
        fs::rename(probe.join("app.wasm"), probe.join(format!("{name}.wasm"))).unwrap();
    }
    let check = probe.join("Request.lean");
    fs::write(
        &check,
        format!(
            r#"import Artifact
open HaleWasm.Heap.Spine {ns}

{witnesses}
def main (args : List String) : IO Unit := do
  let [count, tail, copy, dir] := args | throw (IO.userError "missing mutation files")
  let read := fun path => do
    let data ← IO.FS.readBinFile path
    pure (⟨data.size, data.data.foldr (fun x n => n * 256 + x.toNat) 1⟩ : HaleWasm.Bytes)
  let request := fun b => act [156,120]
    (Preparation.toward b Selector.entry Initial.symbol Initial.callee 1 1)
  let original := request artifactBytes
  unless original == some (.resume [32768] none) do
    throw (IO.userError "lost the original request")
  unless request (← read count) == some (.resume [2048] none) do
    throw (IO.userError "did not read the changed shift count")
  unless (request (← read tail)).isNone do
    throw (IO.userError "accepted the arena in place of the input tail")
  let reply := fun b => act [156,120]
    (Preparation.toward b Selector.entry Initial.symbol Initial.callee 1 1 (some 0))
  let altered ← read copy
  let terminal := reply artifactBytes
  unless request altered == original &&
      terminal == some (.resume [32768] (some ⟨0,[]⟩)) && (reply altered).isNone do
    throw (IO.userError "the request alone must not certify the returned copy")
  let load := fun file => read (dir ++ "/" ++ file ++ ".wasm")
  let step := fun b k ws => Payload.evaluate (261 :: 32768 :: ws)
    (Preparation.foldStep b Selector.entry Initial.callee 1 k)
  let pending := fun n => some [Row.mk 1 [some n,some 5]]
  unless step artifactBytes 0 [] == pending 1 && step (← load "state") 0 [] == pending 2 do
    throw (IO.userError "lost the changed field on the first nonempty return")
  for file in ["window","inner","outer"] do
    unless (step (← load file) 0 []).isNone do throw (IO.userError file)
  let body := fun b => step b 4 [0,23,19]
  unless body artifactBytes == some [⟨4,[none,some 23,some 19]⟩,⟨1,[some 261,none]⟩] &&
      (body (← load "link")).isNone do throw (IO.userError "wrong nested image")
  let caller ← load "caller"
  let through := fun b => act [156,120]
    (Preparation.innerCopy b Selector.entry Initial.symbol Initial.callee 1 1)
  unless reply caller == terminal && through artifactBytes == original &&
      (through caller).isNone do throw (IO.userError "stale caller field")
  let route := fun b => Continuation.operands b Return.site 4 [true,false,false]
  unless route artifactBytes == some ([.arg 2],[.arg 1,.lit 1,.lit 0]) &&
      route (← load "limit") == some ([.arg 1],[.arg 1,.lit 1,.lit 0]) do
    throw (IO.userError "wrong header word")
  for file in ["reply","room","history","inspection","delivery","stale"] do
    let changed ← load file
    unless ParserCall.checked changed Pair.entry Invocation.site && (route changed).isNone do
      throw (IO.userError file)
  let nested := fun b => Continuation.checkCopy b Return.site 6 [true] true
  let wrong ← load "nested"
  unless nested artifactBytes && !nested wrong && route wrong == route artifactBytes do
    throw (IO.userError "wrong child of the parser reply")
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
        .arg(probe.join("copy.wasm"))
        .arg(&probe)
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
fn retained_header(tag: &str) -> PathBuf {
    let dir = zlib_frame(tag);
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
    dir
}

fn header_namespace(m: &serde_json::Value, frame: usize) -> String {
    assert_eq!(m["theorems"][frame]["name"], "boundedFrame");
    let a = &m["artifact"];
    assert_eq!(a["command"]["ordinal"], frame);
    let linked: Vec<_> = a["bindings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|b| {
            let i = b["ordinal"].as_u64().unwrap() as usize;
            m["theorems"][i]["name"].as_str().unwrap()
        })
        .collect();
    assert_eq!(linked, ["width", "checked", "expansion"]);
    assert!(a["coverage"]["model_only_ordinals"]
        .as_array()
        .unwrap()
        .contains(&serde_json::json!(frame)));
    let f = &a["byte_transfers"][1]["source_calls"][0]["prepared"]["frames"][0];
    assert_eq!(f["ordinal"], frame);
    assert_eq!(
        f["open"],
        serde_json::json!(["input_mapping", "parser", "output_stores"])
    );
    assert_eq!(
        f["continuation"]["requires"],
        serde_json::json!(["parser_correspondence"])
    );
    let exec = &f["continuation"]["execution"];
    assert_eq!(exec["domain"], "empty_first_or_short_second");
    let root = exec["theorem"].as_str().unwrap();
    assert_eq!(
        exec["source_bytes"],
        serde_json::json!([
            format!("{root}_prefix0_excluded"),
            format!("{root}_prefix1_bytes"),
            format!("{root}_prefix2_bytes"),
            format!("{root}_prefix2_literals"),
            format!("{root}_prefix2_tokens")
        ])
    );
    assert_eq!(exec["worker"], a["parser_results"][0]["parser_execution"]);
    assert_eq!(
        exec["theorem"],
        format!("{}_executed", f["theorem"].as_str().unwrap())
    );
    assert!(f["guarded_return"]["theorem"]
        .as_str()
        .unwrap()
        .ends_with(".Initial.checked"));
    let namespace = f["guarded_return"]["request"]
        .as_str()
        .unwrap()
        .strip_suffix(".Initial.send")
        .unwrap()
        .to_owned();
    assert_eq!(
        f["guarded_return"]["complete"],
        format!("{namespace}.Initial.complete")
    );
    assert_eq!(
        f["continuation"]["theorem"],
        format!("{namespace}.Return.run")
    );
    namespace
}

// Check the entire source proof inventory independently of the linked
// reader. Its Lean files must be the ones the full Wasm package imports.
#[test]
fn header_return_checks_all_source_claims() {
    if !available() {
        return;
    }
    let dir = retained_header("wasm-header-source");
    let full = crate::verification::wasm_output::emit_wasm_manifest(&dir, "full");
    header_namespace(&full, 8);
    let (code, out, err) = run(
        &[
            "verify",
            "main.hl",
            "--target",
            "wasm32",
            "--lean-derive",
            "--lean",
            "pkg",
            "--check-lean",
            "pkg",
        ],
        &dir,
    );
    assert_eq!(code, 0, "{out} {err}");
    let m = manifest(&dir);
    assert_eq!(m["theorems"].as_array().unwrap().len(), 13);
    assert_eq!(m["theorems"], full["theorems"]);
    for file in ["Proofs.lean", "Derivation.lean"] {
        let digest = m["files"][file].as_str().unwrap();
        assert_eq!(full["files"][file], digest);
    }
    let (code, out, err) = run(
        &[
            "ingest-lean",
            "--fold-imports",
            "--package",
            "pkg",
            "-o",
            "audited",
        ],
        &dir,
    );
    assert_eq!(code, 0, "{out} {err}");
    let report: serde_json::Value =
        serde_json::from_slice(&fs::read(dir.join("audited/coverage.json")).unwrap()).unwrap();
    assert_eq!(report["package"]["model_theorems"], 13);
    assert_eq!(report["flagged"], serde_json::json!([]));
    fs::remove_dir_all(dir).unwrap();
}

// Each group of refusal checks rewrites MANIFEST.json and invokes Lake.
// Copy the checked package, including its build products, so neither
// the manifest nor Lake's writable files are shared across groups.
fn copy_checked_package(src: &Path, dst: &Path) {
    fs::create_dir(dst).unwrap();
    for entry in fs::read_dir(src).unwrap() {
        let entry = entry.unwrap();
        let dest = dst.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy_checked_package(&entry.path(), &dest);
        } else {
            fs::copy(entry.path(), dest).unwrap();
        }
    }
}

#[test]
fn header_return_checks_the_reached_payload_and_copies() {
    if !available() {
        return;
    }
    let dir = retained_header("wasm-header-remainder");
    // The module was built with all thirteen claims. Keep every executable
    // declaration, all three linked claims, the frame and its delivery premise.
    let path = dir.join("main.hl");
    let claims = ["checked", "failures", "expansion", "boundedFrame", "width"];
    let src = fs::read_to_string(&path).unwrap();
    let selected = src
        .lines()
        .filter(|line| {
            let Some((prefix, _)) = line.split_once(": require refines(") else {
                return true;
            };
            claims.contains(&prefix.split_whitespace().next_back().unwrap())
        })
        .collect::<Vec<_>>()
        .join("\n");
    assert_eq!(selected.matches("require refines(").count(), claims.len());
    fs::write(path, format!("{selected}\n")).unwrap();
    let (code, out, err) = verify(&dir);
    assert_eq!(code, 0, "{out} {err}");
    let parser = dir.join("parser");
    fs::create_dir(&parser).unwrap();
    fs::copy(dir.join("app.wasm"), parser.join("app.wasm")).unwrap();
    copy_checked_package(&dir.join("pkg"), &parser.join("pkg"));

    let m = manifest(&dir);
    let namespace = header_namespace(&m, 3);
    let witnesses = caller_witnesses(&m, &namespace);
    // The byte probes import the already checked Artifact module and
    // write only to scratch. Each manifest has a single writer.
    std::thread::scope(|scope| {
        scope.spawn(|| check_request(&dir, &namespace, &witnesses));
        audit_header(&dir, m);
    });
    fs::remove_dir_all(dir).unwrap();
}

fn audit_header(dir: &Path, m: serde_json::Value) {
    std::thread::scope(|scope| {
        scope.spawn(|| super::super::parser::check(&dir.join("parser"), &m, false));
        audit_frame(dir, m.clone());
    });
}

fn audit_frame(dir: &Path, mut m: serde_json::Value) {
    audit_results(dir, "app.wasm", &m, "audited", None);

    let mut redirected = m.clone();
    let exec = &mut redirected["artifact"]["byte_transfers"][1]["source_calls"][0]["prepared"]
        ["frames"][0]["continuation"]["execution"];
    exec["source_bytes"][0] = exec["prefixes"][0]["theorem"].clone();
    audit_results(
        dir,
        "app.wasm",
        &redirected,
        "wrong_source",
        Some("invalid source byte path"),
    );

    let mut swapped = m.clone();
    let paths = &mut swapped["artifact"]["byte_transfers"][1]["source_calls"][0]["prepared"]
        ["frames"][0]["continuation"]["execution"]["prefixes"];
    paths[1]["worker"] = paths[0]["worker"].clone();
    audit_results(
        dir,
        "app.wasm",
        &swapped,
        "swapped_guard",
        Some("invalid frame prefix"),
    );

    let mut overclaimed = m.clone();
    let claim = &mut overclaimed["artifact"]["byte_transfers"][1]["source_calls"][0]["prepared"]
        ["frames"][0];
    claim["continuation"]["execution"]["domain"] = serde_json::json!("all");
    claim["open"] = serde_json::json!(["input_mapping", "output_stores"]);
    audit_results(
        dir,
        "app.wasm",
        &overclaimed,
        "no_domain",
        Some("invalid linked frame"),
    );
    let mut missing = m.clone();
    missing["artifact"]["byte_transfers"][1]["source_calls"][0]["prepared"]["frames"][0]
        ["guarded_return"]
        .as_object_mut()
        .unwrap()
        .remove("complete");
    audit_results(
        dir,
        "app.wasm",
        &missing,
        "without_fold",
        Some("wrong frame observation"),
    );
    // A checked request alone cannot replace its return proof.
    let g = &mut missing["artifact"]["byte_transfers"][1]["source_calls"][0]["prepared"]["frames"]
        [0]["guarded_return"];
    g["complete"] = g["request"].clone();
    audit_results(
        dir,
        "app.wasm",
        &missing,
        "request_only",
        Some("invalid linked frame"),
    );
    // Substituting the header worker for the deferred call would let
    // every input defer to the initial request itself.
    let f = &mut m["artifact"]["byte_transfers"][1]["source_calls"][0]["prepared"]["frames"][0];
    f["guarded_return"]["deferred"] = f["initial_step"].clone();
    audit_results(
        dir,
        "app.wasm",
        &m,
        "recursive",
        Some("invalid linked frame"),
    );
}
