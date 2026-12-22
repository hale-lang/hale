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
        if !should_pass {
            assert!(err.contains("Artifact.lean"), "{out} {err}");
        }
    };
    check(&original, "-1", true);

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
