//! A case equation must be re-proved before it can be used in a fold.
use super::{check, fs, lake, repo, run, scratch, Command, Path};
use serde_json::{json, Value};

fn project(dir: &Path, src: &str, derive: bool, count: usize, proved: &[usize]) -> Value {
    fs::write(dir.join("main.hl"), src).unwrap();
    let mut args = vec!["verify", "main.hl", "--lean", "pkg"];
    if derive {
        args.push("--lean-derive");
    }
    let (status, out, err) = run(&args, dir);
    assert_eq!(status, i32::from(proved.len() != count), "{out} {err}");
    let m: Value =
        serde_json::from_slice(&fs::read(dir.join("pkg/MANIFEST.json")).unwrap()).unwrap();
    assert_eq!(
        m.get("term_proofs").cloned().unwrap_or(json!([])),
        json!(proved)
    );
    assert_eq!(
        m["not_emitted"].as_array().map_or(0, Vec::len),
        count - proved.len()
    );
    m
}

fn reversed(s: &str) -> String {
    let (head, block) = s.split_once("claims {\n").unwrap();
    let (claims, tail) = block.split_once("}\n").unwrap();
    let rows = claims.lines().rev().collect::<Vec<_>>().join("\n");
    format!("{head}claims {{\n{rows}\n}}\n{tail}")
}

#[test]
fn batch_fold_proves_the_actual_insert_before_reusing_it() {
    let dir = scratch("journal-fold");
    let src = fs::read_to_string(repo().join("tests/lean/verification/journal_fold.hl")).unwrap();
    project(&dir, &src, false, 3, &[2]);
    project(&dir, &reversed(&src), true, 3, &[0, 1, 2]);
    let proof = check(&dir, &src);
    assert_eq!(proof.matches("theorem induction_helper_").count(), 2);
    if let Some(lake) = lake() {
        let row = proof
            .lines()
            .find(|s| s.starts_with("theorem induction_helper_"))
            .unwrap();
        let (before, after) = row.split_once(" = ").unwrap();
        let forged = format!("{before} = {}", after.replacen(" x1 ", " 0 ", 1));
        assert_ne!(row, forged);
        fs::write(dir.join("Changed.lean"), proof.replacen(row, &forged, 1)).unwrap();
        let output = Command::new(lake)
            .current_dir(dir.join("pkg"))
            .args(["env", "lean", "../Changed.lean"])
            .output()
            .unwrap();
        let err = String::from_utf8_lossy(&output.stdout);
        assert!(
            !output.status.success() && err.contains("unsolved goals"),
            "{err}"
        );
    }
    // Without the independently checked insertion there is no support
    // for either consumer, even if the two rows can refer to each other.
    let missing = src.replace("insert: require refines(all inserts, record);", "");
    let rows = project(&dir, &missing, true, 2, &[]);
    for r in rows["not_emitted"].as_array().unwrap() {
        assert_eq!(r["verdict"], "uncertified");
    }
    let swapped = src.replace("write(n, write(m, t))", "write(m, write(n, t))");
    let rows = project(&dir, &swapped, true, 3, &[]);
    assert_eq!(rows["not_emitted"][2]["verdict"], "violated");
    let shifted = src.replace("charges(commit(xs), rate)", "charges(commit(xs), rate + 1)");
    project(&dir, &shifted, true, 3, &[1, 2]);
    let unrelated = src.replace("close(append(p, n))", "close(append(p, 0))");
    let rows = project(&dir, &unrelated, true, 3, &[]);
    assert_eq!(rows["not_emitted"][0]["verdict"], "uncertified");
    assert_eq!(rows["not_emitted"][2]["verdict"], "violated");
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn distance_writer_checks_every_stage_and_keeps_independent_guarantees() {
    let dir = scratch("distance-writer");
    let base = repo().join("tests/lean/verification");
    let src = fs::read_to_string(base.join("distance_writer.hl")).unwrap();
    fs::create_dir(dir.join("deflate")).unwrap();
    for entry in fs::read_dir(base.join("deflate")).unwrap() {
        let file = entry.unwrap();
        fs::copy(file.path(), dir.join("deflate").join(file.file_name())).unwrap();
    }
    let all = (0..18).collect::<Vec<_>>();
    let retained = |except: &[usize]| {
        all.iter()
            .copied()
            .filter(|i| !except.contains(i))
            .collect::<Vec<_>>()
    };
    project(&dir, &src, false, all.len(), &retained(&[1, 14]));
    let m = project(&dir, &src, true, all.len(), &all);
    let reference = |ordinal: usize| {
        let row = &m["structural_projections"][ordinal];
        assert_eq!(row["ordinal"], ordinal);
        let bound = m["sequence_bounds"]
            .as_array()
            .unwrap()
            .iter()
            .find(|b| b["ordinal"] == ordinal)
            .unwrap();
        assert_eq!(bound["argument"], 1);
        assert_eq!(bound["interpretation"], "unsigned");
        assert_eq!(
            bound["word_fit"]["theorem"],
            format!("c_{ordinal}_capacity_bytes")
        );
        row["functions"]
            .as_array()
            .unwrap()
            .iter()
            .find(|f| f["name"].as_str().unwrap().ends_with("__observed"))
            .unwrap()["index"]
            .as_u64()
            .unwrap()
    };
    assert_eq!(reference(14), reference(17));
    project(&dir, &reversed(&src), true, all.len(), &all);
    for (from, to, missing, violated) in [
        (
            "copies(3, 1,",
            "copies(3, 2,",
            &[3, 4, 11, 12, 13, 14][..],
            3,
        ),
        ("seven(1, bit", "seven(2, bit", &[3, 11, 12, 13, 14][..], 3),
        (
            "Batch::Four(x, t) })",
            "Batch::One(x, t) })",
            &[0, 1, 14][..],
            0,
        ),
        (
            "inflate(compact(xs), n)",
            "inflate(compact(xs), n + 1)",
            &[14][..],
            14,
        ),
    ] {
        let changed = src.replace(from, to);
        assert_ne!(src, changed);
        let m = project(&dir, &changed, true, all.len(), &retained(missing));
        assert!(
            m["not_emitted"]
                .as_array()
                .unwrap()
                .iter()
                .any(|r| r["ordinal"] == violated && r["verdict"] == "violated"),
            "{from}"
        );
    }
    // Moving a single reader's capacity affects only its group.
    // Moving the common observation invalidates both groups, while
    // leaving all intermediate claims intact.
    for (file, from, to, missing) in [
        (
            "envelope.hl",
            "inflate(compress(xs), n)",
            "inflate(compress(xs), n + 1)",
            &[17][..],
        ),
        (
            "fixed.hl",
            "limit(normalized(xs), n);",
            "limit(normalized(xs), n - 1);",
            &[14, 17][..],
        ),
    ] {
        let path = dir.join("deflate").join(file);
        let original = fs::read_to_string(&path).unwrap();
        assert_eq!(original.matches(from).count(), 1);
        fs::write(&path, original.replace(from, to)).unwrap();
        let m = project(&dir, &src, true, all.len(), &retained(missing));
        assert!(m["not_emitted"]
            .as_array()
            .unwrap()
            .iter()
            .all(|r| r["verdict"] == "violated"));
        fs::write(path, original).unwrap();
    }
    fs::remove_dir_all(dir).unwrap();
}
