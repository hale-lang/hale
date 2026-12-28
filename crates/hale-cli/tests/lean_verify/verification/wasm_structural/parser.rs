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
        assert_eq!(targets.len(), 6);
        let routes = r["prefixes"].as_array().unwrap();
        assert!(routes
            .iter()
            .any(|p| p["cells"] == 2 && p["closed"] == true));
        assert!(routes.iter().any(|p| {
            p["cells"] == 3
                && p["closed"] == false
                && p["guards"]
                    == serde_json::json!([
                        {"word":2,"equal":false,"value":0}, {"word":1,"equal":false,"value":0}
                    ])
        }));
        let folded = routes.iter().find(|p| p.get("fold").is_some()).unwrap();
        assert_eq!(folded["cells"], 10);
        assert_eq!(folded["closed"], false);
        assert_eq!(
            folded["fold"],
            serde_json::json!({"start":3,"seed":0,"scale":2,"value":0})
        );
        assert_eq!(
            folded["guards"],
            serde_json::json!([
                {"word":2,"equal":true,"value":0},{"word":1,"equal":false,"value":0},{"word":0,"equal":true,"value":1}
            ])
        );
        // Use a different register for the final flag, build a different
        // prefix, change the equality and consume a different suffix.
        change(
            "argument",
            &[0x42, 1, 0x42, 0, 0x42, 0, 0x42, 0, 0x42, 1, 0x20, 5, 0x10],
            11,
            6,
        );
        change(
            "shift",
            &[
                0x20, 11, 0x20, 4, 0x42, 1, 0x86, 0x7c, 0x42, 0, 0x42, 1, 0x20, 7, 0x10,
            ],
            5,
            2,
        );
        change(
            "end",
            &[
                0x20, 11, 0x20, 4, 0x42, 1, 0x86, 0x7c, 0x22, 3, 0x42, 0, 0x52, 0x0d, 0,
            ],
            11,
            1,
        );
        change("room", &[0x20, 0, 0x20, 10, 0x42, 7, 0x10], 5, 6);
        let suffix = [
            0x20, 5, 0x41, 5, 0x36, 2, 0, 0x0c, 1, 0x0b, 0x20, 0, 0x20, 4, 0x41, 12, 0x6a, 0x28, 0,
            0, 0x20, 2, 0x42, 0x7f, 0x7c, 0x10,
        ];
        change("remaining", &suffix, 23, 0x7e);
        change("trailing", &suffix, 3, 0);
        // Read the next link from a word field, reverse the deeper
        // comparison, or reuse the first word for the second test.
        change(
            "link",
            &[
                0x20, 4, 0x41, 12, 0x6a, 0x28, 0, 0, 0x21, 3, 0x20, 4, 0x29, 0, 4,
            ],
            3,
            4,
        );
        change(
            "third",
            &[0x20, 7, 0x29, 0, 4, 0x42, 0, 0x52, 0x0d, 0],
            7,
            0x51,
        );
        change(
            "earlier",
            &[0x20, 6, 0x50, 0x0d, 0, 0x20, 0, 0x42, 4, 0x42, 16],
            1,
            5,
        );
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
        // Even with the original names and worker scope, a changed
        // recurrence must fail the reconstructed Lean type.
        let mut forged = m.clone();
        let paths = forged["artifact"]["parser_results"][0]["prefixes"]
            .as_array_mut()
            .unwrap();
        let folded = paths.iter_mut().find(|p| p.get("fold").is_some()).unwrap();
        folded["fold"]["scale"] = serde_json::json!(4);
        audit_results(
            dir,
            "app.wasm",
            &forged,
            "forged-prefix",
            Some("could not confirm linked reference or structural observations"),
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
  let peek := fun b => if {full} then none else
    let cell := some (1,true)
    ParserResult.eval [0,1,1,0]
      (ParserResult.readPrefix b {ns}.group 1 cell cell [cell,none])
  let stages := fun b => if {full} then [] else
    let cell := some (1,true)
    let first := ParserResult.readPrefix b {ns}.group 1 cell cell [cell,none]
    let reader := ParserResult.read b {ns}.group 4 cell none
    let suffix := ParserResult.read b {ns}.group 5 cell none
    [ParserResult.eval [1,3,0,0] first,
     ParserResult.eval [1,0,1,2,2,0,1,1] reader,
     ParserResult.eval [0,0,1,6,0,0,1,1] reader,
     ParserResult.eval [1,0,0] suffix, ParserResult.eval [1,0,7] suffix]
  let original := transition artifactBytes
  let reached := stages artifactBytes
  unless reached.all Option.isSome do throw (IO.userError "missing reader transition")
  let deeper := peek artifactBytes
  unless {full} || deeper == some ([], .make 2 [] none) do
    throw (IO.userError "no linked three-cell transition")
  unless original.isSome do throw (IO.userError "no recursive transition")
  for file in args do
    let d ← IO.FS.readBinFile file
    let b : HaleWasm.Bytes := ⟨d.size,d.data.foldr (fun x n => n * 256 + x.toNat) 1⟩
    if transition b == original && peek b == deeper && stages b == reached then throw (IO.userError file)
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
