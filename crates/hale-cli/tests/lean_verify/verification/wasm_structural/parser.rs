//! Exercise the same checked worker as the return proof. A mutation can
//! still decode successfully, but must lose the original transition.
use super::*;

pub(super) fn check(dir: &Path, m: &serde_json::Value, full: bool) {
    let results = m["artifact"]["parser_results"].as_array().unwrap();
    assert_eq!(results.len(), 1);
    let r = &results[0];
    let ns = format!("Parser{}_{}", r["ordinal"], r["function"]);
    let targets = r["targets"].as_array().unwrap();
    assert_eq!(r["scope"], "worker");
    let bytes = fs::read(dir.join("app.wasm")).unwrap();
    let probe = scratch("wasm-parser-worker");
    let mut paths = vec![];
    let mut change = |name: &str, pattern: &[u8], at: usize, word: u8| {
        mutate_word(&probe, &bytes, pattern, at, word);
        let file = probe.join(format!("{name}.wasm"));
        fs::rename(probe.join("app.wasm"), &file).unwrap();
        paths.push(file);
    };
    let mut wrong = m.clone();
    let row = &mut wrong["artifact"]["parser_results"][0];
    if full {
        assert_eq!(r["domain"], "all");
        assert_eq!(targets.len(), 1);
        // Send the remaining first argument twice. Then separately lose
        // a bit of the result or store the wrong child after the call.
        change("operand", &[0x21, 4, 0x20, 0, 0x20, 1, 0x20, 2, 0x10], 7, 1);
        change(
            "mask",
            &[0x22, 1, 0x20, 5, 0x42, 15, 0x83, 0x37, 0, 4],
            5,
            7,
        );
        change(
            "child",
            &[
                0x20, 1, 0x41, 12, 0x6a, 0x20, 2, 0x36, 0, 0, 0x0b, 0x20, 4, 0x20, 0, 0x10,
            ],
            6,
            1,
        );
        row["targets"][0]["symbol"] = serde_json::json!("finishSamples");
    } else {
        assert_eq!(r["domain"], "empty_first_or_short_second");
        assert_eq!(targets.len(), 4);
        let recur = [0x20, 0, 0x20, 5, 0x20, 0, 0x20, 0, 0x20, 2, 0x10];
        change("tail", &recur, 3, 2);
        change("second", &recur, 9, 5);
        // Both locals carry the same constructor image. Returning the
        // original reply bypasses the copy into the caller's arena.
        let at = bytes.windows(recur.len()).position(|w| w == recur).unwrap();
        let end = bytes[at..]
            .windows(3)
            .position(|w| w == [0x20, 0, 0x0b])
            .unwrap();
        change("uncopied", &bytes[at..at + end + 3], end + 1, 1);
        change(
            "guard",
            &[
                0x20, 6, 0x42, 1, 0x52, 0x0d, 2, 0x0b, 0x20, 0, 0x20, 2, 0x10,
            ],
            3,
            0,
        );
        row["domain"] = serde_json::json!("all");
    }
    let check = probe.join("Parser.lean");
    fs::write(
        &check,
        format!(
            r#"import Artifact
open HaleWasm.Heap.Spine
def main (args : List String) : IO Unit := do
  let transition := fun b => ParserResult.eval [15,0]
    (ParserResult.read b {ns}.group 0 (some (1,true)) (some (1,true)))
  let original := transition artifactBytes
  unless original.isSome do throw (IO.userError "no recursive transition")
  for file in args do
    let d ← IO.FS.readBinFile file
    let b : HaleWasm.Bytes := ⟨d.size,d.data.foldr (fun x n => n * 256 + x.toNat) 1⟩
    if transition b == original then throw (IO.userError file)
"#
        ),
    )
    .unwrap();
    let result = std::process::Command::new(lake().unwrap())
        .current_dir(dir.join("pkg"))
        .args(["env", "lean", "--run"])
        .arg(check)
        .args(paths)
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}{}",
        String::from_utf8_lossy(&result.stdout),
        String::from_utf8_lossy(&result.stderr)
    );
    fs::remove_dir_all(probe).unwrap();
    audit_results(
        dir,
        "app.wasm",
        &wrong,
        "forged-parser",
        Some("invalid parser worker"),
    );
}
