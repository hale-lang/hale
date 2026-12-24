//! Exercise both a composed seam with a repository and an inferred
//! single adapter. Keeping the declaration fixed, relink a different
//! receipt computation or change the parent of a subregion.
use super::*;
fn available() -> bool {
    lake().is_some()
        && std::process::Command::new("wasm-ld")
            .arg("--version")
            .output()
            .is_ok()
}

fn build(dir: &std::path::Path) {
    let (code, out, err) = run(
        &["build", "main.hl", "--target", "wasm32", "-o", "app.wasm"],
        dir,
    );
    assert_eq!(code, 0, "{out} {err}");
}

fn prove(dir: &std::path::Path) -> (i32, String, String) {
    run(
        &[
            "verify",
            "main.hl",
            "--target",
            "wasm32",
            "--lean",
            "pkg",
            "--lean-derive",
            "--lean-artifact",
            "app.wasm",
            "--check-lean",
            "pkg",
        ],
        dir,
    )
}

fn check(dir: &Path, symbol: &str, fields: &[usize], laws: usize, repeated: bool) {
    build(dir);
    let (code, out, err) = prove(dir);
    assert_eq!(code, 0, "{out} {err}");
    let manifest = manifest(dir);
    let artifact = &manifest["artifact"];
    let entry = artifact["entries"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["symbol"] == symbol)
        .unwrap();
    let id = entry["function"].as_u64().unwrap();
    assert_eq!(entry["offsets"], serde_json::json!(fields));
    assert_eq!(entry["child_offset"], 4);
    assert!(entry["observes"].as_str().unwrap().contains("refusal"));
    assert_eq!(entry["storage"], format!("service_{id}_history"));
    assert_eq!(entry["invocation"], format!("service_{id}_invoke"));
    assert_eq!(entry["refinement"].is_string(), repeated);
    assert!(!artifact["coverage"]["whole_program"].as_bool().unwrap());
    let claims = artifact["bindings"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|b| b["function"] == id && b["observation"] == "method-commit-and-receipt")
        .count();
    assert_eq!(claims, laws, "{artifact}");
    let text = fs::read_to_string(dir.join("pkg/Artifact.lean")).unwrap();
    assert!(text.contains("held_history reads path"));
    assert!(text.contains("captured reads path"));
    assert!(text.contains("o.events observe"));
    assert_eq!(
        text.contains(&format!("theorem service_{id}_retry ")),
        repeated
    );
}

// Reduce the linked reader in the kernel. The conditional dispatch
// theorem is useful only with a nonempty list of interpreted calls.
fn dispatches(dir: &Path, expected: &[bool], request: Option<u64>) -> [Vec<usize>; 3] {
    let pkg = manifest(dir);
    let entry = pkg["artifact"]["entries"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["profile"] == "wasm-service")
        .unwrap();
    let id = entry["function"].as_u64().unwrap();
    assert_eq!(entry["dispatch"], format!("service_{id}_dispatch"));
    assert_eq!(
        entry["dispatch_scope"]["intervals"],
        format!("service_{id}_intervals")
    );
    assert_eq!(
        entry["dispatch_scope"]["entry"],
        format!("service_{id}_entry")
    );
    let callers = entry["caller_segments"].as_array().unwrap();
    assert_eq!(
        callers.len(),
        pkg["lifecycle_pairs"].as_array().unwrap().len()
    );
    assert!(!callers.is_empty());
    let mut evidence = String::new();
    for (row, base) in callers
        .iter()
        .zip(pkg["lifecycle_pairs"].as_array().unwrap())
    {
        assert_eq!(row["source"], base["theorem"]);
        assert_eq!(row["receiver_offset"], 4);
        assert_eq!(
            row["registered"],
            format!("{}_registered", row["theorem"].as_str().unwrap())
        );
        assert_eq!(
            row["outcome"],
            format!("{}_outcome", row["theorem"].as_str().unwrap())
        );
        assert_eq!(
            row["verified"],
            format!("{}_verified", row["theorem"].as_str().unwrap())
        );
        let pairs = row["pairs"].as_str().unwrap();
        assert_eq!(
            row["arrival"],
            format!("{}_arrival", row["theorem"].as_str().unwrap())
        );
        let count = usize::from(expected.iter().any(|&reuse| reuse));
        evidence.push_str(&format!(
            "example : ({pairs} 2).map List.length = some {count} := by decide +kernel\n"
        ));
    }
    let request = request.map_or_else(|| "none".to_owned(), |word| format!("some {word}"));
    let check = format!(
        "import Artifact
open HaleWasm.Trace
set_option maxRecDepth 8192
set_option maxHeartbeats 6000000
example : service_{id}_intervals.map (List.map Dispatch.reuse) = some {expected:?} := by
  decide +kernel
example : service_{id}_entry.map (fun row => row.2.toNat) = {request} := by
  decide +kernel
{evidence}
#eval [(service_{id}_intervals.getD []).map Interval.last,
       (service_{id}_entry.map (fun row => row.1.branches)).getD [],
       ((service_{id}_intervals.getD []).head?.bind fun i => do
         let body ← serviceSpan artifactBytes i.target
         let (n,p) ← HaleWasm.read artifactBytes body.lo
         let pc ← HaleWasm.localsEnd artifactBytes p n
         return [pc,body.hi]).getD []]
"
    );
    serde_json::from_slice(&check_interval_lean(dir, &check)).unwrap()
}

fn check_interval_lean(dir: &Path, check: &str) -> Vec<u8> {
    fs::write(dir.join("Intervals.lean"), check).unwrap();
    let checked = std::process::Command::new(lake().unwrap())
        .args(["env", "lean", "../Intervals.lean"])
        .current_dir(dir.join("pkg"))
        .output()
        .unwrap();
    assert!(
        checked.status.success(),
        "{} {}",
        String::from_utf8_lossy(&checked.stdout),
        String::from_utf8_lossy(&checked.stderr)
    );
    checked.stdout
}

// The application observation can hide a journal write only after
// showing it leaves the selected state and receipts intact. Its own
// effect can be checked independently using the record interpreter.
fn check_journal(dir: &Path, bytes: &[u8], end: usize) {
    // Flip the earlier comparison inside the caller, keeping every
    // receipt pointer, method and retry site unchanged.
    let cmp = bytes[..end]
        .windows(7)
        .position(|w| w == [0x29, 3, 0, 0x42, 18, 0x51, 0x21])
        .unwrap()
        + 5;
    // The helper calls fail on one arm and pass on the other. Redirect
    // the latter to the former, keeping the Boolean and signature intact.
    let mut arms = bytes.windows(16).enumerate().filter(|(_, w)| {
        w[0] == 0x10
            && w[2..10] == [128, 128, 128, 0, 12, 1, 11, 16]
            && w[11..16] == [128, 128, 128, 0, 11]
    });
    let (at, calls) = arms.next().unwrap();
    assert!(arms.next().is_none());
    let pass = at + 10;
    let flip = calls[1] ^ calls[10];
    assert_ne!(flip, 0);
    let inc = bytes[..end]
        .windows(4)
        .rposition(|w| w == [0x42, 1, 0x7c, 0x37])
        .unwrap()
        + 1;
    let check = format!(
        "import Artifact
open HaleWasm HaleWasm.Trace HaleWasm.Trace.Dispatch
set_option maxRecDepth 8192
set_option maxHeartbeats 6000000
def journalEffects (b : Bytes) :=
  (Dispatch.linked b {:?}).map (List.map fun i => betweenCalls i (runtime b) 2 [.direct 8] [])
def changed : Bytes := {{artifactBytes with data := artifactBytes.data ^^^ (3 <<< (8*{inc}))}}
example : byte changed {inc} = 2 := by decide +kernel
example : journalEffects artifactBytes =
    some [some [.state 0],some [.state 0],some [.add (.state 0) (.lit 1)]] := by decide +kernel
def selection (b : Bytes) (segment : HaleCore.Retry.Lifecycle.Pair) (cursor : Cursor) :=
  (Dispatch.linked b {:?}).map (List.map (selected b lifecycleTrace_0 segment cursor))
example : (wasm_lifecycle_0_0_1_arrival 2).map Prod.snd = some none := by decide +kernel
def earlier (b : Bytes) :=
  (Dispatch.linked b {:?}).bind fun xs =>
    (Dispatch.capture b wasmServiceCalls lifecycleTrace_0 lifecycle_0_10_1_segment
      (27,()) (wasm_lifecycle_0_10_1_cursor 2) xs).map fun row =>
      (row.1.prior.reverse.map (fun call => (call.request,call.receipt)),row.1.passes.reverse,row.2)
example : wasm_lifecycle_0_10_1_registered.map (fun (c,_,j) => (c.localId,c.link,c.offset,j)) =
    some (2,4,8,some 0) := by decide +kernel
example : wasm_lifecycle_0_0_1_registered.map (fun (c,_,j) => (c.link,j)) =
    some (4,none) := by decide +kernel
def staleRegistration := wasm_lifecycle_0_0_1_registered.bind fun (_,z,_) =>
  anchored artifactBytes {{z with slots := []}} (wasm_lifecycle_0_0_1_cursor 0) false
example : staleRegistration.isNone = true := by decide +kernel
def missingBus := wasm_lifecycle_0_0_1_registered.bind fun (_,z,_) =>
  anchored artifactBytes {{z with slots := z.slots.filter fun row => z.bus != some row.2}}
    (wasm_lifecycle_0_0_1_cursor 0) false
example : missingBus.isNone = true := by decide +kernel
example : earlier artifactBytes =
    some ([(18,0),(18,18),(2^64-9,18),(18,0)],[2,2,4,4],some 0) := by decide +kernel
def switched : Bytes := {{artifactBytes with data := artifactBytes.data ^^^ (3 <<< (8*{cmp}))}}
example : byte switched {cmp} = 0x52 := by decide +kernel
example : earlier switched = none := by decide +kernel
open WasmService1 in
def latePair (b : Bytes) :=
  (Dispatch.linked b {:?}).bind (Dispatch.replayPair b wasmServiceCalls
    locations (HaleWasm.Trace.service b {:?}) lifecycleTrace_0 lifecycle_0_10_1_segment
    (27,()) (wasm_lifecycle_0_10_1_cursor 0))
example : latePair changed = none := by decide +kernel
example : latePair switched = none := by decide +kernel
def wrongNotice : Bytes := {{artifactBytes with data := artifactBytes.data ^^^ ({flip} <<< (8*{pass}))}}
example : earlier wrongNotice = none := by decide +kernel
example : latePair wrongNotice = none := by decide +kernel
example : ((Dispatch.linked wrongNotice {:?}).bind fun xs =>
    (Dispatch.capture wrongNotice wasmServiceCalls lifecycleTrace_0 lifecycle_0_0_1_segment
      (18,()) (wasm_lifecycle_0_0_1_cursor 2) xs).map Prod.snd) = some none := by decide +kernel
example : selection switched lifecycle_0_10_1_segment (wasm_lifecycle_0_10_1_cursor 2) =
    some [false,false,true] := by decide +kernel
example : selection artifactBytes lifecycle_0_0_1_segment (wasm_lifecycle_0_0_1_cursor 2) =
    some [true,false,false] := by decide +kernel
example : selection artifactBytes lifecycle_0_10_1_segment (wasm_lifecycle_0_10_1_cursor 2) =
    some [false,false,true] := by decide +kernel
example : selection changed lifecycle_0_10_1_segment (wasm_lifecycle_0_10_1_cursor 2) =
    some [false,false,false] := by decide +kernel
example : selection changed lifecycle_0_0_1_segment (wasm_lifecycle_0_0_1_cursor 2) =
    some [true,false,false] := by decide +kernel
example : journalEffects changed =
    some [some [.state 0],some [.state 0],some [.add (.state 0) (.lit 2)]] := by decide +kernel
",
        b"Panel.apply", b"Panel.apply", b"Panel.apply", b"Panel.apply", b"Panel.apply", b"Panel.apply"
    );
    check_interval_lean(dir, &check);
}

fn reject(dir: &Path) {
    let (code, out, err) = prove(dir);
    assert_ne!(code, 0, "{out} {err}");
    // A broken support module also makes Lean reject the package. Only
    // count a failed obligation inside the generated method simulation.
    let proof = fs::read_to_string(dir.join("pkg/Artifact.lean")).unwrap();
    let mut failed = false;
    for line in err.lines().chain(out.lines()) {
        let Some((_, site)) = line.split_once("Artifact.lean:") else {
            continue;
        };
        let Some((number, message)) = site.split_once(':') else {
            continue;
        };
        let Some(at) = number.parse::<usize>().ok() else {
            continue;
        };
        let enclosing = proof
            .lines()
            .take(at)
            .filter(|s| {
                ["theorem ", "def ", "end ", "namespace "]
                    .iter()
                    .any(|prefix| s.starts_with(prefix))
            })
            .last();
        // The same changed word can also refute the shared method
        // equation. Require the independent service proof to fail too.
        if enclosing.is_some_and(|s| s.starts_with("theorem hrun_"))
            && (message.contains("`grind` failed") || message.contains("unsolved goals"))
        {
            continue;
        }
        assert!(
            enclosing.is_some_and(|s| s.starts_with("theorem answered :"))
                && message.contains("`grind` failed"),
            "unexpected Lean failure at {enclosing:?}\n{line}"
        );
        failed = true;
    }
    assert!(failed, "missing method failure\n{out} {err}");
}

fn dial(tag: &str) -> PathBuf {
    let dir = scratch(tag);
    fs::copy(
        repo().join("tests/lean/regressions/wasm-dial.hl"),
        dir.join("main.hl"),
    )
    .unwrap();
    dir
}

fn audit(dir: &Path, out: &str) -> (i32, String, String) {
    run(
        &[
            "ingest-lean",
            "--fold-imports",
            "--package",
            "pkg",
            "--artifact",
            "app.wasm",
            "-o",
            out,
        ],
        dir,
    )
}

#[test]
fn wasm_service_and_ordered_array_keep_both_heaps_in_one_package() {
    if !available() {
        return;
    }
    let dir = dial("wasm-service-array");
    let file = dir.join("main.hl");
    let dial = fs::read_to_string(&file).unwrap();
    let berths = fs::read_to_string(repo().join("tests/lean/verification/berths.hl")).unwrap();
    let (trade, _) = berths.split_once("fn enter(").unwrap();
    // A main locus owns the claims. Keep an actual call in its run
    // so that both the service and the array function reach the link.
    let dial = dial
        .replace(
            "    claims {",
            "    claims {\n        settled: require terminates(all trades);",
        )
        .replace(
            "    run() {",
            "    run() {\n        let mut row = [11, 12, 13, 14];\n        std::test::assert(trade(row) == 3, \"trade\");",
        );
    fs::write(&file, format!("{trade}group trades = {{ trade }};\n{dial}")).unwrap();
    build(&dir);
    let (code, out, err) = prove(&dir);
    assert_eq!(code, 0, "{out} {err}");
    let package = manifest(&dir);
    let artifact = &package["artifact"];
    let array = &artifact["buffers"][0];
    assert_eq!(array["symbol"], "trade");
    assert_eq!(array["status"], "linked");
    let service = artifact["entries"]
        .as_array()
        .unwrap()
        .iter()
        .find(|entry| entry["profile"] == "wasm-service" && entry["symbol"] == "Relay.rotate")
        .unwrap();
    let (code, out, err) = audit(&dir, "mixed");
    assert_eq!(code, 0, "{out} {err}");
    let roots = fs::read_to_string(dir.join("mixed/roots.txt")).unwrap();
    for name in [
        &array["theorem"],
        &service["storage"],
        &service["invocation"],
    ] {
        assert!(
            roots.lines().any(|s| s == name.as_str().unwrap()),
            "{roots}"
        );
    }
    fs::remove_dir_all(dir).unwrap();
}

fn check_receiver_history(dir: &std::path::Path) {
    let (code, out, err) = audit(dir, "receiver-history");
    assert_eq!(code, 0, "{out} {err}");
    let path = dir.join("pkg/MANIFEST.json");
    let original = fs::read(&path).unwrap();
    let mut edited = manifest(dir);
    let entries = edited["artifact"]["entries"].as_array_mut().unwrap();
    let record = entries
        .iter()
        .position(|e| e["profile"] == "wasm-service")
        .unwrap();
    let scalar = entries
        .iter()
        .position(|e| e["profile"] == "wasm-scalar")
        .unwrap();
    assert_eq!(entries[record]["offsets"], entries[scalar]["offsets"]);
    // The two methods have the same physical fields. Only the record
    // method keeps a new allocation for each completed receipt.
    let first = entries[record]["storage"].take();
    assert_ne!(first, entries[scalar]["storage"]);
    entries[record]["storage"] = entries[scalar]["storage"].take();
    entries[scalar]["storage"] = first;
    fs::write(&path, serde_json::to_vec(&edited).unwrap()).unwrap();
    let (code, out, err) = audit(dir, "swapped-histories");
    fs::write(&path, original).unwrap();
    assert_ne!(code, 0, "{out} {err}");
    assert!(err.contains("mismatched Wasm receiver"), "{err}");
    assert!(!dir.join("swapped-histories/coverage.json").exists());
}

#[test]
fn wasm_service_reaches_the_journal_with_the_checked_request_and_receiver() {
    if !available() {
        return;
    }
    let dir = fixture("settings.hl", "wasm-reached-journal");
    let source = dir.join("main.hl");
    let mut text = fs::read_to_string(&source).unwrap();
    let begin = text.find("let request = Change").unwrap();
    let end = text.find("let update = Change").unwrap();
    text.replace_range(begin..end, "");
    fs::write(&source, text).unwrap();
    check(&dir, "Panel.apply", &[8, 24, 16], 3, true);
    let [sites, _, _] = dispatches(&dir, &[true], Some(27));
    check_interval_lean(
        &dir,
        "
import Artifact
set_option maxRecDepth 8192
set_option maxHeartbeats 6000000
example : (wasm_lifecycle_0_0_1_arrival 2).map Prod.snd = some (some 0) := by decide +kernel
example : (wasm_lifecycle_0_0_1_arrival 0).isNone = true := by decide +kernel
",
    );
    // Both calls still consume the same local, but the actual word
    // now differs from the source request. Keep the method proof.
    let wasm = dir.join("app.wasm");
    let mut bytes = fs::read(&wasm).unwrap();
    let at = bytes[..sites[0]]
        .windows(5)
        .rposition(|w| w == [0x42, 27, 0x37, 3, 0])
        .unwrap()
        + 1;
    bytes[at] = 28;
    fs::write(wasm, bytes).unwrap();
    let (code, out, err) = prove(&dir);
    assert_eq!(code, 0, "{out} {err}");
    dispatches(&dir, &[true], Some(28));
    check_interval_lean(
        &dir,
        "
import Artifact
set_option maxRecDepth 8192
set_option maxHeartbeats 6000000
example : (wasm_lifecycle_0_0_1_arrival 2).isNone = true := by decide +kernel
example : wasm_lifecycle_0_0_1_registered.isNone = true := by decide +kernel
example : wasm_lifecycle_0_0_1_outcome = none := by decide +kernel
example : wasm_lifecycle_0_0_1_available.val = false := rfl
example : wasm_lifecycle_0_0_1_outcome = none := wasm_lifecycle_0_0_1_verified
",
    );
}

#[test]
fn wasm_service_carries_the_prior_receipts_and_heap_into_a_later_retry() {
    if !available() {
        return;
    }
    let dir = fixture("settings.hl", "wasm-prior-calls");
    let source = dir.join("main.hl");
    let mut text = fs::read_to_string(&source).unwrap();
    let begin = text.find("let row = self.panel.store.get").unwrap();
    let end = text.find("let update = Change").unwrap();
    text.replace_range(begin..end, "");
    fs::write(source, text).unwrap();
    check(&dir, "Panel.apply", &[8, 24, 16], 3, true);
    let [sites, _, _] = dispatches(&dir, &[true, true], Some(18));
    let bytes = fs::read(dir.join("app.wasm")).unwrap();
    // Change only the earlier request, before the first retry.
    let at = bytes[..sites[0]]
        .windows(5)
        .rposition(|w| w == [0x42, 18, 0x37, 3, 0])
        .unwrap()
        + 1;
    let check = format!(
        r#"import Artifact
open HaleWasm HaleWasm.Trace HaleWasm.Trace.Dispatch
set_option maxRecDepth 8192
set_option maxHeartbeats 6000000
def changed : Bytes := {{artifactBytes with data := artifactBytes.data ^^^ (1 <<< (8*{at}))}}
def prior (b : Bytes) : Option (List (Nat × Nat) × Nat × Option (BitVec 64)) := do
  let xs ← Dispatch.linked b {:?}
  let (z,j) ← Dispatch.capture b wasmServiceCalls lifecycleTrace_0 lifecycle_0_3_1_segment
    (27,()) (wasm_lifecycle_0_3_1_cursor 2) xs
  let panel ← z.load (z.reg 2 + 4) 4
  let store ← z.load (panel+4) 4
  let level ← z.load (store+16) 8
  return (z.prior.reverse.map (fun p => (p.request,p.receipt)),level.toNat,j)
example : (wasm_lifecycle_0_3_1_arrival 2).map Prod.snd = some (some 0) := by decide +kernel
example : prior artifactBytes = some ([(18,0),(18,18)],18,some 0) := by decide +kernel
example : prior changed = some ([(19,0),(19,19)],19,some 0) := by decide +kernel
"#,
        b"Panel.apply",
    );
    check_interval_lean(&dir, &check);
}

// Keep the same ABI and independently relink each different transition.
// Build with the matching law, then check against the original claims.
#[test]
fn wasm_service_rejects_changed_key_receipt_and_clamp() {
    if !available() {
        return;
    }
    let dir = fixture("settings.hl", "wasm-commit-control");
    let path = dir.join("main.hl");
    let original = fs::read_to_string(&path).unwrap();
    for (body, replacement, law, adjusted) in [
        (
            "self.key = 7;",
            "self.key = 6;",
            "store.key == 7",
            "store.key == 6",
        ),
        (
            "previous: prior }",
            "previous: prior + 1 }",
            "result.previous == old(store.level)",
            "result.previous == old(store.level) + 1",
        ),
        (
            "self.level = 0; } else",
            "self.level = 1; } else",
            "choose(change.level < 0, 0,",
            "choose(change.level < 0, 1,",
        ),
    ] {
        assert_eq!(original.matches(body).count(), 1);
        assert_eq!(original.matches(law).count(), 1);
        fs::write(
            &path,
            original.replace(body, replacement).replace(law, adjusted),
        )
        .unwrap();
        build(&dir);
        fs::write(&path, &original).unwrap();
        reject(&dir);
    }
}

// Swapping private state with the child link leaves all application
// proofs and the artifact digest intact. Compare the inventory with the
// compiled caller definition before accepting that attribution.
fn check_caller_layout(dir: &Path) {
    let (code, out, err) = audit(dir, "original-caller");
    assert_eq!(code, 0, "{out} {err}");
    let path = dir.join("pkg/MANIFEST.json");
    let original = fs::read(&path).unwrap();
    let mut edited = manifest(dir);
    let segment = edited["artifact"]["entries"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .filter_map(|entry| entry.get_mut("caller_segments")?.as_array_mut())
        .flatten()
        .find(|pair| pair["journal"].is_array())
        .unwrap();
    let link = segment["receiver_offset"].take();
    assert_ne!(link, segment["journal"][1]);
    segment["receiver_offset"] = segment["journal"][1].take();
    segment["journal"][1] = link;
    fs::write(&path, serde_json::to_vec(&edited).unwrap()).unwrap();
    let (code, out, err) = audit(dir, "swapped-caller");
    fs::write(&path, &original).unwrap();
    assert_ne!(code, 0, "{out} {err}");
    assert!(err.contains("Wasm method layouts do not match"), "{err}");
    assert!(!dir.join("swapped-caller/coverage.json").exists());

    // The direct leaf has no frame. Reusing the adapter's session
    // changes only one field and adds no theorem to the root set.
    let mut edited = manifest(dir);
    let entries = edited["artifact"]["entries"].as_array_mut().unwrap();
    let adapter = entries
        .iter()
        .find(|entry| entry["profile"] == "wasm-service")
        .unwrap();
    let session = adapter["execution"].as_str().unwrap().to_owned();
    let leaf = entries
        .iter_mut()
        .find(|entry| entry["profile"] == "wasm-direct")
        .unwrap();
    assert!(leaf.get("frame_transfer").is_none() && leaf.get("execution").is_none());
    leaf["execution"] = serde_json::json!(session);
    fs::write(&path, serde_json::to_vec(&edited).unwrap()).unwrap();
    let (code, out, err) = audit(dir, "borrowed-session");
    fs::write(&path, &original).unwrap();
    assert_ne!(code, 0, "{out} {err}");
    assert!(err.contains("missing Wasm frame transfer"), "{err}");
    assert!(!dir.join("borrowed-session/coverage.json").exists());

    // Keep the owner, the source field order and the proof fixed.
    // The two equal-width words have different meanings.
    let mut edited = manifest(dir);
    let receiver = edited["artifact"]["entries"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|entry| entry["profile"] == "wasm-service")
        .unwrap();
    let offsets = receiver["offsets"].as_array_mut().unwrap();
    assert_ne!(offsets[1], offsets[2]);
    offsets.swap(1, 2);
    // Mirror both positions in the shared step. The two inventory
    // copies agree, but the imported method still has the old layout.
    let function = receiver["function"].clone();
    let step = edited["artifact"]["methods"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|row| row["function"] == function)
        .unwrap();
    step["cells"].as_array_mut().unwrap().swap(1, 2);
    fs::write(&path, serde_json::to_vec(&edited).unwrap()).unwrap();
    let (code, out, err) = audit(dir, "swapped-receiver");
    fs::write(&path, &original).unwrap();
    assert_ne!(code, 0, "{out} {err}");
    assert!(
        err.contains("Wasm receiver layouts do not match the imported methods"),
        "{err}"
    );
    assert!(!dir.join("swapped-receiver/coverage.json").exists());

    // Both copies can drop the same repetition theorem. The source
    // law still requires that root for the linked step.
    let mut edited = manifest(dir);
    for table in ["entries", "methods"] {
        let row = edited["artifact"][table]
            .as_array_mut()
            .unwrap()
            .iter_mut()
            .find(|row| row["function"] == function && row["repetition"].is_string())
            .unwrap();
        row.as_object_mut().unwrap().remove("repetition");
    }
    fs::write(&path, serde_json::to_vec(&edited).unwrap()).unwrap();
    let (code, out, err) = audit(dir, "omitted-repetition");
    fs::write(&path, &original).unwrap();
    assert_ne!(code, 0, "{out} {err}");
    assert!(
        err.contains("missing or unexpected Wasm method repetition"),
        "{err}"
    );
    assert!(!dir.join("omitted-repetition/coverage.json").exists());

    // The hooks, endpoints, source names, proofs and layouts stay fixed.
    // Exchange occurrences in *both* inventories. Agreement between
    // the manifest rows cannot show which pair the theorem covers.
    let mut edited = manifest(dir);
    let [first, last] = edited["lifecycle_pairs"]
        .as_array_mut()
        .unwrap()
        .as_mut_slice()
    else {
        panic!("expected two checked pairs")
    };
    for key in ["ordinal", "first_site", "second_site"] {
        assert_ne!(first[key], last[key]);
        std::mem::swap(&mut first[key], &mut last[key]);
    }
    let sources = edited["lifecycle_pairs"].take();
    let mut changed = 0;
    for row in edited["artifact"]["entries"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .filter_map(|entry| entry.get_mut("caller_segments")?.as_array_mut())
        .flatten()
    {
        let source = sources
            .as_array()
            .unwrap()
            .iter()
            .find(|s| s["theorem"] == row["source"])
            .unwrap();
        row["ordinal"] = source["ordinal"].clone();
        row["sites"] = serde_json::json!([source["first_site"], source["second_site"]]);
        changed += 1;
    }
    assert_eq!(changed, 2);
    edited["lifecycle_pairs"] = sources;
    fs::write(&path, serde_json::to_vec(&edited).unwrap()).unwrap();
    let (code, out, err) = audit(dir, "swapped-sites");
    fs::write(&path, &original).unwrap();
    assert_ne!(code, 0, "{out} {err}");
    assert!(
        err.contains("lifecycle rows do not match the imported calls"),
        "{err}"
    );
    assert!(!dir.join("swapped-sites/coverage.json").exists());
}

#[test]
fn wasm_service_checks_record_state_reply_and_parent() {
    if !available() {
        return;
    }
    let dir = fixture("settings.hl", "wasm-service");
    check(&dir, "Panel.apply", &[8, 24, 16], 3, true);
    check_receiver_history(&dir);
    let package = manifest(&dir);
    let service = &package["artifact"];
    let methods = service["methods"].as_array().unwrap();
    let linked = methods.iter().filter(|m| m["status"] == "linked");
    assert_eq!(linked.clone().count(), 3);
    for m in linked {
        let id = m["function"].as_u64().unwrap();
        let e = service["entries"]
            .as_array()
            .unwrap()
            .iter()
            .find(|e| e["function"] == id && e["invocation"].is_string())
            .unwrap();
        assert_eq!(m["theorem"], format!("handles_{id}"));
        assert_eq!(e["method_step"], m["theorem"]);
        assert_eq!(m["reply"], true);
        assert_eq!(m["pointer_bytes"], 4);
        assert_eq!(m["run"], format!("hrun_{id}"));
        assert_eq!(m["tree"], format!("WasmService{id}.serviceTree"));
        assert_eq!(m["repetition"], format!("repeats_{id}"));
        assert_eq!(e["repetition"], m["repetition"]);
        if e["symbol"] == "Register.install" {
            assert_eq!(m["cells"], serde_json::json!([[8], [24], [16]]));
        } else {
            assert_eq!(m["cells"], serde_json::json!([[4, 8], [4, 24], [4, 16]]));
        }
        assert_eq!(
            e["parameter"],
            if e["symbol"] == "Panel.apply" {
                "record"
            } else {
                "word"
            }
        );
    }
    assert!(service["bindings"]
        .as_array()
        .unwrap()
        .iter()
        .any(|b| b["ordinal"] == 2
            && b["symbol"] == "Panel.commit"
            && b["observation"] == "method-commit-and-word"));
    assert!(service["entries"]
        .as_array()
        .unwrap()
        .iter()
        .any(|e| e["symbol"] == "Panel.commit"
            && e["profile"] == "wasm-scalar"
            && e["offsets"] == serde_json::json!([8, 24, 16])));
    let write = service["entries"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["symbol"] == "Register.install")
        .unwrap();
    assert_eq!(write["profile"], "wasm-direct");
    assert!(write["refinement"].is_string());
    assert!(write["storage"].is_string());
    // Frame transfers cover the two adapters over this storage
    // operation. The directly callable leaf keeps its own guarantees.
    for name in ["Panel.apply", "Panel.commit"] {
        let entry = service["entries"]
            .as_array()
            .unwrap()
            .iter()
            .find(|e| e["symbol"] == name)
            .unwrap();
        let id = entry["function"].as_u64().unwrap();
        assert_eq!(entry["execution"], format!("service_{id}_session"));
        assert_eq!(entry["commit"], format!("service_{id}_commit"));
        assert_eq!(entry["routed"], format!("service_{id}_routed"));
        assert_eq!(
            entry["frame_transfer"]["source"],
            format!("frame_retry_{id}")
        );
        assert_eq!(entry["frame_transfer"]["operation"], write["function"]);
    }
    let panel = service["entries"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["symbol"] == "Panel.apply")
        .unwrap();
    for row in panel["caller_segments"].as_array().unwrap() {
        assert_eq!(row["store"]["operation"], write["function"]);
        assert_eq!(row["store"]["agreement"], "retry_view_1");
        assert_eq!(row["store"]["provider"], "reports_1");
        assert_eq!(row["store"]["session"], "frame_session_1");
        assert_eq!(
            row["store"]["routed"],
            format!("{}_routed", row["theorem"].as_str().unwrap())
        );
    }
    assert!(write["frame_transfer"].is_null());
    check_caller_layout(&dir);
    check_examples(&dir, "wasm-service");
    let [sites, branches, span] = dispatches(&dir, &[true, false, true], Some(18));
    let path = dir.join("app.wasm");
    let mut bytes = fs::read(&path).unwrap();
    check_journal(&dir, &bytes, sites[2]);
    // The body still contains the same pairs. Flip the guard that
    // controls whether the run hook is entered. A scan alone cannot
    // prove the first pair reachable. The method proofs still stand.
    let [branch] = branches.as_slice() else {
        panic!("one conditional branch on the path to the pair")
    };
    assert_eq!(&bytes[branch - 1..=*branch], &[0x52, 0x0d]);
    bytes[branch - 1] = 0x51;
    fs::write(&path, &bytes).unwrap();
    let (code, out, err) = prove(&dir);
    assert_eq!(code, 0, "{out} {err}");
    dispatches(&dir, &[true, false, true], None);
    bytes[branch - 1] = 0x52;
    // Keep the calls and the request unchanged, but restore the
    // saved fallback arena in place of the live caller before retry.
    let owner = sites[0] - 11;
    assert_eq!(&bytes[owner - 1..=owner + 1], &[0x20, 1, 0x10]);
    bytes[owner] = 5;
    fs::write(&path, &bytes).unwrap();
    let (code, out, err) = prove(&dir);
    assert_eq!(code, 0, "{out} {err}");
    dispatches(&dir, &[true, false, true], None);
    bytes[owner] = 1;
    // Use the child link instead of the arena word as input to the
    // first subregion creation. Every observed field is unchanged.
    // Start at the first instruction of the actual callee, after its locals.
    let [pc, end]: [usize; 2] = span.try_into().unwrap();
    assert!(pc + 5 < end);
    assert_eq!(&bytes[pc..=pc + 4], &[0x20, 0, 0x28, 2, 0]);
    bytes[pc + 4] = 4;
    fs::write(path, bytes).unwrap();
    reject(&dir);
}

// Both the direct method and the adapter have a source step here,
// even though neither is marked. The independent service history
// cannot stand in for the shared method and repetition theorems.
fn check_inferred_steps(dir: &Path) {
    let mut package = manifest(dir);
    let laws = package["inferred_repetition"].as_array().unwrap();
    assert_eq!(laws.len(), 2);
    let (code, out, err) = audit(dir, "inferred");
    assert_eq!(code, 0, "{out} {err}");
    let roots = fs::read_to_string(dir.join("inferred/roots.txt")).unwrap();
    let entries = package["artifact"]["entries"].as_array().unwrap();
    for law in laws {
        let id = law["function"].as_u64().unwrap();
        let entry = entries.iter().find(|e| e["function"] == id).unwrap();
        assert_eq!(law["status"], "proved");
        for (key, name) in [("method_step", "handles"), ("repetition", "repeats")] {
            let root = format!("{name}_{id}");
            assert_eq!(entry[key], root);
            assert!(roots.lines().any(|r| r == root), "{root}");
        }
    }

    // Recreate the old omission. All service_F_retry roots and both
    // source laws are still present, but neither shared step is.
    let artifact = &mut package["artifact"];
    artifact.as_object_mut().unwrap().remove("methods");
    for entry in artifact["entries"].as_array_mut().unwrap() {
        let row = entry.as_object_mut().unwrap();
        row.remove("method_step");
        row.remove("repetition");
    }
    let path = dir.join("pkg/MANIFEST.json");
    let original = fs::read(&path).unwrap();
    fs::write(&path, serde_json::to_vec(&package).unwrap()).unwrap();
    let (code, out, err) = audit(dir, "omitted-steps");
    fs::write(path, original).unwrap();
    assert_ne!(code, 0, "{out} {err}");
    assert!(err.contains("missing checked Wasm method"), "{err}");
    assert!(!dir.join("omitted-steps/coverage.json").exists());
}

#[test]
fn wasm_service_checks_inferred_repetition_and_arithmetic_receipts() {
    if !available() {
        return;
    }
    let dir = dial("wasm-dial");
    check(&dir, "Relay.rotate", &[8], 2, true);
    check_inferred_steps(&dir);
    let [sites, _, _] = dispatches(&dir, &[true], Some(4));
    check_interval_lean(
        &dir,
        "
import Artifact
set_option maxRecDepth 8192
set_option maxHeartbeats 6000000
example : wasm_lifecycle_2_0_1_registered.map (fun (c,_,j) => (c.localId,c.link,j)) =
    some (2,28,none) := by decide +kernel
example : wasm_lifecycle_2_0_1_outcome =
    some ⟨11,7,none,[10],[6],[6]⟩ := by decide +kernel
",
    );
    // Redirect just the second request from the original pointer to
    // the first receipt in local 3. Both are i32 and point to one word.
    // The method still checks but the two request operands now differ.
    let module = dir.join("app.wasm");
    let mut bytes = fs::read(&module).unwrap();
    let [second] = sites.as_slice() else {
        panic!("one pair")
    };
    assert_eq!(&bytes[second - 2..=*second], &[0x20, 0, 0x10]);
    bytes[second - 1] = 3;
    fs::write(module, bytes).unwrap();
    let (code, out, err) = prove(&dir);
    assert_eq!(code, 0, "{out} {err}");
    dispatches(&dir, &[false], Some(4));
    let path = dir.join("main.hl");
    let src = fs::read_to_string(&path).unwrap();
    let new = src
        .replace("prior + 1", "prior + 3")
        .replace(
            "first.before == 11 && next.before == 7",
            "first.before == 13 && next.before == 9",
        )
        .replace("old(dial.reading) + 1", "old(dial.reading) + 3");
    fs::write(&path, new).unwrap();
    build(&dir);
    fs::write(&path, src).unwrap();
    reject(&dir);
}

#[test]
fn wasm_service_retains_single_call_proofs_without_repetition() {
    if !available() {
        return;
    }
    let dir = dial("wasm-dial-add");
    let path = dir.join("main.hl");
    let src = fs::read_to_string(&path)
        .unwrap()
        .replace("self.reading = d", "self.reading += d")
        .replace(
            "dial.reading == shift.desired + 2",
            "dial.reading == old(dial.reading) + (shift.desired + 2)",
        )
        .replace("next.before == 7", "next.before == 17");
    fs::write(path, src).unwrap();
    check(&dir, "Relay.rotate", &[8], 2, false);
    let package = manifest(&dir);
    let service = &package["artifact"];
    let leaf = service["entries"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["profile"] == "wasm-direct")
        .unwrap();
    assert_eq!(leaf["method_step"], format!("handles_{}", leaf["function"]));
    assert!(leaf.get("repetition").is_none());
    let (code, out, err) = audit(&dir, "single-invocation");
    assert_eq!(code, 0, "{out} {err}");
    assert!(package["inferred_repetition"]
        .as_array()
        .unwrap()
        .iter()
        .any(|m| m["status"] == "refuted"));
}

#[test]
fn unrelated_word_claims_do_not_require_an_unused_service() {
    if !available() {
        return;
    }
    let dir = dial("wasm-unused-service");
    let path = dir.join("main.hl");
    let src = fs::read_to_string(&path).unwrap();
    let defs = src.split_once("api Controls").unwrap().0;
    let unrelated = fs::read_to_string(repo().join("tests/lean/verification/ordinary.hl")).unwrap();
    fs::write(
        &path,
        format!("{defs}\ngroup operations = {{ Relay::rotate }};\n{unrelated}"),
    )
    .unwrap();
    build(&dir);
    let (code, out, err) = prove(&dir);
    assert_eq!(code, 0, "{out} {err}");
    let pkg = manifest(&dir);
    let artifact = &pkg["artifact"];
    let entries = artifact["entries"].as_array().unwrap();
    assert!(entries.iter().any(|e| e["symbol"] == "quote"), "{artifact}");
    assert!(
        entries.iter().all(|e| e["symbol"] != "Relay.rotate"),
        "{artifact}"
    );
}

#[test]
fn cleared_override_can_query_the_fallback_but_is_not_the_issued_subregion() {
    if !available() {
        return;
    }
    let dir = fixture("settings.hl", "wasm-service-clear");
    build(&dir);
    let path = dir.join("app.wasm");
    let mut bytes = fs::read(&path).unwrap();
    // Replace the local holding the first subregion with i32.const 0.
    // The setter still has its original signature and the next query
    // can return a perfectly good fallback handle.
    let index = bytes
        .windows(12)
        .position(|b| b[..5] == [0x21, 4, 0x20, 2, 0x10] && b[6..] == [128, 128, 128, 0, 32, 0])
        .unwrap();
    bytes[index + 2..index + 4].copy_from_slice(&[0x41, 0]);
    fs::write(path, bytes).unwrap();
    reject(&dir);
}

#[test]
fn imported_scalar_receiver_uses_the_canonical_method_with_its_own_history() {
    if !available() {
        return;
    }
    let dir = scratch("wasm-knob-library");
    let source = fs::read_to_string(repo().join("tests/lean/regressions/wasm-knob.hl")).unwrap();
    let (leaf, owner) = source.split_once("locus Board {").unwrap();
    fs::create_dir(dir.join("lib")).unwrap();
    fs::write(dir.join("lib/knob.hl"), leaf).unwrap();
    let owner = owner.replace("Knob", "dial::Knob");
    fs::write(
        dir.join("main.hl"),
        format!("import \"./lib\" as dial;\nlocus Board {{{owner}"),
    )
    .unwrap();
    build(&dir);
    let (code, out, err) = prove(&dir);
    assert_eq!(code, 0, "{out} {err}");
    let package = manifest(&dir);
    let leaf = package["method_projections"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["method"] == "dial::Knob::replace")
        .unwrap();
    let entry = package["artifact"]["entries"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["function"] == leaf["function"])
        .unwrap();
    let canonical = leaf["canonical_method"].as_str().unwrap();
    assert_ne!(canonical, leaf["method"].as_str().unwrap());
    let (owner, method) = canonical.rsplit_once("::").unwrap();
    assert_eq!(entry["symbol"], format!("{owner}.{method}"));
    let (code, out, err) = audit(&dir, "imported-knob");
    assert_eq!(code, 0, "{out} {err}");
    assert!(dir.join("imported-knob/coverage.json").exists());
}

#[test]
fn scalar_adapter_proves_the_reference_but_cannot_credit_a_partial_group() {
    if !available() {
        return;
    }
    let dir = scratch("wasm-service-scalar");
    let path = dir.join("main.hl");
    let source = fs::read_to_string(repo().join("tests/lean/regressions/wasm-knob.hl")).unwrap();
    fs::write(&path, &source).unwrap();
    build(&dir);
    let (code, out, err) = prove(&dir);
    assert_eq!(code, 0, "{out} {err}");
    let package = manifest(&dir);
    let artifact = &package["artifact"];
    let entry = artifact["entries"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["symbol"] == "Board.tune")
        .unwrap();
    assert_eq!(entry["abi"], "hale-receiver");
    assert_eq!(entry["profile"], "wasm-scalar");
    assert_eq!(entry["offsets"], serde_json::json!([8]));
    assert_eq!(entry["child_offset"], 4);
    let ids: Vec<_> = artifact["bindings"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|b| b["observation"] == "method-commit-and-word")
        .map(|b| b["ordinal"].as_u64().unwrap())
        .collect();
    // The third claim includes both physical entries. The last
    // group also mentions a self adapter outside these profiles.
    assert_eq!(ids, vec![0, 1, 2, 2], "{artifact}");
    for symbol in ["Board.tune", "Knob.replace"] {
        assert!(artifact["bindings"]
            .as_array()
            .unwrap()
            .iter()
            .any(|b| b["ordinal"] == 2 && b["symbol"] == symbol));
    }
    let proof = fs::read_to_string(dir.join("pkg/Artifact.lean")).unwrap();
    assert!(proof.contains("HaleReference.member c_0.2.2"));
    assert!(proof.contains("Scalar.attempts"));
    audit_method_group(&dir, "app.wasm");
    // Same store, changed returned word. Check against the original law.
    fs::write(
        &path,
        source
            .replace("return before + 2", "return before + 5")
            .replace("previous + 2", "previous + 5")
            .replace("a == 12 && b == 6", "a == 15 && b == 9"),
    )
    .unwrap();
    build(&dir);
    fs::write(path, source).unwrap();
    reject(&dir);
}

#[test]
fn direct_receiver_retains_the_old_word_and_the_untouched_field() {
    if !available() {
        return;
    }
    let dir = fixture("methods.hl", "wasm-direct");
    build(&dir);
    let (code, out, err) = prove(&dir);
    assert_eq!(code, 0, "{out} {err}");
    let package = manifest(&dir);
    let artifact = &package["artifact"];
    let entry = artifact["entries"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["symbol"] == "Ledger.apply")
        .unwrap();
    assert_eq!(entry["profile"], "wasm-direct");
    assert!(entry["child_offset"].is_null());
    assert_eq!(entry["offsets"], serde_json::json!([8, 16]));
    assert!(entry["storage"].is_string());
    assert!(entry["refinement"].is_null());
    let bindings = artifact["bindings"].as_array().unwrap();
    for id in 0..4 {
        assert!(
            bindings
                .iter()
                .any(|b| b["ordinal"] == id && b["symbol"] == "Ledger.apply"),
            "{artifact}"
        );
    }
    // This direct service has an invocation but no separate step.
    assert!(entry.get("method_step").is_none());
    let (code, out, err) = audit_methods(&dir, "app.wasm", &package, "valid");
    assert_eq!(code, 0, "{out} {err}");
    let mut changed = package.clone();
    changed["artifact"]["bindings"][0]["observation"] = "method-commit-and-receipt".into();
    let (code, out, err) = audit_methods(&dir, "app.wasm", &changed, "receipt");
    assert_ne!(code, 0, "{out} {err}");
    assert!(err.contains("method observation mismatch"), "{out} {err}");
    assert!(!dir.join("receipt/coverage.json").exists());
    fs::write(dir.join("pkg/MANIFEST.json"), package.to_string()).unwrap();
    // Redirect the actual store to the other valid, aligned field.
    // The value returned from the original load is unchanged.
    let file = dir.join("app.wasm");
    let mut bytes = fs::read(&file).unwrap();
    let instruction = [0x7c, 0x37, 3, 8, 0x20, 2, 0x0b];
    let at = bytes
        .windows(instruction.len())
        .position(|w| w == instruction)
        .unwrap();
    bytes[at + 3] = 16;
    fs::write(file, bytes).unwrap();
    reject(&dir);
}

#[test]
fn unmarked_store_keeps_independent_evidence_without_a_retry_theorem() {
    if !available() {
        return;
    }
    let dir = fixture("methods.hl", "wasm-unmarked");
    let path = dir.join("main.hl");
    let src = fs::read_to_string(&path)
        .unwrap()
        .replace("self.balance = self.balance + n", "self.balance = n")
        .replace("balance == old(balance) + n", "balance == n")
        .replace("ledger.balance == 13", "ledger.balance == 9");
    fs::write(path, src).unwrap();
    build(&dir);
    let (code, out, err) = prove(&dir);
    assert_eq!(code, 0, "{out} {err}");
    let pkg = manifest(&dir);
    let artifact = &pkg["artifact"];
    let entry = artifact["entries"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["symbol"] == "Ledger.apply")
        .unwrap();
    assert!(entry["invocation"].is_string());
    assert!(entry["storage"].is_string());
    assert!(entry["refinement"].is_null());
    assert_eq!(artifact["bindings"].as_array().unwrap().len(), 4);
}
