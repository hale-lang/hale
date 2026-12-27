//! Both calls must execute on the actual intermediate image. Keep these
//! separate from the original suite in which only the consumer survives.
use super::*;

const CLIPPED: &str = r#"import "./deflate" as wire { Output, ResultCode, checkedPrefix, restricted, status, totalBytes };

group clipped = { checkedPrefix };
claims { checked: require refines(all clipped, restricted); }

fn main() {
    let empty = Output { };
    let next = Output { node: ResultCode::Byte(2, empty) };
    let pair = Output { node: ResultCode::Byte(1, next) };
    let complete = checkedPrefix(pair, 2, 393220, 1, 0);
    std::test::assert(status(complete) == 0, "matching checksum");
    std::test::assert(totalBytes(complete) == 3, "two bytes");
    let clipped = checkedPrefix(pair, 1, 0, 0, 1);
    std::test::assert(status(clipped) == 5, "full before checksum");
    std::test::assert(totalBytes(clipped) == 1, "short buffer");
    let changed = checkedPrefix(next, 3, 2, 0, 3);
    std::test::assert(status(changed) == 6, "wrong checksum");
    std::test::assert(totalBytes(changed) == 2, "partial delivery");
    let invalid = Output { node: ResultCode::Dictionary };
    std::test::assert(status(checkedPrefix(invalid, 0, 0, 0, 0)) == 7, "earlier error");
}
"#;

const SENSOR: &str = r#"// A log can end cleanly only after consuming the requested number of readings.
type Log { row: Row = Row::Done; }
type Row = enum { Done, Missing, Invalid, Limit, Reading(Int, Log) };

fn restrict(rows: Log, n: Int) -> Log {
    return match rows.row {
        Row::Reading(w, rest) -> if n == 0 { Log { row: Row::Limit } }
        else { Log { row: Row::Reading(w, restrict(rest, n - 1)) } },
        Row::Done -> Log { row: Row::Done },
        Row::Missing -> Log { row: Row::Missing },
        Row::Invalid -> Log { row: Row::Invalid },
        Row::Limit -> Log { row: Row::Limit },
    };
}

fn finish(rows: Log, expected: Int) -> Log {
    return match rows.row {
        Row::Reading(w, rest) -> Log { row: Row::Reading(w, finish(rest, expected - 1)) },
        Row::Done -> if expected == 0 { Log { row: Row::Done } } else { Log { row: Row::Missing } },
        Row::Missing -> Log { row: Row::Missing },
        Row::Invalid -> Log { row: Row::Invalid },
        Row::Limit -> Log { row: Row::Limit },
    };
}

fn logPrefix(xs: Log, n: Int, count: Int) -> Log { return finish(restrict(xs, n), count); }
fn report(xs: Log, n: Int, count: Int) -> Log { return restrict(finish(xs, count), n); }

group bounded = { logPrefix };
claims { prefix: require refines(all bounded, report); }

fn total(xs: Log) -> Int {
    return match xs.row {
        Row::Done -> 0,
        Row::Invalid -> -10,
        Row::Limit -> -20,
        Row::Missing -> -30,
        Row::Reading(w, rest) -> w + total(rest),
    };
}

fn main() {
    let last = Log { row: Row::Reading(8, Log { }) };
    let both = Log { row: Row::Reading(5, last) };
    std::test::assert(total(logPrefix(both, 2, 2)) == 13, "complete");
    std::test::assert(total(logPrefix(both, 1, 2)) == -15, "full");
    std::test::assert(total(logPrefix(last, 4, 3)) == -22, "short");
    std::test::assert(total(logPrefix(Log { row: Row::Invalid }, 0, 1)) == -10, "invalid");
}
"#;

fn check_pair(dir: &Path, source: &str, words: usize) {
    fs::write(dir.join("main.hl"), source).unwrap();
    build(dir);
    check_export(dir, "0\n");
    let (code, out, err) = verify(dir);
    assert_eq!(code, 0, "{out} {err}");
    let mut m = manifest(dir);
    let b = &m["artifact"]["bindings"][0];
    assert_eq!(b["observation"], "composed-recursive-image");
    assert_eq!(b["forwarded_words"], words);
    assert_eq!(b["prior"]["arguments"], serde_json::json!([1]));
    assert_eq!(b["capacity"], "c_0_capacity");
    assert_eq!(m["artifact"]["entries"][0]["arity"], words);
    assert_eq!(m["sequence_bounds"][0]["argument"], 1);
    audit_results(dir, "app.wasm", &m, "graph", None);
    // A readable slot that belongs to the second worker cannot replace
    // the capacity argument of the first.
    m["artifact"]["bindings"][0]["prior"]["arguments"][0] = serde_json::json!(2);
    audit_results(
        dir,
        "app.wasm",
        &m,
        "swapped",
        Some("invalid register partition"),
    );
}

#[test]
fn distinct_checksum_and_capacity_arguments_share_the_exact_prefix() {
    if available() {
        check_pair(&window_modules("wasm-checked-prefix"), CLIPPED, 4);
    }
}

#[test]
fn readings_distinguish_full_capacity_from_a_missing_sample() {
    if available() {
        check_pair(&scratch("wasm-distinct-counts"), SENSOR, 2);
    }
}

#[test]
fn signed_checksum_update_is_required_even_on_nonnegative_commands() {
    if !available() {
        return;
    }
    let dir = window_modules("wasm-prefix-registers");
    fs::write(dir.join("main.hl"), CLIPPED).unwrap();
    build(&dir);
    check_export(&dir, "0\n");
    let path = dir.join("app.wasm");
    let mut bytes = fs::read(&path).unwrap();
    let operand = [0x42, 0xf1, 0xff, 0x03, 0x81]; // 65521, i64.rem_s
    let matches: Vec<_> = bytes
        .windows(operand.len())
        .enumerate()
        .filter_map(|(i, window)| (window == operand).then_some(i))
        .collect();
    assert_eq!(matches.len(), 2);
    bytes[matches[1] + operand.len() - 1] = 0x82; // i64.rem_u
    fs::write(&path, bytes).unwrap();
    check_export(&dir, "0\n");
    rejects(&dir);
    let m = manifest(&dir);
    assert_eq!(
        m["artifact"]["bindings"][0]["observation"],
        "composed-recursive-image"
    );
}

#[test]
fn retained_stage_must_run_and_supply_the_delivered_result() {
    if !available() {
        return;
    }
    let dir = zlib_frame("wasm-retained-path");
    // Keep the expansion and enclosing frame with its supporting laws.
    let path = dir.join("main.hl");
    let source = fs::read_to_string(&path).unwrap();
    let (imports, _) = source.split_once("group octetReaders").unwrap();
    let (_, claims) = source.split_once("group sums").unwrap();
    let (laws, _) = claims.split_once("    transferred:").unwrap();
    let (_, main) = source.split_once("fn main()").unwrap();
    fs::write(
        path,
        format!("{imports}group sums{laws}}}\nfn main(){main}"),
    )
    .unwrap();
    let (code, out, err) = run(
        &[
            "build",
            "--lean-derive",
            "main.hl",
            "--target",
            "wasm32",
            "-o",
            "app.wasm",
        ],
        &dir,
    );
    assert_eq!(code, 0, "{out} {err}");
    let (code, out, err) = run(
        &[
            "verify",
            "main.hl",
            "--target",
            "wasm32",
            "--lean-derive",
            "--lean",
            "pkg",
            "--lean-artifact",
            "app.wasm",
        ],
        &dir,
    );
    assert_eq!(code, 0, "{out} {err}");

    // Both rewrites are definitionally equal to the real caller. All
    // the kernel proofs still check. Only the claimed path has changed.
    let mut m = manifest(&dir);
    let transfer = &mut m["artifact"]["byte_transfers"][0];
    let ordinal = &transfer["ordinal"];
    let path = dir.join("pkg/Proofs.lean");
    let source = fs::read_to_string(&path).unwrap();
    let ns = format!("namespace HaleIR.Equations{ordinal}\n");
    let (before, source) = source.split_once(&ns).unwrap();
    let sites = transfer["source_calls"].as_array_mut().unwrap();
    let wrapper = sites[0]["path"][0].as_u64().unwrap();
    let inner = sites[1]["path"][0].as_u64().unwrap();
    assert_eq!(sites[0]["path"], serde_json::json!([wrapper, inner]));
    let def = |i| {
        let start = format!("def f{i} ");
        source.lines().find(|l| l.starts_with(&start)).unwrap()
    };
    let (head, result) = def(inner).split_once(" := ").unwrap();
    let (caller, call) = def(wrapper).split_once(" := ").unwrap();
    let input = call
        .strip_prefix(&format!("(f{inner} "))
        .unwrap()
        .strip_suffix(" x1)")
        .unwrap();
    let ty = head.rsplit_once(" : ").unwrap().1;
    let worker = sites[1]["prepared"]["stage"]["worker"].as_u64().unwrap();
    // Leave the reader explicit so the independent reader substitution
    // still checks. Only the ignored operand calls the named consumer.
    let alternate = result.replace(&format!("(f{worker} "), "(alternate ");
    assert_ne!(alternate, result);
    let direct = format!(
        "def alternate := f{worker}\ndef ignoreFirst (_ y : {ty}) := y\n\
         {head} := ignoreFirst {result} {alternate}"
    );
    // Inline the original inner call into the other caller, but only
    // under a dead conditional. Record that shorter path in the manifest.
    sites[0]["path"] = serde_json::json!([wrapper]);
    let dead = format!(
        "{caller} := if False then {} else {}",
        result.replace("x0", input),
        alternate.replace("x0", input)
    );
    let changed = source
        .replacen(def(inner), &direct, 1)
        .replacen(def(wrapper), &dead, 1);
    let changed = format!("{before}{ns}{changed}");
    fs::write(path, &changed).unwrap();
    let rejected = |s: &serde_json::Value, reason: &str| {
        let root = s["prepared"]["stage"]["theorem"].as_str().unwrap();
        format!("{reason} for {root}")
    };
    let conditional = rejected(&sites[0], "non-strict retained path");
    let discarded = rejected(&sites[1], "non-unique retained path");
    let digest: String = openssl::sha::sha256(changed.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    m["files"]["Proofs.lean"] = digest.into();
    let (code, out, err) = audit_methods(&dir, "app.wasm", &m, "refused");
    assert_ne!(code, 0, "{out} {err}");
    let log = format!("{out}{err}");
    for reason in [conditional, discarded] {
        assert!(log.contains(&reason), "missing {reason} in {log}");
    }
    assert!(!dir.join("refused/coverage.json").exists());
}
