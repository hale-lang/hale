//! Instantiate the conditional caller on actual octets at arbitrary
//! room. A valid back-reference has an exact expansion too, but does
//! not satisfy the recursive reader predicate.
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
    assert_eq!(
        a["frame_readers"],
        serde_json::json!([{
            "frame_execution":caller,"worker":unit["final"]["parser_execution"]
        }])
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

    let ns = f["continuation"]["theorem"]
        .as_str()
        .unwrap()
        .strip_suffix(".Return.run")
        .unwrap();
    let group = format!("Parser{}_{}", f["ordinal"], parser["function"]);
    let reference = format!("HaleIR.Equations{}.f{}", f["ordinal"], f["reference"]);
    let mut tests = String::from("section\nvariable (room : BitVec 64)\n");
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
    tests.push_str("end\n");
    tests
}
