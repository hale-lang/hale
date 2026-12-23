//! A valid command image may have the right private entry but a
//! different observable output. Keep each changed module executable.
use super::*;

fn number(bytes: &[u8], p: &mut usize) -> usize {
    let mut n = 0;
    for shift in (0..35).step_by(7) {
        let byte = bytes[*p];
        *p += 1;
        n |= usize::from(byte & 127) << shift;
        if byte < 128 {
            return n;
        }
    }
    panic!("expected a Wasm index");
}

fn emit(mut n: usize, out: &mut Vec<u8>) {
    while n >= 128 {
        out.push((n as u8 & 127) | 128);
        n >>= 7;
    }
    out.push(n as u8);
}

// Reframe the function and section lengths. Preserve the private
// definition and the original data segment in both test images.
fn rewrite(module: &[u8], index: usize, f: impl FnOnce(&mut Vec<u8>)) -> Vec<u8> {
    let mut p = 8;
    while module[p] != 10 {
        p += 1;
        let n = number(module, &mut p);
        p += n;
    }
    p += 1;
    let mut out = module[..p].to_vec();
    let size = number(module, &mut p);
    let start = p;
    let count = number(module, &mut p);
    assert!(index < count);
    for _ in 0..index {
        let n = number(module, &mut p);
        p += n;
    }
    let mut section = module[start..p].to_vec();
    let n = number(module, &mut p);
    let mut body = module[p..p + n].to_vec();
    f(&mut body);
    emit(body.len(), &mut section);
    section.extend(body);
    section.extend(&module[p + n..start + size]);
    emit(section.len(), &mut out);
    out.extend(section);
    out.extend(&module[start + size..]);
    out
}

// The command profile has one imported function, so definition zero
// is at function index one. Resolve the wrapper by its public export.
fn main_wrapper(bytes: &[u8]) -> usize {
    let mut p = 8;
    while bytes[p] != 7 {
        p += 1;
        let n = number(bytes, &mut p);
        p += n;
    }
    p += 1;
    let _size = number(bytes, &mut p);
    for _ in 0..number(bytes, &mut p) {
        let len = number(bytes, &mut p);
        let name = &bytes[p..p + len];
        p += len;
        let kind = bytes[p];
        p += 1;
        let index = number(bytes, &mut p);
        if name == b"main" && kind == 0 {
            return index - 1;
        }
    }
    panic!("missing command export");
}

#[test]
fn replay_rejects_constructor_writes_and_print_result_branches() {
    if lake().is_none()
        || std::process::Command::new("wasm-ld")
            .arg("--version")
            .output()
            .is_err()
    {
        return;
    }
    let dir = fixture("recurrence.hl", "command-replay");
    let source = dir.join("main.hl");
    let src = fs::read_to_string(&source)
        .unwrap()
        .replace("units(5, 3, 2)", "units(5, 3, -16)");
    fs::write(source, src).unwrap();
    let module = "app.wasm";
    let (code, out, err) = run(
        &["build", "main.hl", "--target", "wasm32", "-o", module],
        &dir,
    );
    assert_eq!(code, 0, "{out} {err}");
    let path = dir.join(module);
    let original = fs::read(&path).unwrap();
    let check = |image: &[u8], output: &str, should_pass: bool| {
        fs::write(&path, image).unwrap();
        check_application_run(&dir, module, Some("app.mjs"), output);
        let (code, out, err) = run(
            &[
                "verify",
                "main.hl",
                "--target",
                "wasm32",
                "--lean",
                "pkg",
                "--lean-derive",
                "--lean-artifact",
                module,
                "--check-lean",
                "pkg",
            ],
            &dir,
        );
        assert_eq!(code == 0, should_pass, "{out} {err}");
        if should_pass {
            let m = manifest(&dir);
            assert_eq!(m["artifact"]["command"]["prints"], "command_prints");
            let proof = fs::read_to_string(dir.join("pkg/Artifact.lean")).unwrap();
            assert!(proof.contains("HaleIR.PrintsWord HaleWasm.stdout HaleWasm.status"));
        } else {
            assert!(err.contains("Artifact.lean"), "{out} {err}");
        }
    };
    check(&original, "-1", true);
    check_examples(&dir, "wasm-print");

    // Spill argv to a local before running the constructors and the
    // result to a different local afterwards. Both are i32.
    let wrapper = main_wrapper(&original);
    let moved = rewrite(&original, wrapper, |body| {
        assert_eq!(body[0], 0);
        let arg = body.windows(2).position(|w| w == [0x20, 1]).unwrap();
        body[arg + 1] = 2;
        body.splice(0..1, [1, 2, 127, 0x20, 1, 0x21, 2]);
        let end = body.len() - 1;
        body.splice(end..end, [0x21, 3, 0x20, 3]);
    });
    // The command can also spill to an additional i64 local. Place
    // the new group after the i32 locals so their indices stay fixed.
    let moved = rewrite(&moved, 2, |body| {
        assert_eq!(body[0], 1);
        let mut p = 1;
        let count = number(body, &mut p);
        assert_eq!(body[p], 127);
        body[0] = 2;
        let mut extra = vec![1, 126, 0x42, 0, 0x21];
        emit(2 + count, &mut extra);
        body.splice(p + 1..p + 1, extra);
    });
    check(&moved, "-1", true);

    // Both arguments are zero on this host. The observation is also
    // unchanged if the implementation's exit code is discarded. The
    // forwarding obligation must distinguish both edits.
    let swapped = rewrite(&original, wrapper, |body| {
        let i = body.windows(4).position(|w| w == [32, 0, 32, 1]).unwrap();
        body.swap(i + 1, i + 3);
    });
    check(&swapped, "-1", false);
    let replaced = rewrite(&original, wrapper, |body| {
        let end = body.len() - 1;
        body.splice(end..end, [0x1a, 0x20, 0]);
    });
    check(&replaced, "-1", false);

    // Capture the complete printf call in main, including the operands.
    let mut fmt = 0;
    let second = rewrite(&original, 2, |body| {
        let call = [0x10, 0x80, 0x80, 0x80, 0x80, 0, 0x1a];
        let end = body.windows(call.len()).position(|w| w == call).unwrap() + call.len();
        let start = body[..end].iter().rposition(|b| *b == 0x23).unwrap();
        let mut p = start + 1;
        assert_eq!(number(body, &mut p), 1);
        assert_eq!(body[p], 0x22);
        p += 1;
        let _ = number(body, &mut p);
        assert_eq!(body[p], 0x41);
        p += 1;
        fmt = number(body, &mut p);
        assert_eq!(body[p], 0x6a);
        // The loader returns zero. The fallthrough prints a second line.
        let mut block = vec![2, 64];
        block.extend(&body[start..end - 1]);
        block.extend([0x0d, 0]);
        block.extend(&body[start..end]);
        block.push(0x0b);
        body.splice(start..end, block);
    });
    check(&second, "-1\n-1", false);

    // Rewrite 'd' to 'u' after loading the active data. The next
    // constructor calls still run and the data section is unchanged.
    let unsigned = rewrite(&original, 0, |body| {
        assert_eq!(body[0], 0);
        let mut store = vec![0x41, 0, 0x41, 0xf5, 0, 0x3a, 0];
        emit(fmt + 3, &mut store);
        body.splice(1..1, store);
    });
    check(&unsigned, "18446744073709551615", false);
}
