//! End-to-end preservation of quantized inference guarantees across Python
//! `ctypes` bindings, OS `PROT_READ` (`mmap.ACCESS_READ`) memory-mapped weight
//! pages, and dynamically loaded external C accelerators (`@ffi("c")`).
#![cfg(any(
    all(target_os = "linux", target_arch = "x86_64"),
    all(target_os = "macos", target_arch = "aarch64")
))]
use super::*;
use object::{Object, ObjectSymbol};
use serde_json::Value;

fn find_python3() -> Option<String> {
    for cand in ["python3", "/usr/bin/python3"] {
        let ok = std::process::Command::new(cand)
            .args(["-c", "import ctypes, mmap, struct"])
            .output()
            .map(|o| o.status.success())
            .unwrap_or(false);
        if ok {
            return Some(cand.to_string());
        }
    }
    None
}

fn find_cc() -> String {
    if let Ok(cc) = std::env::var("CC") {
        if !cc.trim().is_empty() {
            return cc;
        }
    }
    for cand in ["clang", "clang-18", "cc", "gcc"] {
        if std::process::Command::new(cand)
            .arg("--version")
            .output()
            .map(|o| o.status.success())
            .unwrap_or(false)
        {
            return cand.to_string();
        }
    }
    "cc".to_string()
}

fn export_symbol_address(bytes: &[u8], base_name: &str) -> u64 {
    let file = object::File::parse(bytes).expect("parse linked native binary");
    let prefixed = format!("_{base_name}");
    file.symbols()
        .find(|s| {
            s.is_definition()
                && matches!(s.name(), Ok(n) if n == base_name || n == prefixed)
        })
        .map(|s| s.address())
        .unwrap_or_else(|| panic!("missing exported symbol `{base_name}`"))
}

fn host_linked_source(base_src: &str) -> String {
    let (body, _) = base_src
        .split_once("fn main()")
        .expect("mapped_acoustic_beamformer.hl has fn main()");
    let header = concat!(
        "type MappedWeightPage {\n",
        "    sw0: Int = 0;\n",
        "    sw1: Int = 0;\n",
        "    bg0: Int = 0;\n",
        "    bg1: Int = 0;\n",
        "    bg2: Int = 0;\n",
        "    bg3: Int = 0;\n",
        "}\n\n",
        "@ffi(\"c\") fn sonar_host_drive() -> Int;\n",
        "@ffi(\"c\") fn sonar_fetch_beam(handle: Int, lane: Int) -> Int;\n\n",
    );
    let tail = concat!(
        "@export fn eval_hale_dispatch(\n",
        "    weights: MappedWeightPage,\n",
        "    s0: Int,\n",
        "    s1: Int,\n",
        "    handle: Int\n",
        ") -> Int {\n",
        "    let hydro = [s0, s1];\n",
        "    let steer = [weights.sw0, weights.sw1];\n",
        "    let gains = [weights.bg0, weights.bg1, weights.bg2, weights.bg3];\n",
        "    let mut beams = [-1, -1];\n",
        "    let mut alerts = [999, 999, 999, 999];\n",
        "    let status = stage1_beam_dispatch(hydro, steer, beams, handle);\n",
        "    if status == 0 {\n",
        "        beams[0] = sonar_fetch_beam(handle, 0);\n",
        "        beams[1] = sonar_fetch_beam(handle, 1);\n",
        "    }\n",
        "    stage2_band_alerts(beams, gains, alerts);\n",
        "    for i in 0..4 {\n",
        "        if alerts[i] < 0 || alerts[i] > 127 {\n",
        "            return -9999;\n",
        "        }\n",
        "    }\n",
        "    return alerts[0] + (alerts[1] << 8) + (alerts[2] << 16) + (alerts[3] << 24);\n",
        "}\n\n",
        "fn main() {\n",
        "    let rc = sonar_host_drive();\n",
        "    if rc != 0 {\n",
        "        std::process::exit(rc);\n",
        "    }\n",
        "}\n",
    );
    format!("{header}{body}{tail}")
}

/// Live Python `ctypes` + `PROT_READ` (`mmap.ACCESS_READ`) + dynamically loaded
/// C accelerator shared library execution over the exact Lean-verified and
/// `leanchecker`-replayed native binary (`mapped_acoustic_beamformer.hl`).
#[test]
fn python_mmap_and_c_accelerator_preserve_linked_quantized_contracts() {
    let Some(lake_bin) = lake() else {
        return;
    };
    let Some(py) = find_python3() else {
        panic!("python3 with ctypes and mmap is required");
    };
    let dir = scratch("python-mapped-accel");
    let support = repo().join("tests/lean/verification/python_mapped_accel");
    for name in ["sonar_accel.c", "host_bridge.c", "verify_python_mapped_accel.py"] {
        fs::copy(support.join(name), dir.join(name)).unwrap();
    }
    let base_src =
        fs::read_to_string(repo().join("tests/lean/verification/mapped_acoustic_beamformer.hl"))
            .unwrap();
    fs::write(dir.join("main.hl"), host_linked_source(&base_src)).unwrap();

    // 1. Compile external C accelerator shared library (`libsonar_accel.{dylib,so}`).
    let dylib_name = if cfg!(target_os = "macos") {
        "libsonar_accel.dylib"
    } else {
        "libsonar_accel.so"
    };
    let cc = find_cc();
    let cc_out = std::process::Command::new(&cc)
        .current_dir(&dir)
        .args(["-shared", "-fPIC", "-O2", "sonar_accel.c", "-o", dylib_name])
        .output()
        .unwrap();
    assert!(
        cc_out.status.success(),
        "failed to compile {dylib_name} with {cc}: {}{}",
        String::from_utf8_lossy(&cc_out.stdout),
        String::from_utf8_lossy(&cc_out.stderr)
    );

    // 2. Build the host-bridged Hale binary and check its linked Lean proofs.
    let mut build_args = vec![
        "build",
        "--lean-derive",
        "--csrc",
        "host_bridge.c",
        "main.hl",
        "-o",
        "host_app",
    ];
    build_args.extend(tuning(true));
    let (code, out, err) = run(&build_args, &dir);
    assert_eq!(code, 0, "{out} {err}");

    let (code, out, err) = run(
        &[
            "verify",
            "main.hl",
            "--lean",
            "host_pkg",
            "--lean-derive",
            "--lean-artifact",
            "host_app",
            "--check-lean",
            "host_pkg",
        ],
        &dir,
    );
    assert_eq!(code, 0, "{out} {err}");

    let m: Value =
        serde_json::from_str(&fs::read_to_string(dir.join("host_pkg/MANIFEST.json")).unwrap())
            .unwrap();
    assert_eq!(
        m["artifact"]["quantized_transfers"].as_array().unwrap().len(),
        2
    );
    assert_eq!(m["artifact"]["mapped_weights"].as_array().unwrap().len(), 2);
    assert!(
        m["artifact"]["mapped_weights"][0]["dispatches"]
            .as_array()
            .is_some_and(|d| d.len() == 1),
        "{m}"
    );
    assert!(
        m["artifact"]["buffer_pipelines"]
            .as_array()
            .unwrap()
            .iter()
            .any(|p| p.get("accelerated_stage1").is_some()),
        "{m}"
    );

    // 3. Audit theorem dependencies and byte inputs via `ingest-lean --artifact`
    //    and replay from scratch with `leanchecker --fresh Main`.
    let (code, out, err) = run(
        &[
            "ingest-lean",
            "--fold-imports",
            "--package",
            "host_pkg",
            "--artifact",
            "host_app",
            "-o",
            "host_graph",
        ],
        &dir,
    );
    let ingest_text = format!("{out} {err}");
    assert_eq!(code, 0, "{ingest_text}");
    assert!(ingest_text.contains(" 0 flagged"), "{ingest_text}");
    let (code, out, err) = run(&["verify", "host_graph/main.hl"], &dir);
    assert_eq!(code, 0, "{out} {err}");

    let has_checker = std::process::Command::new(&lake_bin)
        .current_dir(dir.join("host_pkg"))
        .args(["env", "which", "leanchecker"])
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false);
    if has_checker {
        let checked = std::process::Command::new(&lake_bin)
            .current_dir(dir.join("host_pkg"))
            .args(["env", "leanchecker", "--fresh", "Main"])
            .output()
            .unwrap();
        assert!(
            checked.status.success(),
            "leanchecker rejected Main: {}{}",
            String::from_utf8_lossy(&checked.stdout),
            String::from_utf8_lossy(&checked.stderr)
        );
    }

    // 4. Execute Python `ctypes` + `PROT_READ` `mmap` + C accelerator across
    //    healthy, adversarial intermediate-corruption, failing fallback,
    //    repeated multi-call trajectories, and hardware `PROT_READ` fault probe.
    let app_bytes = fs::read(dir.join("host_app")).unwrap();
    let export_addr = export_symbol_address(&app_bytes, "eval_hale_dispatch");
    let py_out = std::process::Command::new(&py)
        .current_dir(&dir)
        .env("SONAR_EXPORT_ADDR", format!("0x{export_addr:x}"))
        .args(["verify_python_mapped_accel.py", ".", dylib_name])
        .output()
        .unwrap();
    assert!(
        py_out.status.success(),
        "python verifier failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&py_out.stdout),
        String::from_utf8_lossy(&py_out.stderr)
    );
    assert!(
        String::from_utf8_lossy(&py_out.stdout).contains("45 Python+mmap+accelerator calls"),
        "{py_out:?}"
    );
    fs::remove_dir_all(dir).unwrap();
}

/// Negative mutations on external accelerator dispatch contracts, mapped-weight
/// write confinement, and linked Stage-2 SIMD binary bytes are refused.
#[test]
fn broken_accelerator_dispatch_and_mapped_port_contracts_are_refused() {
    if lake().is_none() {
        return;
    }
    let dir = scratch("python-mapped-accel-neg");
    let base_src =
        fs::read_to_string(repo().join("tests/lean/verification/mapped_acoustic_beamformer.hl"))
            .unwrap();

    // 1. Breaking any external accelerator dispatch contract removes both
    //    `mapped_weights[0].dispatches` and `buffer_pipelines[0].accelerated_stage1`.
    for (label, bad_src) in [
        (
            "inverted-status",
            base_src.replace("if status != 0 {", "if status == 0 {"),
        ),
        (
            "swapped-accel-args",
            base_src.replace(
                "hydrophones[0],\n        hydrophones[1],",
                "hydrophones[1],\n        hydrophones[0],",
            ),
        ),
        (
            "double-fallback",
            base_src.replacen(
                "stage1_beam_fallback(hydrophones, steering_weights, beams);",
                "stage1_beam_fallback(hydrophones, steering_weights, beams); stage1_beam_fallback(hydrophones, steering_weights, beams);",
                1,
            ),
        ),
        (
            "non-ffi-callee",
            base_src.replace(
                "@ffi(\"c\") fn sonar_accel_beamform(handle: Int, s0: Int, s1: Int, w0: Int, w1: Int) -> Int;",
                "fn sonar_accel_beamform(handle: Int, s0: Int, s1: Int, w0: Int, w1: Int) -> Int { return handle + s0 + s1 + w0 + w1; }",
            ),
        ),
    ] {
        assert_ne!(base_src, bad_src, "{label}");
        let sub = dir.join(label);
        fs::create_dir_all(&sub).unwrap();
        fs::write(sub.join("main.hl"), &bad_src).unwrap();
        let (code, out, err) = run(
            &["verify", "main.hl", "--lean", "pkg", "--lean-derive"],
            &sub,
        );
        assert_eq!(code, 0, "{label}: {out} {err}");
        let m: Value =
            serde_json::from_str(&fs::read_to_string(sub.join("pkg/MANIFEST.json")).unwrap())
                .unwrap();
        assert_eq!(m["mapped_weights"].as_array().unwrap().len(), 2, "{label}: {m}");
        assert!(
            m["mapped_weights"][0].get("dispatches").is_none(),
            "{label}: unexpected mapped dispatch theorem: {m}"
        );
        assert!(
            m["buffer_pipelines"]
                .as_array()
                .into_iter()
                .flatten()
                .all(|p| p.get("accelerated_stage1").is_none()),
            "{label}: unexpected accelerated pipeline theorem: {m}"
        );
    }

    // 2. Writing to a read-only mapped gain port (`band_gains[0] = 0;`) prevents
    //    Stage 2 from certifying mapped-weight preservation on `band_gains`.
    let write_mapped = base_src.replace(
        "alerts[0] = quant_band_alert(b0, g0);",
        "band_gains[0] = 0;\n    alerts[0] = quant_band_alert(b0, g0);",
    );
    assert_ne!(base_src, write_mapped);
    let sub_write = dir.join("write-mapped");
    fs::create_dir_all(&sub_write).unwrap();
    fs::write(sub_write.join("main.hl"), &write_mapped).unwrap();
    let (code, out, err) = run(
        &["verify", "main.hl", "--lean", "pkg", "--lean-derive"],
        &sub_write,
    );
    assert_ne!(code, 0, "{out} {err}");
    let wm: Value =
        serde_json::from_str(&fs::read_to_string(sub_write.join("pkg/MANIFEST.json")).unwrap())
            .unwrap();
    assert_eq!(
        wm["mapped_weights"].as_array().unwrap().len(),
        1,
        "multi-port write must be excluded from mapped_weights: {wm}"
    );
    assert!(
        wm["buffer_pipelines"]
            .as_array()
            .is_none_or(|a| a.is_empty()),
        "corrupted Stage 2 must not emit buffer_pipelines: {wm}"
    );

    // 3. Binary byte tampering inside Stage 2's linked window is refused by
    //    `--check-lean` on the standalone beamformer executable.
    let bin_dir = dir.join("binary-tamper");
    fs::create_dir_all(&bin_dir).unwrap();
    fs::write(bin_dir.join("main.hl"), &base_src).unwrap();
    let mut build_args = vec!["build", "--lean-derive", "main.hl", "-o", "app"];
    build_args.extend(tuning(true));
    let (code, out, err) = run(&build_args, &bin_dir);
    assert_eq!(code, 0, "{out} {err}");
    let (code, out, err) = run(
        &[
            "verify",
            "main.hl",
            "--lean",
            "pkg",
            "--lean-derive",
            "--lean-artifact",
            "app",
        ],
        &bin_dir,
    );
    assert_eq!(code, 0, "{out} {err}");
    let clean_m: Value =
        serde_json::from_str(&fs::read_to_string(bin_dir.join("pkg/MANIFEST.json")).unwrap())
            .unwrap();
    let s2 = clean_m["artifact"]["buffers"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["symbol"] == "stage2_band_alerts")
        .unwrap()
        .clone();
    let mut app_bytes = fs::read(bin_dir.join("app")).unwrap();
    let at = s2["offset"].as_u64().unwrap() as usize;
    let win = s2["window"].as_u64().unwrap() as usize;
    let code_slice = &mut app_bytes[at..at + win];
    if cfg!(target_arch = "aarch64") {
        // Locate NEON `ushr/sshr vD.2d, vN.2d, #5` or scalar `lsr/asr xD/wD, xN/wN, #5` and change #5 -> #4.
        let mut mutated = false;
        for chunk in code_slice.chunks_exact_mut(4) {
            let w = u32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]);
            if (w & 0xffff_fc00) == 0x6f7b_0400 || (w & 0xffff_fc00) == 0x4f7b_0400 {
                let w4 = (w & !0x007f_0000) | 0x007c_0000;
                chunk.copy_from_slice(&w4.to_le_bytes());
                mutated = true;
                break;
            }
            if (w & 0xffff_fc00) == 0xd345_fc00
                || (w & 0xffff_fc00) == 0x9345_fc00
                || (w & 0xffff_fc00) == 0x5305_7c00
            {
                let w4 = (w & !0x003f_0000) | 0x0004_0000;
                chunk.copy_from_slice(&w4.to_le_bytes());
                mutated = true;
                break;
            }
        }
        assert!(mutated, "locate >> 5 shift in stage2_band_alerts on aarch64");
    } else {
        // Locate VEX `vpsrlq $5`, SSE2 `psrlq $5`, or 64/32-bit `shr/sar $5` and change $5 -> $4.
        let imm_idx = (0..code_slice.len())
            .find_map(|i| {
                let tail = &code_slice[i..];
                if tail.len() >= 5
                    && tail[0] == 0xc5
                    && tail[2] == 0x73
                    && (tail[3] & 0xf8) == 0xd0
                    && tail[4] == 0x05
                {
                    return Some(i + 4);
                }
                if tail.len() >= 5
                    && tail[0] == 0x66
                    && tail[1] == 0x0f
                    && tail[2] == 0x73
                    && (tail[3] & 0xf8) == 0xd0
                    && tail[4] == 0x05
                {
                    return Some(i + 4);
                }
                if tail.len() >= 6
                    && tail[0] == 0x66
                    && (tail[1] & 0xf0) == 0x40
                    && tail[2] == 0x0f
                    && tail[3] == 0x73
                    && (tail[4] & 0xf8) == 0xd0
                    && tail[5] == 0x05
                {
                    return Some(i + 5);
                }
                if tail.len() >= 4
                    && (tail[0] & 0xf0) == 0x40
                    && tail[1] == 0xc1
                    && ((tail[2] & 0xf8) == 0xf8 || (tail[2] & 0xf8) == 0xe8)
                    && tail[3] == 0x05
                {
                    return Some(i + 3);
                }
                if tail.len() >= 3
                    && tail[0] == 0xc1
                    && ((tail[1] & 0xf8) == 0xf8 || (tail[1] & 0xf8) == 0xe8)
                    && tail[2] == 0x05
                {
                    return Some(i + 2);
                }
                None
            })
            .expect("locate >> 5 shift in stage2_band_alerts on x86_64");
        code_slice[imm_idx] = 0x04;
    }
    fs::write(bin_dir.join("bad_app"), app_bytes).unwrap();

    let (code, out, err) = run(
        &[
            "verify",
            "main.hl",
            "--lean",
            "bad_pkg",
            "--lean-derive",
            "--lean-artifact",
            "bad_app",
            "--check-lean",
            "bad_pkg",
        ],
        &bin_dir,
    );
    let refused = format!("{out} {err}");
    assert_ne!(code, 0, "{refused}");
    assert!(refused.contains("artifact proof refused"), "{refused}");
    fs::remove_dir_all(dir).unwrap();
}
