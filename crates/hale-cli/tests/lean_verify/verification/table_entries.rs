//! Entries that read a table in the image's read-only data, on Linux
//! x86-64 and macOS ARM64. `rate_card.hl` returns one of sixteen packed
//! words by a band number, and both compilers build that as bounds on
//! the band and loads from two tables of seven words. The two
//! accessors make no call, so each is a plain entry: the trace reader
//! reads it as a tree of branches and returns with no event in it, and
//! a load from the table is the word there, as a choice on the index
//! the path bounds. The table's bytes are part of the artifact, as the
//! instruction bytes are. `charge` calls both accessors, masks a second
//! argument with what one returns and adds what the other does, inside
//! a scratch subregion: it is compared with its body by cases of the
//! band. A changed table word and a loosened bound in the linked file
//! are refused.
use super::*;

#[cfg(any(
    all(target_os = "linux", target_arch = "x86_64"),
    all(target_os = "macos", target_arch = "aarch64")
))]
#[test]
fn a_table_in_read_only_data_is_read_under_the_bound_of_its_index() {
    if lake().is_none() {
        return;
    }
    let arm = cfg!(target_arch = "aarch64");
    let dir = fixture("rate_card.hl", "table-entries");
    let mut build = vec!["build", "main.hl", "-o", "app"];
    if !arm {
        build.extend(["--target-cpu", "portable"]);
    }
    let (code, out, err) = run(&build, &dir);
    assert_eq!(code, 0, "{out} {err}");
    let check = || {
        run(
            &[
                "verify",
                "main.hl",
                "--lean",
                "pkg",
                "--lean-derive",
                "--lean-artifact",
                "app",
                "--check-lean",
                "pkg",
            ],
            &dir,
        )
    };
    let (code, out, err) = check();
    assert_eq!(code, 0, "{out} {err}");
    let m = manifest(&dir);
    let a = &m["artifact"];
    // Both claims are bound, each to the accessor of its group.
    assert_eq!(
        a["coverage"]["model_only_ordinals"],
        serde_json::json!([]),
        "{a}"
    );
    let bound = |claim: &str| {
        let n = m["theorems"]
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["name"] == claim)
            .unwrap_or_else(|| panic!("no theorem `{claim}`: {m}"))["ordinal"]
            .clone();
        let mut symbols: Vec<_> = a["bindings"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|b| b["ordinal"] == n)
            .map(|b| b["symbol"].as_str().unwrap().to_owned())
            .collect();
        symbols.sort();
        symbols
    };
    assert_eq!(bound("baseListed"), ["cardBase"], "{a}");
    assert_eq!(bound("maskListed"), ["cardMask"], "{a}");
    let entry = |symbol: &str| {
        a["entries"]
            .as_array()
            .unwrap()
            .iter()
            .find(|e| e["symbol"] == symbol)
            .unwrap_or_else(|| panic!("no entry for `{symbol}`: {a}"))
            .clone()
    };
    // Each accessor is a plain entry: it owes that it makes no event.
    for symbol in ["cardBase", "cardMask"] {
        let e = entry(symbol);
        assert_eq!(
            e["execution"],
            format!("pure_{}", e["function"]).as_str(),
            "{e}"
        );
        assert!(e["regions"].is_null(), "{e}");
    }
    // The caller of both is read as a scratch entry, with the call that
    // hands the runtime its caller's arena between the two region
    // calls, and its refinement covers both call sites.
    let charge = entry("charge");
    let f = &charge["function"];
    assert_eq!(
        charge["regions"]["execution"],
        format!("scratch_{f}").as_str(),
        "{charge}"
    );
    assert!(
        charge["regions"]["targets"]["lotus_set_caller_arena"].is_u64(),
        "{charge}"
    );
    assert_eq!(
        charge["enclosing"],
        serde_json::json!(["cardBase", "cardMask"]),
        "{charge}"
    );
    let sites: Vec<_> = a["coverage"]["call_sites"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|s| s["caller"] == "charge")
        .map(|s| s["enclosing_theorem"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(sites, [format!("refine_{f}"), format!("refine_{f}")], "{a}");
    // The trees are read with the table's bytes beside the code, and
    // the caller is offered the comparison by cases of one input.
    let artifact = fs::read_to_string(dir.join("pkg/Artifact.lean")).unwrap();
    let near = if arm {
        "HaleTrace.readARMNear"
    } else {
        "HaleTrace.readSysVNear"
    };
    assert_eq!(artifact.matches(near).count(), 3, "{artifact}");
    assert!(
        artifact.contains(&format!(
            "have agreed := HaleWord.staged_agree (code := linked_{f})"
        )),
        "{artifact}"
    );
    // Both trace readers on compiled code that calls a function of the
    // same code and reads a table, and what they refuse.
    check_examples(&dir, "near-calls");

    // The first word of the base table is changed from 5 to 6 in the
    // linked file. The source is as it was, and the artifact is refused
    // by the comparison of the entry with its body.
    let path = dir.join("app");
    let original = fs::read(&path).unwrap();
    let words: Vec<u8> = [5u64, 7, 10].iter().flat_map(|w| w.to_le_bytes()).collect();
    let places: Vec<_> = (0..original.len() - words.len())
        .filter(|&i| original[i..i + words.len()] == words[..])
        .collect();
    assert_eq!(
        places.len(),
        1,
        "the base table is not in the linked file once"
    );
    let mut bytes = original.clone();
    bytes[places[0]] = 6;
    fs::write(&path, &bytes).unwrap();
    let (code, out, err) = check();
    assert_ne!(code, 0, "{out} {err}");
    assert!(
        format!("{out}{err}").contains("differs from the body on some value of the input bits"),
        "{out} {err}"
    );

    // The bound of the first table load in `cardBase` is changed from 7
    // to 8, so that the eighth band reads the word after the table in
    // place of its own literal. It is refused the same way.
    let base = entry("cardBase");
    let at = base["offset"].as_u64().unwrap() as usize;
    let window = base["window"].as_u64().unwrap() as usize;
    let mut bytes = original.clone();
    let code = &mut bytes[at..at + window];
    let edited = if arm {
        // cmp x8, #7 before a b.hs
        (0..window / 4 - 1).find_map(|i| {
            (code[4 * i..4 * i + 4] == [0x1f, 0x1d, 0x00, 0xf1] && code[4 * i + 7] == 0x54)
                .then(|| code[4 * i + 1] = 0x21)
        })
    } else {
        // cmp rsi, 7 before a jae
        (0..window - 5).find_map(|i| {
            (code[i..i + 5] == [0x48, 0x83, 0xfe, 0x07, 0x73]).then(|| code[i + 3] = 0x08)
        })
    };
    assert!(edited.is_some(), "the bound is not in `cardBase`: {base}");
    fs::write(&path, &bytes).unwrap();
    let (code, out, err) = check();
    assert_ne!(code, 0, "{out} {err}");
    assert!(
        format!("{out}{err}").contains("differs from the body on some value of the input bits"),
        "{out} {err}"
    );
    fs::remove_dir_all(dir).unwrap();
}
