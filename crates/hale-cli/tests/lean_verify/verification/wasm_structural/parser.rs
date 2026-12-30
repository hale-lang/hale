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
    // Pin each mutation to the observation it must change. Decoding
    // unrelated targets would both repeat work and let a different
    // missing observation mask a surviving mutation.
    let mut change = |observation: &str, name: &str, pattern: &[u8], at: usize, word: u8| {
        mutate_word(&probe, &bytes, pattern, at, word);
        let file = probe.join(format!("{name}.wasm"));
        fs::rename(probe.join("app.wasm"), &file).unwrap();
        paths.push(std::ffi::OsString::from(observation));
        paths.push(file.into_os_string());
    };
    let mut wrong = m.clone();
    let row = &mut wrong["artifact"]["parser_results"][0];
    if full {
        assert_eq!(r["domain"], "all");
        assert_eq!(targets.len(), 1);
        // Send the remaining first argument twice. Then separately lose
        // a bit of the result or store the wrong child after the call.
        change(
            "outer",
            "operand",
            &[0x21, 4, 0x20, 0, 0x20, 1, 0x20, 2, 0x10],
            7,
            1,
        );
        change(
            "outer",
            "mask",
            &[0x22, 1, 0x20, 5, 0x42, 15, 0x83, 0x37, 0, 4],
            5,
            7,
        );
        change(
            "outer",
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
            "prefix",
            "argument",
            &[0x42, 1, 0x42, 0, 0x42, 0, 0x42, 0, 0x42, 1, 0x20, 5, 0x10],
            11,
            6,
        );
        change(
            "cell",
            "shift",
            &[
                0x20, 11, 0x20, 4, 0x42, 1, 0x86, 0x7c, 0x42, 0, 0x42, 1, 0x20, 7, 0x10,
            ],
            5,
            2,
        );
        change(
            "cell",
            "end",
            &[
                0x20, 11, 0x20, 4, 0x42, 1, 0x86, 0x7c, 0x22, 3, 0x42, 0, 0x52, 0x0d, 0,
            ],
            11,
            1,
        );
        change("cell", "room", &[0x20, 0, 0x20, 10, 0x42, 7, 0x10], 5, 6);
        let suffix = [
            0x20, 5, 0x41, 5, 0x36, 2, 0, 0x0c, 1, 0x0b, 0x20, 0, 0x20, 4, 0x41, 12, 0x6a, 0x28, 0,
            0, 0x20, 2, 0x42, 0x7f, 0x7c, 0x10,
        ];
        change("padding", "remaining", &suffix, 23, 0x7e);
        change("padding", "trailing", &suffix, 3, 0);
        // Read the next link from a word field, reverse the deeper
        // comparison, or reuse the first word for the second test.
        change(
            "prefix",
            "link",
            &[
                0x20, 4, 0x41, 12, 0x6a, 0x28, 0, 0, 0x21, 3, 0x20, 4, 0x29, 0, 4,
            ],
            3,
            4,
        );
        change(
            "prefix",
            "third",
            &[0x20, 7, 0x29, 0, 4, 0x42, 0, 0x52, 0x0d, 0],
            7,
            0x51,
        );
        change(
            "prefix",
            "earlier",
            &[0x20, 6, 0x50, 0x0d, 0, 0x20, 0, 0x42, 4, 0x42, 16],
            1,
            5,
        );
        // Read the boundary tag instead of its child, or return the
        // preceding plan rather than the continuation on the join.
        change(
            "boundary",
            "boundary",
            &[0x28, 0, 4, 0x21, 1, 0x0c, 1],
            2,
            0,
        );
        change(
            "join",
            "join",
            &[0x20, 2, 0x21, 1, 0x20, 3, 0x50, 0x0d, 1],
            1,
            1,
        );
        let recur = [0x20, 0, 0x20, 5, 0x20, 0, 0x20, 0, 0x20, 2, 0x10];
        change("outer", "tail", &recur, 3, 2);
        change("outer", "second", &recur, 9, 5);
        // Both locals carry the same constructor image. Returning the
        // original reply bypasses the copy into the caller's arena.
        let at = bytes.windows(recur.len()).position(|w| w == recur).unwrap();
        let end = bytes[at..]
            .windows(3)
            .position(|w| w == [0x20, 0, 0x0b])
            .unwrap();
        change("outer", "uncopied", &bytes[at..at + end + 3], end + 1, 1);
        change(
            "outer",
            "guard",
            &[
                0x20, 6, 0x42, 1, 0x52, 0x0d, 2, 0x0b, 0x20, 0, 0x20, 2, 0x10,
            ],
            3,
            0,
        );
        let reader = &r["reader"];
        assert_eq!(reader["target"], 4);
        assert_eq!(reader["scope"], "worker");
        assert_eq!(reader["unit"]["target"], 1);
        assert_eq!(reader["erased"], 5);
        assert_eq!(
            reader["arguments"],
            serde_json::json!([1, "count", "accumulator", 0, 1, 1, "flag"])
        );
        assert_eq!(reader["tokens"]["scope"], "worker");
        assert_eq!(reader["tokens"]["target"], reader["target"]);
        assert_eq!(reader["tokens"]["unit"]["target"], reader["unit"]["target"]);
        // Keep the types, but change a retained word comparison, a bit
        // weight, the reservation threshold, shift mask, a call operand,
        // a span guard and the row tag of the second span constructor.
        change(
            "tokens",
            "length-base",
            &[0x20, 0, 0x42, 0x88, 2, 0x55, 0x0d, 0],
            3,
            0x87,
        );
        change(
            "tokens",
            "length-weight",
            &[
                0x20, 11, 0x20, 6, 0x7e, 0x20, 5, 0x7c, 0x20, 6, 0x42, 1, 0x86,
            ],
            3,
            5,
        );
        change(
            "tokens",
            "distance-limit",
            &[0x22, 3, 0x42, 30, 0x53, 0x0d, 0],
            3,
            29,
        );
        change(
            "tokens",
            "distance-shift",
            &[
                0x42, 15, 0x83, 0x86, 0x42, 1, 0x7c, 0x20, 5, 0x42, 1, 0x20, 7, 0x10,
            ],
            1,
            7,
        );
        change(
            "tokens",
            "direct-distance",
            &[0x20, 0, 0x20, 5, 0x20, 3, 0x42, 1, 0x7c, 0x20, 0],
            5,
            5,
        );
        change(
            "tokens",
            "distance-extra",
            &[0x20, 11, 0x20, 6, 0x7e, 0x20, 4, 0x7c, 0x20, 0],
            6,
            5,
        );
        change(
            "tokens",
            "span-mask",
            &[0x20, 1, 0x42, 0x80, 2, 0x83, 0x50],
            3,
            0x81,
        );
        let row_store = [
            0x20, 6, 0x41, 8, 0x36, 2, 0, 0x20, 5, 0x20, 6, 0x36, 2, 0, 0x20, 6, 0x41, 12, 0x6a,
            0x20, 2, 0x36, 0, 0,
        ];
        let at = bytes
            .windows(row_store.len())
            .rposition(|w| w == row_store)
            .unwrap();
        change(
            "tokens",
            "span-tag",
            &bytes[at..at + row_store.len() + 12],
            3,
            7,
        );
        // Break both literal biases, the forwarded accumulator, the
        // returned literal child, the unread suffix and the reserved edge.
        change(
            "cell",
            "short-bias",
            &[0x22, 9, 0x20, 3, 0x42, 0x50, 0x7c, 0x37, 0, 4],
            5,
            0x51,
        );
        change(
            "cell",
            "long-bias",
            &[0x20, 4, 0x42, 1, 0x86, 0x20, 11, 0x7c, 0x42, 0x80, 0x7e],
            9,
            0x81,
        );
        change(
            "cell",
            "continue",
            &[0x20, 10, 0x42, 1, 0x42, 8, 0x20, 3, 0x42, 0, 0x42, 1],
            7,
            4,
        );
        change(
            "cell",
            "literal-child",
            &[0x20, 9, 0x41, 12, 0x6a, 0x20, 10, 0x36, 0, 0, 0x0c, 8],
            6,
            1,
        );
        change(
            "cell",
            "unread",
            &[0x22, 9, 0x20, 10, 0x36, 0, 4, 0x20, 9, 0x41, 6],
            3,
            1,
        );
        change(
            "cell",
            "reserved",
            &[0x20, 3, 0x42, 0xc8, 1, 0x54, 0x0d, 4],
            3,
            0xc7,
        );
        change(
            "empty",
            "truncated",
            &[
                0x20, 9, 0x41, 1, 0x36, 2, 0, 0x0c, 1, 0x0b, 0x41, 0, 0x21, 1, 0x20, 10, 0x41, 1,
                0x47, 0x0d, 0, 0x20, 9, 0x41, 12, 0x6a, 0x28, 0, 0, 0x21, 10, 0x20, 9, 0x29, 0, 4,
                0x21, 11, 2, 0x40, 2,
            ],
            3,
            3,
        );
        let mut wrong_positions = m.clone();
        wrong_positions["artifact"]["parser_results"][0]["reader"]["arguments"]
            .as_array_mut()
            .unwrap()
            .swap(1, 2);
        audit_results(
            dir,
            "app.wasm",
            &wrong_positions,
            "reader-positions",
            Some("could not confirm linked reference or structural observations"),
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
    let coverage = if full {
        "  let tokenPass := fun (_ : HaleWasm.Bytes) => true\n".to_owned()
    } else {
        let model = format!("HaleIR.Equations{}.D{}", r["ordinal"], r["input"]);
        // Exercise the exact predicate occurring in the theorem. Include
        // both ends of the two widths and every cut of a mixed stream.
        format!(
            r#"  let accepts := fun (xs : List Nat) (flag : BitVec 64) =>
    {ns}.Accepts (xs.foldr (fun w t => {model}.c1 (BitVec.ofNat 64 w) t) {model}.c0) 0 0 flag
  let stop := List.replicate 7 0
  let short := [0,0,1,1,0,0,0,0] ++ [1,0,1,1,1,1,1,1]
  let long := [1,1,0,0,1,0,0,0,0] ++ List.replicate 9 1
  let stream := short ++ long ++ short ++ stop
  unless (List.range (stream.length + 1)).all (fun i => accepts (stream.take i) 1) do
    throw (IO.userError "missing finite prefix or end marker")
  unless accepts (long ++ stop ++ [0,0,0,0,0,0,1]) 0 &&
      accepts (short ++ stop ++ List.replicate 8 1) 1 &&
      accepts (long ++ [1,1,0,0,0,1,1,0]) 1 && accepts [1,1,0,0,0,1,1,1] 1 do
    throw (IO.userError "lost boundary, excess padding or reserved code")
  if accepts (long ++ [0,0,0,0,0,0,1]) 1 || accepts (short ++ [1,1,0,0,0,0,0,0]) 1 then
    throw (IO.userError "literal predicate unexpectedly accepts a length")
  let tokenPass := fun b =>
    let route := ParserResult.readTokens b {ns}.group 4 (1,true)
    let next := fun (ws : List (BitVec 64)) => some ([ParserResult.Request.mk 4 [1] ws], ParserResult.Result.pass 3)
    let append := fun (n d : BitVec 64) => some ([ParserResult.Request.mk 4 [1] [1,0,0,0,1,1],
      ParserResult.Request.mk ({ns}.group.targets.length + {ns}.Tokens.appender) [3] [n,d]], ParserResult.Result.pass 4)
    ParserResult.eval [0,0,1,6,4,0,1,1] route == next [3,0,0,10,1,1] &&
    ParserResult.eval [1,0,1,6,4,0,1,1] route == next [2,1,0,11,1,1] &&
    ParserResult.eval [0,0,1,7,98,0,1,1] route == next [2,5,0,227,1,1] &&
    ParserResult.eval [1,0,1,7,98,0,1,1] route == next [3,0,0,258,1,1] &&
    ParserResult.eval [1,0,2,2,0,17,2,1] route == next [2,1,0,19,4,1] &&
    ParserResult.eval [1,0,2,1,0,242,16,1] route == next [3,0,0,258,1,1] &&
    ParserResult.eval [1,0,3,4,1,19,1,1] route == append 19 4 &&
    ParserResult.eval [0,0,3,4,2,19,1,1] route == next [4,1,5,19,1,1] &&
    ParserResult.eval [1,0,3,4,14,258,1,1] route == next [4,13,24577,258,1,1] &&
    ParserResult.eval [0,0,3,4,15,258,1,1] route == some ([],.make 3 [] none) &&
    ParserResult.eval [1,0,3,4,15,258,1,1] route == some ([],.make 3 [] none) &&
    ParserResult.eval [1,0,4,1,28672,258,4096,1] route == append 258 32768 &&
    Append.read b {ns}.t0.entry {ns}.Tokens.appender 8 {ns}.Tokens.spanNames == some {ns}.Tokens.stages
  unless tokenPass artifactBytes do throw (IO.userError "missing token transition")
"#
        )
    };
    let caller = super::frame_reader::check(dir, m, full);
    let check = probe.join("Parser.lean");
    fs::write(
        &check,
        format!(
            r#"import Artifact
open HaleWasm.Heap.Spine
{caller}
def main (args : List String) : IO Unit := do
{coverage}  let transition := fun b => ParserResult.eval [15,0]
    (ParserResult.read b {ns}.group 0 (some (1,true)) (some (1,true)))
  let cell := some (1,true)
  let readHead := fun b =>
    let first := ParserResult.readPrefix b {ns}.group 1 cell cell [cell,none]
    [ParserResult.eval [0,1,1,0] first, ParserResult.eval [1,3,0,0] first]
  let stages := fun b =>
    let reader := ParserResult.read b {ns}.group 4 cell none
    [ParserResult.eval [1,0,1,2,2,0,1,1] reader,
     ParserResult.eval [0,0,1,6,0,0,1,1] reader,
     ParserResult.eval [0,0,1,6,0,0,1,0] reader,
     ParserResult.eval [0,0,1,7,24,0,1,1] reader,
     ParserResult.eval [1,0,1,7,99,0,1,1] reader,
     ParserResult.eval [0,0,1,7,100,0,1,1] reader,
     ParserResult.eval [0,0,1,8,200,0,1,0] reader]
  let empty := fun b =>
    ParserResult.eval [0,0,1,7,24,0,1,0] (ParserResult.read b {ns}.group 4 (some (0,false)) none)
  let padding := fun b =>
    let suffix := ParserResult.read b {ns}.group 5 cell none
    [ParserResult.eval [1,0,0] suffix, ParserResult.eval [1,0,7] suffix]
  let boundary := fun b => ParserResult.eval [0,0] (ParserResult.readLink b {ns}.group 2 6)
  let join := fun b => ParserResult.eval [0,0,0] (ParserResult.readLink b {ns}.group 3 6)
  let original := transition artifactBytes
  unless original.isSome do throw (IO.userError "no recursive transition")
  let first := if {full} then [] else readHead artifactBytes
  let reached := if {full} then [] else stages artifactBytes
  let cut := if {full} then none else empty artifactBytes
  let remaining := if {full} then [] else padding artifactBytes
  if !{full} then
    unless (first ++ reached ++ [cut] ++ remaining).all Option.isSome do
      throw (IO.userError "missing reader transition")
    unless first.head? == some (some ([], .make 2 [] none)) do
      throw (IO.userError "no linked three-cell transition")
    unless boundary artifactBytes == some ([], .pass 1) && join artifactBytes == some ([], .pass 1) do
      throw (IO.userError "missing unread suffix or continuation")
  unless args.length % 2 == 0 do throw (IO.userError "missing mutation path")
  for i in [:args.length / 2] do
    let kind := args[2*i]!
    let file := args[2*i+1]!
    let d ← IO.FS.readBinFile file
    let b : HaleWasm.Bytes := ⟨d.size,d.data.foldr (fun x n => n * 256 + x.toNat) 1⟩
    let changed : Bool := match kind with
      | "outer" => transition b != original
      | "prefix" => readHead b != first
      | "padding" => padding b != remaining
      | "empty" => empty b != cut
      | "cell" => stages b != reached
      | "boundary" => boundary b != some ([], .pass 1)
      | "join" => join b != some ([], .pass 1)
      | "tokens" => !tokenPass b
      | _ => false
    unless changed do throw (IO.userError file)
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
