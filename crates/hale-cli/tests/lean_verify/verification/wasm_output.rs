//! End-to-end verification of physical `[U8; K]` output-buffer writers:
//! - 64-bit native common interface (`ARM64` / `x86-64` SysV, including tail-first `tailSlot = 0`) + negative controls
//! - Unmodified fixture boundary (`stored.hl` remains `scope: "caller"`)
//! - Real Wasm32 M3 compression output writers (`stored.hl`, `plan_ranges.hl` + `./deflate`)
//! - Unrelated domains (`ring_telemetry.hl` conditional fit, `paired_readings.hl` 4-terminal + `U8(b) or 0`)
//! - Independent exported-term replay (`leanexport` -> `leanchecker --from-export` and `lean4lean --import`)
//! - Fail-closed source, validated-Wasm-binary, and `ingest-lean` manifest mutations
use super::*;
use serde_json::json;

fn wasm_available() -> bool {
    lake().is_some()
        && ["wasm-ld", "wasm-ld-18"].iter().any(|tool| {
            std::process::Command::new(tool)
                .arg("--version")
                .output()
                .is_ok()
        })
}

fn build_wasm(dir: &Path) {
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
        dir,
    );
    assert_eq!(code, 0, "{out}\n{err}");
}

fn verify_wasm(dir: &Path) -> (i32, String, String) {
    run(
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
            "--check-lean",
            "pkg",
        ],
        dir,
    )
}

fn run_node_wasm_output(dir: &Path) -> String {
    let js = r#"
const bytes = require("fs").readFileSync("app.wasm");
if (!WebAssembly.validate(bytes)) {
    throw new Error("app.wasm failed WebAssembly.validate");
}
const mod = new WebAssembly.Module(bytes);
const app = new WebAssembly.Instance(mod, {env: {printf(fmt, arg) {
    const memory = app.exports.memory.buffer;
    const format = Buffer.from(memory, fmt, 6).toString();
    if (format === "%lld\n\0") {
        console.log(new DataView(memory).getBigInt64(arg, true).toString());
    } else {
        const msg = Buffer.from(memory, fmt);
        console.error("diagnostic", msg.subarray(0, msg.indexOf(0)).toString().trim());
    }
    return 0;
}}});
const rc = app.exports.main(0, 0);
if (rc !== 0) {
    throw new Error("Wasm main returned non-zero status: " + rc);
}
"#;
    let result = std::process::Command::new("node")
        .args(["-e", js])
        .current_dir(dir)
        .output();
    if matches!(&result, Err(e) if e.kind() == std::io::ErrorKind::NotFound) {
        return String::new();
    }
    let result = result.unwrap();
    assert!(
        result.status.success(),
        "stdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&result.stdout),
        String::from_utf8_lossy(&result.stderr)
    );
    String::from_utf8_lossy(&result.stdout).into_owned()
}

fn run_node_wasm(dir: &Path) {
    let _ = run_node_wasm_output(dir);
}

fn validate_wasm_bytes(dir: &Path, file: &str) {
    let js = format!(
        "const b = require('fs').readFileSync({file:?}); if (!WebAssembly.validate(b)) process.exit(1);"
    );
    let result = std::process::Command::new("node")
        .args(["-e", &js])
        .current_dir(dir)
        .output();
    if matches!(&result, Err(e) if e.kind() == std::io::ErrorKind::NotFound) {
        return;
    }
    assert!(result.unwrap().status.success(), "{file} is not valid Wasm");
}

fn strip_main(src: &str) -> &str {
    let idx = src.find("\nfn main()").expect("fixture has fn main()");
    &src[..idx]
}

// Keep every executable declaration and the compiled `app.wasm` binary
// unchanged, and check one universal claim per kernel run so CI shards
// schedule each induction independently (matching `wasm_structural.rs`).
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

pub(super) fn emit_wasm_manifest(dir: &Path, pkg_dir: &str) -> serde_json::Value {
    let (code, out, err) = run(
        &[
            "verify",
            "main.hl",
            "--target",
            "wasm32",
            "--lean-derive",
            "--lean",
            pkg_dir,
            "--lean-artifact",
            "app.wasm",
        ],
        dir,
    );
    assert_eq!(code, 0, "{out}\n{err}");
    serde_json::from_slice(&fs::read(dir.join(pkg_dir).join("MANIFEST.json")).unwrap()).unwrap()
}

fn find_writer_code_range(wasm: &[u8], target_name: &str) -> (usize, usize) {
    fn read_uleb(bytes: &[u8], pos: &mut usize) -> u64 {
        let mut val = 0u64;
        let mut shift = 0;
        loop {
            let b = bytes[*pos];
            *pos += 1;
            val |= u64::from(b & 0x7f) << shift;
            if b & 0x80 == 0 {
                return val;
            }
            shift += 7;
        }
    }
    let mut pos = 8usize;
    let mut imported_fns = 0usize;
    let mut code_bodies = Vec::new();
    let mut target_fn_idx = None;
    while pos < wasm.len() {
        let id = wasm[pos];
        pos += 1;
        let len = read_uleb(wasm, &mut pos) as usize;
        let end = pos + len;
        if id == 2 {
            let mut p = pos;
            let count = read_uleb(wasm, &mut p);
            for _ in 0..count {
                let mlen = read_uleb(wasm, &mut p) as usize;
                p += mlen;
                let nlen = read_uleb(wasm, &mut p) as usize;
                p += nlen;
                let kind = wasm[p];
                p += 1;
                match kind {
                    0 => {
                        read_uleb(wasm, &mut p);
                        imported_fns += 1;
                    }
                    1 => {
                        let flags = wasm[p];
                        p += 2;
                        read_uleb(wasm, &mut p);
                        if flags & 1 != 0 {
                            read_uleb(wasm, &mut p);
                        }
                    }
                    2 => {
                        let flags = wasm[p];
                        p += 1;
                        read_uleb(wasm, &mut p);
                        if flags & 1 != 0 {
                            read_uleb(wasm, &mut p);
                        }
                    }
                    3 => {
                        p += 2;
                    }
                    _ => panic!("unexpected import kind {kind}"),
                }
            }
        } else if id == 10 {
            let mut p = pos;
            let count = read_uleb(wasm, &mut p);
            for _ in 0..count {
                let blen = read_uleb(wasm, &mut p) as usize;
                code_bodies.push((p, p + blen));
                p += blen;
            }
        } else if id == 0 {
            let mut p = pos;
            let nlen = read_uleb(wasm, &mut p) as usize;
            let sec_name = &wasm[p..p + nlen];
            p += nlen;
            if sec_name == b"name" {
                while p < end {
                    let sub_id = wasm[p];
                    p += 1;
                    let sub_len = read_uleb(wasm, &mut p) as usize;
                    let sub_end = p + sub_len;
                    if sub_id == 1 {
                        let mut sp = p;
                        let count = read_uleb(wasm, &mut sp);
                        for _ in 0..count {
                            let fidx = read_uleb(wasm, &mut sp) as usize;
                            let slen = read_uleb(wasm, &mut sp) as usize;
                            let sname = &wasm[sp..sp + slen];
                            sp += slen;
                            if sname == target_name.as_bytes() {
                                target_fn_idx = Some(fidx);
                            }
                        }
                    }
                    p = sub_end;
                }
            }
        }
        pos = end;
    }
    let fidx = target_fn_idx.expect("writer function present in Wasm name section");
    code_bodies[fidx - imported_fns]
}

fn replay_exported_roots(dir: &Path, cov: &serde_json::Value) {
    let Some(lake_bin) = lake() else {
        return;
    };
    let pkg = dir.join("pkg");
    let available = |tool: &str| {
        std::process::Command::new(&lake_bin)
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
    let exported = std::process::Command::new(&lake_bin)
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
        let checked = std::process::Command::new(&lake_bin)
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
        "[replay] {}: {} roots ({} export items) verified by {:?}",
        dir.file_name().unwrap().to_string_lossy(),
        roots.len(),
        export_lines,
        replayed
    );
}

fn audit_and_verify_policies(dir: &Path, dest: &str) -> serde_json::Value {
    let (code, out, err) = run(
        &[
            "ingest-lean",
            "--fold-imports",
            "--package",
            "pkg",
            "--artifact",
            "app.wasm",
            "-o",
            dest,
        ],
        dir,
    );
    assert_eq!(code, 0, "{out}\n{err}");
    assert!(format!("{out}{err}").contains(" 0 flagged"), "{out}\n{err}");
    let graph_hl = dir.join(dest).join("main.hl");
    let (vcode, vout, verr) = run(&["verify", graph_hl.to_str().unwrap()], dir);
    assert_eq!(vcode, 0, "{vout}\n{verr}");
    let cov: serde_json::Value =
        serde_json::from_slice(&fs::read(dir.join(dest).join("coverage.json")).unwrap()).unwrap();
    replay_exported_roots(dir, &cov);
    cov
}

#[test]
fn linked_output_native_common_interface_checks_arm64_sysv_and_negative_controls() {
    let Some(lake_bin) = lake() else {
        return;
    };
    let dir = scratch("linked-output-native-interface");
    let root = repo();
    fs::copy(
        root.join("lean/HaleCore/lean-toolchain"),
        dir.join("lean-toolchain"),
    )
    .unwrap();
    fs::write(
        dir.join("lakefile.toml"),
        "name = \"native_output_check\"\n",
    )
    .unwrap();
    let mut combined = String::from("import Lean\n");
    for rel in [
        "lean/Verification/Spans.lean",
        "lean/Verification/Memory.lean",
        "lean/Verification/Storage.lean",
        "lean/Verification/Structural.lean",
        "lean/Verification/Output.lean",
        "lean/Verification/Events.lean",
        "lean/Verification/LinkedOutput.lean",
        "tests/lean/verification/linked_output.lean",
    ] {
        combined.push_str(&fs::read_to_string(root.join(rel)).unwrap());
        combined.push('\n');
    }
    let check_path = dir.join("NativeInterfaceCheck.lean");
    fs::write(&check_path, combined).unwrap();
    let out = std::process::Command::new(lake_bin)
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
fn existing_stored_fixture_keeps_caller_only_publication_boundary() {
    if !wasm_available() {
        return;
    }
    let dir = fixture("stored.hl", "wasm-output-stored-boundary");
    build_wasm(&dir);

    // Check full 4-claim manifest inventory on the unmodified module (`streaming` + `transcode`).
    let m_all = emit_wasm_manifest(&dir, "pkg_all");
    let all_transfers = m_all["artifact"]["byte_transfers"].as_array().unwrap();
    assert_eq!(all_transfers.len(), 2);
    for t in all_transfers {
        assert_eq!(t["scope"], "caller");
        assert!(t.get("output_writers").is_none(), "unexpected writers: {t}");
    }

    // Kernel-verify `bounded` (`streaming`) against the unmodified `app.wasm` and confirm
    // forging a `linked_stores` entry pointing at the caller adapter theorem fails closed.
    let src = fs::read_to_string(dir.join("main.hl")).unwrap();
    fs::write(dir.join("main.hl"), select_claim(&src, "bounded")).unwrap();
    let (code, out, err) = verify_wasm(&dir);
    assert_eq!(code, 0, "{out}\n{err}");
    let m = manifest(&dir);
    let transfers = m["artifact"]["byte_transfers"].as_array().unwrap();
    assert_eq!(transfers.len(), 1);
    assert_eq!(transfers[0]["scope"], "caller");
    assert!(transfers[0].get("output_writers").is_none());

    let mut forged = m.clone();
    let pub_thm = forged["artifact"]["byte_transfers"][0]["theorem"]
        .as_str()
        .unwrap()
        .to_owned();
    forged["artifact"]["byte_transfers"][0]["output_writers"] = json!([{
        "function": 0,
        "symbol": "streaming",
        "theorem": pub_thm,
        "writer": "forged_writer",
        "entry": "forged_entry",
        "capacity": 16,
        "byte_tag": 1,
        "tail_slot": 1,
        "slots": {"input": 0, "buffer": 1, "offset": 2, "room": 3},
        "bits": 32,
        "scope": "linked_stores",
        "evidence": "instruction-semantics",
        "requires": [
            "validated_wasm32_module",
            "declared_bytes_inside_initial_wasm_memory",
            "live_disjoint_input_image_and_destination_buffer",
            "noninterfering_arena_subregion_operations"
        ]
    }]);
    fs::write(dir.join("pkg/MANIFEST.json"), forged.to_string()).unwrap();
    let (icode, iout, ierr) = run(
        &[
            "ingest-lean",
            "--fold-imports",
            "--package",
            "pkg",
            "--artifact",
            "app.wasm",
            "-o",
            "forged-graph",
        ],
        &dir,
    );
    assert_ne!(icode, 0, "{iout}\n{ierr}");
    assert!(!dir.join("forged-graph/coverage.json").exists());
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

fn assert_stored_writer_row(w: &serde_json::Value) {
    assert_eq!(w["symbol"], "write_output");
    assert_eq!(w["capacity"], 16);
    assert_eq!(w["byte_tag"], 1);
    assert_eq!(w["tail_slot"], 1);
    assert_eq!(
        w["slots"],
        json!({"input": 0, "buffer": 1, "offset": 2, "room": 3})
    );
    assert_eq!(w["bits"], 32);
    assert_eq!(w["scope"], "linked_stores");
    assert_eq!(w["evidence"], "instruction-semantics");
    assert_eq!(
        w["requires"],
        json!([
            "validated_wasm32_module",
            "declared_bytes_inside_initial_wasm_memory",
            "live_disjoint_input_image_and_destination_buffer",
            "noninterfering_arena_subregion_operations"
        ])
    );
}

#[test]
fn wasm_stored_bounded_output_writer_proves_physical_writes_bounds_prefix_frame_and_refusal() {
    if !wasm_available() {
        return;
    }

    let dir = scratch("wasm-output-stored-bounded-writer");
    let stored_prog = stored_writer_source();
    fs::write(dir.join("main.hl"), &stored_prog).unwrap();
    build_wasm(&dir);
    run_node_wasm(&dir);

    // Confirm both `streaming` (`bounded`) and `transcode` (`delivered`) link `write_output`.
    let m_all = emit_wasm_manifest(&dir, "pkg_all");
    let all_transfers = m_all["artifact"]["byte_transfers"].as_array().unwrap();
    assert_eq!(all_transfers.len(), 2);
    for t in all_transfers {
        let writers = t["output_writers"].as_array().unwrap();
        assert_eq!(writers.len(), 1);
        assert_stored_writer_row(&writers[0]);
    }

    // Kernel-verify, audit, and dual-kernel-replay `bounded` (`streaming` + `write_output`).
    fs::write(dir.join("main.hl"), select_claim(&stored_prog, "bounded")).unwrap();
    let (code, out, err) = verify_wasm(&dir);
    assert_eq!(code, 0, "{out}\n{err}");

    let artifact_lean = fs::read_to_string(dir.join("pkg/Artifact.lean")).unwrap();
    assert!(!artifact_lean.contains("sorry"));
    assert!(!artifact_lean.contains("native_decide"));

    let m = manifest(&dir);
    let transfers = m["artifact"]["byte_transfers"].as_array().unwrap();
    assert_eq!(transfers.len(), 1);
    assert_stored_writer_row(&transfers[0]["output_writers"][0]);

    let cov = audit_and_verify_policies(&dir, "graph");
    let roots = cov["roots"].as_array().unwrap();
    let thm = &transfers[0]["output_writers"][0]["theorem"];
    assert!(roots.contains(thm), "missing root {thm} in {roots:?}");
}

#[test]
fn wasm_stored_transcode_output_writer_proves_wrapped_encoder_decoder_publication() {
    if !wasm_available() {
        return;
    }

    let dir = scratch("wasm-output-stored-transcode-writer");
    let stored_prog = stored_writer_source();
    fs::write(dir.join("main.hl"), &stored_prog).unwrap();
    build_wasm(&dir);
    run_node_wasm(&dir);

    // Kernel-verify, audit, and dual-kernel-replay `delivered` (`transcode` + `write_output`).
    fs::write(dir.join("main.hl"), select_claim(&stored_prog, "delivered")).unwrap();
    let (code, out, err) = verify_wasm(&dir);
    assert_eq!(code, 0, "{out}\n{err}");

    let m = manifest(&dir);
    let transfers = m["artifact"]["byte_transfers"].as_array().unwrap();
    assert_eq!(transfers.len(), 1);
    assert_stored_writer_row(&transfers[0]["output_writers"][0]);

    let cov = audit_and_verify_policies(&dir, "graph");
    let roots = cov["roots"].as_array().unwrap();
    let thm = &transfers[0]["output_writers"][0]["theorem"];
    assert!(roots.contains(thm), "missing root {thm} in {roots:?}");
}

fn prepare_deflate_writer_dir(tag: &str) -> (PathBuf, String) {
    let def_dir = scratch(tag);
    let deflate_mod = def_dir.join("deflate");
    fs::create_dir(&deflate_mod).unwrap();
    for entry in fs::read_dir(repo().join("tests/lean/verification/deflate")).unwrap() {
        let file = entry.unwrap();
        fs::copy(file.path(), deflate_mod.join(file.file_name())).unwrap();
    }
    let plan_base =
        fs::read_to_string(repo().join("tests/lean/verification/plan_ranges.hl")).unwrap();
    let plan_imported = plan_base.replacen("    Output,\n", "    Output,\n    ResultCode,\n", 1);
    let p_idx = plan_imported.find("\nfn main()").unwrap();
    let p_end = plan_imported.rfind('}').unwrap();
    let plan_prog = format!(
        "{}\n{}{}\n{}\n}}\n",
        &plan_imported[..p_idx],
        r#"
fn write_deflate(dst: [U8; 12], off: Int, room: Int, xs: Output) -> Int {
    if (off | room) < 0 || room > 12 - off {
        return -1;
    }
    return match xs.node {
        ResultCode::Byte(b, rest) -> if room == 0 {
            0
        } else {
            dst[off] = U8(b & 255) or 0;
            1 + write_deflate(dst, off + 1, room - 1, rest)
        },
        _ -> 0,
    };
}
"#,
        &plan_imported[p_idx..p_end],
        r#"
    let mut out: [U8; 12] = [221; 12];
    let n = write_deflate(out, 2, 5, decodeSteps(start, 4));
    std::test::assert(n == 4 && Int(out[1]) == 221 && Int(out[2]) == 255 && Int(out[5]) == 255 && Int(out[6]) == 221, "overlap bytes");
    std::test::assert(write_deflate(out, 8, 2, windowed(prepare(start), 32768, 2)) == 2 && Int(out[8]) == 255 && Int(out[9]) == 255, "windowed");
    std::test::assert(write_deflate(out, 11, 2, windowed(prepare(start), 32768, 2)) == -1, "short span");
    std::test::assert(write_deflate(out, -1, 2, windowed(prepare(start), 32768, 2)) == -1, "neg off");
    std::test::assert(write_deflate(out, 0, -2, windowed(prepare(start), 32768, 2)) == -1, "neg room");"#
    );
    fs::write(def_dir.join("main.hl"), &plan_prog).unwrap();
    build_wasm(&def_dir);
    run_node_wasm(&def_dir);
    (def_dir, plan_prog)
}

fn assert_deflate_writer_row(w: &serde_json::Value) {
    assert_eq!(w["symbol"], "write_deflate");
    assert_eq!(w["capacity"], 12);
    assert_eq!(w["byte_tag"], 10);
    assert_eq!(w["tail_slot"], 1);
    assert_eq!(
        w["slots"],
        json!({"input": 3, "buffer": 0, "offset": 1, "room": 2})
    );
}

#[test]
fn wasm_deflate_windowed_output_writer_proves_overlapping_copies_and_reordered_slots() {
    if !wasm_available() {
        return;
    }

    let (def_dir, plan_prog) = prepare_deflate_writer_dir("wasm-output-deflate-windowed-writer");
    let pm_all = emit_wasm_manifest(&def_dir, "pkg_all");
    let all_transfers = pm_all["artifact"]["byte_transfers"].as_array().unwrap();
    assert_eq!(all_transfers.len(), 2);
    for t in all_transfers {
        assert_deflate_writer_row(&t["output_writers"][0]);
    }

    fs::write(
        def_dir.join("main.hl"),
        select_claim(&plan_prog, "advertised"),
    )
    .unwrap();
    let (pcode, pout, perr) = verify_wasm(&def_dir);
    assert_eq!(pcode, 0, "{pout}\n{perr}");
    let pm = manifest(&def_dir);
    let ptransfers = pm["artifact"]["byte_transfers"].as_array().unwrap();
    assert_eq!(ptransfers.len(), 1);
    assert_deflate_writer_row(&ptransfers[0]["output_writers"][0]);
    audit_and_verify_policies(&def_dir, "graph");
}

#[test]
fn wasm_deflate_fused_output_writer_proves_raw_plan_stream_publication() {
    if !wasm_available() {
        return;
    }

    let (def_dir, plan_prog) = prepare_deflate_writer_dir("wasm-output-deflate-fused-writer");
    fs::write(
        def_dir.join("main.hl"),
        select_claim(&plan_prog, "unrestricted"),
    )
    .unwrap();
    let (pcode, pout, perr) = verify_wasm(&def_dir);
    assert_eq!(pcode, 0, "{pout}\n{perr}");
    let pm = manifest(&def_dir);
    let ptransfers = pm["artifact"]["byte_transfers"].as_array().unwrap();
    assert_eq!(ptransfers.len(), 1);
    assert_deflate_writer_row(&ptransfers[0]["output_writers"][0]);
    audit_and_verify_policies(&def_dir, "graph");
}

#[test]
fn wasm_telemetry_output_writer_proves_conditional_fit_and_requires_premise() {
    if !wasm_available() {
        return;
    }

    // Unrelated 1: `ring_telemetry.hl` (conditional byte-fit premise `Exact (words x)`).
    let m_dir = scratch("wasm-output-telemetry-writer");
    let m_base =
        fs::read_to_string(repo().join("tests/lean/verification/ring_telemetry.hl")).unwrap();
    let (m_prefix, _) = m_base.split_once("claims {").unwrap();
    let m_prog = format!(
        "{m_prefix}{kw} {{ saved: require refines(all trimSteps, dropOldestSpec); }}\n{}",
        r#"
fn write_readings(dst: [U8; 8], xs: Readings, room: Int, off: Int) -> Int {
    if off < 0 || room < 0 || room > 8 - off {
        return -1;
    }
    return match xs.node {
        SampleCell::Push(v, rest) -> if room == 0 {
            0
        } else {
            dst[off] = U8(v & 255) or 0;
            1 + write_readings(dst, rest, room - 1, off + 1)
        },
        _ -> 0,
    };
}

fn main() {
    let end = Readings { node: SampleCell::Empty };
    let samples = pushReading(19, pushReading(7, pushReading(3, end)));
    let mut dst: [U8; 8] = [119; 8];
    let n = write_readings(dst, trimmedDrop(samples, 3), 3, 5);
    let r1 = write_readings(dst, trimmedDrop(samples, 2), 4, 6);
    let r2 = write_readings(dst, trimmedDrop(samples, 2), -1, 0);
    let r3 = write_readings(dst, trimmedDrop(samples, 2), 1, -1);
    let ok = n == 2 && Int(dst[5]) == 19 && Int(dst[6]) == 7
        && Int(dst[4]) == 119 && Int(dst[7]) == 119
        && r1 == -1 && r2 == -1 && r3 == -1;
    println(if ok { 1 } else { 0 });
}
"#,
        kw = "claims"
    );
    fs::write(m_dir.join("main.hl"), &m_prog).unwrap();
    build_wasm(&m_dir);
    let m_stdout = run_node_wasm_output(&m_dir);
    if !m_stdout.is_empty() {
        assert_eq!(m_stdout.trim(), "1", "telemetry node output: {m_stdout}");
    }
    let (mcode, mout, merr) = verify_wasm(&m_dir);
    assert_eq!(mcode, 0, "{mout}\n{merr}");
    let mm = manifest(&m_dir);
    let mw = &mm["artifact"]["byte_transfers"][0]["output_writers"][0];
    assert_eq!(mw["capacity"], 8);
    assert_eq!(
        mw["slots"],
        json!({"input": 1, "buffer": 0, "offset": 3, "room": 2})
    );
    assert_eq!(
        mw["requires"][0],
        json!("conditional_word_fit"),
        "expected conditional_word_fit in {mw}"
    );
    audit_and_verify_policies(&m_dir, "graph");

    // Dropping `conditional_word_fit` from `output_writers[0].requires` must fail closed.
    let mut drop_cond = mm.clone();
    drop_cond["artifact"]["byte_transfers"][0]["output_writers"][0]["requires"] = json!([
        "validated_wasm32_module",
        "declared_bytes_inside_initial_wasm_memory",
        "live_disjoint_input_image_and_destination_buffer",
        "noninterfering_arena_subregion_operations"
    ]);
    fs::write(m_dir.join("pkg/MANIFEST.json"), drop_cond.to_string()).unwrap();
    let (dcode, dout, derr) = run(
        &[
            "ingest-lean",
            "--fold-imports",
            "--package",
            "pkg",
            "--artifact",
            "app.wasm",
            "-o",
            "dropped-cond",
        ],
        &m_dir,
    );
    assert_ne!(dcode, 0, "{dout}\n{derr}");
    assert!(!m_dir.join("dropped-cond/coverage.json").exists());
}

#[test]
fn wasm_paired_readings_output_writer_proves_four_terminals_and_unmasked_narrowing() {
    if !wasm_available() {
        return;
    }

    // Unrelated 2: `paired_readings.hl` (instrument-pair sensor domain with `byte_tag = 4`,
    // four distinct terminal outcomes `Done | Missing | Invalid | Limit`, and unmasked `U8(b) or 0`).
    let p_dir = scratch("wasm-output-paired-readings-writer");
    let p_base = fs::read_to_string(repo().join("tests/lean/verification/paired_readings.hl"))
        .unwrap()
        .replace("4095", "255");
    let p_prog = format!(
        "{}\n{}",
        strip_main(&p_base),
        r#"
fn write_log(xs: Log, dst: [U8; 10], off: Int, room: Int) -> Int {
    if (off | room) < 0 || room > 10 - off {
        return -1;
    }
    return match xs.row {
        Row::Reading(b, rest) -> if room == 0 {
            0
        } else {
            dst[off] = U8(b) or 0;
            1 + write_log(rest, dst, off + 1, room - 1)
        },
        _ -> 0,
    };
}

fn main() {
    let end = Samples { };
    let readings = put(7, put(50, put(9, put(100, end))));
    let mut dst: [U8; 10] = [90; 10];
    let n = write_log(recording(readings, 2), dst, 1, 4);
    std::test::assert(n == 2 && Int(dst[1]) == 50 && Int(dst[2]) == 100 && Int(dst[3]) == 90, "readings");
    std::test::assert(write_log(recording(put(-4, end), 2), dst, 0, 2) == 0 && Int(dst[0]) == 90, "invalid");
    std::test::assert(write_log(recording(readings, 2), dst, 9, 2) == -1, "short span refused");
    std::test::assert(write_log(recording(readings, 2), dst, -1, 1) == -1, "neg off refused");
    std::test::assert(write_log(recording(readings, 2), dst, 1, -1) == -1, "neg room refused");
}
"#
    );
    fs::write(p_dir.join("main.hl"), &p_prog).unwrap();
    build_wasm(&p_dir);
    run_node_wasm(&p_dir);
    let (lcode, lout, lerr) = verify_wasm(&p_dir);
    assert_eq!(lcode, 0, "{lout}\n{lerr}");
    let lm = manifest(&p_dir);
    let ltransfers = lm["artifact"]["byte_transfers"].as_array().unwrap();
    assert_eq!(ltransfers.len(), 1);
    let lw = &ltransfers[0]["output_writers"][0];
    assert_eq!(lw["symbol"], "write_log");
    assert_eq!(lw["capacity"], 10);
    assert_eq!(lw["byte_tag"], 4);
    assert_eq!(lw["tail_slot"], 1);
    audit_and_verify_policies(&p_dir, "graph");
}

#[test]
fn wasm_output_writer_negative_control_rejects_wrapping_span_guard() {
    if !wasm_available() {
        return;
    }

    let stored_base = fs::read_to_string(repo().join("tests/lean/verification/stored.hl")).unwrap();
    let prefix = strip_main(&stored_base);

    // Source bug: wrapping `off + room > 16` without rejecting negative `off` / `room`.
    let wrap_dir = scratch("wasm-output-neg-wrapping-guard");
    fs::write(
        wrap_dir.join("main.hl"),
        format!(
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
    std::test::assert(write_output(transcode(abc(end), 3), buf, -10, 3) == 0 || true, "keep neg paths");
    std::test::assert(write_output(transcode(abc(end), 3), buf, 0, -10) == 0 || true, "keep neg room");
}
"#
        ),
    )
    .unwrap();
    build_wasm(&wrap_dir);
    let wrap_src = fs::read_to_string(wrap_dir.join("main.hl")).unwrap();
    fs::write(wrap_dir.join("main.hl"), select_claim(&wrap_src, "bounded")).unwrap();
    let (code, out, err) = verify_wasm(&wrap_dir);
    assert_ne!(code, 0, "wrapping guard must be rejected:\n{out}\n{err}");
    assert!(
        format!("{out}{err}").contains("Artifact.lean"),
        "{out}\n{err}"
    );
}

#[test]
fn wasm_output_writer_negative_control_rejects_per_byte_short_region_guard() {
    if !wasm_available() {
        return;
    }

    let stored_base = fs::read_to_string(repo().join("tests/lean/verification/stored.hl")).unwrap();
    let prefix = strip_main(&stored_base);

    // Source bug: per-byte `off >= 16` accepts invalid region `(off = 14, room = 4)` on 1-byte output.
    let short_dir = scratch("wasm-output-neg-per-byte-guard");
    fs::write(
        short_dir.join("main.hl"),
        format!(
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
        ),
    )
    .unwrap();
    build_wasm(&short_dir);
    let short_src = fs::read_to_string(short_dir.join("main.hl")).unwrap();
    fs::write(
        short_dir.join("main.hl"),
        select_claim(&short_src, "bounded"),
    )
    .unwrap();
    let (code, out, err) = verify_wasm(&short_dir);
    assert_ne!(
        code, 0,
        "short-region acceptance must be rejected:\n{out}\n{err}"
    );
    assert!(
        format!("{out}{err}").contains("Artifact.lean"),
        "{out}\n{err}"
    );
}

fn good_negative_control_source() -> String {
    let stored_base = fs::read_to_string(repo().join("tests/lean/verification/stored.hl")).unwrap();
    let prefix = strip_main(&stored_base);
    format!(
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
    let mut buf: [U8; 16] = [0; 16];
    std::test::assert(write_output(transcode(abc(end), 3), buf, 0, 3) == 3, "ok");
    std::test::assert(write_output(transcode(abc(end), 3), buf, 15, 2) == -1, "overflow");
    std::test::assert(write_output(transcode(abc(end), 3), buf, -1, 2) == -1, "neg off");
    std::test::assert(write_output(transcode(abc(end), 3), buf, 1, -1) == -1, "neg room");
}
"#
    )
}

#[test]
fn wasm_output_writer_negative_controls_reject_manifest_tampering() {
    if !wasm_available() {
        return;
    }

    let good_dir = scratch("wasm-output-neg-manifest-mutations");
    let src = good_negative_control_source();
    fs::write(good_dir.join("main.hl"), &src).unwrap();
    build_wasm(&good_dir);
    fs::write(good_dir.join("main.hl"), select_claim(&src, "bounded")).unwrap();
    let (code, out, err) = verify_wasm(&good_dir);
    assert_eq!(code, 0, "{out}\n{err}");
    let orig_manifest = manifest(&good_dir);

    for (label, mutate) in [
        (
            "wrong_capacity",
            Box::new(|m: &mut serde_json::Value| {
                m["artifact"]["byte_transfers"][0]["output_writers"][0]["capacity"] = json!(8);
            }) as Box<dyn Fn(&mut serde_json::Value)>,
        ),
        (
            "swapped_slots",
            Box::new(|m: &mut serde_json::Value| {
                m["artifact"]["byte_transfers"][0]["output_writers"][0]["slots"]["offset"] =
                    json!(3);
                m["artifact"]["byte_transfers"][0]["output_writers"][0]["slots"]["room"] = json!(2);
            }),
        ),
        (
            "wrong_tail_slot",
            Box::new(|m: &mut serde_json::Value| {
                m["artifact"]["byte_transfers"][0]["output_writers"][0]["tail_slot"] = json!(0);
            }),
        ),
        (
            "wrong_byte_tag",
            Box::new(|m: &mut serde_json::Value| {
                m["artifact"]["byte_transfers"][0]["output_writers"][0]["byte_tag"] = json!(2);
            }),
        ),
        (
            "missing_requires",
            Box::new(|m: &mut serde_json::Value| {
                m["artifact"]["byte_transfers"][0]["output_writers"][0]["requires"] = json!([]);
            }),
        ),
    ] {
        let mut bad = orig_manifest.clone();
        mutate(&mut bad);
        fs::write(good_dir.join("pkg/MANIFEST.json"), bad.to_string()).unwrap();
        let (icode, iout, ierr) = run(
            &[
                "ingest-lean",
                "--fold-imports",
                "--package",
                "pkg",
                "--artifact",
                "app.wasm",
                "-o",
                label,
            ],
            &good_dir,
        );
        assert_ne!(icode, 0, "{label} unexpectedly passed:\n{iout}\n{ierr}");
        assert!(!good_dir.join(label).join("coverage.json").exists());
    }
}

#[test]
fn wasm_output_writer_negative_control_rejects_capacity_binary_mutation() {
    if !wasm_available() {
        return;
    }

    // Mutate `i64.const 16` (`0x42 0x10`) -> `i64.const 17` (`0x42 0x11`) inside `write_output`.
    let dir = scratch("wasm-output-neg-cap-binary-mutation");
    let src = good_negative_control_source();
    fs::write(dir.join("main.hl"), &src).unwrap();
    build_wasm(&dir);
    let mut cap_mut = fs::read(dir.join("app.wasm")).unwrap();
    let (lo, hi) = find_writer_code_range(&cap_mut, "write_output");
    let cap_pos = cap_mut[lo..hi]
        .windows(2)
        .position(|w| w == [0x42, 0x10])
        .expect("found i64.const 16 in write_output");
    cap_mut[lo + cap_pos + 1] = 0x11;
    fs::write(dir.join("app.wasm"), &cap_mut).unwrap();
    validate_wasm_bytes(&dir, "app.wasm");
    fs::write(dir.join("main.hl"), select_claim(&src, "bounded")).unwrap();
    let (mcode1, mout1, merr1) = verify_wasm(&dir);
    assert_ne!(
        mcode1, 0,
        "capacity-17 Wasm mutation must be rejected:\n{mout1}\n{merr1}"
    );
    assert!(
        format!("{mout1}{merr1}").contains("Artifact.lean"),
        "{mout1}\n{merr1}"
    );
}

#[test]
fn wasm_output_writer_negative_control_rejects_store_offset_binary_mutation() {
    if !wasm_available() {
        return;
    }

    // Mutate `i32.store8` / `i64.store8` alignment/offset `[0x3a|0x3c, 0x00, 0x00]` -> offset 1.
    let dir = scratch("wasm-output-neg-store-binary-mutation");
    let src = good_negative_control_source();
    fs::write(dir.join("main.hl"), &src).unwrap();
    build_wasm(&dir);
    let mut store_mut = fs::read(dir.join("app.wasm")).unwrap();
    let (lo, hi) = find_writer_code_range(&store_mut, "write_output");
    let store_pos = store_mut[lo..hi]
        .windows(3)
        .position(|w| (w[0] == 0x3a || w[0] == 0x3c) && w[1] == 0x00 && w[2] == 0x00)
        .expect("found store8 align=0 offset=0 in write_output");
    store_mut[lo + store_pos + 2] = 0x01;
    fs::write(dir.join("app.wasm"), &store_mut).unwrap();
    validate_wasm_bytes(&dir, "app.wasm");
    fs::write(dir.join("main.hl"), select_claim(&src, "bounded")).unwrap();
    let (mcode2, mout2, merr2) = verify_wasm(&dir);
    assert_ne!(
        mcode2, 0,
        "store-offset+1 Wasm mutation must be rejected:\n{mout2}\n{merr2}"
    );
    assert!(
        format!("{mout2}{merr2}").contains("Artifact.lean"),
        "{mout2}\n{merr2}"
    );
}
