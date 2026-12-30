//! Instantiate the conditional caller on actual octets at arbitrary
//! room. A valid back-reference distinguishes the literal predicate
//! from the token reader over the same expansion.
use super::*;

fn spine(xs: &[u8]) -> String {
    xs.iter()
        .rev()
        .fold(".c0".to_string(), |t, w| format!("(.c1 {w} {t})"))
}

pub(super) fn check(dir: &Path, m: &serde_json::Value, full: bool) -> String {
    let a = &m["artifact"];
    if full {
        assert!(a.get("frame_readers").is_none());
        return String::new();
    }
    let parser = &a["parser_results"][0];
    let unit = &parser["reader"]["unit"];
    let f = &a["byte_transfers"][1]["source_calls"][0]["prepared"]["frames"][0];
    let base = f["continuation"]["execution"]["theorem"].as_str().unwrap();
    let caller = format!("{base}_final");
    let blocks = format!("{base}_blocks");
    let stream = format!("{base}_prefix2_stream");
    let source = format!("{base}_prefix2_tokens");
    assert_eq!(
        a["frame_readers"],
        serde_json::json!([
            {"frame_execution":caller,"worker":unit["final"]["parser_execution"]},
            {"frame_execution":blocks,"worker":parser["blocks"]["parser_execution"]},
            {"frame_execution":stream,"caller":blocks,"source":source}
        ])
    );
    let mut claimed = m.clone();
    claimed["artifact"]["bindings"][0]["theorem"] = serde_json::json!(caller);
    audit_results(
        dir,
        "app.wasm",
        &claimed,
        "final-as-claim",
        Some("cannot certify another role"),
    );
    let mut swapped = m.clone();
    swapped["artifact"]["frame_readers"][0]["worker"] = unit["parser_execution"].clone();
    audit_results(
        dir,
        "app.wasm",
        &swapped,
        "wrong-final",
        Some("invalid frame reader"),
    );

    let mut wrong = m.clone();
    wrong["artifact"]["parser_results"][0]["blocks"]["suffix"] = parser["blocks"]["join"].clone();
    audit_results(
        dir,
        "app.wasm",
        &wrong,
        "wrong-suffix",
        Some("invalid block continuation"),
    );

    let mut wrong = m.clone();
    wrong["artifact"]["frame_readers"][2]["source"] = serde_json::json!(caller);
    audit_results(
        dir,
        "app.wasm",
        &wrong,
        "stale-stream",
        Some("invalid frame reader"),
    );

    let ns = f["continuation"]["theorem"]
        .as_str()
        .unwrap()
        .strip_suffix(".Return.run")
        .unwrap();
    let group = format!("Parser{}_{}", f["ordinal"], parser["function"]);
    let reference = format!("HaleIR.Equations{}.f{}", f["ordinal"], f["reference"]);
    let mut tests = format!(
        "section\nderiving instance DecidableEq for HaleIR.Equations{}.D2\nvariable (room : BitVec 64)\n",
        f["ordinal"]
    );
    // The first frame spells A and 255 with an eight- and a nine-bit
    // code. The second spells AAAA with A followed by a length and distance.
    for (accepted, xs) in [
        (true, [120u8, 1, 115, 252, 15, 0, 1, 131, 1, 65]),
        (false, [120u8, 1, 115, 4, 2, 0, 2, 142, 1, 5]),
    ] {
        let bits = xs[2..6]
            .iter()
            .flat_map(|b| (0..8).map(move |i| (b >> i) & 1))
            .collect::<Vec<_>>();
        assert_eq!(&bits[..3], &[1, 1, 0]);
        let tail = spine(&bits[3..]);
        let call = |raw: &[u8]| {
            format!(
                "{caller} {} room 1 1 0 {tail} rfl (by decide) rfl rfl rfl",
                spine(raw)
            )
        };
        tests.push_str(&format!(
            "example : {group}.Accepts {tail} 0 0 1 = {accepted} := rfl\n"
        ));
        if accepted {
            let input = spine(&xs);
            let mut stale = xs;
            stale[5] = 1;
            tests.push_str(&format!(
                "example : Continuation.Executes artifactBytes {ns}.Return.site {ns}.Return.parser
    ({ns}.Pair.Input.image {input}) room ({ns}.Output.image ({reference} {input} room)) := {}
#check_failure {}
",
                call(&xs),
                call(&stale)
            ));
        } else {
            tests.push_str(&format!("#check_failure {}\n", call(&xs)));
        }
    }
    // A, empty block, 255. Headers start at bits 0, 18 and 28.
    // Both ends of a recursive step refer to the very same suffix.
    let raw = [120, 1, 114, 4, 8, 176, 255, 0, 1, 131, 1, 65];
    let bits = raw[2..8]
        .iter()
        .flat_map(|b| (0..8).map(move |i| (b >> i) & 1))
        .collect::<Vec<_>>();
    let last = format!(
        "({group}.Blocks.last 1 1 0 {} rfl (by decide) rfl rfl)",
        spine(&bits[31..])
    );
    let step = |tail: &[u8], rest: &str| {
        format!(
            "({group}.Blocks.step 0 1 0 {} rfl (by decide) (by decide) rfl {rest})",
            spine(tail)
        )
    };
    let middle = step(&bits[21..], &last);
    let all = step(&bits[3..], &middle);
    let input = spine(&raw);
    tests.push_str(&format!(
        "example : Continuation.Executes artifactBytes {ns}.Return.site {ns}.Return.parser
    ({ns}.Pair.Input.image {input}) room ({ns}.Output.image ({reference} {input} room)) :=
  {blocks} {input} room {all}
example : {reference} {input} 0 = .c5 := by decide +kernel
example : {reference} {input} 1 = (.c10 65 .c5) := by decide +kernel
example : {reference} {input} 2 = (.c10 65 (.c10 255 .c0)) := by decide +kernel
#check_failure {blocks} {input} room {}
#check_failure {blocks} {input} room {}
",
        step(&bits[3..], &last),
        step(&bits[3..], &step(&bits[22..], &last))
    ));
    // A cut within a code, a reserved next header, two bits left
    // after three empty blocks, and trailing data. Check the exact
    // projected plan as well as its linked use at arbitrary room.
    for (payload, starts, terminal, want, output) in [
        (
            &[114u8, 4][..],
            &[0][..],
            "base .c0 (fun _ => trivial)",
            "(.c7 65 .c1)",
            "(.c10 65 .c1)",
        ),
        (
            &[114, 4, 28][..],
            &[0][..],
            "stop1 1 1 1 (.c1 0 (.c1 0 (.c1 0 .c0))) (by decide) (by decide)",
            "(.c7 65 .c2)",
            "(.c10 65 .c2)",
        ),
        (
            &[2, 8, 32, 0][..],
            &[0, 10, 20][..],
            "stop0 0 0",
            ".c1",
            ".c1",
        ),
        (
            &[114, 4, 8, 176, 255, 0, 0][..],
            &[0, 18][..],
            "last",
            "(.c7 65 (.c7 255 .c5))",
            "(.c10 65 (.c10 255 .c8))",
        ),
    ] {
        let tape = payload
            .iter()
            .flat_map(|x| (0..8).map(move |i| (x >> i) & 1))
            .collect::<Vec<_>>();
        let bits = spine(&tape);
        let rest = if terminal == "last" {
            format!(
                "({group}.Blocks.last 1 1 0 {} rfl (by decide) rfl rfl)",
                spine(&tape[31..])
            )
        } else {
            format!("({group}.Blocks.{terminal})")
        };
        let proof = starts
            .iter()
            .rev()
            .fold(rest, |p, i| step(&tape[i + 3..], &p));
        let input = spine(&[&raw[..2], payload, &raw[8..]].concat());
        tests.push_str(&format!(
            "example : HaleIR.Equations{}.f{} {bits} {bits} = {want} := rfl
#check {blocks} {input} room {proof}
example : {reference} {input} 2 = {output} := by decide +kernel
",
            f["ordinal"], parser["function"]
        ));
    }
    tests.push_str("end\n");
    tests
}
