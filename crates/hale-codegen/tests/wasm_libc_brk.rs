//! The wasm32 bundled libc's bump allocator places a block by
//! `lotus_wasm_brk_end` (`runtime/wasm/lotus_wasm_libc.c`). Its boundary
//! arithmetic is checked here without a full wasm32 heap: the block between
//! the file's `BEGIN`/`END lotus_wasm_brk_end` markers is compiled natively
//! with a driver that asks it the edge cases (#2302 review): the alignment
//! carrying the break past 4 GiB, an end of exactly 2^32, a request past the
//! address space, and the ordinary placements below them.

use std::process::Command;

#[path = "support/harness.rs"]
mod harness;

const LIBC: &str = include_str!("../runtime/wasm/lotus_wasm_libc.c");

fn block() -> &'static str {
    let begin = LIBC.find("/* BEGIN lotus_wasm_brk_end").expect("the BEGIN marker");
    let end = LIBC.find("/* END lotus_wasm_brk_end */").expect("the END marker");
    &LIBC[begin..end]
}

#[test]
fn the_wasm32_break_never_wraps_past_four_gib() {
    let cc = ["clang", "cc"].into_iter().find(|c| Command::new(c).arg("--version").output().is_ok());
    let Some(cc) = cc else {
        eprintln!("SKIP: no C compiler");
        return;
    };
    let bin = harness::unique_bin("wasm_libc_brk");
    let src = bin.with_extension("c");
    std::fs::write(
        &src,
        format!(
            r#"#include <stdio.h>
typedef unsigned long long lotus_u64;
{block}
static int fail = 0;
static void want(lotus_u64 brk, lotus_u64 n, lotus_u64 end, lotus_u64 start) {{
    lotus_u64 s = 0xdead;
    lotus_u64 e = lotus_wasm_brk_end(brk, n, &s);
    if (e != end || (end != 0 && s != start)) {{
        printf("brk %llx n %llx: end %llx start %llx, want end %llx start %llx\n", brk, n, e, s, end, start);
        fail = 1;
    }}
}}
int main(void) {{
    want(0x10, 1, 0x11, 0x10);                 /* aligned already */
    want(0x11, 1, 0x21, 0x20);                 /* rounded up to 16 */
    want(0xFFFFFF00ull, 0xF0, 0xFFFFFFF0ull, 0xFFFFFF00ull); /* just below 4 GiB */
    want(0xFFFFFF00ull, 0x100, 0, 0);          /* an end of exactly 2^32 */
    want(0xFFFFFFF1ull, 0, 0, 0);              /* the alignment alone reaches 2^32 */
    want(0x1000, 0xFFFFFFFFull, 0, 0);         /* a request past the address space */
    want(0x04000000ull, 0xF0000000ull, 0xF4000000ull, 0x04000000ull); /* large, still inside */
    return fail;
}}
"#,
            block = block()
        ),
    )
    .unwrap();
    let built = Command::new(cc).arg("-o").arg(&bin).arg(&src).output().expect("cc runs");
    assert!(built.status.success(), "{}", String::from_utf8_lossy(&built.stderr));
    let run = Command::new(&bin).output().expect("the driver runs");
    let _ = std::fs::remove_file(&src);
    let _ = std::fs::remove_file(&bin);
    assert!(run.status.success(), "{}", String::from_utf8_lossy(&run.stdout));
}
