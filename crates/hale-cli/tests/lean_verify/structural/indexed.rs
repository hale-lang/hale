use super::{check, deflate_entry, deflate_library, fs, lake, repo, run, scratch, Command, Path};
use serde_json::Value;

fn bounds(dir: &Path) -> Value {
    let m: Value =
        serde_json::from_slice(&fs::read(dir.join("pkg/MANIFEST.json")).unwrap()).unwrap();
    m["sequence_bounds"].clone()
}

fn derive(dir: &Path, source: &str, claims: usize) -> String {
    fs::write(dir.join("main.hl"), source).unwrap();
    let (status, out, err) = run(
        &["verify", "main.hl", "--lean", "pkg", "--lean-derive"],
        dir,
    );
    assert_eq!(status, 0, "{out} {err}");
    let rows = bounds(dir);
    assert_eq!(rows.as_array().unwrap().len(), claims);
    for row in rows.as_array().unwrap() {
        assert_eq!(row["byte_output"]["conditional"], true);
    }
    fs::read_to_string(dir.join("pkg/Proofs.lean")).unwrap()
}

#[test]
fn directory_positions_are_nonnegative_only_under_the_checked_length_bound() {
    let dir = scratch("directory-positions");
    let src = fs::read_to_string(repo().join("tests/lean/verification/indexed_codes.hl")).unwrap();
    let proof = check(&dir, &src);
    let (status, out, err) = run(&["run", "main.hl"], &dir);
    assert_eq!(status, 0, "{out} {err}");
    assert!(proof.contains("Index.bounded (prefix_"));
    assert!(proof.contains("Index.current h1"));
    assert!(proof.contains("Index.advance h1"));
    assert!(proof.contains("Index.low "));
    let rows = bounds(&dir);
    assert!(rows[0].get("word_fit").is_none());
    assert_eq!(rows[1]["word_fit"]["theorem"], "c_1_capacity_bytes");
    assert_eq!(proof.matches("theorem conditionalReady :").count(), 1);

    if let Some(lake) = lake() {
        let changed = proof.replacen("x1.toNat + width_", "0 + width_", 1);
        assert_ne!(changed, proof);
        fs::write(dir.join("Dropped.lean"), changed).unwrap();
        let result = Command::new(lake)
            .args(["env", "lean", "../Dropped.lean"])
            .current_dir(dir.join("pkg"))
            .output()
            .unwrap();
        let log = String::from_utf8_lossy(&result.stdout);
        assert!(
            !result.status.success() && log.contains("mismatch"),
            "{log}"
        );
    }

    let direct = src.replace("7 + (flags & 511)", "flags");
    let conditional = check(&dir, &direct);
    assert!(bounds(&dir)[1].get("word_fit").is_none());
    assert_eq!(conditional.matches("theorem conditionalReady :").count(), 2);
    assert!(conditional.contains("x3.toNat < 2^63 → HaleIR.Structural.Output.Ready"));

    for (old, new) in [
        ("Record::Empty -> 999", "Record::Empty -> -1"),
        ("enumerate(t, i + 1)", "enumerate(t, i + 2)"),
        ("7 + (flags & 511)", "7 + (flags & 9223372036854775807)"),
        ("256 > locate(dir, id)", "256 > locate(dir, id + 1)"),
        ("prefix(t, n - 1)", "prefix(t, n)"),
    ] {
        let bad = src.replace(old, new);
        assert_ne!(src, bad);
        let remaining = derive(&dir, &bad, 2);
        assert!(bounds(&dir)[1].get("word_fit").is_none(), "{old}");
        assert!(!remaining.contains("theorem c_1_capacity_bytes :"));
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn word_fit_ingestion_rejects_a_promoted_input_condition_or_one_weakened_conjunct() {
    if lake().is_none() {
        return;
    }
    let dir = scratch("indexed-coverage");
    let src = fs::read_to_string(repo().join("tests/lean/verification/indexed_codes.hl")).unwrap();
    let proof = derive(&dir, &src, 2);
    let ingest = |out| {
        run(
            &[
                "ingest-lean",
                "--fold-imports",
                "--package",
                "pkg",
                "-o",
                out,
            ],
            &dir,
        )
    };
    let (code, out, err) = ingest("graph");
    assert_eq!(code, 0, "{out} {err}");
    let read = |name| serde_json::from_slice::<Value>(&fs::read(dir.join(name)).unwrap()).unwrap();
    let graph = read("graph/coverage.json");
    let rows = &graph["package"]["claim_rows"];
    assert!(rows[0]["sequence_bound"].get("word_fit").is_none());
    assert_eq!(
        rows[1]["sequence_bound"]["word_fit"]["theorem"],
        "c_1_capacity_bytes"
    );

    let mut inventory = read("pkg/MANIFEST.json");
    let reject = |changed: String, mut package: Value, dst| {
        let digest: String = openssl::sha::sha256(changed.as_bytes())
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        package["files"]["Proofs.lean"] = Value::String(digest);
        fs::write(dir.join("pkg/Proofs.lean"), changed).unwrap();
        fs::write(dir.join("pkg/MANIFEST.json"), package.to_string()).unwrap();
        let (code, out, err) = ingest(dst);
        assert_ne!(code, 0, "{out} {err}");
        assert!(
            err.contains("could not confirm capacity or byte range"),
            "{out} {err}"
        );
        assert!(
            format!("{out}{err}").contains("byte range type mismatch"),
            "{out} {err}"
        );
        assert!(!dir.join(dst).join("coverage.json").exists());
    };

    // Keep both proof dependencies and the second conjunct unchanged.
    let marker = "theorem c_1_capacity_bytes :";
    let (before, after) = proof.split_once(marker).unwrap();
    let weaker = after
        .replacen("x2 x3, HaleIR.", "x2 x3, False → HaleIR.", 1)
        .replacen("x2 x3 => ⟨", "x2 x3 _ => ⟨", 1);
    reject(
        format!("{before}{marker}{weaker}"),
        inventory.clone(),
        "weaker",
    );

    // Preserve the entire conditional proof and statement. Only its name
    // and claimed inventory status change.
    let marker =
        "namespace HaleIR.Equations0\nopen HaleIR.Structural.Output\ntheorem conditionalReady :";
    let (before, after) = proof.split_once(marker).unwrap();
    let (body, rest) = after.split_once("end HaleIR.Equations0").unwrap();
    let promoted = format!("{before}open HaleIR.Equations0 in\nopen HaleIR.Structural.Output in\ntheorem c_0_capacity_bytes :{body}{rest}");
    let mut fit = inventory["sequence_bounds"][1]["word_fit"].clone();
    fit["theorem"] = "c_0_capacity_bytes".into();
    fit["adapter"] = "c_0_capacity_buffer".into();
    // Replace the entire status so that this still tests the theorem's
    // actual premise, independently of conflicting manifest statuses.
    inventory["sequence_bounds"][0]
        .as_object_mut()
        .unwrap()
        .remove("conditional_word_fit")
        .unwrap();
    inventory["sequence_bounds"][0]["word_fit"] = fit;
    reject(promoted, inventory, "promoted");
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_renamed_capacity_cannot_substitute_distance_for_room() {
    if lake().is_none() {
        return;
    }
    let dir = scratch("capacity-binder");
    let src = fs::read_to_string(repo().join("tests/lean/verification/history.hl")).unwrap();
    let proof = check(&dir, &src);
    let ingest = |out| {
        run(
            &[
                "ingest-lean",
                "--fold-imports",
                "--package",
                "pkg",
                "-o",
                out,
            ],
            &dir,
        )
    };
    let (code, out, err) = ingest("original");
    assert_eq!(code, 0, "{out} {err}");
    // Keep the elaborated propositions and proofs intact. On the ordinary
    // overlapping copy in main, room is three and distance is one.
    let file = dir.join("pkg/MANIFEST.json");
    let rename = |s: &str| s.replace("c_0_capacity_arg2", "c_0_capacity_arg3");
    let mut package: Value =
        serde_json::from_str(&rename(&fs::read_to_string(&file).unwrap())).unwrap();
    let changed = rename(&proof);
    assert_eq!(
        changed.matches("≤ x2.toNat").count(),
        proof.matches("≤ x2.toNat").count()
    );
    assert!(changed.contains("theorem c_0_capacity_arg3_bytes :"));
    package["sequence_bounds"][0]["argument"] = 3.into();
    let digest: String = openssl::sha::sha256(changed.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    package["files"]["Proofs.lean"] = digest.into();
    fs::write(dir.join("pkg/Proofs.lean"), changed).unwrap();
    // Removing both optional observations must leave the length check active.
    for dst in ["renamed", "length_only"] {
        if dst == "length_only" {
            let bound = package["sequence_bounds"][0].as_object_mut().unwrap();
            bound.remove("byte_output").unwrap();
            bound.remove("word_fit").unwrap();
        }
        fs::write(&file, package.to_string()).unwrap();
        let (code, out, err) = ingest(dst);
        assert_ne!(code, 0, "{out} {err}");
        let log = format!("{out}{err}");
        assert!(
            log.contains("byte range type mismatch for c_0_capacity_arg3 at argument 3"),
            "{log}"
        );
        if dst == "renamed" {
            for suffix in ["buffer", "bytes"] {
                assert!(
                    log.contains(&format!(
                        "byte range type mismatch for c_0_capacity_arg3_{suffix} at argument 3"
                    )),
                    "{log}"
                );
            }
        }
        assert!(!dir.join(dst).join("coverage.json").exists());
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_fixed_positive_marker_can_supply_the_same_lower_bound() {
    let dir = scratch("signed-marker");
    let src = fs::read_to_string(repo().join("tests/lean/verification/indexed_codes.hl"))
        .unwrap()
        .replace("if label == id { i }", "if label == id { i & 255 }")
        .replace(
            "== -2, \"raw negative position\"",
            "== 254, \"masked position\"",
        );
    let proof = check(&dir, &src);
    let (status, out, err) = run(&["run", "main.hl"], &dir);
    assert_eq!(status, 0, "{out} {err}");
    assert!(proof.contains("Or.elim (octets_"));
    assert!(proof.contains("theorem c_0_capacity_bytes :"));
    assert!(proof.contains("theorem c_1_capacity_bytes :"));
    let bad = src
        .replace("Record::Empty -> 999", "Record::Empty -> -1")
        .replace(
            "== 601, \"missing label\"",
            "== -1, \"negative marker emitted\"",
        );
    let remaining = derive(&dir, &bad, 2);
    assert!(!remaining.contains("_capacity_bytes :"));
    let (status, out, err) = run(&["run", "main.hl"], &dir);
    assert_eq!(status, 0, "{out} {err}");
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn signed_guards_do_not_shadow_a_checked_counter_interval() {
    let dir = scratch("signed-pulse");
    let source =
        fs::read_to_string(repo().join("tests/lean/verification/packed_fields.hl")).unwrap();
    let guarded = source.replace(
        "), scale * x + value) }",
        "), if scale * x + value < 256 { scale * x + value } else { 0 }) }",
    );
    assert_eq!(guarded.matches("if scale * x + value < 256").count(), 2);
    let proof = check(&dir, &guarded);
    assert!(proof.contains("theorem c_0_capacity_bytes :"));
    assert!(proof.contains("Band.byte "));
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn the_same_field_can_supply_a_pulse_and_a_signed_lower_bound() {
    let dir = scratch("signed-and-bit");
    let source =
        fs::read_to_string(repo().join("tests/lean/verification/packed_fields.hl")).unwrap();
    let source = source
        .split_once("fn pulse(")
        .unwrap()
        .0
        .replace(
            "fn sample(",
            "fn forward(x: Int) -> Int { return x; }\nfn sample(",
        )
        .replace(
            "), scale * x + value) }",
            "), if forward(x) < 256 { forward(x) } else { scale * x + value }) }",
        );
    let direct = source
        .replace("planned(xs: Input", "planned(xs: Wire")
        .replace("immediate(xs: Input", "immediate(xs: Wire")
        .replace("sample(low(xs),", "sample(xs,")
        .replace("send(low(xs),", "send(xs,");
    let proof = check(&dir, &direct);
    assert!(proof.contains("theorem conditionalReady :"));
    assert!(proof.contains("w1.toNat < 2 ∧"));
    assert!(proof.contains("2 < 2^63"));
    assert!(bounds(&dir)[0].get("word_fit").is_none());

    let masked = check(&dir, &source);
    assert!(masked.contains("theorem c_0_capacity_bytes :"));
    let bad = source.replace("1 & v", "3 & v");
    assert!(!derive(&dir, &bad, 1).contains("theorem c_0_capacity_bytes :"));
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_signed_upper_check_is_specific_to_the_literal_alphabet_and_arguments() {
    let dir = scratch("dynamic-alphabet");
    let entry = deflate_entry("dynamic_block");
    let (_, part) = entry.split_once("group readers =").unwrap();
    let (claim, _) = part.split_once("group budgets").unwrap();
    let source = format!("{}\ngroup readers ={claim}", deflate_library());
    let proof = derive(&dir, &source, 1);
    assert!(proof.contains("theorem c_0_capacity_bytes :"));

    // A single-block reader never consumes the returned suffix. The
    // mixed decoder must lose its proof for this same mutation.
    let boundary = source.replace("advance(l, n, p, x) == 256 { Plan { node: Action::Boundary(t)",
        "advance(l, n, p, x) == 256 { Plan { node: Action::Boundary(Tape { node: Bit::Next(2, t) })");
    assert_ne!(source, boundary);
    assert!(derive(&dir, &boundary, 1).contains("theorem c_0_capacity_bytes :"));

    for (old, new) in [
        ("advance(l, n, p, x) < 256", "advance(l, n, p, x) < 257"),
        ("advance(l, n, p, x) < 256", "advance(d, n, p, x) < 256"),
        ("257 + (s & 31)", "-1"),
        ("take(t, n - 1)", "take(t, n)"),
        (
            "assign(xs, xs, Octets { node: Item::End }, 0)",
            "assign(xs, xs, Octets { node: Item::End }, -1)",
        ),
    ] {
        let bad = source.replace(old, new);
        assert_ne!(bad, source);
        let remaining = derive(&dir, &bad, 1);
        assert!(bounds(&dir)[0].get("word_fit").is_none(), "{old}");
        assert!(!remaining.contains("theorem c_0_capacity_bytes :"));
    }
    fs::remove_dir_all(dir).unwrap();
}
