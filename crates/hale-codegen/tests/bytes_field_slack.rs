//! A `Bytes` a long-lived locus keeps and replaces with payloads of
//! varying length is reclaimed whole: the arena stops growing once every
//! length has been seen (downstream handoff: an RSS that grew about 45 MB
//! an hour, about 500 bytes a replace).
//!
//! A String's blocks have come from size classes since GH #1490; a
//! Bytes' were retired at their value's length through the general
//! freelist, so a block reused for a shorter payload lost its slack for
//! good. Each shape keeps the value in a different place: a field, a
//! field of a struct field, a struct replaced whole, a map's cell, a vec's
//! element, and a String field beside it, which shares its class lists.
//!
//! Each program warms every length, dumps arena residency, runs to 60,000
//! cycles and dumps again: the arena that keeps the value must have used
//! the same bytes at both points. The value is read back every cycle, and
//! the same program under AddressSanitizer checks that no reclaimed block
//! is still read.

use std::process::Command;

#[path = "support/harness.rs"]
mod harness;
#[path = "support/build.rs"]
mod build_opts;

/// The bytes used in the arena labelled `label`, per residency dump.
fn arena_used(stderr: &str, label: &str) -> Vec<u64> {
    let tag = format!("label={label}]");
    stderr
        .lines()
        .filter(|l| l.contains(&tag))
        .map(|l| {
            l.split_whitespace()
                .find_map(|w| w.strip_prefix("used="))
                .and_then(|v| v.parse().ok())
                .expect("a residency row carries used=N")
        })
        .collect()
}

/// `store` puts the cycle's payload `v` where the locus keeps it, `read`
/// is the expression that reads it back; `late` is the last cycle.
fn program(store: &str, read: &str, late: u32) -> String {
    format!(
        r#"
        type Frame {{ data: Bytes = b""; subject: String = ""; }}
        type Row {{ k: Int = 0; data: Bytes = b""; }}
        type Outer {{ frame: Frame = Frame {{ }}; n: Int = 0; }}
        type Ev = enum {{ Idle, Text(String), Raw(Bytes) }};
        fn raw_of(e: Ev) -> Bytes {{
            return match e {{ Ev::Raw(b) -> b, Ev::Text(t) -> std::bytes::from_string(t), Ev::Idle -> b"" }};
        }}
        @form(hashmap) locus M {{ capacity {{ pool cells of Row indexed_by k; }} }}
        @form(vec) locus V {{ capacity {{ heap items of Frame; }} }}
        fn size(i: Int) -> Int {{
            let k = i % 14;
            if k == 0 {{ return 2800 + (i / 14) % 7; }}
            return 560 + k * 23 + (i * 31) % 5;
        }}
        locus H {{
            params {{
                b: Bytes = b""; s: String = ""; f: Frame = Frame {{ }};
                m: M = M {{ }}; v: V = V {{ }}; bad: Int = 0;
                o: Outer = Outer {{ }}; e: Ev = Ev::Idle;
                xs: bounded[Frame; 4];
            }}
            fn begin() {{ self.v.push(Frame {{ }}); self.xs.push(Frame {{ }}) or discard; }}
            fn step(i: Int) {{
                let text = std::str::repeat(to_string(i % 10), size(i));
                let v = std::bytes::from_string(text);
                {store}
            }}
            fn check(i: Int) {{
                let got = {read};
                let want = std::str::repeat(to_string(i % 10), size(i));
                if std::str::from_bytes(got) != want {{ self.bad = self.bad + 1; }}
            }}
        }}
        fn main() {{
            let h = H {{ }};
            h.begin();
            let mut i = 0;
            while i < 2000 {{ h.step(i); h.check(i); i = i + 1; }}
            let _warm = std::process::dump_arena_residency();
            while i < {late} {{ h.step(i); h.check(i); i = i + 1; }}
            let _late = std::process::dump_arena_residency();
            println("bad=", to_string(h.bad));
        }}
        "#
    )
}

fn assert_flat(name: &str, label: &str, store: &str, read: &str) {
    let bin = harness::unique_bin(&format!("hale_bytes_field_slack_{name}"));
    build_opts::build_source(&program(store, read, 60000), &bin, &build_opts::options())
        .expect("build");
    let out = Command::new(&bin).env("LOTUS_ARENA_RESIDENCY", "1").output().expect("run");
    let _ = std::fs::remove_file(&bin);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{name}: non-zero {:?}; stderr: {stderr}", out.status);
    assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "bad=0", "{name}: read back");
    let used = arena_used(&stderr, label);
    assert!(used.len() >= 2, "{name}: expected two residency dumps; stderr: {stderr}");
    assert_eq!(
        used[0], used[1],
        "{name}: {label}'s arena grew between 2,000 and 60,000 replaces; stderr: {stderr}"
    );
}

const FIELD: (&str, &str) = ("self.b = v;", "self.b");
const STRUCT_FIELD: (&str, &str) = ("self.f.data = v;", "self.f.data");
const WHOLE_STRUCT: (&str, &str) =
    (r#"self.f = Frame { data: v, subject: text };"#, "self.f.data");
const CELL: (&str, &str) =
    ("self.m.set(Row { k: 1, data: v });", "(self.m.get(1) or Row { }).data");
const ELEMENT: (&str, &str) =
    ("self.v.set(0, Frame { data: v }) or discard;", "(self.v.get(0) or Frame { }).data");
/// The String takes the block the Bytes gave back and the other way
/// round, the two of one class in turn.
const BESIDE_A_STRING: (&str, &str) = (
    r#"if i % 2 == 0 { self.s = ""; self.b = v; } else { self.b = b""; self.s = text; self.b = v; }"#,
    "self.b",
);

#[test]
fn a_bytes_field_of_varying_length_is_flat() {
    assert_flat("field", "H", FIELD.0, FIELD.1);
}

#[test]
fn a_bytes_field_of_a_struct_field_is_flat() {
    assert_flat("struct_field", "H", STRUCT_FIELD.0, STRUCT_FIELD.1);
}

#[test]
fn a_struct_replaced_whole_is_flat() {
    assert_flat("whole_struct", "H", WHOLE_STRUCT.0, WHOLE_STRUCT.1);
}

#[test]
fn a_map_cells_bytes_are_flat() {
    assert_flat("cell", "M", CELL.0, CELL.1);
}

#[test]
fn a_vec_elements_bytes_are_flat() {
    assert_flat("element", "V", ELEMENT.0, ELEMENT.1);
}

#[test]
fn a_bytes_field_beside_a_string_field_is_flat() {
    assert_flat("beside_a_string", "H", BESIDE_A_STRING.0, BESIDE_A_STRING.1);
}

/// A field cleared before each write (#2517 review): every value is stored
/// over a literal, so the store that begins the scheme is the clear's.
const CLEARED: (&str, &str) =
    (r#"self.b = b""; let w = std::bytes::from_string(text); self.b = w;"#, "self.b");
const CLEARED_STRING: (&str, &str) =
    (r#"self.s = ""; self.s = text;"#, "std::bytes::from_string(self.s)");

/// A value in a record nested inside the replaced one, and a payload enum's
/// (GH #2516): the walk that retires a nested block begins the scheme too.
const NESTED: (&str, &str) =
    (r#"self.o = Outer { frame: Frame { data: v }, n: i };"#, "self.o.frame.data");
const NESTED_STRING: (&str, &str) = (
    r#"self.o = Outer { frame: Frame { subject: text }, n: i };"#,
    "std::bytes::from_string(self.o.frame.subject)",
);
/// A record read out of a locus's list, one field written, set back (a
/// downstream handoff's node: the field written held a String of the
/// element's own, which the write used to overwrite in the element's
/// block, so the `set` that retired the element never reached it).
const SET_BACK: (&str, &str) = (
    "let mut x = self.xs.at(0) or Frame { }; x.subject = text; self.xs.set(0, x) or discard;",
    "std::bytes::from_string((self.xs.at(0) or Frame { }).subject)",
);
const SET_BACK_BYTES: (&str, &str) = (
    "let mut x = self.xs.at(0) or Frame { }; x.data = v; self.xs.set(0, x) or discard;",
    "(self.xs.at(0) or Frame { }).data",
);
const PAYLOAD: (&str, &str) = ("self.e = Ev::Raw(v);", "raw_of(self.e)");
const PAYLOAD_STRING: (&str, &str) = ("self.e = Ev::Text(text);", "raw_of(self.e)");

#[test]
fn a_nested_records_values_are_flat() {
    assert_flat("nested", "H", NESTED.0, NESTED.1);
    assert_flat("nested_string", "H", NESTED_STRING.0, NESTED_STRING.1);
}

#[test]
fn a_record_read_out_of_a_list_written_and_set_back_is_flat() {
    assert_flat("set_back", "H", SET_BACK.0, SET_BACK.1);
    assert_flat("set_back_bytes", "H", SET_BACK_BYTES.0, SET_BACK_BYTES.1);
}

#[test]
fn a_payload_enums_values_are_flat() {
    assert_flat("payload", "H", PAYLOAD.0, PAYLOAD.1);
    assert_flat("payload_string", "H", PAYLOAD_STRING.0, PAYLOAD_STRING.1);
}

#[test]
fn a_bytes_field_cleared_before_each_write_is_flat() {
    assert_flat("cleared", "H", CLEARED.0, CLEARED.1);
}

#[test]
fn a_string_field_cleared_before_each_write_is_flat() {
    assert_flat("cleared_string", "H", CLEARED_STRING.0, CLEARED_STRING.1);
}

#[test]
fn no_reclaimed_block_is_read_under_asan() {
    for (name, (store, read)) in [
        ("field", FIELD),
        ("struct_field", STRUCT_FIELD),
        ("whole_struct", WHOLE_STRUCT),
        ("cell", CELL),
        ("element", ELEMENT),
        ("beside_a_string", BESIDE_A_STRING),
        ("cleared", CLEARED),
        ("cleared_string", CLEARED_STRING),
        ("nested", NESTED),
        ("nested_string", NESTED_STRING),
        ("payload", PAYLOAD),
        ("payload_string", PAYLOAD_STRING),
        ("set_back", SET_BACK),
        ("set_back_bytes", SET_BACK_BYTES),
    ] {
        let bin = harness::unique_bin(&format!("hale_bytes_field_slack_asan_{name}"));
        harness::build_source_asan(&program(store, read, 4000), &bin);
        let out = Command::new(&bin)
            .env("ASAN_OPTIONS", harness::ASAN_LEAKS)
            .output()
            .expect("run");
        let _ = std::fs::remove_file(&bin);
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(out.status.success(), "{name}: {:?}; stderr: {stderr}", out.status);
        assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "bad=0", "{name}: read back");
    }
}
