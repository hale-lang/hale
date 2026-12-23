//! The runtime's caller-arena setter is followed one instruction at a
//! time, not compared with a fixed byte sequence. An equivalent encoding
//! of the linked Wasm function still checks. One that stores a single
//! byte does not.
use super::*;

/// Every body of the form `i32.const 0; local.get 0; i32.store align=2
/// offset=N; end` with no locals, as its start and the position of the
/// closing `end`. The runtime has several setters of this shape.
fn setter_bodies(bytes: &[u8]) -> Vec<(usize, usize)> {
    let head = [0x00, 0x41, 0x00, 0x20, 0x00, 0x36, 0x02];
    let mut found = Vec::new();
    for at in 0..bytes.len().saturating_sub(head.len() + 2) {
        if bytes[at..at + head.len()] != head {
            continue;
        }
        let mut end = at + head.len();
        while end < bytes.len() && bytes[end] & 0x80 != 0 {
            end += 1;
        }
        end += 1;
        if end < bytes.len() && bytes[end] == 0x0b {
            found.push((at, end));
        }
    }
    found
}

#[test]
fn wasm_setter_is_followed_not_matched() {
    if lake().is_none()
        || std::process::Command::new("wasm-ld")
            .arg("--version")
            .output()
            .is_err()
    {
        eprintln!("SKIP: lake or wasm-ld unavailable");
        return;
    }
    let dir = fixture("ledger.hl", "wasm-setter");
    let module = dir.join("app.wasm");
    let (code, out, err) = run(
        &["build", "main.hl", "--target", "wasm32", "-o", "app.wasm"],
        &dir,
    );
    assert_eq!(code, 0, "{out} {err}");
    let verify = || {
        run(
            &[
                "verify",
                "main.hl",
                "--target",
                "wasm32",
                "--lean",
                "pkg",
                "--lean-derive",
                "--lean-artifact",
                "app.wasm",
                "--check-lean",
                "pkg",
            ],
            &dir,
        )
    };
    let original = fs::read(&module).unwrap();
    let bodies = setter_bodies(&original);
    assert!(!bodies.is_empty());

    // Move each address from the store's offset into the constant:
    // `i32.const N; local.get 0; i32.store align=2 offset=0; end`. The
    // body keeps its length and its meaning.
    let mut same = original.clone();
    for &(at, end) in &bodies {
        let address = &original[at + 7..end];
        // The bytes also read as a non-negative signed constant.
        assert!(*address.last().unwrap() < 0x40);
        let mut body = vec![0x00, 0x41];
        body.extend(address);
        body.extend([0x20, 0x00, 0x36, 0x02, 0x00, 0x0b]);
        same[at..=end].copy_from_slice(&body);
    }
    assert_ne!(same, original);
    fs::write(&module, &same).unwrap();
    let (code, out, err) = verify();
    assert_eq!(code, 0, "{out} {err}");
    let a = &manifest(&dir)["artifact"];
    let method = a["entries"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["abi"] == "hale-receiver")
        .unwrap();
    assert_eq!(method["runtime"]["evidence"], "instruction-semantics");

    assert_eq!(method["runtime"]["execution"], "arenaSlot_runs");
    check_examples(&dir, "wasm-setter");

    // `i32.store8` writes one byte of the caller arena.
    let mut narrow = original.clone();
    for &(at, _) in &bodies {
        narrow[at + 5] = 0x3a;
    }
    fs::write(&module, &narrow).unwrap();
    let (code, out, err) = verify();
    assert_ne!(code, 0, "{out} {err}");

    // The operands the other way round store a constant through the
    // parameter.
    let mut swapped = original.clone();
    for &(at, _) in &bodies {
        swapped[at + 1..at + 5].copy_from_slice(&[0x20, 0x00, 0x41, 0x00]);
    }
    fs::write(&module, &swapped).unwrap();
    let (code, out, err) = verify();
    assert_ne!(code, 0, "{out} {err}");
}
