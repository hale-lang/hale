//! bounded[T; N] (2026-07-02): fixed-capacity counted buffers in
//! types and locus params — `{ i64 len, [N x T] }` inline layout,
//! push/at/count/clear intrinsics, iteration, auto-empty init.

use std::process::Command;

#[path = "support/harness.rs"]
mod harness;
#[path = "support/build.rs"]
mod build_opts;

fn build_and_run(name: &str, src: &str) -> String {
    let bin = harness::unique_bin(name);
    build_opts::build_source(src, &bin, &build_opts::options()).expect("build");
    let out = Command::new(&bin).output().expect("run");
    let _ = std::fs::remove_file(&bin);
    assert!(out.status.success(), "non-zero: {:?}", out.status);
    String::from_utf8_lossy(&out.stdout).into_owned()
}

#[test]
fn type_field_full_lifecycle() {
    let out = build_and_run(
        "ty",
        r#"
        type Recent {
            tag: Int;
            vals: bounded[Int; 8];
        }
        fn main() {
            let r = Recent { tag: 7 };
            println("count0=", r.vals.count());
            let mut i = 0;
            while i < 8 {
                r.vals.push(i * 10) or raise;
                i = i + 1;
            }
            println("count8=", r.vals.count());
            r.vals.push(999)
                or println("full: cap=", err.cap, " count=", err.count);
            let v3 = r.vals.at(3) or raise;
            println("v3=", v3);
            let oob = r.vals.at(42) or 0 - 1;
            println("oob=", oob);
            let mut sum = 0;
            for x in r.vals {
                sum = sum + x;
            }
            println("sum=", sum);
            r.vals.clear();
            println("cleared=", r.vals.count());
        }
    "#,
    );
    for want in [
        "count0=0",
        "count8=8",
        "full: cap=8 count=8",
        "v3=30",
        "oob=-1",
        "sum=280",
        "cleared=0",
    ] {
        assert!(out.contains(want), "missing {:?} in {:?}", want, out);
    }
}

#[test]
fn locus_params_field_with_self_receivers() {
    let out = build_and_run(
        "locus",
        r#"
        locus Tracker {
            params { name: String = "t"; recent: bounded[Float; 4]; }
            fn note(v: Float) -> Int {
                self.recent.push(v) or (self.recent.clear());
                return self.recent.count();
            }
            fn total() -> Float {
                let mut s = 0.0;
                for x in self.recent {
                    s = s + x;
                }
                return s;
            }
        }
        fn main() {
            let t = Tracker { };
            println("c1=", t.note(1.5));
            println("c2=", t.note(2.5));
            println("total=", t.total());
        }
    "#,
    );
    assert!(out.contains("c1=1"), "got: {:?}", out);
    assert!(out.contains("c2=2"), "got: {:?}", out);
    assert!(out.contains("total=4"), "got: {:?}", out);
}

#[test]
fn whole_struct_copy_carries_elements() {
    // The bounded storage is inline — a struct copy must carry the
    // live elements and count (deep-correct by construction).
    let out = build_and_run(
        "copy",
        r#"
        type Box { vals: bounded[Int; 4]; }
        fn main() {
            let a = Box { };
            a.vals.push(5) or raise;
            a.vals.push(6) or raise;
            let b = a;
            let mut s = 0;
            for x in b.vals {
                s = s + x;
            }
            println("bsum=", s);
            println("bcount=", b.vals.count());
        }
    "#,
    );
    assert!(out.contains("bsum=11"), "got: {:?}", out);
    assert!(out.contains("bcount=2"), "got: {:?}", out);
}

#[test]
fn float_elem_int_widening_on_push() {
    let out = build_and_run(
        "widen",
        r#"
        type W { vals: bounded[Float; 4]; }
        fn main() {
            let w = W { };
            w.vals.push(2) or raise;
            w.vals.push(0.5) or raise;
            let mut s = 0.0;
            for x in w.vals {
                s = s + x;
            }
            println("s=", s);
        }
    "#,
    );
    assert!(out.contains("s=2.5"), "got: {:?}", out);
}

// ── Stage 1: pointer-shaped elements ──

#[test]
fn string_elements_survive_cross_fn_and_return_copy() {
    // Elements pushed from another fn's frame (scratch strings) and
    // a struct returned through the deep-copy path — dangling
    // pointers would print garbage.
    let out = build_and_run(
        "strelem",
        r#"
        type Params {
            n: Int;
            keys: bounded[String; 16];
            vals: bounded[String; 16];
        }
        fn add_pair(p: Params, k: String, v: String) {
            p.keys.push(k) or raise;
            p.vals.push(v) or raise;
        }
        fn build() -> Params {
            let p = Params { n: 3 };
            let mut i = 0;
            while i < 3 {
                add_pair(p, "route_k" + to_string(i), "v" + to_string(i));
                i = i + 1;
            }
            return p;
        }
        fn main() {
            let p = build();
            println("count=", p.keys.count());
            let mut i = 0;
            while i < 3 {
                let k = p.keys.at(i) or "?";
                let v = p.vals.at(i) or "?";
                println(k, "=", v);
                i = i + 1;
            }
        }
    "#,
    );
    assert!(out.contains("count=3"), "got: {:?}", out);
    for want in ["route_k0=v0", "route_k1=v1", "route_k2=v2"] {
        assert!(out.contains(want), "missing {:?} in {:?}", want, out);
    }
}

#[test]
fn struct_elements_in_type_and_locus_field() {
    let out = build_and_run(
        "structelem",
        r#"
        type Msg { role: String; text: String; }
        type Convo { history: bounded[Msg; 64]; }
        fn say(c: Convo, role: String, text: String) {
            c.history.push(Msg { role: role, text: text }) or raise;
        }
        locus Agent {
            params { convo: Convo = Convo { }; }
            fn hear(t: String) -> Int {
                self.convo.history.push(Msg { role: "user", text: t })
                    or raise;
                return self.convo.history.count();
            }
            fn dump() {
                for m in self.convo.history {
                    println(m.role, ": ", m.text);
                }
            }
        }
        fn main() {
            let c = Convo { };
            let mut i = 0;
            while i < 40 {
                say(c, "sys", "msg_" + to_string(i * 7));
                i = i + 1;
            }
            println("c40=", c.history.count());
            let m39 = c.history.at(39) or raise;
            println("last=", m39.text);
            let a = Agent { };
            println("h1=", a.hear("hello"));
            a.dump();
        }
    "#,
    );
    assert!(out.contains("c40=40"), "got: {:?}", out);
    assert!(out.contains("last=msg_273"), "got: {:?}", out);
    assert!(out.contains("h1=1"), "got: {:?}", out);
    assert!(out.contains("user: hello"), "got: {:?}", out);
}

#[test]
fn scalar_bounded_travels_the_bus() {
    let out = build_and_run(
        "bus",
        r#"
        type Window { id: Int; samples: bounded[Float; 16]; }
        locus Listener {
            params { seen: Int = 0; }
            bus { subscribe "win" as on_win of type Window; }
            fn on_win(w: Window) {
                let mut s = 0.0;
                for x in w.samples {
                    s = s + x;
                }
                println("got id=", w.id, " n=", w.samples.count(),
                        " sum=", s);
            }
        }
        locus Sender {
            params { l: Listener = Listener { }; }
            bus { publish "win" of type Window; }
            run() {
                let w = Window { id: 42 };
                w.samples.push(1.5) or raise;
                w.samples.push(2.25) or raise;
                w.samples.push(3.0) or raise;
                "win" <- w;
            }
        }
        fn main() { Sender { }; }
    "#,
    );
    assert!(
        out.contains("got id=42 n=3 sum=6.75"),
        "got: {:?}",
        out
    );
}

#[test]
fn set_truncate_drop_front_idiom() {
    let out = build_and_run(
        "settrunc",
        r#"
        type Buf { vals: bounded[String; 8]; }
        fn main() {
            let b = Buf { };
            let mut i = 0;
            while i < 6 {
                b.vals.push("m" + to_string(i)) or raise;
                i = i + 1;
            }
            let n = b.vals.count();
            let k = 2;
            let mut j = 0;
            while j < n - k {
                let v = b.vals.at(j + k) or "?";
                b.vals.set(j, v) or raise;
                j = j + 1;
            }
            b.vals.truncate(n - k);
            println("count=", b.vals.count());
            let first = b.vals.at(0) or "?";
            let last = b.vals.at(3) or "?";
            println(first, " ", last);
            b.vals.set(99, "nope")
                or println("oob idx=", err.index);
            println("t0=", b.vals.truncate(0));
        }
    "#,
    );
    assert!(out.contains("count=4"), "got: {:?}", out);
    assert!(out.contains("m2 m5"), "got: {:?}", out);
    assert!(out.contains("oob idx=99"), "got: {:?}", out);
    assert!(out.contains("t0=0"), "got: {:?}", out);
}

/// A whole assignment of a locus's bounded field from a record built in
/// a method, its Strings computed there: the field's elements are
/// anchored in the locus's arena, not the method's scratch, so they are
/// whole after the method returns and its scratch is freed. Under
/// AddressSanitizer (with the chunk pool off, which an ASan build
/// defaults), a slot left in the scratch is a use-after-free at the
/// read. A record local's field and a nested record field of the
/// locus's are the other two places.
#[test]
fn a_whole_assigned_bounded_field_outlives_its_method_under_asan() {
    let src = r#"
        type R { xs: bounded[String; 2]; }
        type Row { name: String = ""; xs: bounded[String; 2]; }
        locus L {
            params { xs: bounded[String; 2]; row: Row = Row { }; }
            fn put(k: Int) {
                let mut r = R { };
                r.xs.push("first " + to_string(k)) or raise;
                r.xs.push(std::str::upper("second ") + to_string(k)) or raise;
                self.xs = r.xs;
                let mut local = Row { name: "l" };
                local.xs = r.xs;
                self.row.xs = local.xs;
            }
            fn read() -> String {
                return (self.xs.at(0) or "") + "|" + (self.xs.at(1) or "") + "|" + (self.row.xs.at(1) or "");
            }
        }
        fn main() {
            let l = L { };
            let mut k = 0;
            while k < 50 {
                l.put(k);
                k = k + 1;
            }
            println(l.read());
        }
    "#;
    let bin = harness::unique_bin("bounded_whole_assign_asan");
    let options = hale_codegen::BuildOptions { asan: true, ..build_opts::options() };
    build_opts::build_source(src, &bin, &options).expect("asan build");
    let out = Command::new(&bin).output().expect("run");
    let _ = std::fs::remove_file(&bin);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success() && !stderr.contains("AddressSanitizer"), "{:?}: {stderr}", out.status);
    assert_eq!(String::from_utf8_lossy(&out.stdout), "first 49|SECOND 49|SECOND 49\n");
}

/// A bounded local bound from a place is the method's own copy
/// (decisions F.49, GH #1951): the elements a `push` or a `set` stores
/// through it are kept in the method's frame and never reach the field
/// (`let mut dest = self.xs`, a child's `let mut d = self.child.xs`, a
/// copy of a copy `let mut e = d`, an inner block's local shadowing an
/// outer one). Stored back whole (`self.xs = dest`), each element is
/// anchored in the locus's arena, so it reads whole after the methods
/// returned. Under AddressSanitizer (chunk recycling off, as an ASan build
/// defaults), an element left in the method's scratch would be a
/// use-after-free at the read.
#[test]
fn an_element_stored_through_a_bounded_local_and_stored_back_outlives_its_method_under_asan() {
    let src = r#"
        locus Child {
            params { xs: bounded[String; 4]; }
            fn first() -> String { return self.xs.at(0) or ""; }
            fn put(xs: bounded[String; 4]) { self.xs = xs; }
        }
        locus L {
            params { child: Child = Child { }; xs: bounded[String; 4]; ys: bounded[String; 4]; }
            fn put(k: Int) {
                let mut dest = self.xs;
                dest.clear();
                dest.push("first " + to_string(k)) or raise;
                dest.push(std::str::upper("second ") + to_string(k)) or raise;
                dest.set(0, "set " + to_string(k)) or raise;
                self.xs = dest;
                let mut dropped = self.xs;
                dropped.push("dropped " + to_string(k)) or discard;
                let mut d = self.child.xs;
                d.clear();
                d.push("child " + to_string(k)) or raise;
                let mut e = d;
                e.set(0, "alias " + to_string(k)) or raise;
                self.child.put(e);
                let mut v = self.ys;
                if k > 0 {
                    let mut v = self.child.xs;
                    v.push("inner " + to_string(k)) or discard;
                }
                v.clear();
                v.push("outer " + to_string(k)) or raise;
                self.ys = v;
            }
            fn read() -> String {
                return (self.xs.at(0) or "") + "|" + (self.xs.at(1) or "") + "|" + self.child.first() + "|"
                    + (self.ys.at(0) or "") + "|" + to_string(self.xs.count()) + "|"
                    + to_string(self.child.xs.count());
            }
        }
        fn main() {
            let l = L { };
            let mut k = 0;
            while k < 50 {
                l.put(k);
                k = k + 1;
            }
            println(l.read());
        }
    "#;
    let bin = harness::unique_bin("bounded_local_anchor_asan");
    let options = hale_codegen::BuildOptions { asan: true, ..build_opts::options() };
    build_opts::build_source(src, &bin, &options).expect("asan build");
    let out = Command::new(&bin).output().expect("run");
    let _ = std::fs::remove_file(&bin);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success() && !stderr.contains("AddressSanitizer"), "{:?}: {stderr}", out.status);
    assert_eq!(String::from_utf8_lossy(&out.stdout), "set 49|SECOND 49|alias 49|outer 49|2|1\n");
}

/// GH #1951: a member, a free fn and an interface method return a
/// `bounded` by value. The list's String and record elements are built in
/// the callee's scratch (a member's) or its arena (a free fn's); the
/// return copies them into the caller's arena, so each reads whole after
/// the callee returned, and a returned list stored whole into a field
/// stays whole after the storing method returned. Under AddressSanitizer
/// an element left in the callee's frame is a use-after-free at the read.
#[test]
fn a_returned_bounded_outlives_its_callee_under_asan() {
    let src = r#"
        type Item { k: Int = 0; s: String = ""; }
        interface Named { fn names() -> bounded[String; 4]; }
        locus Store {
            params { prefix: String = "p"; kept: bounded[Item; 4]; }
            fn items(k: Int) -> bounded[Item; 4] {
                let mut out: bounded[Item; 4] = [Item { k: k, s: self.prefix + to_string(k) }];
                out.push(Item { k: k + 1, s: std::str::upper("two ") + to_string(k) }) or raise;
                return out;
            }
            fn names() -> bounded[String; 4] {
                return [self.prefix + "-a", self.prefix + "-b"];
            }
            fn keep(k: Int) { self.kept = self.items(k); }
        }
        fn tags(k: Int) -> bounded[String; 4] {
            let mut out: bounded[String; 4] = [];
            out.push("tag " + to_string(k)) or raise;
            return out;
        }
        fn through(n: Named) -> String { return n.names().at(1) or ""; }
        fn main() {
            let s = Store { };
            let mut k = 0;
            let mut last = "";
            while k < 50 {
                let its = s.items(k);
                let t = tags(k);
                last = (its.at(1) or Item { }).s + "|" + (t.at(0) or "") + "|" + through(s);
                s.keep(k);
                k = k + 1;
            }
            println(last + "|" + (s.kept.at(0) or Item { }).s + "|" + to_string(s.items(1).count()));
        }
    "#;
    let bin = harness::unique_bin("bounded_return_asan");
    let options = hale_codegen::BuildOptions { asan: true, ..build_opts::options() };
    build_opts::build_source(src, &bin, &options).expect("asan build");
    let out = Command::new(&bin).output().expect("run");
    let _ = std::fs::remove_file(&bin);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success() && !stderr.contains("AddressSanitizer"), "{:?}: {stderr}", out.status);
    assert_eq!(String::from_utf8_lossy(&out.stdout), "TWO 49|tag 49|p-b|p49|2\n");
}

/// GH #1608 review: a bounded place is evaluated once. A local bound from
/// an indexed place (`let mut v = self.slots[self.next()].xs;`) calls the
/// index's method once; the local is the method's own copy (decisions
/// F.49), so the element pushed through it never reaches the slot, and the
/// slot stored whole from it reads whole after the method returned.
#[test]
fn an_indexed_bounded_place_is_evaluated_once() {
    let src = r#"
        locus Slot {
            params { xs: bounded[String; 4]; }
            fn first() -> String { return self.xs.at(0) or ""; }
            fn put(xs: bounded[String; 4]) { self.xs = xs; }
        }
        locus Store {
            params { slots: [Slot; 2] = [Slot { }, Slot { }]; calls: Int = 0; }
            fn next() -> Int { self.calls = self.calls + 1; return 0; }
            fn view(k: Int) {
                let mut v = self.slots[self.next()].xs;
                v.clear();
                v.push("viewed " + to_string(k)) or raise;
                if k > 1 {
                    self.slots[0].put(v);
                }
            }
        }
        fn main() {
            let s = Store { };
            s.view(1);
            println(s.slots[0].first());
            s.view(2);
            println(s.calls);
            println(s.slots[0].first());
        }
    "#;
    let bin = harness::unique_bin("bounded_indexed_once");
    let options = hale_codegen::BuildOptions { asan: true, ..build_opts::options() };
    build_opts::build_source(src, &bin, &options).expect("build");
    let out = Command::new(&bin).output().expect("run");
    let _ = std::fs::remove_file(&bin);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success() && !stderr.contains("AddressSanitizer"), "{:?}: {stderr}", out.status);
    assert_eq!(String::from_utf8_lossy(&out.stdout), "\n2\nviewed 2\n");

    let ir_bin = harness::unique_bin("bounded_indexed_once_ir");
    let ir = harness::build_source_ir_text(src, &ir_bin).expect("ir");
    let _ = std::fs::remove_file(&ir_bin);
    for f in ["Store.view"] {
        let body = ir_fn_body(&ir, f).unwrap_or_else(|| panic!("no `{f}` in the IR"));
        let calls = body.lines().filter(|l| l.contains("call") && l.contains("Store.next")).count();
        assert_eq!(calls, 1, "`{f}` calls `next` once:\n{body}");
    }
}

/// The body of the IR function whose name contains `name`.
fn ir_fn_body(ir: &str, name: &str) -> Option<String> {
    let start = ir.lines().position(|l| l.starts_with("define") && l.contains(&format!("@\"{name}\"")) || l.starts_with("define") && l.contains(&format!("@{name}(")))?;
    let lines: Vec<&str> = ir.lines().skip(start).collect();
    let end = lines.iter().position(|l| *l == "}")?;
    Some(lines[..=end].join("\n"))
}

/// GH #1608 follow-up: the shape the check gives in place of an element
/// stored through a parameter's place: a free fn fills a record of the
/// calling frame, and the method stores it whole into its field, which
/// anchors the elements in the locus's arena. Under AddressSanitizer
/// (chunk recycling off) the field reads whole after the methods returned.
/// The refused member shape is refused by the build too.
#[test]
fn a_record_filled_by_a_free_fn_and_stored_whole_outlives_its_method_under_asan() {
    let src = r#"
        type Row { xs: bounded[String; 4]; }
        fn fill(r: Row, k: Int) {
            r.xs.clear();
            r.xs.push("free fn " + to_string(k)) or raise;
            r.xs.push(std::str::upper("second ") + to_string(k)) or raise;
        }
        locus L {
            params { row: Row = Row { }; }
            fn put(k: Int) {
                let mut mine = Row { };
                fill(mine, k);
                self.row = mine;
            }
            fn read() -> String { return (self.row.xs.at(0) or "") + "|" + (self.row.xs.at(1) or ""); }
        }
        fn main() {
            let l = L { };
            let mut k = 0;
            while k < 50 {
                l.put(k);
                k = k + 1;
            }
            println(l.read());
        }
    "#;
    let bin = harness::unique_bin("bounded_param_place_asan");
    let options = hale_codegen::BuildOptions { asan: true, ..build_opts::options() };
    build_opts::build_source(src, &bin, &options).expect("asan build");
    let out = Command::new(&bin).output().expect("run");
    let _ = std::fs::remove_file(&bin);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success() && !stderr.contains("AddressSanitizer"), "{:?}: {stderr}", out.status);
    assert_eq!(String::from_utf8_lossy(&out.stdout), "free fn 49|SECOND 49\n");

    let refused = r#"
        type Row { xs: bounded[String; 4]; }
        locus L {
            params { row: Row = Row { }; }
            fn through(r: Row, k: Int) { r.xs.push("m" + to_string(k)) or raise; }
            fn put(k: Int) { self.through(self.row, k); }
        }
        fn main() { let l = L { }; l.put(1); }
    "#;
    let bin = harness::unique_bin("bounded_param_place_refused");
    let err = build_opts::build_source(refused, &bin, &build_opts::options()).expect_err("the member shape is refused");
    let _ = std::fs::remove_file(&bin);
    assert!(format!("{err:?}").contains("under the member parameter `r`"), "{err:?}");
}

/// Review of #1612: the member-parameter backstop follows the binding, so a
/// `let` that shadows the parameter's name binds a fresh record of the
/// method's own, which builds and runs.
#[test]
fn a_local_shadowing_a_member_parameter_is_its_own_binding() {
    let src = r#"
        type Row { xs: bounded[String; 4]; }
        locus L {
            fn put(r: Row) -> Int {
                let r = Row { };
                r.xs.push("fresh" + to_string(1)) or raise;
                return r.xs.count();
            }
        }
        fn main() { let l = L { }; println(l.put(Row { })); }
    "#;
    assert_eq!(build_and_run("bounded_member_param_shadow", src), "1\n");
}

/// A `bounded` returned inside a record (a fn cannot return one by value,
/// the check refuses that): the String elements the callee pushed are read
/// whole, and grown, after it returned, under AddressSanitizer (chunk
/// recycling off, as an ASan build defaults).
#[test]
fn a_bounded_returned_in_a_record_outlives_its_fn_under_asan() {
    let src = r#"
        type Names { items: bounded[String; 4]; }
        fn names(k: Int) -> Names {
            let mut n = Names { };
            n.items.push("a" + to_string(k)) or discard;
            n.items.push(std::str::upper("b") + to_string(k)) or discard;
            return n;
        }
        fn main() {
            let mut k = 0;
            let mut last = "";
            while k < 50 {
                let mut n = names(k);
                n.items.push("c" + to_string(k)) or discard;
                last = (n.items.at(0) or "") + "|" + (n.items.at(1) or "") + "|" + (n.items.at(2) or "") + "|" + to_string(n.items.count());
                k = k + 1;
            }
            println(last);
        }
    "#;
    let bin = harness::unique_bin("bounded_record_return_asan");
    let options = hale_codegen::BuildOptions { asan: true, ..build_opts::options() };
    build_opts::build_source(src, &bin, &options).expect("asan build");
    let out = Command::new(&bin).output().expect("run");
    let _ = std::fs::remove_file(&bin);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success() && !stderr.contains("AddressSanitizer"), "{:?}: {stderr}", out.status);
    assert_eq!(String::from_utf8_lossy(&out.stdout), "a49|B49|c49|3\n");
}

/// GH #2099: a bounded list of records holding nested blocks, copied by
/// each spelling (a field assigned whole, a record literal's field, from
/// a record local and from a locus's field), gives the copy its own
/// elements all the way down. A write below an element of the copy,
/// through a local read with `at` or through a callee it is handed to,
/// never shows in the source, and the locus replacing its row whole
/// (retiring the elements it held) leaves the copy whole. Under
/// AddressSanitizer (chunk recycling off, as an ASan build defaults), a
/// copy still sharing a retired element's blocks would be a
/// use-after-free at the read.
#[test]
fn a_nested_record_list_copied_whole_is_its_own_under_asan() {
    let src = r#"
        type Meta { notes: bounded[String; 4]; }
        type Tag { name: String = ""; notes: bounded[String; 4]; meta: Meta; }
        type Row { tags: bounded[Tag; 4]; }
        fn grow(t: Tag, k: Int) {
            t.notes.push("n" + to_string(k)) or discard;
            t.meta.notes.push("m" + to_string(k)) or discard;
        }
        fn grow_first(q: Row, k: Int) {
            grow(q.tags.at(0) or Tag { meta: Meta { } }, k);
        }
        fn deep(r: Row) -> Int {
            let t = r.tags.at(0) or Tag { meta: Meta { } };
            return t.notes.count() * 10 + t.meta.notes.count();
        }
        fn last_note(r: Row) -> String {
            let t = r.tags.at(0) or Tag { meta: Meta { } };
            return t.meta.notes.at(t.meta.notes.count() - 1) or "";
        }
        fn seed(k: Int) -> Row {
            let mut r = Row { };
            let mut m = Meta { };
            m.notes.push("seed " + to_string(k)) or discard;
            r.tags.push(Tag { name: "t" + to_string(k), meta: m }) or discard;
            return r;
        }
        locus L {
            params { row: Row = Row { }; }
            fn fill(k: Int) { self.row = seed(k); }
            fn copied(k: Int) -> Row {
                let mut q = Row { };
                q.tags = self.row.tags;
                grow_first(q, k);
                let mut t = q.tags.at(0) or Tag { meta: Meta { } };
                t.meta.notes.push("local " + to_string(k)) or discard;
                q.tags.set(0, t) or discard;
                return q;
            }
            fn own() -> Int { return deep(self.row); }
        }
        fn main() {
            let l = L { };
            let mut k = 0;
            let mut kept = Row { };
            let mut sum = 0;
            while k < 40 {
                l.fill(k);
                kept = l.copied(k);
                sum = sum + l.own();
                l.fill(k + 100);
                let r = seed(k);
                let mut q = Row { };
                q.tags = r.tags;
                grow_first(q, k);
                let mut w = Row { tags: r.tags };
                grow_first(w, k);
                sum = sum + deep(r);
                k = k + 1;
            }
            println(sum, " ", deep(kept), " ", last_note(kept), " ", l.own());
        }
    "#;
    let bin = harness::unique_bin("bounded_nested_copy_asan");
    let options = hale_codegen::BuildOptions { asan: true, ..build_opts::options() };
    build_opts::build_source(src, &bin, &options).expect("asan build");
    let out = Command::new(&bin).output().expect("run");
    let _ = std::fs::remove_file(&bin);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success() && !stderr.contains("AddressSanitizer"), "{:?}: {stderr}", out.status);
    // The locus's row and each seeded source with their seed note alone,
    // 40 × (1 + 1) (a write of a copy's showing in either would add the
    // callee's notes); the copy kept with its own writes (one `n`; the
    // seed's, the callee's and the local's notes); the locus's row as it
    // was last filled.
    assert_eq!(String::from_utf8_lossy(&out.stdout), "80 13 local 39 1\n");
}
