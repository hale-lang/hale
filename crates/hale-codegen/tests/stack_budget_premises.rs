//! The premises `@budget(stack_bytes)` rests on (#326).
//!
//! The estimator is 32 bytes of call overhead, 8 per parameter, 8 per
//! local — except an array local, charged its declared extent.
//! Whether that is sound has nothing to do with the arithmetic and
//! everything to do with a fact about Hale's memory model:
//!
//!     ALMOST NOTHING IS ON THE STACK.
//!
//! Structs and string/bytes buffers are arena-allocated, so a local is
//! a pointer and 8 bytes is close to *correct* for the scalars that
//! remain. The same estimator in C would be wrong by orders of
//! magnitude — a `char buf[65536]` local is 8 bytes to this model and
//! 64 KiB to the machine.
//!
//! That premise is load-bearing and invisible. If a shape ever became
//! stack-allocated — for performance, for a new backend, for wasm —
//! the estimate would silently under-count by the size of that shape,
//! and every `@budget(stack_bytes)` certificate in the tree would
//! quietly become wrong. Nothing would fail; the numbers would just
//! stop meaning anything.
//!
//! Which is exactly what GH #767 did to fixed arrays: a non-escaping
//! `[c; N]` bound to a `let` is a frame slot now, up to 8 KiB per fn.
//! The estimator was corrected in the same change to charge an array
//! its declared extent, so the two halves are pinned together here —
//! the shapes that are still NOT on the stack, and the one that is,
//! with the estimate that has to cover it.
//!
//! So the premise is pinned here rather than assumed. These tests do
//! not check the budget arithmetic (that has its own tests) — they
//! check the fact the arithmetic depends on.
//!
//! What they deliberately do NOT establish: that the estimate bounds
//! actual machine stack. It does not, and cannot. Register spills are
//! invisible to any source-level model, and at `-O3` with
//! `target-cpu=native` a spilled AVX-512 register is 64 bytes against
//! a model whose unit is 8. See spec/verification.md for the full
//! statement; settling that needs post-codegen measurement
//! (`.stack_sizes`), which is not wired up.

#[path = "../../hale-types/tests/support/entries.rs"]
mod entries;

#[path = "support/harness.rs"]
mod harness;

/// Emit pre-optimization IR for a program and return it.
fn ir_for(name: &str, src: &str) -> String {
    let bin = harness::unique_bin(&format!(
        "hale_stackprem_{}_{}",
        name,
        std::process::id()
    ));
    let ir = harness::build_source_ir_text(src, &bin).expect("build");
    let _ = std::fs::remove_file(&bin);
    ir
}

/// Stack bytes an `alloca` reserves, when that is statically
/// obvious. Only the TYPE position is parsed — matching digits
/// anywhere in the line picks up SSA names (`%req96`) and `align 8`,
/// which is how the first version of this test reported a String
/// local as a 96-byte stack buffer.
///
/// Handles the two shapes that matter: `alloca [N x T]` and
/// `alloca T, i64 N`. Anything else counts as small, which is the
/// safe direction for a premise check — a missed shape shows up as a
/// passing test, not a false alarm, and the budget arithmetic has its
/// own coverage.
fn alloca_extent(line: &str) -> usize {
    let Some(rest) = line.split_once("alloca ").map(|(_, r)| r) else {
        return 0;
    };
    let rest = rest.trim();
    // `[4096 x i64]`
    if let Some(inner) = rest.strip_prefix('[') {
        if let Some((n, _)) = inner.split_once(" x ") {
            return n.trim().parse::<usize>().unwrap_or(0);
        }
    }
    // An aggregate type contains its own commas — `{ i64, i64 }` was
    // matching the explicit-count branch below and reporting its
    // alignment as a size. Only a SIMPLE type can carry a count. An
    // aggregate holding an array (`{ i64, [4096 x { ptr, ptr, i1 }] }`,
    // a `bounded` list's storage, GH #2395) is as big as that array.
    if rest.starts_with('{') || rest.starts_with('<') {
        if let Some((_, inner)) = rest.split_once('[') {
            if let Some((n, _)) = inner.split_once(" x ") {
                return n.trim().parse::<usize>().unwrap_or(0);
            }
        }
        return 0;
    }
    // `i8, i64 65536, align 16`
    if let Some((_, count)) = rest.split_once(", i64 ") {
        return count
            .split(|c: char| !c.is_ascii_digit())
            .find(|s| !s.is_empty())
            .and_then(|s| s.parse::<usize>().ok())
            .unwrap_or(0);
    }
    0
}

/// An `alloca %type.Held` names a type the module defines
/// (`%type.Held = type { { i64, [4096 x ptr] } }`, GH #2395): its extent
/// is the definition's.
fn named_alloca_extent(ir: &str, line: &str) -> usize {
    let Some(rest) = line.split_once("alloca %").map(|(_, r)| r) else {
        return 0;
    };
    let name: String = rest.chars().take_while(|c| !c.is_whitespace() && *c != ',').collect();
    let def_prefix = format!("%{name} = type ");
    ir.lines()
        .find_map(|l| l.strip_prefix(&def_prefix))
        .map(|body| alloca_extent(&format!("alloca {body}")))
        .unwrap_or(0)
}

fn big_allocas(ir: &str, min_elems: usize) -> Vec<String> {
    ir.lines()
        .filter(|l| l.contains("alloca"))
        .filter(|l| alloca_extent(l).max(named_alloca_extent(ir, l)) > min_elems)
        .map(|l| l.trim().to_string())
        .collect()
}

/// THE premise, post-#767: a fixed-size array local past the 8 KiB
/// per-fn stack cap must not become a stack allocation. `[Int; 4096]`
/// is 32 KiB — it stays in the arena, and a coroutine stack
/// (`LOTUS_CORO_STACK_BYTES`, 64 KiB) stays intact.
#[test]
fn a_large_array_local_is_not_on_the_stack() {
    let ir = ir_for(
        "array",
        "@budget(stack_bytes = 64)\n\
         fn big(n: Int) -> Int {\n\
             let mut buf: [Int; 4096] = [0; 4096];\n\
             let mut i = 0;\n\
             while i < 4096 { buf[i] = i * n; i = i + 1; }\n\
             return buf[n];\n\
         }\n\
         fn main() { println(big(3)); }",
    );
    let big = big_allocas(&ir, 1024);
    assert!(
        big.is_empty(),
        "a [Int; 4096] local became a stack allocation. That is 32 KiB \
         of a 64 KiB coroutine stack for one local — see \
         STACK_ARRAY_MAX_BYTES in hale-codegen and spec/memory.md \
         § Non-escaping fixed arrays. Offending alloca(s):\n{}",
        big.join("\n")
    );
}

/// The other half of the #767 premise: the array that IS on the frame
/// has to be visible to the estimate, or a `@budget(stack_bytes)`
/// certificate over it means nothing. `[Int; 1024]` is 8 KiB — a frame
/// slot now — so a 64-byte budget must be REJECTED, not silently
/// satisfied by charging the local 8 bytes.
#[test]
fn an_array_on_the_frame_is_charged_by_the_estimator() {
    let src = "@budget(stack_bytes = 64)\n\
               fn tbl(n: Int) -> Int {\n\
                   let t: [Int; 1024] = [0; 1024];\n\
                   return t[0] + n;\n\
               }\n\
               fn main() { println(tbl(3)); }";
    // The premise: it really is on the frame.
    let ir = ir_for("charged", src);
    assert!(
        ir.contains("alloca [1024 x i64]"),
        "expected the 8 KiB table to be a frame slot (GH #767)"
    );
    // And the estimate covers it.
    let program = hale_syntax::parse_source(src).expect("parse");
    let ds: Vec<String> = entries::check_program(&program)
        .into_iter()
        .map(|d| d.message)
        .collect();
    assert!(
        ds.iter().any(|m| m.contains("budget exceeded")
            && m.contains("stack_bytes")),
        "an 8 KiB frame table under a 64-byte stack budget must be \
         rejected — if the estimator still charges 8 bytes for an \
         array local, every stack_bytes certificate over one is \
         wrong: {:?}",
        ds
    );
}

/// Same premise for a wide struct: the estimator charges 8 for the
/// local regardless of the struct's size.
#[test]
fn a_wide_struct_local_is_not_on_the_stack() {
    let ir = ir_for(
        "struct",
        "type Wide {\n\
             a: Int; b: Int; c: Int; d: Int; e: Int; f: Int;\n\
             g: Int; h: Int; i: Int; j: Int; k: Int; l: Int;\n\
         }\n\
         @budget(stack_bytes = 64)\n\
         fn mk(n: Int) -> Int {\n\
             let w = Wide { a: n, b: n, c: n, d: n, e: n, f: n,\n\
                            g: n, h: n, i: n, j: n, k: n, l: n };\n\
             return w.a + w.l;\n\
         }\n\
         fn main() { println(mk(2)); }",
    );
    let big = big_allocas(&ir, 64);
    assert!(
        big.is_empty(),
        "a wide struct local became a stack allocation; the estimator \
         charges 8 bytes for it regardless of width:\n{}",
        big.join("\n")
    );
}

/// A String local is a pointer — the buffer is arena/heap. The
/// estimator's `Bytes/String local carries a pointer` comment is the
/// claim; this is the check.
#[test]
fn a_string_local_is_a_pointer() {
    let ir = ir_for(
        "string",
        "@budget(stack_bytes = 64)\n\
         fn s(n: Int) -> Int {\n\
             let t = \"abcdefghijklmnopqrstuvwxyz\";\n\
             return std::str::index_of(t, \"z\") + n;\n\
         }\n\
         fn main() { println(s(1)); }",
    );
    let big = big_allocas(&ir, 64);
    assert!(
        big.is_empty(),
        "a String local put its buffer on the stack:\n{}",
        big.join("\n")
    );
}

/// The budget must still FIRE — a premise test that passed because
/// the analysis had been disabled would be worthless.
#[test]
fn the_budget_still_rejects_an_over_deep_chain() {
    let src = "@budget(stack_bytes = 8)\n\
               fn a(n: Int) -> Int { let x = n; return b(x); }\n\
               fn b(n: Int) -> Int { let y = n; return y; }\n\
               fn main() { println(a(1)); }";
    let program = hale_syntax::parse_source(src).expect("parse");
    let ds: Vec<String> = entries::check_program(&program)
        .into_iter()
        .map(|d| d.message)
        .collect();
    assert!(
        ds.iter().any(|m| m.contains("budget exceeded")
            && m.contains("stack_bytes")),
        "an 8-byte budget over a two-frame chain must be rejected — \
         if this stops firing the premise tests above are guarding \
         nothing: {:?}",
        ds
    );
}

/// Negative control for the detector itself.
///
/// The three tests above pass by finding NO large alloca, so they are
/// only as good as `alloca_extent`. The first version of it matched
/// digits anywhere in the line and read `%req96` as a 96-byte buffer —
/// a detector that cried wolf. Overcorrecting to one that never fires
/// would be worse: every premise test would pass forever and guard
/// nothing.
#[test]
fn the_detector_recognises_a_stack_buffer() {
    assert_eq!(
        alloca_extent("  %buf = alloca [4096 x i64], align 8"),
        4096,
        "the `[N x T]` shape must be measured"
    );
    assert_eq!(
        alloca_extent("  %b = alloca i8, i64 65536, align 16"),
        65536,
        "the explicit-count shape must be measured"
    );
    // ...and must NOT fire on an ordinary scalar slot whose SSA name
    // or alignment happens to contain a large number.
    assert_eq!(
        alloca_extent("  %req96 = alloca { i64, i64 }, align 8"),
        0,
        "an SSA name is not a size"
    );
    assert_eq!(
        alloca_extent("  %x = alloca i64, align 8"),
        0,
        "a scalar slot is not a buffer"
    );
    assert!(
        !big_allocas("  %buf = alloca [4096 x i64], align 8", 1024)
            .is_empty(),
        "big_allocas must report a genuine 4096-element buffer"
    );
}

/// `Store.renew` over a `bounded[Row; cap]` place: a walk of the list it
/// owns and an assignment of the new list to the field, the shape of a
/// data plane's row renewal.
fn bounded_program(cap: usize) -> String {
    format!(
        "type Row {{ id: String = \"\"; key: String = \"\"; present: Bool = false; }}\n\
         type Held {{ rows: bounded[Row; {cap}]; }}\n\
         locus Store {{\n\
             params {{ rows: Held = Held {{ }}; }}\n\
             @bounded_by(self.rows)\n\
             fn renew(row: Row) -> Row {{\n\
                 let mut next = Held {{ }};\n\
                 let mut out = Row {{ }};\n\
                 for held in self.rows.rows {{\n\
                     if held.key == row.key {{ out = held; }}\n\
                     next.rows.push(held) or discard;\n\
                 }}\n\
                 if !out.present {{ out = row; out.present = true; next.rows.push(out) or discard; }}\n\
                 self.rows = next;\n\
                 return out;\n\
             }}\n\
         }}\n\
         main locus App {{\n\
             params {{ store: Store = Store {{ }}; }}\n\
             run() {{ let r = self.store.renew(Row {{ id: \"r\", key: \"k\" }}); println(r.id); }}\n\
         }}\n\
         fn main() {{ App {{ }}; }}"
    )
}

/// GH #2395: the frame copies the compiler makes of a `bounded` list (the
/// walk of an owned place's list, the old list on a locus place's
/// assignment) take the arena past the same cap. `bounded[Row; 4096]` of
/// a three-field row is about 98 KiB of storage; as a frame slot it
/// overran a 64 KiB coroutine stack into the heap.
#[test]
fn a_large_bounded_snapshot_is_not_on_the_stack() {
    let ir = ir_for("bounded", &bounded_program(4096));
    let big = big_allocas(&ir, 1024);
    assert!(
        big.is_empty(),
        "a bounded list's frame copy became a stack allocation past the cap:\n{}",
        big.join("\n")
    );
}

/// The detector sees a `bounded` storage's shape and a named record type's
/// definition (GH #2395), and still not a plain aggregate's alignment.
#[test]
fn the_detector_recognises_a_bounded_storage() {
    assert_eq!(alloca_extent("  %snap = alloca { i64, [4096 x { ptr, ptr, i1 }] }, align 8"), 4096);
    assert_eq!(alloca_extent("  %s = alloca { i64, i64 }, align 8"), 0);
    let ir = "%type.Held = type { { i64, [4096 x ptr] } }\n%type.Row = type { ptr, ptr, i1 }\n";
    assert_eq!(named_alloca_extent(ir, "  %snap = alloca %type.Held, align 8"), 4096);
    assert_eq!(named_alloca_extent(ir, "  %r = alloca %type.Row, align 8"), 0);
}

/// The cap is the fn's, not the copy's (GH #2395 review): with a
/// capacity of 640 each copy is about 5 KiB and fits alone, and three of
/// them would be 15 KiB of frame. Only what fits under 8 KiB in total
/// stays a frame slot; the rest take the arena.
#[test]
fn frame_copies_share_the_fn_cap() {
    let ir = ir_for(
        "bounded640",
        &bounded_program(640),
    );
    let renew: String = ir
        .lines()
        .skip_while(|l| !(l.starts_with("define ") && l.contains("Store") && l.contains("renew")))
        .take_while(|l| !l.starts_with('}'))
        .collect::<Vec<_>>()
        .join("\n");
    assert!(!renew.is_empty(), "Store.renew is in the IR");
    let copies: Vec<&str> = renew
        .lines()
        .filter(|l| l.contains("alloca") && (l.contains("for.bounded.owned") || l.contains("self_field.snap") || l.contains("self_field.old_snap")))
        .filter(|l| alloca_extent(l).max(named_alloca_extent(&ir, l)) >= 640)
        .collect();
    assert!(
        copies.len() <= 1,
        "frame copies that fit alone still share the fn's 8 KiB cap; {} are stack slots:\n{}",
        copies.len(),
        copies.join("\n")
    );
}
