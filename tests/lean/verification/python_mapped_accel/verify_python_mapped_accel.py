#!/usr/bin/env python3
"""End-to-end Python ctypes + PROT_READ mmap + external C accelerator verifier."""
import ctypes
import json
import mmap
import os
import random
import stat
import struct
import subprocess
import sys


def sat_u7(x):
    return 0 if x < 0 else (127 if x > 127 else x)


def full_hydro(v):
    return (v & 63) - 32


def quant_hydro(v):
    return (v & 62) - 32


def full_steer(w):
    return (w & 31) - 16


def round_steer(w):
    return (full_steer(w) + 1) & -2


def rescale_beam(acc):
    return (acc + 16 + 1024) >> 5


def ref_band_alert(beam, gain):
    return sat_u7(((beam & 127) * (gain & 31) + 16) >> 5)


def quant_band_alert(beam, gain):
    return sat_u7(((beam & 127) * (gain & 30) + 16) >> 5)


def full_reference(s0, s1, weights):
    sw0, sw1, bg0, bg1, bg2, bg3 = weights
    fb0 = rescale_beam(full_hydro(s0) * full_steer(sw0) + full_hydro(s1) * full_steer(sw1))
    fb1 = rescale_beam(full_hydro(s0) * full_steer(sw1) - full_hydro(s1) * full_steer(sw0))
    return [
        ref_band_alert(fb0, bg0),
        ref_band_alert(fb1, bg1),
        ref_band_alert(fb0, bg2),
        ref_band_alert(fb1, bg3),
    ]


def local_quantized(s0, s1, weights):
    sw0, sw1, bg0, bg1, bg2, bg3 = weights
    qb0 = sat_u7(rescale_beam(quant_hydro(s0) * round_steer(sw0) + quant_hydro(s1) * round_steer(sw1)))
    qb1 = sat_u7(rescale_beam(quant_hydro(s0) * round_steer(sw1) - quant_hydro(s1) * round_steer(sw0)))
    return [qb0, qb1], [
        quant_band_alert(qb0, bg0),
        quant_band_alert(qb1, bg1),
        quant_band_alert(qb0, bg2),
        quant_band_alert(qb1, bg3),
    ]


def find_export_symbol_addr(app_path, sym_base):
    env_addr = os.environ.get("SONAR_EXPORT_ADDR")
    if env_addr:
        return int(env_addr, 0)
    out = subprocess.check_output(["nm", app_path], universal_newlines=True)
    candidates = [sym_base, "_" + sym_base]
    for line in out.splitlines():
        parts = line.split()
        if len(parts) == 3 and parts[2] in candidates and parts[1] in ("T", "t"):
            return int(parts[0], 16)
    raise RuntimeError("missing export symbol in nm output: " + sym_base)


def main():
    work = sys.argv[1]
    app_path = os.path.join(work, "host_app")
    accel_lib_path = os.path.join(work, sys.argv[2])
    manifest_path = os.path.join(work, "host_pkg", "MANIFEST.json")

    with open(manifest_path, "r") as f:
        manifest = json.load(f)

    buffers = {b["symbol"]: b for b in manifest["artifact"]["buffers"]}
    s1_row = buffers["stage1_beam_fallback"]
    s2_row = buffers["stage2_band_alerts"]
    assert s1_row["status"] == "linked" and s2_row["status"] == "linked"

    pipe_rows = [
        p for p in manifest["buffer_pipelines"] if "accelerated_stage1" in p
    ]
    assert len(pipe_rows) == 1
    e2e_bounds = [row["error"] for row in pipe_rows[0]["end_to_end"]]
    out_ranges = [row["range"] for row in pipe_rows[0]["output_ranges"]]

    with open(app_path, "rb") as f:
        app_bytes = f.read()
    h1 = struct.unpack_from("<I", app_bytes, s1_row["offset"])[0]
    h2 = struct.unpack_from("<I", app_bytes, s2_row["offset"])[0]
    export_addr = find_export_symbol_addr(app_path, "eval_hale_dispatch")
    delta1 = int(s1_row["address"]) - int(export_addr)
    delta2 = int(s2_row["address"]) - int(export_addr)

    # 1. Create page-aligned read-only weight image and map with ACCESS_READ (PROT_READ).
    weights = (29, 7, 31, 19, 25, 11)
    weights_path = os.path.join(work, "weights.bin")
    page = bytearray(4096)
    struct.pack_into("<6q", page, 0, *weights)
    for off in range(48, 4096, 8):
        struct.pack_into("<Q", page, off, 0xA5A5F0F000000000 | off)
    expected_page_bytes = bytes(page)
    with open(weights_path, "wb") as f:
        f.write(expected_page_bytes)
        f.flush()
        os.fsync(f.fileno())
    os.chmod(weights_path, stat.S_IRUSR | stat.S_IRGRP | stat.S_IROTH)

    ro_fd = os.open(weights_path, os.O_RDONLY)
    mm = mmap.mmap(ro_fd, 4096, access=mmap.ACCESS_READ)
    os.close(ro_fd)

    # Python buffer-protocol contract check: writable ctypes view over ACCESS_READ must fail.
    writable_rejected = False
    try:
        (ctypes.c_int64 * 6).from_buffer(mm)
    except TypeError:
        writable_rejected = True
    assert writable_rejected, "ctypes.from_buffer must refuse ACCESS_READ mmap"

    ro_words = struct.unpack_from("<6q", mm, 0)
    assert ro_words == weights

    # 2. Direct Python ctypes binding test against external C accelerator shared library.
    accel = ctypes.CDLL(accel_lib_path)
    accel.sonar_accel_register.argtypes = [
        ctypes.c_int64,
        ctypes.POINTER(ctypes.c_int64),
        ctypes.c_int64,
        ctypes.c_int64,
    ]
    accel.sonar_accel_register.restype = None
    accel.sonar_accel_beamform.argtypes = [
        ctypes.c_int64,
        ctypes.c_int64,
        ctypes.c_int64,
        ctypes.c_int64,
        ctypes.c_int64,
    ]
    accel.sonar_accel_beamform.restype = ctypes.c_int64
    accel.sonar_accel_call_count.argtypes = []
    accel.sonar_accel_call_count.restype = ctypes.c_int64

    py_mid_framed = (ctypes.c_int64 * 4)(0x1111, -1, -1, 0x2222)
    mid_ptr = ctypes.cast(
        ctypes.addressof(py_mid_framed) + ctypes.sizeof(ctypes.c_int64),
        ctypes.POINTER(ctypes.c_int64),
    )
    accel.sonar_accel_register(7, mid_ptr, 0, 1)
    rc_ok = accel.sonar_accel_beamform(7, 57, 14, ro_words[0], ro_words[1])
    assert rc_ok == 0
    assert py_mid_framed[0] == 0x1111 and py_mid_framed[3] == 0x2222
    assert 0 <= py_mid_framed[1] <= 127 and 0 <= py_mid_framed[2] <= 127

    accel.sonar_accel_register(8, mid_ptr, 2, 0)
    rc_fail = accel.sonar_accel_beamform(8, 57, 14, ro_words[0], ro_words[1])
    assert rc_fail == -19 and py_mid_framed[1] == -777777
    assert py_mid_framed[0] == 0x1111 and py_mid_framed[3] == 0x2222
    assert accel.sonar_accel_call_count() == 2

    # 3. Build 45-call multi-regime trajectory (Healthy, Adversarial, Failing, + replay edges).
    edge_inputs = [(0, 0), (63, 63), (32, 31), (57, 14), (-1, -64)]
    cases = []
    for s0, s1 in edge_inputs:
        cases.append((2, 0, s0, s1))  # failing -> fallback baseline
    rng = random.Random(255504)
    for idx in range(35):
        s0 = rng.randrange(-(2 ** 40), 2 ** 40)
        s1 = rng.randrange(-(2 ** 40), 2 ** 40)
        mode = idx % 3
        delta = (idx % 3) - 1 if mode == 0 else (idx & 1)
        cases.append((mode, delta, s0, s1))
    for s0, s1 in edge_inputs:
        cases.append((2, 0, s0, s1))  # replay identical edge inputs after interleaved regimes

    cases_path = os.path.join(work, "cases.txt")
    out_path = os.path.join(work, "out.txt")
    with open(cases_path, "w") as f:
        for mode, delta, s0, s1 in cases:
            f.write("%d %d %d %d\n" % (mode, delta, s0, s1))

    env = dict(os.environ)
    env.update(
        SONAR_ACCEL_LIB=accel_lib_path,
        SONAR_WEIGHTS_PATH=weights_path,
        SONAR_CASES_PATH=cases_path,
        SONAR_OUT_PATH=out_path,
        SONAR_DELTA_STAGE1=str(delta1),
        SONAR_DELTA_STAGE2=str(delta2),
        SONAR_HEAD4_STAGE1="%08x" % h1,
        SONAR_HEAD4_STAGE2="%08x" % h2,
    )
    subprocess.check_call([app_path], env=env)

    with open(out_path, "r") as f:
        rows = [list(map(int, line.split())) for line in f if line.strip()]
    assert len(rows) == len(cases)

    first_edge_outputs = []
    replay_edge_outputs = []
    for i, ((mode, delta, s0, s1), row) in enumerate(zip(cases, rows)):
        status, fb_ret, s2_ret, export_ret, b0, b1, a0, a1, a2, a3, frame_ok = row
        alerts = [a0, a1, a2, a3]
        assert frame_ok == 1, "canary frame corrupted at step %d" % i

        # Stage-2 output saturation & MANIFEST output_ranges hold in EVERY regime!
        for lane in range(4):
            lo, hi = out_ranges[lane]
            assert 0 <= alerts[lane] <= 127
            assert lo <= alerts[lane] <= hi, (lane, alerts[lane], lo, hi)
        assert 0 <= s2_ret <= 16

        full_ref = full_reference(s0, s1, weights)
        q_beams, q_alerts = local_quantized(s0, s1, weights)
        packed_actual = alerts[0] + (alerts[1] << 8) + (alerts[2] << 16) + (alerts[3] << 24)
        assert export_ret == packed_actual, (i, mode, export_ret, packed_actual)

        if mode == 0:
            # Healthy accelerator: bounded perturbation |delta| <= 1 -> perturbed end-to-end bound.
            assert status == 0
            for lane in range(4):
                lo, hi = e2e_bounds[lane]
                err = full_ref[lane] - alerts[lane]
                assert (lo - 2) <= err <= (hi + 2), (lane, err, lo, hi)
        elif mode == 1:
            # Adversarial accelerator: mid_buf held INT64_MAX/INT64_MIN/-999999999/0x7feedface,
            # yet Stage-2 SIMD saturation unconditionally kept every output in [0, 119] <= 127!
            assert status == 0
            assert b0 in ((1 << 63) - 1, -999999999)
        else:
            # Failing accelerator: nonzero status triggered fallback recovery over PROT_READ mmap!
            assert status == -19
            assert -8 <= fb_ret <= 8
            assert [b0, b1] == q_beams
            assert alerts == q_alerts
            for lane in range(4):
                lo, hi = e2e_bounds[lane]
                err = full_ref[lane] - alerts[lane]
                assert lo <= err <= hi, (lane, err, lo, hi)
            if i < len(edge_inputs):
                first_edge_outputs.append(alerts)
            elif i >= len(cases) - len(edge_inputs):
                replay_edge_outputs.append(alerts)

    assert first_edge_outputs == replay_edge_outputs, "trajectory drift across regimes"

    # Verify PROT_READ MAP_SHARED weight page is bit-for-bit untouched across all 45 calls.
    assert mm[:] == expected_page_bytes, "PROT_READ mapped weights mutated"
    mm.close()
    with open(weights_path, "rb") as f:
        assert f.read() == expected_page_bytes

    # 4. Negative hardware page-protection control: passing PROT_READ mapped weights as
    #    Stage-2's output port (`output_port_unmapped` violated) must fault at the OS MMU.
    fault_env = dict(env)
    fault_env["SONAR_FAULT_PROBE"] = "1"
    fault_proc = subprocess.Popen(
        [app_path],
        env=fault_env,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
    )
    fault_proc.communicate()
    assert fault_proc.returncode < 0, (
        "expected hardware SIGSEGV/SIGBUS on PROT_READ output port, got %d"
        % fault_proc.returncode
    )
    print("ok: 45 Python+mmap+accelerator calls and PROT_READ fault probe verified")


if __name__ == "__main__":
    main()
