//! WASM target — Phase 0 foundation (full-stack web / WASM plan).
//!
//! Locks in the `CompileTarget::Wasm32` codegen path proven by the
//! Phase-0 spike: Hale's codegen (inkwell, LLVM 18) emits a valid
//! `wasm32-unknown-unknown` object, and that object — once linked —
//! runs correctly on the 32-bit-pointer ABI (struct layout, GEP,
//! arithmetic, the free-fn `__caller_arena` calling convention).
//!
//! Two tiers, so the codegen regression net needs NO external tooling
//! while end-to-end coverage runs where it's available:
//!   1. `wasm_object_emits_valid_module` — always runs. Asserts codegen
//!      produces a well-formed wasm module (magic + version). Pure
//!      codegen; catches any regression in the triple/init/emit plumbing.
//!   2. `wasm_struct_runs_in_node` — runs only when `wasm-ld` + `node`
//!      are present; links the pure-compute symbol with `--gc-sections`
//!      (+ inert runtime-import stubs, since the runtime core isn't
//!      ported yet) and asserts the result on the wasm32 ABI.

use hale_codegen::{BuildOptions, CompileTarget};
use hale_syntax::ast::Program;
use std::path::{Path, PathBuf};
use std::process::Command;

#[path = "support/harness.rs"]
mod harness;
#[path = "support/build.rs"]
mod build_opts;
#[path = "support/wasm_module.rs"]
mod wasm_module;

fn wasm_opts() -> BuildOptions {
    BuildOptions { target: CompileTarget::Wasm32, ..build_opts::options() }
}

/// Build the source text `src` for wasm32 into `wasm` (with its loader
/// beside it) and hold the module to the import backstop.
fn build_wasm(src: &str, wasm: &Path) {
    build_opts::build_source(src, wasm, &wasm_opts()).expect("wasm codegen + link");
    let program = hale_syntax::parse_source(src).expect("parse");
    let origin = std::thread::current().name().unwrap_or("wasm_target").to_string();
    wasm_module::backstop(&origin, &program, wasm).unwrap_or_else(|e| panic!("{e}"));
}

/// [`build_wasm`] for a program the test transformed itself (the
/// `--wrap-main` desugar), which no source text spells: built from the
/// AST through `Snapshot::from_program`.
fn build_wasm_program(program: &Program, wasm: &Path) {
    build_opts::build_program(program, wasm, &[], &wasm_opts()).expect("wasm codegen + link");
    let origin = std::thread::current().name().unwrap_or("wasm_target").to_string();
    wasm_module::backstop(&origin, program, wasm).unwrap_or_else(|e| panic!("{e}"));
}

fn tmp(name: &str) -> PathBuf {
    let p = harness::unique_bin(&format!("hale_wasm_target_{}", name));
    p
}

/// `@ffi("js")` host imports — the games-stdlib enabler. A Hale program
/// declares a host import; the wasm build turns it into an `env` import
/// the JS loader provides (here the built-in `console_log`). Proves the
/// whole chain: parse `@ffi("js")` -> lower to a wasm import -> loader
/// wires it -> visible output.
#[test]
fn wasm_ffi_js_host_import() {
    let (Some(_clang), Some(_wasm_ld), Some(node)) =
        (tool("clang"), tool("wasm-ld"), tool("node"))
    else {
        eprintln!("SKIP wasm_ffi_js_host_import: clang/wasm-ld/node not all found");
        return;
    };
    let src = r#"
        target wasm { }
        @ffi("js") fn console_log(msg: String);
        fn main() { console_log("FFIJS_OK"); }
    "#;
    let wasm = tmp("ffijs.wasm");
    build_wasm(src, &wasm);
    let loader = wasm.with_extension("mjs");
    let run = Command::new(&node).arg(&loader).output().expect("run node loader");
    let stdout = String::from_utf8_lossy(&run.stdout);
    let _ = std::fs::remove_file(&wasm);
    let _ = std::fs::remove_file(&loader);
    assert!(
        run.status.success() && stdout.contains("FFIJS_OK"),
        "@ffi(\"js\") host import should print via the loader:\nstdout: {}\nstderr: {}",
        stdout,
        String::from_utf8_lossy(&run.stderr)
    );
}

/// `String + Int` (and `Int + String`) must format the integer's
/// decimal digits under wasm32, matching native. Regression: the
/// wasm libc shim's `snprintf` was a no-op stub, so `lotus_str_from_int`
/// (the to_string/`+` Int path) emitted nothing — every interpolated
/// Int vanished (`"n=" + 5` → `"n="`), while native was correct. The
/// shim now carries a real minimal `(v)snprintf`. A Float arg
/// (`"f=" + 3.5`) goes through the same `%g` path and is checked too.
#[test]
fn wasm_string_int_concat_formats() {
    let (Some(_clang), Some(_wasm_ld), Some(node)) =
        (tool("clang"), tool("wasm-ld"), tool("node"))
    else {
        eprintln!("SKIP wasm_string_int_concat_formats: toolchain missing");
        return;
    };
    let src = r#"
        target wasm { }
        @ffi("js") fn console_log(msg: String);
        fn main() {
            console_log("n=" + 5);
            console_log("neg=" + (0 - 42));
            console_log(7 + "=seven");
            console_log("{\"kind\":" + 3 + ",\"ref\":" + 11 + "}");
            console_log("f=" + 3.5);
        }
    "#;
    let wasm = tmp("concat.wasm");
    build_wasm(src, &wasm);
    let loader = wasm.with_extension("mjs");
    let run = Command::new(&node).arg(&loader).output().expect("run node loader");
    let stdout = String::from_utf8_lossy(&run.stdout);
    let _ = std::fs::remove_file(&wasm);
    let _ = std::fs::remove_file(&loader);
    for expect in [
        "n=5",
        "neg=-42",
        "7=seven",
        "{\"kind\":3,\"ref\":11}",
        "f=3.5",
    ] {
        assert!(
            stdout.contains(expect),
            "wasm String+Int concat dropped a value (expected line {:?}):\n\
             stdout: {}\nstderr: {}",
            expect,
            stdout,
            String::from_utf8_lossy(&run.stderr)
        );
    }
}

/// `Decimal<S>` above scale 9 on wasm32: the i128 mantissa at scale 18,
/// its `*` and `/` through the i256 intermediate (which LLVM expands
/// inline on wasm32), `.rescale(T)` and the scale-aware renderer
/// (`lotus_decimal_to_string`'s zero-padded fraction is written by hand:
/// the wasm libc shim's snprintf has no `*` width) must all agree with
/// native.
#[test]
fn wasm_decimal_scale_18_matches_native() {
    let (Some(_clang), Some(_wasm_ld), Some(node)) =
        (tool("clang"), tool("wasm-ld"), tool("node"))
    else {
        eprintln!("SKIP wasm_decimal_scale_18_matches_native: toolchain missing");
        return;
    };
    let src = r#"
        target wasm { }
        @ffi("js") fn console_log(msg: String);
        fn main() {
            let a: Decimal<18> = 1.5d;
            let wei: Decimal<18> = 0.000000000000000003d;
            let big: Decimal<18> = 100d;
            console_log("sum=" + (a * a + wei));
            console_log("wide=" + (big * big));
            console_log("third=" + (1d / 3d * a));
            console_log("narrow=" + ((a / 3d).rescale(4) or half_even));
            console_log("fmt=" + std::decimal::format(a / 7d, 6));
            let p: Decimal<18> = std::str::parse_decimal("0.123456789012345678") or 0d;
            console_log("parsed=" + p);
        }
    "#;
    let wasm = tmp("decimal18.wasm");
    build_wasm(src, &wasm);
    let loader = wasm.with_extension("mjs");
    let run = Command::new(&node).arg(&loader).output().expect("run node loader");
    let stdout = String::from_utf8_lossy(&run.stdout);
    let _ = std::fs::remove_file(&wasm);
    let _ = std::fs::remove_file(&loader);
    for expect in [
        "sum=2.250000000000000003",
        "wide=10000",
        "third=0.499999999999999999",
        "narrow=0.5",
        "fmt=0.214286",
        "parsed=0.123456789012345678",
    ] {
        assert!(
            stdout.contains(expect),
            "wasm Decimal<18> disagrees with native (expected line {:?}):\n\
             stdout: {}\nstderr: {}",
            expect,
            stdout,
            String::from_utf8_lossy(&run.stderr)
        );
    }
}

/// `@ffi("js")` marshals Hale `Int` as a JS `number` (f64), not a
/// `BigInt` (i64). Before, a host handler `(n) => ...` received a
/// BigInt and had to `Number(n)` everywhere — a recurring sharp edge.
/// Now `typeof n === "number"` on the way out, and an `Int`-returning
/// host import accepts a plain JS number on the way back (f64→i64).
/// `@ffi("c")` keeps i64 (those are linked C symbols). 2^53 caveat.
#[test]
fn wasm_ffi_js_int_marshals_as_number() {
    let (Some(_clang), Some(_wasm_ld), Some(node)) =
        (tool("clang"), tool("wasm-ld"), tool("node"))
    else {
        eprintln!("SKIP wasm_ffi_js_int_marshals_as_number: toolchain missing");
        return;
    };
    let src = r#"
        target wasm { }
        @ffi("js") fn want_number(n: Int);
        @ffi("js") fn next_id() -> Int;
        @export locus M {
            params { _x: Int = 0; }
            birth() { }
            fn go() {
                want_number(42);
                want_number(0 - 7);
                let id = next_id();
                want_number(id + 1);
            }
        }
    "#;
    let wasm = tmp("ffijs_int.wasm");
    build_wasm(src, &wasm);
    let loader = wasm.with_extension("mjs");
    let harness = wasm.with_extension("harness.mjs");
    let loader_name = loader.file_name().unwrap().to_str().unwrap();
    std::fs::write(
        &harness,
        format!(
            r#"import {{ run }} from "./{loader_name}";
const seen = [];
const inst = await run(() => ({{
  want_number: (n) => seen.push([typeof n, Number(n)]),
  next_id: () => 1000,
}}));
inst.exports.go();
const ok = seen.length === 3 && seen.every(([t]) => t === "number")
  && seen[0][1] === 42 && seen[1][1] === -7 && seen[2][1] === 1001;
console.log(ok ? "FFIJS_NUMBER_OK" : ("FFIJS_NUMBER_FAIL:" + JSON.stringify(seen)));
"#
        ),
    )
    .expect("write harness");
    let run = Command::new(&node).arg(&harness).output().expect("run node harness");
    let stdout = String::from_utf8_lossy(&run.stdout);
    let _ = std::fs::remove_file(&wasm);
    let _ = std::fs::remove_file(&loader);
    let _ = std::fs::remove_file(&harness);
    assert!(
        run.status.success() && stdout.contains("FFIJS_NUMBER_OK"),
        "@ffi(\"js\") Int should cross as a JS number both ways:\n\
         stdout: {}\nstderr: {}",
        stdout,
        String::from_utf8_lossy(&run.stderr)
    );
}

/// Decimal (i128 mantissa, scale 9) must format and compute correctly
/// under wasm32. Regression: clang lowers i128 multiply/divide/→double
/// to compiler-rt libcalls (`__multi3` / `__udivti3` / `__umodti3` /
/// `__floatuntidf`), Ubuntu's clang ships no wasm32 builtins archive, so
/// `--allow-undefined` turned them into imports the loader stubbed to 0 —
/// every Decimal came out garbage. The bundled wasm libc now defines
/// those builtins (64-bit-only bodies). Checks formatting, negatives,
/// `*`, `/`, `+`, and `std::decimal::to_float`.
#[test]
fn wasm_decimal_i128_builtins() {
    let (Some(_clang), Some(_wasm_ld), Some(node)) =
        (tool("clang"), tool("wasm-ld"), tool("node"))
    else {
        eprintln!("SKIP wasm_decimal_i128_builtins: toolchain missing");
        return;
    };
    let src = r#"
        target wasm { }
        @ffi("js") fn console_log(msg: String);
        fn main() {
            console_log("a=" + 5.0d);
            console_log("b=" + 19.99d);
            console_log("neg=" + (0.0d - 2.5d));
            console_log("mul=" + (19.99d * 3.0d));
            console_log("div=" + (10.0d / 4.0d));
            console_log("tf=" + std::decimal::to_float(19.99d));
        }
    "#;
    let wasm = tmp("decimal.wasm");
    build_wasm(src, &wasm);
    let loader = wasm.with_extension("mjs");
    let run = Command::new(&node).arg(&loader).output().expect("run node loader");
    let stdout = String::from_utf8_lossy(&run.stdout);
    let _ = std::fs::remove_file(&wasm);
    let _ = std::fs::remove_file(&loader);
    for expect in ["a=5", "b=19.99", "neg=-2.5", "mul=59.97", "div=2.5", "tf=19.99"] {
        assert!(
            stdout.contains(expect),
            "wasm Decimal wrong (expected line {:?}):\nstdout: {}\nstderr: {}",
            expect,
            stdout,
            String::from_utf8_lossy(&run.stderr)
        );
    }
}

/// WASM entry-inversion: `@export fn` + the synthesized `_hale_start` +
/// the runtime state cell give a wasm module PERSISTENT state across
/// separate host calls. A program with only `@export` fns (no `fn main`)
/// builds; the loader auto-calls `_hale_start` (persistent arena) and the
/// host then drives the exports. Here `bump()` increments a counter
/// packed into a Bytes blob parked in the state cell, and `get()` reads
/// it back — three separate `bump()` calls must accumulate to 3, proving
/// the state survived across calls (not reset per call like `main`).
#[test]
fn wasm_export_entry_inversion_persists_state() {
    let (Some(_clang), Some(_wasm_ld), Some(node)) =
        (tool("clang"), tool("wasm-ld"), tool("node"))
    else {
        eprintln!("SKIP wasm_export_entry_inversion_persists_state: toolchain missing");
        return;
    };
    let src = r#"
        target wasm { }
        @ffi("c") fn lotus_wasm_state_set(b: Bytes);
        @ffi("c") fn lotus_wasm_state_get() -> Bytes;
        fn current() -> Int {
            let s = lotus_wasm_state_get();
            if len(s) >= 4 { return std::bytes::read_u32_le(s, 0) or 0; }
            return 0;
        }
        @export fn bump() {
            let n = current() + 1;
            let b = std::bytes::BytesBuilder { };
            b.append_u32_le(n);
            lotus_wasm_state_set(b.snapshot() or raise);
        }
        @export fn get() -> Int { return current(); }
    "#;
    let wasm = tmp("export_ei.wasm");
    build_wasm(src, &wasm);
    let loader = wasm.with_extension("mjs");
    // Drive the exports from a harness: _hale_start runs at load, then
    // three bumps, then read the accumulated counter.
    let harness = wasm.with_extension("harness.mjs");
    let loader_name = loader.file_name().unwrap().to_str().unwrap();
    std::fs::write(
        &harness,
        format!(
            r#"import {{ run }} from "./{loader_name}";
const inst = await run(() => ({{}}));
if (inst.exports.get() !== 0n) {{ console.log("BAD_INIT"); process.exit(1); }}
inst.exports.bump(); inst.exports.bump(); inst.exports.bump();
const v = inst.exports.get();
console.log(v === 3n ? "EXPORT_STATE_OK" : ("EXPORT_STATE_FAIL:" + v));
"#
        ),
    )
    .expect("write harness");
    let run = Command::new(&node).arg(&harness).output().expect("run node harness");
    let stdout = String::from_utf8_lossy(&run.stdout);
    let _ = std::fs::remove_file(&wasm);
    let _ = std::fs::remove_file(&loader);
    let _ = std::fs::remove_file(&harness);
    assert!(
        run.status.success() && stdout.contains("EXPORT_STATE_OK"),
        "@export persistent state should accumulate to 3:\nstdout: {}\nstderr: {}",
        stdout,
        String::from_utf8_lossy(&run.stderr)
    );
}

/// WASM entry-inversion, persistent-locus model: `@export locus L`
/// designates a singleton instantiated once by `_hale_start` and never
/// dissolved; its `fn` methods become exports, and state lives in the
/// locus's own fields (not packed Bytes). `bump()` increments a field,
/// `get()` reads it — three `bump()` calls accumulate to 3, proving the
/// singleton (and its `self.n`) persisted across host calls.
#[test]
fn wasm_export_locus_persists_field_state() {
    let (Some(_clang), Some(_wasm_ld), Some(node)) =
        (tool("clang"), tool("wasm-ld"), tool("node"))
    else {
        eprintln!("SKIP wasm_export_locus_persists_field_state: toolchain missing");
        return;
    };
    let src = r#"
        target wasm { }
        @export locus Counter {
            params { n: Int = 0; }
            birth() { }
            fn bump() { self.n = self.n + 1; }
            fn get() -> Int { return self.n; }
        }
    "#;
    let wasm = tmp("export_locus.wasm");
    build_wasm(src, &wasm);
    let loader = wasm.with_extension("mjs");
    let harness = wasm.with_extension("harness.mjs");
    let loader_name = loader.file_name().unwrap().to_str().unwrap();
    std::fs::write(
        &harness,
        format!(
            r#"import {{ run }} from "./{loader_name}";
const inst = await run(() => ({{}}));   // _hale_start instantiates Counter
if (inst.exports.get() !== 0n) {{ console.log("BAD_INIT"); process.exit(1); }}
inst.exports.bump(); inst.exports.bump(); inst.exports.bump();
const v = inst.exports.get();
console.log(v === 3n ? "LOCUS_STATE_OK" : ("LOCUS_STATE_FAIL:" + v));
"#
        ),
    )
    .expect("write harness");
    let run = Command::new(&node).arg(&harness).output().expect("run node harness");
    let stdout = String::from_utf8_lossy(&run.stdout);
    let _ = std::fs::remove_file(&wasm);
    let _ = std::fs::remove_file(&loader);
    let _ = std::fs::remove_file(&harness);
    assert!(
        run.status.success() && stdout.contains("LOCUS_STATE_OK"),
        "@export locus field state should accumulate to 3:\nstdout: {}\nstderr: {}",
        stdout,
        String::from_utf8_lossy(&run.stderr)
    );
}

/// Regression: an `@export locus` with MULTIPLE mixed-type fixed-array
/// fields must not alias under wasm. The singleton is instantiated in
/// `_hale_start` but outlives it, so its struct must be heap-allocated
/// in the persistent program arena — a stack alloca dangled, and O2's
/// dead-store elimination then dropped the array-pointer field stores,
/// making the Float arrays read the Int array's bits. Here `fill()`
/// writes distinct values to three Float arrays + one Int array in a
/// loop; reading them back across a separate call must return exactly
/// what was written.
#[test]
fn wasm_export_locus_multiple_array_fields_no_alias() {
    let (Some(_clang), Some(_wasm_ld), Some(node)) =
        (tool("clang"), tool("wasm-ld"), tool("node"))
    else {
        eprintln!("SKIP wasm_export_locus_multiple_array_fields_no_alias: toolchain missing");
        return;
    };
    let src = r#"
        target wasm { }
        @export locus T {
            params {
                ax:[Float;8]=[0.0;8]; ay:[Float;8]=[0.0;8];
                az:[Float;8]=[0.0;8]; owner:[Int;8]=[0;8];
            }
            birth() { }
            fn fill() {
                let mut i = 0;
                while i < 3 {
                    self.ax[i] = 100.0 + std::math::int_to_float(i);
                    self.ay[i] = 200.0 + std::math::int_to_float(i);
                    self.az[i] = 300.0 + std::math::int_to_float(i);
                    self.owner[i] = i * 10;
                    i = i + 1;
                }
            }
            fn rx(k:Int)->Float{return self.ax[k];}
            fn ry(k:Int)->Float{return self.ay[k];}
            fn rz(k:Int)->Float{return self.az[k];}
            fn ro(k:Int)->Int{return self.owner[k];}
        }
    "#;
    let wasm = tmp("export_locus_arrays.wasm");
    build_wasm(src, &wasm);
    let loader = wasm.with_extension("mjs");
    let harness = wasm.with_extension("harness.mjs");
    let loader_name = loader.file_name().unwrap().to_str().unwrap();
    std::fs::write(
        &harness,
        format!(
            r#"import {{ run }} from "./{loader_name}";
const inst = await run(() => ({{}}));
inst.exports.fill();
let ok = true;
for (let k = 0; k < 3; k++) {{
  const x = inst.exports.rx(BigInt(k)), y = inst.exports.ry(BigInt(k));
  const z = inst.exports.rz(BigInt(k)), o = inst.exports.ro(BigInt(k));
  if (x !== 100+k || y !== 200+k || z !== 300+k || o !== BigInt(k*10)) {{
    ok = false; console.log(`MISMATCH k=${{k}}: x=${{x}} y=${{y}} z=${{z}} o=${{o}}`);
  }}
}}
console.log(ok ? "ARRAYS_OK" : "ARRAYS_FAIL");
"#
        ),
    )
    .expect("write harness");
    let run = Command::new(&node).arg(&harness).output().expect("run node harness");
    let stdout = String::from_utf8_lossy(&run.stdout);
    let _ = std::fs::remove_file(&wasm);
    let _ = std::fs::remove_file(&loader);
    let _ = std::fs::remove_file(&harness);
    assert!(
        run.status.success() && stdout.contains("ARRAYS_OK"),
        "multiple mixed-type array fields on an @export locus must not alias \
         under wasm:\nstdout: {}\nstderr: {}",
        stdout,
        String::from_utf8_lossy(&run.stderr)
    );
}

/// `std::math::round` / `trunc` on wasm32 must lower host-free —
/// pure LLVM `fptosi` (+ compare/select shift for round), NOT a
/// libm `round`/`trunc` libcall that would become an undefined
/// `env` import (the way `sin`/`cos` need host glue). The harness
/// instantiates with an EMPTY glue object: if the module imported
/// `round`/`trunc`, instantiation would throw. round(3.7)=4,
/// round(-2.5)=-3 (half away from zero), trunc(9.9)=9.
#[test]
fn wasm_round_trunc_host_free() {
    let (Some(_clang), Some(_wasm_ld), Some(node)) =
        (tool("clang"), tool("wasm-ld"), tool("node"))
    else {
        eprintln!("SKIP wasm_round_trunc_host_free: toolchain missing");
        return;
    };
    let src = r#"
        target wasm { }
        @export locus M {
            params { _x: Int = 0; }
            birth() { }
            fn r_pos() -> Int { return std::math::round(3.7); }
            fn r_neg() -> Int { return std::math::round(0.0 - 2.5); }
            fn t() -> Int { return std::math::trunc(9.9); }
        }
    "#;
    let wasm = tmp("round_trunc.wasm");
    build_wasm(src, &wasm);
    let loader = wasm.with_extension("mjs");
    let harness = wasm.with_extension("harness.mjs");
    let loader_name = loader.file_name().unwrap().to_str().unwrap();
    std::fs::write(
        &harness,
        format!(
            r#"import {{ run }} from "./{loader_name}";
const inst = await run(() => ({{}}));   // EMPTY glue — no host import allowed
const a = inst.exports.r_pos(), b = inst.exports.r_neg(), c = inst.exports.t();
console.log((a === 4n && b === -3n && c === 9n)
  ? "ROUND_TRUNC_OK" : `ROUND_TRUNC_FAIL:${{a}},${{b}},${{c}}`);
"#
        ),
    )
    .expect("write harness");
    let run = Command::new(&node).arg(&harness).output().expect("run node harness");
    let stdout = String::from_utf8_lossy(&run.stdout);
    let _ = std::fs::remove_file(&wasm);
    let _ = std::fs::remove_file(&loader);
    let _ = std::fs::remove_file(&harness);
    assert!(
        run.status.success() && stdout.contains("ROUND_TRUNC_OK"),
        "round/trunc must run host-free on wasm32:\nstdout: {}\nstderr: {}",
        stdout,
        String::from_utf8_lossy(&run.stderr)
    );
}

/// IEEE 754 Float comparisons on wasm32, the same facts
/// `tests/hale/float_ieee_compare_test.hl` holds natively: `!=` is the
/// unordered `fcmp une` (`f64.ne`), so it is true when either side is
/// NaN; `==` and the orderings are false then; `min` / `max` are
/// `f64.min` / `f64.max` (NaN on either side wins, -0.0 below 0.0);
/// `abs` is `f64.abs`. Each fact is one bit of `facts()`, every bit set
/// when all hold, and the glue is EMPTY, so none of it may import.
#[test]
fn wasm_float_compare_is_ieee() {
    let (Some(_clang), Some(_wasm_ld), Some(node)) =
        (tool("clang"), tool("wasm-ld"), tool("node"))
    else {
        eprintln!("SKIP wasm_float_compare_is_ieee: toolchain missing");
        return;
    };
    let src = r#"
        target wasm { }
        fn bit(b: Bool, k: Int) -> Int {
            if b { return k; }
            return 0;
        }
        fn is_nan(x: Float) -> Bool { return x != x; }
        fn neg_zero(x: Float) -> Bool { return x == 0.0 && 1.0 / x < 0.0; }
        @export locus M {
            params { zero: Float = 0.0; one: Float = 1.0; }
            birth() { }
            fn facts() -> Int {
                let z = self.zero;
                let nan = z / z;
                let inf = self.one / z;
                let ninf = 0.0 - inf;
                let nz = z * -1.0;
                let mut f = 0;
                f = f + bit(!(nan == nan), 1);
                f = f + bit(nan != nan, 2);
                f = f + bit(nan != 1.0, 4);
                f = f + bit(!(nan < 1.0) && !(nan >= 1.0), 8);
                f = f + bit(ninf < inf && inf == inf && inf != ninf, 16);
                f = f + bit(nz == z && !(nz != z) && !(nz < z), 32);
                f = f + bit(is_nan(min(nan, 1.0)) && is_nan(min(1.0, nan)), 64);
                f = f + bit(is_nan(max(nan, 1.0)) && is_nan(max(1.0, nan)), 128);
                f = f + bit(neg_zero(min(z, nz)) && !neg_zero(max(nz, z)), 256);
                f = f + bit(!neg_zero(abs(nz)) && abs(ninf) == inf, 512);
                return f;
            }
        }
    "#;
    let wasm = tmp("float_ieee.wasm");
    build_wasm(src, &wasm);
    let loader = wasm.with_extension("mjs");
    let harness = wasm.with_extension("harness.mjs");
    let loader_name = loader.file_name().unwrap().to_str().unwrap();
    std::fs::write(
        &harness,
        format!(
            r#"import {{ run }} from "./{loader_name}";
const inst = await run(() => ({{}}));   // EMPTY glue — no host import allowed
const f = inst.exports.facts();
console.log(f === 1023n ? "FLOAT_IEEE_OK" : `FLOAT_IEEE_FAIL:${{f.toString(2)}}`);
"#
        ),
    )
    .expect("write harness");
    let run = Command::new(&node).arg(&harness).output().expect("run node harness");
    let stdout = String::from_utf8_lossy(&run.stdout);
    let _ = std::fs::remove_file(&wasm);
    let _ = std::fs::remove_file(&loader);
    let _ = std::fs::remove_file(&harness);
    assert!(
        run.status.success() && stdout.contains("FLOAT_IEEE_OK"),
        "Float comparisons must be IEEE 754 on wasm32 (missing bits name the facts):\n\
         stdout: {}\nstderr: {}",
        stdout,
        String::from_utf8_lossy(&run.stderr)
    );
}

/// Regression: an in-process typed bus (`subscribe` / `publish` across
/// loci) must DELIVER under wasm32. The synthesized `__serialize_T` /
/// `__deserialize_T` hardcoded an i64 return + i64 `size_t`-shaped params,
/// but the C runtime's `lotus_serialize_fn` / `lotus_deserialize_fn` are
/// `ssize_t(const void*, …, size_t)` — both i32 on wasm32 — so
/// `lotus_bus_dispatch`'s `call_indirect` trapped with "null function or
/// function signature mismatch". The codecs now use the target-pointer-
/// width type (`usize_type()`), so they match the wasm32 ABI; native was
/// always correct (i64 == usize). `Demo.birth` runs at `_hale_start`,
/// instantiates Receiver+Sender, and the publish must reach `on_ping` and
/// print `got 1`. (The first — and motivating — `target wasm` + bus run
/// fixture; the rest of this file covers @ffi/@export/compute, not the bus.)
#[test]
fn wasm_in_process_bus_dispatch_delivers() {
    let (Some(_clang), Some(_wasm_ld), Some(node)) =
        (tool("clang"), tool("wasm-ld"), tool("node"))
    else {
        eprintln!("SKIP wasm_in_process_bus_dispatch_delivers: toolchain missing");
        return;
    };
    let src = r#"
        target wasm { }
        type Ping { n: Int; }
        locus Receiver {
            bus { subscribe "ping" as on_ping of type Ping; }
            fn on_ping(p: Ping) { println("got ", p.n); }
        }
        locus Sender {
            bus { publish "ping" of type Ping; }
            birth() { "ping" <- Ping { n: 1 }; }
        }
        @export locus Demo { birth() { Receiver { }; Sender { }; } }
    "#;
    let wasm = tmp("bus.wasm");
    build_wasm(src, &wasm);
    let loader = wasm.with_extension("mjs");
    let run = Command::new(&node).arg(&loader).output().expect("run node loader");
    let stdout = String::from_utf8_lossy(&run.stdout);
    let _ = std::fs::remove_file(&wasm);
    let _ = std::fs::remove_file(&loader);
    assert!(
        run.status.success() && stdout.contains("got 1"),
        "in-process typed bus must deliver under wasm32 (was a \
         lotus_bus_dispatch call_indirect signature-mismatch trap):\n\
         stdout: {}\nstderr: {}",
        stdout,
        String::from_utf8_lossy(&run.stderr)
    );
}

fn assert_wasm_stdout(name: &str, src: &str, expected: &str) {
    let (Some(_clang), Some(_wasm_ld), Some(node)) =
        (tool("clang"), tool("wasm-ld"), tool("node"))
    else {
        eprintln!("SKIP {name}: clang/wasm-ld/node not all found");
        return;
    };
    let wasm = tmp(name);
    build_wasm(src, &wasm);
    let loader = wasm.with_extension("mjs");
    let run = Command::new(node).arg(&loader).output().expect("run node loader");
    let _ = std::fs::remove_file(&wasm);
    let _ = std::fs::remove_file(&loader);
    let stderr = String::from_utf8_lossy(&run.stderr);
    assert!(run.status.success(), "{name} exited with {}:\n{stderr}", run.status);
    assert_eq!(String::from_utf8_lossy(&run.stdout), expected, "{name}: {stderr}");
}

/// A handler publishing to a keyed topic used to call a trapping stub:
/// wasm-ld saw an i64 payload size at the call and an i32 in the runtime.
#[test]
fn wasm_keyed_dispatch_from_handler() {
    assert_wasm_stdout(
        "keyed_dispatch.wasm",
        include_str!("fixtures/wasm/keyed_dispatch.hl"),
        "receiver 2 got 2\n",
    );
}

/// Exercise the loader's %llu directly, without converting to a string in Hale.
#[test]
fn wasm_println_u64_above_signed_range() {
    assert_wasm_stdout(
        "println_u64.wasm",
        "fn main() { println(U64::max()); }",
        "18446744073709551615\n",
    );
}

/// Regression: `@form` collections (`vec` / `hashmap` / `ring_buffer`)
/// must run under wasm32. The `lotus_vec_*` / `lotus_hashmap_*` /
/// `lotus_ring_buffer_*` runtime primitives take `size_t` params
/// (`elem_size` / `key_size` / `value_size` / `cap`), but codegen declared
/// them as i64 — so on wasm32 (where `size_t` is i32) the `call`'s
/// signature mismatched the C definition and trapped
/// (`signature_mismatch:lotus_vec_push`). Same class as the bus-codec fix:
/// the declarations now use the target-pointer-width type. (And
/// `lotus_ring_buffer_len` returned `size_t` in C — changed to `int64_t` to
/// match `lotus_vec_len` / `lotus_hashmap_len` and the i64 accessor ABI.)
/// `Demo.birth` runs at `_hale_start`, exercises all three forms, and the
/// printed values are asserted.
#[test]
fn wasm_form_collections_run() {
    let (Some(_clang), Some(_wasm_ld), Some(node)) =
        (tool("clang"), tool("wasm-ld"), tool("node"))
    else {
        eprintln!("SKIP wasm_form_collections_run: toolchain missing");
        return;
    };
    let src = r#"
        target wasm { }
        type Entry { k: Int; v: Int; }
        @form(vec) locus Nums { capacity { heap items of Int; } }
        @form(hashmap) locus Reg { capacity { pool entries of Entry indexed_by k; } }
        @form(ring_buffer, cap = 4) locus Buf { capacity { pool slots of Int; } }
        @export locus Demo {
            birth() {
                let n = Nums { };
                n.push(10); n.push(20); n.push(30);
                println("vec=", n.len(), ",", n.get(1) or -1);
                let r = Reg { };
                r.set(Entry { k: 5, v: 50 });
                r.set(Entry { k: 6, v: 60 });
                println("map=", r.len(), ",", r.has(5), ",", (r.get(6) or Entry{k:0,v:-1}).v);
                let b = Buf { };
                b.push(1); b.push(2);
                println("rb=", b.len());
            }
        }
    "#;
    let wasm = tmp("form.wasm");
    build_wasm(src, &wasm);
    let loader = wasm.with_extension("mjs");
    let run = Command::new(&node).arg(&loader).output().expect("run node loader");
    let stdout = String::from_utf8_lossy(&run.stdout);
    let _ = std::fs::remove_file(&wasm);
    let _ = std::fs::remove_file(&loader);
    for expect in ["vec=3,20", "map=2,true,60", "rb=2"] {
        assert!(
            run.status.success() && stdout.contains(expect),
            "@form collections must run under wasm32 (was a \
             lotus_vec_*/lotus_hashmap_* call signature-mismatch trap); \
             missing {:?}:\nstdout: {}\nstderr: {}",
            expect,
            stdout,
            String::from_utf8_lossy(&run.stderr)
        );
    }
}

/// Regression: the F.22 capacity allocators (`lotus_pool_create` /
/// `lotus_heap_create`), the sized arena create
/// (`lotus_arena_create_labeled_sized`), and the Recognition recpool
/// creators (`lotus_recpool_fixed_create` / `_slab_create`) all took `size_t`
/// params declared as i64 — the same wasm32 ABI mismatch class as the bus
/// codecs / @form collections (found by the preventive sweep). They now use
/// the target-pointer-width type. This exercises a `capacity { pool …; heap
/// …; }` locus AND a `projection recognition(…, fixed_cell)` locus under
/// wasm; instantiating each calls the swept allocators.
#[test]
fn wasm_capacity_and_recognition_run() {
    let (Some(_clang), Some(_wasm_ld), Some(node)) =
        (tool("clang"), tool("wasm-ld"), tool("node"))
    else {
        eprintln!("SKIP wasm_capacity_and_recognition_run: toolchain missing");
        return;
    };
    let src = r#"
        target wasm { }
        locus Reg { capacity { pool entries of Int; heap log of Int; } }
        locus Leaf {
            params { value: Int = 0; }
            contract { expose value: Int; }
        }
        locus Coord : projection recognition(cap = 4, fixed_cell) {
            contract { consume value: Int; }
            accept(c: Leaf) { }
        }
        @export locus Demo {
            birth() {
                let r = Reg { };       // lotus_pool_create + lotus_heap_create
                let co = Coord { };    // lotus_recpool_fixed_create
                println("alloc-ok");
            }
        }
    "#;
    let wasm = tmp("capreg.wasm");
    build_wasm(src, &wasm);
    let loader = wasm.with_extension("mjs");
    let run = Command::new(&node).arg(&loader).output().expect("run node loader");
    let stdout = String::from_utf8_lossy(&run.stdout);
    let _ = std::fs::remove_file(&wasm);
    let _ = std::fs::remove_file(&loader);
    assert!(
        run.status.success() && stdout.contains("alloc-ok"),
        "F.22 capacity allocators + the Recognition recpool must run under \
         wasm32 (were size_t-as-i64 ABI mismatches):\nstdout: {}\nstderr: {}",
        stdout,
        String::from_utf8_lossy(&run.stderr)
    );
}

/// Regression: a bus handler that calls a free fn must deliver messages in
/// order under wasm32 too. The free-fn tail flush drained the bus queue
/// re-entrantly mid-dispatch, reversing delivery (30/20/10) and reading
/// stale self — silent, native AND wasm (the real cause of the earlier
/// "wasm timestamp scramble", where `clock()` was a free fn). Fixed by the
/// `lotus_bus_queue_drain` re-entrancy guard. Here `Demo.birth` runs at
/// `_hale_start`; the three publishes must reach `on_ping` as 10/20/30.
#[test]
fn wasm_free_fn_in_bus_handler_preserves_order() {
    let (Some(_clang), Some(_wasm_ld), Some(node)) =
        (tool("clang"), tool("wasm-ld"), tool("node"))
    else {
        eprintln!("SKIP wasm_free_fn_in_bus_handler_preserves_order: toolchain missing");
        return;
    };
    let src = r#"
        target wasm { }
        type Ping { n: Int; }
        fn label(n: Int, c: Int) -> String {
            return "ping " + to_string(n) + " count " + to_string(c);
        }
        locus Echo {
            params { count: Int = 0; }
            bus { subscribe "pings" as on_ping of type Ping; }
            fn on_ping(p: Ping) {
                self.count = self.count + 1;
                println(label(p.n, self.count));
            }
        }
        locus Pinger {
            bus { publish "pings" of type Ping; }
            birth() {
                "pings" <- Ping { n: 10 };
                "pings" <- Ping { n: 20 };
                "pings" <- Ping { n: 30 };
            }
        }
        @export locus Demo { birth() { Echo { }; Pinger { }; } }
    "#;
    let wasm = tmp("busfreefn.wasm");
    build_wasm(src, &wasm);
    let loader = wasm.with_extension("mjs");
    let run = Command::new(&node).arg(&loader).output().expect("run node loader");
    let stdout = String::from_utf8_lossy(&run.stdout);
    let _ = std::fs::remove_file(&wasm);
    let _ = std::fs::remove_file(&loader);
    // Order matters: the first delivered line must be `ping 10 count 1`,
    // not the reversed `ping 30 count 3`.
    let lines: Vec<&str> = stdout.lines().collect();
    assert!(
        run.status.success()
            && lines == ["ping 10 count 1", "ping 20 count 2", "ping 30 count 3"],
        "free-fn call in a bus handler must keep FIFO delivery under wasm32:\n\
         stdout: {}\nstderr: {}",
        stdout,
        String::from_utf8_lossy(&run.stderr)
    );
}

/// End-to-end `--wrap-main`: a bare `fn main` program, run through the
/// `wrap_main_as_wasm_export` AST transform (what the CLI does for
/// `--wrap-main`), compiles to a wasm module whose `_hale_start`
/// instantiates the synthesized `@export locus __Main` and runs main's body
/// at startup. The browser-playground on-ramp: raw `fn main` source →
/// runnable wasm, no source-text rewrite.
#[test]
fn wasm_wrap_main_runs_bare_main_body() {
    let (Some(_clang), Some(_wasm_ld), Some(node)) =
        (tool("clang"), tool("wasm-ld"), tool("node"))
    else {
        eprintln!("SKIP wasm_wrap_main_runs_bare_main_body: toolchain missing");
        return;
    };
    // Raw source — NO `target wasm`, NO `@export`, just `fn main`.
    let src = r#"
        fn main() {
            let msg: String = "wrapped-main-ran";
            println(msg);
        }
    "#;
    let mut program = hale_syntax::parse_source(src).expect("parse bare main");
    let wrapped = hale_syntax::desugar::wrap_main_as_wasm_export(&mut program);
    assert!(wrapped, "bare `fn main` should be wrapped");
    let wasm = tmp("wrapmain.wasm");
    build_wasm_program(&program, &wasm);
    let loader = wasm.with_extension("mjs");
    let run = Command::new(&node).arg(&loader).output().expect("run node loader");
    let stdout = String::from_utf8_lossy(&run.stdout);
    let _ = std::fs::remove_file(&wasm);
    let _ = std::fs::remove_file(&loader);
    assert!(
        run.status.success() && stdout.contains("wrapped-main-ran"),
        "wrapped `fn main` body must run at _hale_start under wasm:\n\
         stdout: {}\nstderr: {}",
        stdout,
        String::from_utf8_lossy(&run.stderr)
    );
}

fn tool(name: &str) -> Option<String> {
    for cand in [name, &format!("{}-18", name)] {
        if Command::new(cand).arg("--version").output().is_ok() {
            return Some(cand.to_string());
        }
    }
    None
}

/// Emitting a wasm object is pure codegen — always exercised.
/// The wasm build path produces a valid, well-formed wasm module via
/// codegen's link_wasm (compile runtime + wasm-ld). Gated on the wasm
/// toolchain (link_wasm shells out to clang + wasm-ld).
#[test]
fn wasm_build_emits_valid_module() {
    if tool("clang").is_none() || tool("wasm-ld").is_none() {
        eprintln!("SKIP wasm_build_emits_valid_module: clang/wasm-ld not found");
        return;
    }
    let src = r#"
        fn compute() -> Int {
            let mut acc = 0;
            let mut i = 1;
            while i <= 10 { acc = acc + i * i; i = i + 1; }
            return acc;
        }
        fn main() { println("compute=", compute()); }
    "#;
    let obj = tmp("obj.wasm");
    build_wasm(src, &obj);
    let bytes = std::fs::read(&obj).expect("read wasm module");
    let _ = std::fs::remove_file(&obj);
    // WebAssembly module header: "\0asm" + version 1.
    assert!(bytes.len() > 8, "wasm module too small: {} bytes", bytes.len());
    assert_eq!(&bytes[0..4], b"\0asm", "missing wasm magic");
    assert_eq!(&bytes[4..8], &[1, 0, 0, 0], "unexpected wasm version");
    // Entry-inversion regression guard: the wasm `main` must NOT drag in
    // the cross-process transport/thread startup. Import names live as
    // literal strings in the import section, so a byte search suffices.
    for forbidden in ["socket", "bind", "connect", "pthread_create", "lotus_bus_load_config"] {
        assert!(
            !bytes.windows(forbidden.len()).any(|w| w == forbidden.as_bytes()),
            "entry inversion regressed: wasm module imports `{}` (the socket/thread \
             startup should be gated out of `main` on wasm)",
            forbidden
        );
    }
}

/// End-to-end via the real CLI link path: a build
/// with `CompileTarget::Wasm32` now COMPILES + LINKS the self-contained
/// wasm runtime (arena core + bundled libc) into a runnable `.wasm` (the
/// codegen `link_wasm` step — no manual wasm-ld). The module exports
/// `main`; `--gc-sections` strips the unreachable stdlib. We run `main`
/// and capture its `println` output, asserting the allocating program
/// (struct alloc + field GEP) computes 330 on the wasm32 ABI.
///
/// `main`'s startup still references libc-output + (gated-out) IO/thread
/// syscalls as host imports — those become the JS host surface a proper
/// loader will provide; here we stub them (no-ops; printf captures its
/// format string). Skips (passing) when clang/wasm-ld/node aren't found
/// (link_wasm shells out to clang + wasm-ld).
#[test]
fn wasm_struct_runs_self_contained() {
    let (Some(_clang), Some(_wasm_ld), Some(node)) =
        (tool("clang"), tool("wasm-ld"), tool("node"))
    else {
        eprintln!("SKIP wasm_struct_runs_self_contained: clang/wasm-ld/node not all found");
        return;
    };

    let src = r#"
        type Point { a: Int; b: Int; c: Int; }
        fn struct_sum() -> Int {
            let mut p = Point { a: 0, b: 0, c: 0 };
            let mut i = 1;
            while i <= 10 {
                p.a = p.a + i;
                p.b = p.a * 2;
                p.c = p.a + p.b;
                i = i + 1;
            }
            return p.a + p.b + p.c;   // 330
        }
        fn main() { println("STRUCTSUM=", struct_sum()); }
    "#;
    let wasm = tmp("sc.wasm");
    // The wasm path compiles + links the runtime AND emits a `.mjs` loader.
    build_wasm(src, &wasm);
    let loader = wasm.with_extension("mjs");
    assert!(wasm.exists(), "link_wasm should produce a .wasm");
    assert!(loader.exists(), "link_wasm should emit a .mjs loader beside the .wasm");

    // Run the program through the GENERATED loader (the real CLI artifact):
    // `node sc.mjs` instantiates the module, wires console output, and runs
    // `main`, which prints the struct-computed value via the loader's
    // mini-printf (%lld vararg). Asserts the formatted value reaches stdout.
    let run = Command::new(&node).arg(&loader).output().expect("run node loader");
    let stdout = String::from_utf8_lossy(&run.stdout);
    let _ = std::fs::remove_file(&wasm);
    let _ = std::fs::remove_file(&loader);
    assert!(
        run.status.success() && stdout.contains("STRUCTSUM=330"),
        "self-contained wasm run via the generated loader should print STRUCTSUM=330:\n\
         stdout: {}\nstderr: {}",
        stdout,
        String::from_utf8_lossy(&run.stderr)
    );
}

/// A flow type two owner types track (here two interface owners) records
/// its accepting owner's tracker at accept: the addresses of the owner's
/// buffer and count fields, as the owner's layout places them. On wasm32
/// a pointer is 4 bytes, so the count does not sit 8 bytes past the
/// buffer pointer: a removal that assumed it wrote past the count and
/// corrupted the tracker. Each owner's tracker is empty once its flows
/// complete, over a churn too. `Left` declares no params, the shape
/// where the old removal went wrong.
#[test]
fn wasm_a_flow_two_owner_types_track_leaves_its_owners_tracker() {
    let (Some(_clang), Some(_wasm_ld), Some(node)) =
        (tool("clang"), tool("wasm-ld"), tool("node"))
    else {
        eprintln!("SKIP wasm_a_flow_two_owner_types_track_leaves_its_owners_tracker: toolchain missing");
        return;
    };
    let src = r#"
        target wasm { }
        @ffi("js") fn console_log(msg: String);
        interface Job { fn weight() -> Int; }
        locus Small { fn weight() -> Int { return 3; } run() { } }
        // No params: the tracker sits right after the 4-byte arena
        // pointer, so its count is not 8 bytes past it.
        locus Left {
            accept(c: Job) { }
            release (c: Job) { }
            fn go(n: Int) {
                let mut i = 0;
                while i < n { Small { }; i = i + 1; }
            }
            fn kids() -> Int { return self.children.count; }
        }
        locus Right {
            params { released: Int = 0; }
            accept(c: Job) { }
            release (c: Job) { self.released = self.released + 1; }
            fn go(n: Int) {
                let mut i = 0;
                while i < n { Small { }; i = i + 1; }
            }
            fn kids() -> Int { return self.children.count; }
        }
        fn main() {
            let l = Left { };
            l.go(1);
            let r = Right { };
            r.go(1);
            console_log("once left=" + l.kids() + " right=" + r.kids());
            l.go(2000);
            r.go(2000);
            console_log("churn left=" + l.kids() + " right=" + r.kids() + "/" + r.released);
        }
    "#;
    let wasm = tmp("two_owner_tracker.wasm");
    build_wasm(src, &wasm);
    let loader = wasm.with_extension("mjs");
    let run = Command::new(&node).arg(&loader).output().expect("run node loader");
    let stdout = String::from_utf8_lossy(&run.stdout);
    let _ = std::fs::remove_file(&wasm);
    let _ = std::fs::remove_file(&loader);
    assert!(run.status.success(), "stdout: {stdout}\nstderr: {}", String::from_utf8_lossy(&run.stderr));
    assert!(stdout.contains("once left=0 right=0"), "stdout: {stdout}\nstderr: {}", String::from_utf8_lossy(&run.stderr));
    assert!(stdout.contains("churn left=0 right=0/2001"), "stdout: {stdout}\nstderr: {}", String::from_utf8_lossy(&run.stderr));
}

/// `truncate(n)` with `n` at or past the length changes nothing, on
/// wasm32 too, where `size_t` is 32 bits: an `n` past `UINT32_MAX` used
/// to be narrowed before the comparison and wrap to a small length,
/// emptying the vec and reclaiming its elements.
#[test]
fn wasm_vec_truncate_past_u32_keeps_the_vec() {
    let (Some(_clang), Some(_wasm_ld), Some(node)) =
        (tool("clang"), tool("wasm-ld"), tool("node"))
    else {
        eprintln!("SKIP wasm_vec_truncate_past_u32_keeps_the_vec: toolchain missing");
        return;
    };
    let src = r#"
        target wasm { }
        @ffi("js") fn console_log(msg: String);
        type Msg { s: String = ""; }
        @form(vec) locus V { capacity { heap xs of Msg; } }
        fn main() {
            let v = V { };
            v.push(Msg { s: "a" });
            v.push(Msg { s: "b" });
            v.push(Msg { s: "c" });
            v.truncate(4294967296);
            let last = v.get(2) or Msg { s: "gone" };
            console_log("len=" + v.len() + " last=" + last.s);
            v.truncate(1);
            console_log("len=" + v.len());
        }
    "#;
    let wasm = tmp("vec_truncate_u32.wasm");
    build_wasm(src, &wasm);
    let loader = wasm.with_extension("mjs");
    let run = Command::new(&node).arg(&loader).output().expect("run node loader");
    let stdout = String::from_utf8_lossy(&run.stdout);
    let _ = std::fs::remove_file(&wasm);
    let _ = std::fs::remove_file(&loader);
    assert!(
        stdout.contains("len=3 last=c") && stdout.contains("len=1"),
        "truncate past u32 on wasm32:\nstdout: {}\nstderr: {}",
        stdout,
        String::from_utf8_lossy(&run.stderr)
    );
}


/// GH #2433: under wasm the shim's `fprintf` is inert and `abort()` a
/// trap, so the cap diagnostic goes through the loader's console writer
/// first; a program birthing a third child into a cap of two shows the cap
/// and never the third birth.
#[test]
fn wasm_recognition_cap_overflow_names_the_cap() {
    let (Some(_clang), Some(_wasm_ld), Some(node)) =
        (tool("clang"), tool("wasm-ld"), tool("node"))
    else {
        eprintln!("SKIP wasm_recognition_cap_overflow_names_the_cap: toolchain missing");
        return;
    };
    let src = r#"
        target wasm { }
        locus Leaf {
            params {
                value: Int = 0;
                label: String = "";
            }
            contract {
                expose value: Int;
            }
            birth() { self.label = "leaf " + to_string(self.value); }
        }
        locus Parent : projection recognition(cap=2, fixed_cell) {
            contract { consume value: Int; }
            accept(c: Leaf) { }
            run() {
                let _a = Leaf { value: 1 };
                let _b = Leaf { value: 2 };
                println("two fit");
                let _c = Leaf { value: 3 };
                println("three fit");
            }
        }
        fn main() {
            Parent { };
        }
    "#;
    let wasm = tmp("recpool_cap.wasm");
    build_wasm(src, &wasm);
    let loader = wasm.with_extension("mjs");
    let run = Command::new(&node).arg(&loader).output().expect("run node loader");
    let stdout = String::from_utf8_lossy(&run.stdout);
    let stderr = String::from_utf8_lossy(&run.stderr);
    let _ = std::fs::remove_file(&wasm);
    let _ = std::fs::remove_file(&loader);
    assert!(!run.status.success(), "the third birth traps the module:\nstdout: {stdout}\nstderr: {stderr}");
    assert!(
        stdout.contains("two fit") && !stdout.contains("three fit") && stdout.contains("cap = 2"),
        "the cap is named on the console before the trap:\nstdout: {stdout}\nstderr: {stderr}"
    );
}
