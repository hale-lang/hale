//! End-to-end verification of native (`macOS ARM64` and `Linux SysV x86-64`)
//! physical `[U8; K]` output-buffer writers (`HaleNative.Output` +
//! `HaleTrace.Output.nativeLinkedWriter`):
//! - Kernel unit checks on real compiled ARM64 and SysV x86-64 writer windows + negative controls
//! - Image-only refusal boundary on unmodified `stored.hl` (zero `output_writers`, forged row refused)
//! - M3 `stored.hl` + `write_output` physical writes, bounds, prefix on checksum failure, frame, and `-1` refusal
//! - Unrelated non-compression controls (`framed_sums.hl` 6-terminal + unmasked `U8(b) or 0`, and reordered-slot `conditional_word_fit`)
//! - Fail-closed source, native binary instruction/immediate, and `ingest-lean` manifest mutations
//! - Independent exported-term replay (`leanexport` -> `leanchecker --from-export` and `lean4lean --import`)
#![cfg(any(
    all(target_os = "linux", target_arch = "x86_64"),
    all(target_os = "macos", target_arch = "aarch64")
))]
use super::*;
use object::{Object, ObjectSymbol};
use serde_json::json;
use std::process::Command;

const ARM: bool = cfg!(target_arch = "aarch64");

fn build_native(dir: &Path, out_name: &str) {
    let mut args = vec!["build", "main.hl", "--lean-derive", "-o", out_name];
    args.extend(tuning(true));
    let (code, out, err) = run(&args, dir);
    assert_eq!(code, 0, "{out}\n{err}");
}

fn run_native_app(dir: &Path, app: &str) {
    let status = Command::new(dir.join(app))
        .current_dir(dir)
        .output()
        .unwrap();
    assert!(
        status.status.success(),
        "native app failed:\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&status.stdout),
        String::from_utf8_lossy(&status.stderr)
    );
}

fn emit_native_manifest(dir: &Path, app: &str, pkg: &str) -> serde_json::Value {
    let (code, out, err) = run(
        &[
            "verify",
            "main.hl",
            "--lean-derive",
            "--lean",
            pkg,
            "--lean-artifact",
            app,
        ],
        dir,
    );
    assert_eq!(code, 0, "{out}\n{err}");
    serde_json::from_slice(&fs::read(dir.join(pkg).join("MANIFEST.json")).unwrap()).unwrap()
}

fn verify_native(dir: &Path, app: &str, pkg: &str) -> (i32, String, String) {
    run(
        &[
            "verify",
            "main.hl",
            "--lean-derive",
            "--lean",
            pkg,
            "--lean-artifact",
            app,
            "--check-lean",
            pkg,
        ],
        dir,
    )
}

fn audit_native(dir: &Path, pkg: &str, dest: &str, app: Option<&str>) -> (i32, String, String) {
    let mut args = vec!["ingest-lean", "--fold-imports", "--package", pkg];
    if let Some(bin) = app {
        args.extend(["--artifact", bin]);
    }
    args.extend(["-o", dest]);
    run(&args, dir)
}

fn strip_main(src: &str) -> &str {
    let idx = src.find("\nfn main()").expect("fixture has fn main()");
    &src[..idx]
}

fn select_claim(src: &str, claim: &str) -> String {
    let wanted = format!("{claim}: require refines(");
    let single = src
        .lines()
        .filter(|l| !l.contains("require refines(") || l.trim_start().starts_with(&wanted))
        .collect::<Vec<_>>()
        .join("\n");
    assert_eq!(
        single.matches("require refines(").count(),
        1,
        "missing claim {claim}"
    );
    format!("{single}\n")
}

fn replay_exported_roots(dir: &Path, pkg_name: &str, cov: &serde_json::Value) {
    let Some(lake_bin) = lake() else {
        return;
    };
    let pkg = dir.join(pkg_name);
    let available = |tool: &str| {
        Command::new(&lake_bin)
            .current_dir(&pkg)
            .args(["env", "which", tool])
            .output()
            .is_ok_and(|o| o.status.success())
    };
    let require_all = std::env::var_os("HALE_REQUIRE_LEAN").is_some();
    if !available("leanexport") {
        assert!(!require_all, "leanexport missing under HALE_REQUIRE_LEAN");
        return;
    }
    let roots: Vec<String> = cov["roots"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r.as_str().unwrap().to_owned())
        .collect();
    assert!(
        roots.iter().any(|r| r.contains("_write_")),
        "expected physical output-writer root in {roots:?}"
    );
    let exported = Command::new(&lake_bin)
        .current_dir(&pkg)
        .args(["env", "leanexport", "Main", "--"])
        .args(&roots)
        .output()
        .unwrap();
    assert!(
        exported.status.success(),
        "leanexport failed:\n{}",
        String::from_utf8_lossy(&exported.stderr)
    );
    let export_path = dir.join("roots.jsonl");
    let export_lines = exported.stdout.iter().filter(|&&b| b == b'\n').count();
    fs::write(&export_path, &exported.stdout).unwrap();
    let mut replayed = Vec::new();
    for (tool, flag) in [("leanchecker", "--from-export"), ("lean4lean", "--import")] {
        if !available(tool) {
            assert!(!require_all, "{tool} missing under HALE_REQUIRE_LEAN");
            continue;
        }
        let checked = Command::new(&lake_bin)
            .current_dir(&pkg)
            .args(["env", tool, flag])
            .arg(&export_path)
            .output()
            .unwrap();
        assert!(
            checked.status.success(),
            "{tool} failed on {}:\n{}\n{}",
            dir.display(),
            String::from_utf8_lossy(&checked.stdout),
            String::from_utf8_lossy(&checked.stderr)
        );
        replayed.push(tool);
    }
    println!(
        "[native-replay] {}: {} roots ({} export items) verified by {:?}",
        dir.file_name().unwrap().to_string_lossy(),
        roots.len(),
        export_lines,
        replayed
    );
}

fn audit_both_and_replay(dir: &Path, pkg: &str, app: &str) -> serde_json::Value {
    for (dest, bin) in [("graph", Some(app)), ("unbound", None)] {
        let (code, out, err) = audit_native(dir, pkg, dest, bin);
        assert_eq!(code, 0, "{dest}:\n{out}\n{err}");
        assert!(
            format!("{out}{err}").contains("1 linked claims"),
            "{dest}:\n{out}\n{err}"
        );
        assert!(
            format!("{out}{err}").contains(" 0 flagged"),
            "{dest}:\n{out}\n{err}"
        );
        let graph_hl = dir.join(dest).join("main.hl");
        let (vcode, vout, verr) = run(&["verify", graph_hl.to_str().unwrap()], dir);
        assert_eq!(vcode, 0, "{dest} policy verify:\n{vout}\n{verr}");
    }
    let cov: serde_json::Value =
        serde_json::from_slice(&fs::read(dir.join("graph/coverage.json")).unwrap()).unwrap();
    replay_exported_roots(dir, pkg, &cov);
    cov
}

/// stored.hl's claims left to the model: on ARM64 `corrupt` links as a
/// composition of `blocks` and `scan` (native_prior.rs); `direct`, which
/// calls `encode` out of line, and `transcode` remain. On x86-64 `corrupt`
/// remains as well.
fn stored_model_only() -> serde_json::Value {
    if ARM {
        json!([1, 3])
    } else {
        json!([0, 1, 3])
    }
}

fn stored_writer_source() -> String {
    let stored_base = fs::read_to_string(repo().join("tests/lean/verification/stored.hl")).unwrap();
    let s_idx = stored_base.find("\nfn main()").unwrap();
    let s_end = stored_base.rfind('}').unwrap();
    format!(
        "{}\n{}{}\n{}\n}}\n",
        &stored_base[..s_idx],
        r#"
fn write_output(xs: Output, dst: [U8; 16], off: Int, room: Int) -> Int {
    if off < 0 || room < 0 || room > 16 - off {
        return -1;
    }
    return match xs.node {
        ResultNode::More(b, rest) -> if room == 0 {
            0
        } else {
            dst[off] = U8(b & 255) or 0;
            1 + write_output(rest, dst, off + 1, room - 1)
        },
        _ -> 0,
    };
}
"#,
        &stored_base[s_idx..s_end],
        r#"
    // Valid interior write: off = 3, room = 5 -> writes "abc", preserves 0xEE frame.
    let mut buf: [U8; 16] = [238; 16];
    let n1 = write_output(streaming(external, 5), buf, 3, 5);
    std::test::assert(n1 == 3, "wrote three bytes");
    std::test::assert(Int(buf[2]) == 238 && Int(buf[3]) == 97 && Int(buf[4]) == 98, "prefix");
    std::test::assert(Int(buf[5]) == 99 && Int(buf[6]) == 238 && Int(buf[15]) == 238, "frame");

    // Exact buffer-end write: off = 13, room = 3 -> touches up to dst[15].
    let mut edge: [U8; 16] = [238; 16];
    let n_edge = write_output(transcode(abc(end), 3), edge, 13, 3);
    std::test::assert(n_edge == 3, "exact end count");
    std::test::assert(Int(edge[12]) == 238 && Int(edge[13]) == 97 && Int(edge[15]) == 99, "end");
    std::test::assert(write_output(transcode(abc(end), 1), edge, 0, 2) == 1 && Int(edge[0]) == 97, "transcode short room");

    // Late checksum failure: writes valid prefix before BadChecksum, leaves suffix untouched.
    let mut bad_crc: [U8; 16] = [204; 16];
    let n_crc = write_output(corrupt(abc(end)), bad_crc, 1, 5);
    std::test::assert(n_crc == 3 && status(corrupt(abc(end))) == 7, "prefix on checksum failure");
    std::test::assert(Int(bad_crc[0]) == 204 && Int(bad_crc[1]) == 97 && Int(bad_crc[3]) == 99, "crc bytes");
    std::test::assert(Int(bad_crc[4]) == 204, "crc suffix untouched");

    // Room exhaustion (`Full`) and truncated input (`Truncated`).
    let mut short_buf: [U8; 16] = [170; 16];
    let n_short = write_output(streaming(external, 2), short_buf, 4, 2);
    std::test::assert(n_short == 2 && status(streaming(external, 2)) == 9, "full prefix");
    std::test::assert(Int(short_buf[4]) == 97 && Int(short_buf[5]) == 98 && Int(short_buf[6]) == 170, "short frame");
    let n_trunc = write_output(streaming(header(put(1, end)), 4), short_buf, 0, 4);
    std::test::assert(n_trunc == 0 && Int(short_buf[0]) == 170, "truncated writes nothing");

    // Invalid destination spans refuse with -1 and zero stores.
    let mut guard_buf: [U8; 16] = [238; 16];
    std::test::assert(write_output(streaming(external, 4), guard_buf, 14, 4) == -1, "overflow span");
    std::test::assert(write_output(streaming(external, 2), guard_buf, -1, 2) == -1, "neg off");
    std::test::assert(write_output(streaming(external, 2), guard_buf, 2, -1) == -1, "neg room");
    std::test::assert(Int(guard_buf[0]) == 238 && Int(guard_buf[14]) == 238 && Int(guard_buf[15]) == 238, "refusal zero stores");"#
    )
}

fn assert_native_stored_writer_row(w: &serde_json::Value) {
    assert_eq!(w["symbol"], "write_output");
    assert_eq!(w["capacity"], 16);
    assert_eq!(w["byte_tag"], 1);
    assert_eq!(w["tail_slot"], 1);
    assert_eq!(
        w["slots"],
        json!({"input": 0, "buffer": 1, "offset": 2, "room": 3})
    );
    assert_eq!(w["bits"], 64);
    assert_eq!(w["scope"], "linked_stores");
    assert_eq!(w["evidence"], "instruction-semantics");
    assert_eq!(w["window"]["symbol"], "write_output");
    assert!(w["window"]["address"].is_u64(), "{w}");
    assert!(w["window"]["window"].as_u64().unwrap() > 0, "{w}");
    for role in ["create", "set", "release"] {
        assert!(w["runtime"][role]["address"].is_u64(), "{w}");
    }
    assert_eq!(
        w["requires"],
        json!([
            "linked_native_executable_mapping",
            "faithful_private_and_runtime_symbols",
            "live_disjoint_input_image_and_destination_buffer",
            "sufficient_stack_and_noninterfering_arena_subregion_operations"
        ])
    );
    let p = &w["producer"];
    assert_eq!(p["mode"], "caller", "{w}");
    assert_eq!(p["open"], json!([]), "{w}");
    assert_eq!(p["caller"]["symbol"], "streaming", "{w}");
    assert_eq!(p["worker"]["symbol"], "stream", "{w}");
    assert_eq!(
        p["copier"]["symbol"], "__hale_deep_copy.Output.shared",
        "{w}"
    );
    assert_eq!(
        p["phases"],
        json!([0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12]),
        "{w}"
    );
    assert_eq!(p["step_alloc_cap"], 128, "{w}");
    assert_eq!(p["copy_alloc_cap"], 128, "{w}");
    assert_eq!(
        p["requires"],
        json!([
            "producer_layout_valid_and_disjoint_spans",
            "caller_arena_bump_capacity_within_producer_budget",
            "aligned_16_byte_arena_allocations_and_lifo_subregions"
        ]),
        "{w}"
    );
}

fn find_symbol_address(bytes: &[u8], wanted: &str) -> u64 {
    let expected = if ARM {
        format!("_{wanted}")
    } else {
        wanted.to_owned()
    };
    let file = object::File::parse(bytes).unwrap();
    file.symbols()
        .chain(file.dynamic_symbols())
        .find_map(|sym| {
            let raw = sym.name().ok()?;
            (raw == expected && sym.address() != 0).then(|| sym.address())
        })
        .unwrap_or_else(|| panic!("missing symbol {wanted}"))
}

fn retarget_caller_copier_to_foreign(
    dir: &Path,
    m: &serde_json::Value,
    foreign_symbol: &str,
    out_name: &str,
) -> String {
    let prod = &m["artifact"]["output_writers"][0]["producer"];
    let caller_addr = prod["caller"]["address"].as_u64().unwrap();
    let caller_off = prod["caller"]["offset"].as_u64().unwrap() as usize;
    let caller_len = prod["caller"]["window"].as_u64().unwrap() as usize;
    let copier_addr = prod["copier"]["address"].as_u64().unwrap();

    let mut bytes = fs::read(dir.join("app")).unwrap();
    let foreign_addr = find_symbol_address(&bytes, foreign_symbol);
    assert_ne!(foreign_addr, copier_addr);

    let slice = &mut bytes[caller_off..caller_off + caller_len];
    let mut patched = 0usize;
    if ARM {
        for i in (0..caller_len).step_by(4) {
            let word = u32::from_le_bytes(slice[i..i + 4].try_into().unwrap());
            if (word >> 26) == 0b100101 {
                let imm26 = (word & 0x03ff_ffff) as i64;
                let signed_imm = if (imm26 & (1 << 25)) != 0 {
                    imm26 - (1 << 26)
                } else {
                    imm26
                };
                let pc = caller_addr as i64 + i as i64;
                if (pc + signed_imm * 4) as u64 == copier_addr {
                    let new_disp = (foreign_addr as i64 - pc) / 4;
                    let new_word = 0x9400_0000u32 | ((new_disp as u32) & 0x03ff_ffff);
                    slice[i..i + 4].copy_from_slice(&new_word.to_le_bytes());
                    patched += 1;
                }
            }
        }
    } else {
        for i in 0..caller_len.saturating_sub(4) {
            if slice[i] == 0xe8 {
                let rel = i32::from_le_bytes(slice[i + 1..i + 5].try_into().unwrap()) as i64;
                let next_pc = caller_addr as i64 + i as i64 + 5;
                if (next_pc + rel) as u64 == copier_addr {
                    let new_rel = i32::try_from(foreign_addr as i64 - next_pc).unwrap();
                    slice[i + 1..i + 5].copy_from_slice(&new_rel.to_le_bytes());
                    patched += 1;
                }
            }
        }
    }
    assert_eq!(
        patched, 1,
        "expected unique copier call in producer caller window"
    );
    fs::write(dir.join(out_name), bytes).unwrap();
    out_name.to_owned()
}

fn mutate_producer_caller_window(
    dir: &Path,
    m: &serde_json::Value,
    patterns: &[(&[u8], &[u8])],
    out_name: &str,
) -> String {
    let win = &m["artifact"]["output_writers"][0]["producer"]["caller"];
    let start = win["offset"].as_u64().unwrap() as usize;
    let len = win["window"].as_u64().unwrap() as usize;
    let mut bytes = fs::read(dir.join("app")).unwrap();
    let slice = &bytes[start..start + len];
    let found: Vec<(usize, &[u8])> = patterns
        .iter()
        .flat_map(|(from, to)| {
            slice
                .windows(from.len())
                .enumerate()
                .filter(move |(_, s)| s == from)
                .map(move |(i, _)| (i, *to))
        })
        .collect();
    assert_eq!(
        found.len(),
        1,
        "expected unique pattern in producer caller window ({out_name}), found {found:?}"
    );
    let (at, to) = found[0];
    bytes[start + at..start + at + to.len()].copy_from_slice(to);
    fs::write(dir.join(out_name), bytes).unwrap();
    out_name.to_owned()
}

fn mutate_writer_window(
    dir: &Path,
    m: &serde_json::Value,
    patterns: &[(&[u8], &[u8])],
    out_name: &str,
) -> String {
    let win = &m["artifact"]["output_writers"][0]["window"];
    let start = win["offset"].as_u64().unwrap() as usize;
    let len = win["window"].as_u64().unwrap() as usize;
    let mut bytes = fs::read(dir.join("app")).unwrap();
    let slice = &bytes[start..start + len];
    let found: Vec<(usize, &[u8])> = patterns
        .iter()
        .flat_map(|(from, to)| {
            slice
                .windows(from.len())
                .enumerate()
                .filter(move |(_, s)| s == from)
                .map(move |(i, _)| (i, *to))
        })
        .collect();
    assert_eq!(
        found.len(),
        1,
        "expected unique pattern in writer window ({out_name}), found {found:?}"
    );
    let (at, to) = found[0];
    bytes[start + at..start + at + to.len()].copy_from_slice(to);
    fs::write(dir.join(out_name), bytes).unwrap();
    out_name.to_owned()
}

#[test]
fn native_output_unit_checks_arm64_and_x86_64_decoders_and_negative_controls() {
    let Some(lake_bin) = lake() else {
        return;
    };
    let dir = scratch("native-output-unit-checks");
    let root = repo();
    fs::copy(
        root.join("lean/HaleCore/lean-toolchain"),
        dir.join("lean-toolchain"),
    )
    .unwrap();
    fs::write(dir.join("lakefile.toml"), "name = \"native_output_unit\"\n").unwrap();
    let mut combined = String::from("import Lean\n");
    for rel in [
        "lean/Verification/Word.lean",
        "lean/Verification/Spans.lean",
        "lean/Verification/Memory.lean",
        "lean/Verification/Storage.lean",
        "lean/Verification/Heap.lean",
        "lean/Verification/Native.lean",
        "lean/Verification/NativeHeap.lean",
        "lean/Verification/Setter.lean",
        "lean/Verification/Structural.lean",
        "lean/Verification/Output.lean",
        "lean/Verification/Events.lean",
        "lean/Verification/NativeEvents.lean",
        "lean/Verification/NativeFrame.lean",
        "lean/Verification/NativeArith.lean",
        "lean/Verification/NativeArithX86.lean",
        "lean/Verification/NativeSpineX86.lean",
        "lean/Verification/NativeSpine.lean",
        "lean/Verification/LinkedOutput.lean",
    ] {
        combined.push_str(&fs::read_to_string(root.join(rel)).unwrap());
        combined.push('\n');
    }
    // Mirror `Artifact.lean`'s top-level `open HaleWord` so any namespace
    // collision with `open HaleTrace` fails closed here as well.
    combined.push_str("open HaleWord\n");
    for rel in [
        "lean/Verification/NativeOutput.lean",
        "tests/lean/verification/native_output.lean",
    ] {
        combined.push_str(&fs::read_to_string(root.join(rel)).unwrap());
        combined.push('\n');
    }
    let check_path = dir.join("NativeOutputUnit.lean");
    fs::write(&check_path, combined).unwrap();
    let out = Command::new(lake_bin)
        .args(["env", "lean", "-M", "4000", "-DwarningAsError=true"])
        .arg(&check_path)
        .current_dir(&dir)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "stdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
}

#[test]
fn existing_native_stored_fixture_keeps_image_only_boundary_and_refuses_forged_writer() {
    if lake().is_none() {
        return;
    }
    let dir = fixture("stored.hl", "native-output-stored-boundary");
    build_native(&dir, "app");

    // Check full 4-claim manifest inventory on unmodified image-only `stored.hl`.
    let m_all = emit_native_manifest(&dir, "app", "pkg_all");
    let a_all = &m_all["artifact"];
    assert_eq!(a_all["coverage"]["whole_program"], json!(false));
    assert_eq!(a_all["coverage"]["model_only_ordinals"], stored_model_only());
    assert!(
        a_all.get("output_writers").is_none(),
        "unmodified image-only stored.hl must receive zero physical writer rows: {a_all}"
    );

    // Kernel-verify `bounded` against unmodified `app` and confirm forging an `output_writers`
    // row on the image-only package fails closed in `ingest-lean` (with and without `--artifact`).
    let src = fs::read_to_string(dir.join("main.hl")).unwrap();
    fs::write(dir.join("main.hl"), select_claim(&src, "bounded")).unwrap();
    let (code, out, err) = verify_native(&dir, "app", "pkg");
    assert_eq!(code, 0, "{out}\n{err}");

    let m = manifest(&dir);
    let a = &m["artifact"];
    assert_eq!(a["coverage"]["whole_program"], json!(false));
    assert!(a.get("output_writers").is_none(), "{a}");

    let b = &a["bindings"][0];
    let e = &a["entries"][0];
    let ord = b["ordinal"].as_u64().unwrap();
    let f = b["function"].as_u64().unwrap();
    let mut forged = m.clone();
    forged["artifact"]["output_writers"] = json!([{
        "ordinal": ord,
        "function": f,
        "binding": b["theorem"],
        "writer_function": f,
        "symbol": b["symbol"],
        "theorem": b["theorem"],
        "writer": format!("c_{ord}_f{f}_writer_{f}"),
        "entry": format!("c_{ord}_f{f}_writer_{f}_entry"),
        "capacity": 16,
        "byte_tag": 1,
        "tail_slot": 1,
        "slots": {"input": 0, "buffer": 1, "offset": 2, "room": 3},
        "bits": 64,
        "window": e["worker"],
        "runtime": {
            "create": e["runtime"]["create"],
            "set": e["runtime"]["set"],
            "release": e["runtime"]["release"]
        },
        "scope": "linked_stores",
        "evidence": "instruction-semantics",
        "requires": [
            "linked_native_executable_mapping",
            "faithful_private_and_runtime_symbols",
            "live_disjoint_input_image_and_destination_buffer",
            "sufficient_stack_and_noninterfering_arena_subregion_operations"
        ]
    }]);
    fs::write(dir.join("pkg/MANIFEST.json"), forged.to_string()).unwrap();
    for (dest, bin) in [("forged-with-bin", Some("app")), ("forged-no-bin", None)] {
        let (icode, iout, ierr) = audit_native(&dir, "pkg", dest, bin);
        assert_ne!(icode, 0, "{dest} should fail closed:\n{iout}\n{ierr}");
        assert!(!dir.join(dest).join("coverage.json").exists());
    }
}

#[test]
fn native_stored_output_writer_proves_physical_writes_bounds_prefix_frame_and_refusal() {
    if lake().is_none() {
        return;
    }
    let dir = scratch("native-output-stored-writer");
    let stored_prog = stored_writer_source();
    fs::write(dir.join("main.hl"), &stored_prog).unwrap();
    build_native(&dir, "app");
    run_native_app(&dir, "app");

    // Full 4-claim package preserves explicit whole-claim gaps (`stored_model_only()`,
    // `whole_program: false`, `callers[].status: "reduced"`) while emitting `write_output`
    // + `producer` on ordinal 2 (`bounded`).
    let m_all = emit_native_manifest(&dir, "app", "pkg_all");
    let a_all = &m_all["artifact"];
    assert_eq!(a_all["coverage"]["whole_program"], json!(false));
    assert_eq!(a_all["coverage"]["model_only_ordinals"], stored_model_only());
    let all_writers = a_all["output_writers"].as_array().unwrap();
    assert_eq!(all_writers.len(), 1);
    assert_eq!(all_writers[0]["ordinal"], 2);
    assert_native_stored_writer_row(&all_writers[0]);

    // Kernel-verify, folded-audit, and dual-kernel-replay `bounded` (`stream` + `streaming` +
    // `write_output`) against the full 4-claim compiled native binary `app`.
    fs::write(dir.join("main.hl"), select_claim(&stored_prog, "bounded")).unwrap();
    let (code, out, err) = verify_native(&dir, "app", "pkg");
    assert_eq!(code, 0, "{out}\n{err}");

    let artifact_lean = fs::read_to_string(dir.join("pkg/Artifact.lean")).unwrap();
    assert!(!artifact_lean.contains("sorry"));
    assert!(!artifact_lean.contains("native_decide"));

    let m = manifest(&dir);
    let a = &m["artifact"];
    assert_eq!(a["coverage"]["whole_program"], json!(false));
    assert_eq!(a["callers"][0]["status"], json!("reduced"));
    let writers = a["output_writers"].as_array().unwrap();
    assert_eq!(writers.len(), 1);
    assert_native_stored_writer_row(&writers[0]);

    let cov = audit_both_and_replay(&dir, "pkg", "app");
    let roots = cov["roots"].as_array().unwrap();
    let thm = &writers[0]["theorem"];
    let prod_thm = &writers[0]["producer"]["theorem"];
    assert!(roots.contains(thm), "missing root {thm} in {roots:?}");
    assert!(
        roots.contains(prod_thm),
        "missing producer-to-writer root {prod_thm} in {roots:?}"
    );
}

#[test]
fn native_framed_sums_output_writer_proves_six_terminals_and_unmasked_narrowing() {
    if lake().is_none() {
        return;
    }
    // Unrelated control 1: `framed_sums.hl` (framed packet check-summed protocol with
    // six distinct terminal outcomes `End | Short | Flagged | Mismatch | Extra | Full`,
    // `(off | room) < 0` bitwise-OR guard, and unmasked `U8(b) or 0` runtime narrowing).
    let dir = scratch("native-output-framed-sums-writer");
    let f_base = fs::read_to_string(repo().join("tests/lean/verification/framed_sums.hl")).unwrap();
    let f_idx = f_base.find("\nfn main()").unwrap();
    let f_end = f_base.rfind('}').unwrap();
    let f_prog = format!(
        "{}\n{}{}\n{}\n}}\n",
        &f_base[..f_idx],
        r#"
fn write_framed(xs: Output, dst: [U8; 12], off: Int, room: Int) -> Int {
    if (off | room) < 0 || room > 12 - off {
        return -1;
    }
    return match xs.node {
        Event::Byte(b, rest) -> if room == 0 {
            0
        } else {
            dst[off] = U8(b) or 0;
            1 + write_framed(rest, dst, off + 1, room - 1)
        },
        _ -> 0,
    };
}
"#,
        &f_base[f_idx..f_end],
        r#"
    let mut dst: [U8; 12] = [200; 12];
    let n = write_framed(framing(one, 2), dst, 4, 3);
    std::test::assert(n == 2 && Int(dst[3]) == 200 && Int(dst[4]) == 7 && Int(dst[5]) == 9 && Int(dst[6]) == 200, "framed bytes");
    std::test::assert(write_framed(framing(put(16, end), 4), dst, 0, 4) == 0 && Int(dst[0]) == 200, "flagged writes nothing");
    std::test::assert(write_framed(framing(one, 1), dst, 11, 2) == -1, "short span refused");
    std::test::assert(write_framed(framing(one, 2), dst, -1, 1) == -1, "neg off refused");
    std::test::assert(write_framed(framing(one, 2), dst, 1, -1) == -1, "neg room refused");"#
    );
    fs::write(dir.join("main.hl"), &f_prog).unwrap();
    build_native(&dir, "app");
    run_native_app(&dir, "app");

    let (code, out, err) = verify_native(&dir, "app", "pkg");
    assert_eq!(code, 0, "{out}\n{err}");

    let m = manifest(&dir);
    let writers = m["artifact"]["output_writers"].as_array().unwrap();
    assert_eq!(writers.len(), 1);
    let w = &writers[0];
    assert_eq!(w["symbol"], "write_framed");
    assert_eq!(w["capacity"], 12);
    assert_eq!(w["byte_tag"], 1);
    assert_eq!(w["tail_slot"], 1);
    assert_eq!(w["bits"], 64);
    assert_eq!(w["producer"]["mode"], "caller");
    assert_eq!(w["producer"]["open"], json!([]));
    assert_eq!(w["producer"]["caller"]["symbol"], "framing");
    assert_eq!(w["producer"]["worker"]["symbol"], "frames");
    assert_eq!(
        w["producer"]["copier"]["symbol"],
        "__hale_deep_copy.Output.shared"
    );

    let cov = audit_both_and_replay(&dir, "pkg", "app");
    let roots = cov["roots"].as_array().unwrap();
    assert!(roots.contains(&w["theorem"]));
    assert!(roots.contains(&w["producer"]["theorem"]));
}

#[test]
fn native_conditional_output_writer_proves_reordered_slots_and_requires_premise() {
    if lake().is_none() {
        return;
    }
    // Unrelated control 2: unmasked framed packet words (`selected_0 x` conditional byte-fit
    // premise) with reordered writer parameter slots `(dst, xs, room, off)`.
    let dir = scratch("native-output-conditional-writer");
    let f_base = fs::read_to_string(repo().join("tests/lean/verification/framed_sums.hl"))
        .unwrap()
        .replace("Event::Byte(low(x),", "Event::Byte(x,");
    let f_idx = f_base.find("\nfn main()").unwrap();
    let f_end = f_base.rfind('}').unwrap();
    let f_prog = format!(
        "{}\n{}{}\n{}\n}}\n",
        &f_base[..f_idx],
        r#"
fn write_framed(dst: [U8; 10], xs: Output, room: Int, off: Int) -> Int {
    if off < 0 || room < 0 || room > 10 - off {
        return -1;
    }
    return match xs.node {
        Event::Byte(b, rest) -> if room == 0 {
            0
        } else {
            dst[off] = U8(b & 255) or 0;
            1 + write_framed(dst, rest, room - 1, off + 1)
        },
        _ -> 0,
    };
}
"#,
        &f_base[f_idx..f_end],
        r#"
    let mut dst: [U8; 10] = [90; 10];
    let n = write_framed(dst, framing(one, 2), 4, 1);
    std::test::assert(n == 2 && Int(dst[1]) == 7 && Int(dst[2]) == 9 && Int(dst[3]) == 90, "framed");
    std::test::assert(write_framed(dst, framing(put(16, end), 4), 2, 0) == 0 && Int(dst[0]) == 90, "flagged");
    std::test::assert(write_framed(dst, framing(one, 1), 2, 9) == -1, "short span refused");
    std::test::assert(write_framed(dst, framing(one, 2), 1, -1) == -1, "neg off refused");
    std::test::assert(write_framed(dst, framing(one, 2), -1, 1) == -1, "neg room refused");"#
    );
    fs::write(dir.join("main.hl"), &f_prog).unwrap();
    build_native(&dir, "app");
    run_native_app(&dir, "app");

    let (code, out, err) = verify_native(&dir, "app", "pkg");
    assert_eq!(code, 0, "{out}\n{err}");

    let m = manifest(&dir);
    let w = &m["artifact"]["output_writers"][0];
    assert_eq!(w["capacity"], 10);
    assert_eq!(
        w["slots"],
        json!({"input": 1, "buffer": 0, "offset": 3, "room": 2})
    );
    assert_eq!(w["requires"][0], json!("conditional_word_fit"), "{w}");
    assert_eq!(w["producer"]["mode"], "caller", "{w}");
    assert_eq!(w["producer"]["open"], json!([]), "{w}");

    let cov = audit_both_and_replay(&dir, "pkg", "app");
    let roots = cov["roots"].as_array().unwrap();
    assert!(roots.contains(&w["theorem"]));
    assert!(roots.contains(&w["producer"]["theorem"]));

    // Dropping `conditional_word_fit` from `requires` must fail closed in `ingest-lean`.
    let mut dropped = m.clone();
    dropped["artifact"]["output_writers"][0]["requires"] = json!([
        "linked_native_executable_mapping",
        "faithful_private_and_runtime_symbols",
        "live_disjoint_input_image_and_destination_buffer",
        "sufficient_stack_and_noninterfering_arena_subregion_operations"
    ]);
    fs::write(dir.join("pkg/MANIFEST.json"), dropped.to_string()).unwrap();
    let (dcode, dout, derr) = audit_native(&dir, "pkg", "dropped-cond", Some("app"));
    assert_ne!(dcode, 0, "{dout}\n{derr}");
    assert!(!dir.join("dropped-cond/coverage.json").exists());
}

#[test]
fn native_output_writer_negative_control_rejects_wrapping_span_guard() {
    if lake().is_none() {
        return;
    }
    let stored_base = fs::read_to_string(repo().join("tests/lean/verification/stored.hl")).unwrap();
    let prefix = strip_main(&stored_base);
    let dir = scratch("native-output-neg-wrapping-guard");
    let prog = format!(
        "{prefix}\n{}",
        r#"
fn write_output(xs: Output, dst: [U8; 16], off: Int, room: Int) -> Int {
    if off + room > 16 {
        return -1;
    }
    return match xs.node {
        ResultNode::More(b, rest) -> if room == 0 {
            0
        } else {
            dst[off] = U8(b & 255) or 0;
            1 + write_output(rest, dst, off + 1, room - 1)
        },
        _ -> 0,
    };
}

fn main() {
    let end = Octets { };
    let mut buf: [U8; 16] = [0; 16];
    std::test::assert(write_output(transcode(abc(end), 3), buf, 0, 3) == 3, "ok");
    std::test::assert(write_output(transcode(abc(end), 3), buf, 0, -10) != -99, "keep neg room");
    std::test::assert(write_output(transcode(end, 0), buf, -10, 0) != -99, "keep neg off");
}
"#
    );
    fs::write(dir.join("main.hl"), select_claim(&prog, "bounded")).unwrap();
    build_native(&dir, "app");
    let (code, out, err) = verify_native(&dir, "app", "pkg");
    assert_ne!(code, 0, "wrapping guard must be rejected:\n{out}\n{err}");
    assert!(
        format!("{out}{err}").contains("Artifact.lean"),
        "{out}\n{err}"
    );
}

#[test]
fn native_output_writer_negative_control_rejects_per_byte_short_region_guard() {
    if lake().is_none() {
        return;
    }
    let stored_base = fs::read_to_string(repo().join("tests/lean/verification/stored.hl")).unwrap();
    let prefix = strip_main(&stored_base);
    let dir = scratch("native-output-neg-per-byte-guard");
    let prog = format!(
        "{prefix}\n{}",
        r#"
fn write_output(xs: Output, dst: [U8; 16], off: Int, room: Int) -> Int {
    if off < 0 || room < 0 || off >= 16 {
        return -1;
    }
    return match xs.node {
        ResultNode::More(b, rest) -> if room == 0 {
            0
        } else {
            dst[off] = U8(b & 255) or 0;
            1 + write_output(rest, dst, off + 1, room - 1)
        },
        _ -> 0,
    };
}

fn main() {
    let end = Octets { };
    let mut buf: [U8; 16] = [0; 16];
    std::test::assert(write_output(transcode(abc(end), 3), buf, 0, 3) == 3, "ok");
    std::test::assert(write_output(transcode(abc(end), 3), buf, -1, 3) == -1, "neg off");
    std::test::assert(write_output(transcode(abc(end), 3), buf, 0, -1) == -1, "neg room");
}
"#
    );
    fs::write(dir.join("main.hl"), select_claim(&prog, "bounded")).unwrap();
    build_native(&dir, "app");
    let (code, out, err) = verify_native(&dir, "app", "pkg");
    assert_ne!(
        code, 0,
        "short-region per-byte guard must be rejected:\n{out}\n{err}"
    );
    assert!(
        format!("{out}{err}").contains("Artifact.lean"),
        "{out}\n{err}"
    );
}

#[test]
fn native_output_writer_negative_control_rejects_mutated_capacity_binary() {
    if lake().is_none() {
        return;
    }
    let dir = scratch("native-output-neg-capacity-binary");
    let prog = select_claim(&stored_writer_source(), "bounded");
    fs::write(dir.join("main.hl"), &prog).unwrap();
    build_native(&dir, "app");
    let (code, out, err) = verify_native(&dir, "app", "pkg");
    assert_eq!(code, 0, "{out}\n{err}");
    let base_manifest = manifest(&dir);

    // Native binary immediate mutation: capacity `16` -> `17` inside `write_output`.
    let cap_patterns: &[(&[u8], &[u8])] = if ARM {
        // MOV W8, #16 (`0x52800208`) -> MOV W8, #17 (`0x52800228`).
        &[(&[0x08, 0x02, 0x80, 0x52], &[0x28, 0x02, 0x80, 0x52])]
    } else {
        // MOV EAX, 16 (`b8 10 00 00 00`) -> MOV EAX, 17 (`b8 11 00 00 00`).
        &[(
            &[0xb8, 0x10, 0x00, 0x00, 0x00],
            &[0xb8, 0x11, 0x00, 0x00, 0x00],
        )]
    };
    let bad_cap_app = mutate_writer_window(&dir, &base_manifest, cap_patterns, "app_bad_cap");

    // Rejected by `ingest-lean --artifact app_bad_cap` against the original verified package:
    let (acode, aout, aerr) = audit_native(&dir, "pkg", "audit-bad-cap", Some(&bad_cap_app));
    assert_ne!(
        acode, 0,
        "mutated binary passed artifact audit:\n{aout}\n{aerr}"
    );

    // Rejected by Lean kernel `--check-lean` when verified directly against `app_bad_cap`:
    let (vcode, vout, verr) = verify_native(&dir, &bad_cap_app, "pkg_bad_cap");
    assert_ne!(
        vcode, 0,
        "mutated capacity binary passed Lean kernel:\n{vout}\n{verr}"
    );
}

#[test]
fn native_output_writer_negative_control_rejects_mutated_store_index_binary() {
    if lake().is_none() {
        return;
    }
    let dir = scratch("native-output-neg-store-index-binary");
    let prog = select_claim(&stored_writer_source(), "bounded");
    fs::write(dir.join("main.hl"), &prog).unwrap();
    build_native(&dir, "app");
    let base_manifest = emit_native_manifest(&dir, "app", "pkg_meta");

    // Native binary store-index mutation: store at `dst + room` instead of `dst + off`.
    let store_patterns: &[(&[u8], &[u8])] = if ARM {
        // STRB W8, [X20, X21] (`38 35 6a 88`) -> STRB W8, [X20, X23] (`38 37 6a 88`).
        &[(&[0x88, 0x6a, 0x35, 0x38], &[0x88, 0x6a, 0x37, 0x38])]
    } else {
        // MOV BYTE PTR [RDX + R15], AL (`42 88 04 3a`) -> [RDX + R14] (`42 88 04 32`).
        &[(&[0x42, 0x88, 0x04, 0x3a], &[0x42, 0x88, 0x04, 0x32])]
    };
    let bad_store_app = mutate_writer_window(&dir, &base_manifest, store_patterns, "app_bad_store");
    let (scode, sout, serr) = verify_native(&dir, &bad_store_app, "pkg_bad_store");
    assert_ne!(
        scode, 0,
        "mutated store-index binary passed Lean kernel:\n{sout}\n{serr}"
    );
}

#[test]
fn native_output_writer_negative_controls_reject_tampered_manifests() {
    if lake().is_none() {
        return;
    }
    let dir = scratch("native-output-neg-tampered-manifests");
    let prog = select_claim(&stored_writer_source(), "bounded");
    fs::write(dir.join("main.hl"), &prog).unwrap();
    build_native(&dir, "app");
    let (code, out, err) = verify_native(&dir, "app", "pkg");
    assert_eq!(code, 0, "{out}\n{err}");
    let base_manifest = manifest(&dir);

    // Manifest tampering negative controls (must fail closed even without `--artifact`):
    let orig_addr = base_manifest["artifact"]["output_writers"][0]["window"]["address"]
        .as_u64()
        .unwrap();
    let mutations: [(&str, Box<dyn Fn(&mut serde_json::Value)>); 9] = [
        (
            "bad-capacity",
            Box::new(|m| m["artifact"]["output_writers"][0]["capacity"] = json!(17)),
        ),
        (
            "swapped-slots",
            Box::new(|m| {
                m["artifact"]["output_writers"][0]["slots"] =
                    json!({"input": 0, "buffer": 1, "offset": 3, "room": 2});
            }),
        ),
        (
            "wrong-address",
            Box::new(move |m| {
                m["artifact"]["output_writers"][0]["window"]["address"] = json!(orig_addr + 4);
            }),
        ),
        (
            "wrong-bits",
            Box::new(|m| m["artifact"]["output_writers"][0]["bits"] = json!(32)),
        ),
        (
            "wrong-scope",
            Box::new(|m| m["artifact"]["output_writers"][0]["scope"] = json!("caller")),
        ),
        (
            "missing-producer",
            Box::new(|m| {
                m["artifact"]["output_writers"][0]
                    .as_object_mut()
                    .unwrap()
                    .remove("producer");
            }),
        ),
        (
            "downgraded-worker-mode",
            Box::new(|m| {
                let p = m["artifact"]["output_writers"][0]["producer"]
                    .as_object_mut()
                    .unwrap();
                p.insert("mode".to_owned(), json!("worker"));
                p.insert("open".to_owned(), json!(["member_caller_entry"]));
                p.insert(
                    "requires".to_owned(),
                    json!([
                        "producer_layout_valid_and_disjoint_spans",
                        "caller_arena_bump_capacity_within_worker_budget",
                        "aligned_16_byte_arena_allocations_and_lifo_subregions"
                    ]),
                );
                p.remove("caller");
                p.remove("caller_theorem");
                p.remove("caller_entry");
            }),
        ),
        (
            "tampered-producer-phases",
            Box::new(|m| {
                m["artifact"]["output_writers"][0]["producer"]["phases"] =
                    json!([0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11]);
            }),
        ),
        (
            "tampered-producer-copier",
            Box::new(|m| {
                m["artifact"]["output_writers"][0]["producer"]["copier"]["symbol"] =
                    json!("__hale_deep_copy.Octets.shared");
            }),
        ),
    ];
    for (tag, mutate) in mutations {
        let mut bad = base_manifest.clone();
        mutate(&mut bad);
        fs::write(dir.join("pkg/MANIFEST.json"), bad.to_string()).unwrap();
        let (mcode, mout, merr) = audit_native(&dir, "pkg", tag, None);
        assert_ne!(mcode, 0, "{tag} unexpectedly passed:\n{mout}\n{merr}");
        assert!(!dir.join(tag).join("coverage.json").exists());
    }
    fs::write(dir.join("pkg/MANIFEST.json"), base_manifest.to_string()).unwrap();
}

#[test]
fn native_producer_bridge_negative_control_rejects_foreign_copier_binary() {
    if lake().is_none() {
        return;
    }
    let dir = scratch("native-producer-neg-foreign-copier");
    let prog = select_claim(&stored_writer_source(), "bounded");
    fs::write(dir.join("main.hl"), &prog).unwrap();
    build_native(&dir, "app");
    let (code, out, err) = verify_native(&dir, "app", "pkg");
    assert_eq!(code, 0, "{out}\n{err}");
    let base_manifest = manifest(&dir);

    // Retarget `streaming`'s `BL`/`CALL` from `__hale_deep_copy.Output.shared` to
    // `__hale_deep_copy.Octets.shared` (both present in `l.copies`, but wrong output copier).
    let bad_app = retarget_caller_copier_to_foreign(
        &dir,
        &base_manifest,
        "__hale_deep_copy.Octets.shared",
        "app_foreign_copier",
    );

    let (acode, aout, aerr) = audit_native(&dir, "pkg", "audit-foreign-copier", Some(&bad_app));
    assert_ne!(
        acode, 0,
        "foreign copier binary passed artifact audit:\n{aout}\n{aerr}"
    );

    let (vcode, vout, verr) = verify_native(&dir, &bad_app, "pkg_foreign_copier");
    assert_ne!(
        vcode, 0,
        "foreign copier binary passed Lean kernel:\n{vout}\n{verr}"
    );
}

#[test]
fn native_producer_bridge_negative_control_rejects_bad_caller_initial_word_binary() {
    if lake().is_none() {
        return;
    }
    let dir = scratch("native-producer-neg-bad-caller-word");
    let prog = select_claim(&stored_writer_source(), "bounded");
    fs::write(dir.join("main.hl"), &prog).unwrap();
    build_native(&dir, "app");
    let base_manifest = emit_native_manifest(&dir, "app", "pkg_meta");

    // Mutate `streaming`'s initial Adler-A literal `1` -> `0` before calling `stream`.
    let adler_patterns: &[(&[u8], &[u8])] = if ARM {
        // MOV W5, #1 (`0x52800025`) -> MOV W5, #0 (`0x52800005`).
        &[(&[0x25, 0x00, 0x80, 0x52], &[0x05, 0x00, 0x80, 0x52])]
    } else {
        // MOV R9D, 1 (`41 b9 01 00 00 00`) -> MOV R9D, 0 (`41 b9 00 00 00 00`).
        &[(
            &[0x41, 0xb9, 0x01, 0x00, 0x00, 0x00],
            &[0x41, 0xb9, 0x00, 0x00, 0x00, 0x00],
        )]
    };
    let bad_word_app =
        mutate_producer_caller_window(&dir, &base_manifest, adler_patterns, "app_bad_adler_word");
    let (vcode, vout, verr) = verify_native(&dir, &bad_word_app, "pkg_bad_adler_word");
    assert_ne!(
        vcode, 0,
        "mutated caller initial word passed Lean kernel:\n{vout}\n{verr}"
    );
}

#[test]
fn native_producer_bridge_validates_worker_only_mode_when_member_caller_unlinked() {
    if lake().is_none() {
        return;
    }
    let stored_base = fs::read_to_string(repo().join("tests/lean/verification/stored.hl")).unwrap();
    let prefix = strip_main(&stored_base);
    let dir = scratch("native-producer-worker-only-mode");
    // `main()` invokes `stream(...)` and `write_output(...)` directly without calling
    // `streaming(...)`, so LLVM dead-strips `streaming` from the linked native executable.
    let prog = format!(
        "{prefix}\n{}",
        r#"
fn write_output(xs: Output, dst: [U8; 16], off: Int, room: Int) -> Int {
    if off < 0 || room < 0 || room > 16 - off {
        return -1;
    }
    return match xs.node {
        ResultNode::More(b, rest) -> if room == 0 {
            0
        } else {
            dst[off] = U8(b & 255) or 0;
            1 + write_output(rest, dst, off + 1, room - 1)
        },
        _ -> 0,
    };
}

fn main() {
    let end = Octets { };
    let external = put(120, put(1, put(1, put(3, put(0, put(252, put(255,
        put(97, put(98, put(99, put(2, put(77, put(1, put(39, end))))))))))))));
    let mut buf: [U8; 16] = [238; 16];
    let n = write_output(stream(external, 0, 0, 0, 1, 0, 5), buf, 3, 5);
    std::test::assert(n == 3 && Int(buf[3]) == 97 && Int(buf[5]) == 99, "worker direct");
    std::test::assert(write_output(stream(external, 0, 0, 0, 1, 0, 2), buf, 14, 4) == -1, "overflow span");
    std::test::assert(write_output(stream(external, 0, 0, 0, 1, 0, 2), buf, -1, 2) == -1, "neg off");
    std::test::assert(write_output(stream(external, 0, 0, 0, 1, 0, 2), buf, 2, -1) == -1, "neg room");
    std::test::assert(status(reference(external, 5)) == 0, "keep ref");
}
"#
    );
    fs::write(dir.join("main.hl"), select_claim(&prog, "bounded")).unwrap();
    build_native(&dir, "app");
    run_native_app(&dir, "app");

    let (code, out, err) = verify_native(&dir, "app", "pkg");
    assert_eq!(code, 0, "{out}\n{err}");

    let m = manifest(&dir);
    let a = &m["artifact"];
    assert_eq!(a["coverage"]["whole_program"], json!(false));
    assert!(
        a.get("callers").is_none(),
        "dead-stripped `streaming` must not appear in callers: {a}"
    );
    let w = &a["output_writers"][0];
    assert_eq!(w["producer"]["mode"], "worker", "{w}");
    assert_eq!(w["producer"]["open"], json!(["member_caller_entry"]), "{w}");
    assert!(w["producer"].get("caller").is_none(), "{w}");

    let cov = audit_both_and_replay(&dir, "pkg", "app");
    let roots = cov["roots"].as_array().unwrap();
    assert!(roots.contains(&w["theorem"]));
    assert!(roots.contains(&w["producer"]["theorem"]));

    // Forging `mode: "caller"` when `callers` does not link `streaming` must fail closed.
    let mut forged = m.clone();
    forged["artifact"]["output_writers"][0]["producer"]["mode"] = json!("caller");
    forged["artifact"]["output_writers"][0]["producer"]["open"] = json!([]);
    fs::write(dir.join("pkg/MANIFEST.json"), forged.to_string()).unwrap();
    let (fcode, fout, ferr) = audit_native(&dir, "pkg", "forged-caller-mode", None);
    assert_ne!(fcode, 0, "{fout}\n{ferr}");
    assert!(!dir.join("forged-caller-mode/coverage.json").exists());
}
