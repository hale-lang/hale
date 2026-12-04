//! UDP ingress (downstream handoff, 2026-11-06 and 2026-11-07): an empty
//! datagram is an ordinary frame, not the reader's stop; a frame shorter
//! than its type, or one whose announced length runs past its end, is
//! dropped and counted, never decoded from what the reader's buffer held
//! before it; and the reader's stop at the exit quiesce is an explicit
//! wake on every platform.
//!
//! The reader took recvfrom's n == 0 as its stop sentinel (what a
//! shutdown(SHUT_RDWR) of the socket produced on Linux), so a genuine
//! zero-byte datagram ended ingress for good: every later datagram went
//! unread, silently. And Darwin does not honour shutdown() on an
//! unconnected UDP socket, so an idle reader there never woke at the
//! quiesce ("ingress quiesce: reader(s) still draining after 500 ms") and
//! the process hung on shutdown. The reader now polls the socket and a
//! stop pipe, on both platforms; the quiesce and the teardown write the
//! pipe.
//!
//! Once the empty datagram was a frame, the generated deserializer
//! decoded it: it copied each fixed field with no check against the
//! frame's length, so an empty datagram was delivered as `n=0`, an empty
//! one after a valid frame replayed that frame from the stale buffer, and
//! a one-byte one delivered the stale frame with its first byte replaced.
//! A String's announced length was checked against the whole frame, not
//! the bytes after it. Every read now checks what remains, a frame
//! shorter than its type's minimum is refused before any read, and the
//! reader counts the refusal (`dropped_decode` in the counters dump).
//! Held here on Linux: the review's sequence (empty, a valid frame, empty,
//! one byte), sent once a first valid frame shows the subscription live,
//! delivers exactly the valid frame, and a valid frame sent after it is
//! delivered too; a String payload whose length lies is dropped; then
//! SIGTERM ends the program promptly.

use std::io::{BufRead, BufReader, Read};
use std::net::UdpSocket;
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

#[path = "support/harness.rs"]
mod harness;
#[path = "support/build.rs"]
mod build_opts;
#[path = "support/child.rs"]
mod child;

const SUBSCRIBER: &str = r#"
    type Ping { n: Int; }
    locus Sub {
        bus { subscribe "evt" as on_evt of type Ping; }
        fn on_evt(p: Ping) { println("got n=" + to_string(p.n)); }
    }
    main locus App {
        params { s: Sub = Sub { }; }
        run() { while !self.draining { std::time::sleep(20ms); } println("main run done"); }
    }
    fn main() { App { }; }
"#;

const PUBLISHER: &str = r#"
    type Ping { n: Int; }
    locus Pub {
        bus { publish "evt" of type Ping; }
        birth() { "evt" <- Ping { n: 4242 }; }
    }
    fn main() { Pub { }; }
"#;

const STRING_SUBSCRIBER: &str = r#"
    type Msg { tag: Int; name: String; }
    locus Sub {
        bus { subscribe "evt" as on_evt of type Msg; }
        fn on_evt(m: Msg) { println("got tag=" + to_string(m.tag) + " name=" + m.name); }
    }
    main locus App {
        params { s: Sub = Sub { }; }
        run() { while !self.draining { std::time::sleep(20ms); } println("main run done"); }
    }
    fn main() { App { }; }
"#;

const BYTES_SUBSCRIBER: &str = r#"
    type Msg { tag: Int; payload: Bytes; tail: Int; }
    locus Sub {
        bus { subscribe "evt" as on_evt of type Msg; }
        fn on_evt(m: Msg) { println("got tag=" + to_string(m.tag) + " size=" + to_string(len(m.payload)) + " tail=" + to_string(m.tail)); }
    }
    main locus App {
        params { s: Sub = Sub { }; }
        run() { while !self.draining { std::time::sleep(20ms); } println("main run done"); }
    }
    fn main() { App { }; }
"#;

struct Stopped(std::process::Child);
impl Drop for Stopped {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn wait_for_line(lines: &Arc<Mutex<Vec<String>>>, want: &str, limit: Duration) -> bool {
    let start = Instant::now();
    while start.elapsed() < limit {
        if lines.lock().unwrap().iter().any(|l| l.trim() == want) {
            return true;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    false
}

/// A listening subscriber on a reserved address, its stdout collected.
struct Listener {
    sub: Stopped,
    lines: Arc<Mutex<Vec<String>>>,
    reader: Option<std::thread::JoinHandle<()>>,
    addr: child::Reserved,
    files: Vec<std::path::PathBuf>,
}

impl Listener {
    fn start(name: &str, source: &str) -> Listener {
        Listener::start_on(name, source, "evt")
    }

    /// As `start`, binding the subject `subject` to the listener.
    fn start_on(name: &str, source: &str, subject: &str) -> Listener {
        Listener::start_with(name, source, subject, &[])
    }

    /// As `start_on`, with `env` set on the subscriber besides.
    fn start_with(name: &str, source: &str, subject: &str, env: &[(&str, &str)]) -> Listener {
        let sub_bin = harness::unique_bin(&format!("udp_ingress_{name}"));
        build_opts::build_source(source, &sub_bin, &build_opts::options()).expect("build subscriber");
        // an address the subscriber is told before it binds: held, not drawn
        let addr = child::Reserved::new();
        let sub_cfg = harness::unique_bin(&format!("udp_ingress_{name}.conf"));
        std::fs::write(&sub_cfg, format!("{subject} = udp://{}:{}:listen\n", addr.host(), addr.port())).expect("sub cfg");
        let mut sub = Command::new(&sub_bin)
            .env("LOTUS_BUS_CONFIG", &sub_cfg)
            .env("LOTUS_BUS_COUNTERS_DUMP", "1")
            .env("LOTUS_DRAIN_GRACE_MS", "5000")
            .envs(env.iter().copied())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("spawn subscriber");
        let stdout = sub.stdout.take().unwrap();
        let lines: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
        let sink = Arc::clone(&lines);
        let reader = std::thread::spawn(move || {
            for l in BufReader::new(stdout).lines().map_while(Result::ok) {
                sink.lock().unwrap().push(l);
            }
        });
        let mut sub = Stopped(sub);
        // the subscriber's reader has bound the reserved address
        let bound = child::udp_port_on(&mut sub.0, *addr.addr.ip());
        assert_eq!(bound, addr.port());
        Listener { sub, lines, reader: Some(reader), addr, files: vec![sub_bin, sub_cfg] }
    }

    fn send(&self, probe: &UdpSocket, frame: &[u8]) {
        probe.send_to(frame, self.addr.addr).expect("send the datagram");
        std::thread::sleep(Duration::from_millis(50));
    }

    /// Send `frame` again until `want` is printed: the subscription is live
    /// before anything else goes out. The socket is bound before the
    /// subscription registers, and a datagram read in that window is kept
    /// in the early buffer and delivered only once a later one arrives, so a
    /// first frame sent once and waited for alone could wait forever (stdout
    /// empty after 10 s on a loaded runner). A frame of the window may be
    /// delivered more than once; one still in flight is delivered before
    /// the next datagram (loopback keeps the order), so this waits it out.
    fn first_delivered(&self, probe: &UdpSocket, frame: &[u8], want: &str) {
        let ready = Instant::now();
        loop {
            self.send(probe, frame);
            if wait_for_line(&self.lines, want, Duration::from_millis(500)) {
                break;
            }
            assert!(ready.elapsed() < Duration::from_secs(30), "no frame delivered within 30 s; stdout:\n{}", self.lines.lock().unwrap().join("\n"));
        }
        std::thread::sleep(Duration::from_millis(200));
    }

    /// SIGTERM, then the program's exit status, how long it took, its stderr
    /// and its stdout.
    fn stop(mut self) -> (std::process::ExitStatus, Duration, String, String) {
        let sent = Instant::now();
        Command::new("kill").args(["-TERM", &self.sub.0.id().to_string()]).status().expect("kill");
        let deadline = sent + Duration::from_secs(5);
        let status = loop {
            if let Some(st) = self.sub.0.try_wait().expect("try_wait") {
                break st;
            }
            assert!(Instant::now() < deadline, "the program did not end within 5 s of SIGTERM: the reader did not stop");
            std::thread::sleep(Duration::from_millis(10));
        };
        let took = sent.elapsed();
        let mut stderr = String::new();
        if let Some(mut e) = self.sub.0.stderr.take() {
            let _ = e.read_to_string(&mut stderr);
        }
        if let Some(r) = self.reader.take() {
            let _ = r.join();
        }
        for f in &self.files {
            let _ = std::fs::remove_file(f);
        }
        let out = self.lines.lock().unwrap().join("\n");
        (status, took, stderr, out)
    }
}

/// The `got ...` lines of a subscriber's stdout, in order.
fn got(out: &str) -> Vec<&str> {
    out.lines().filter(|l| l.starts_with("got ")).collect()
}

/// A counter of the binding's `[bus counters]` line.
fn counter(stderr: &str, name: &str) -> u64 {
    counter_of(stderr, "evt", name)
}

fn counter_of(stderr: &str, subject: &str, name: &str) -> u64 {
    let line = stderr
        .lines()
        .find(|l| l.contains("[bus counters]") && l.contains(&format!("subject={subject} ")))
        .unwrap_or_else(|| panic!("no counters line for {subject} in:\n{stderr}"));
    line.split_whitespace()
        .find_map(|kv| kv.strip_prefix(&format!("{name}=")))
        .unwrap_or_else(|| panic!("no `{name}=` in: {line}"))
        .parse()
        .expect("a count")
}

#[test]
fn an_empty_or_short_datagram_is_dropped_and_counted_and_sigterm_ends_the_program() {
    let pub_bin = harness::unique_bin("udp_ingress_pub");
    build_opts::build_source(PUBLISHER, &pub_bin, &build_opts::options()).expect("build publisher");
    let l = Listener::start("sub", SUBSCRIBER);
    let pub_cfg = harness::unique_bin("udp_ingress_pub.conf");
    std::fs::write(&pub_cfg, format!("evt = udp://{}:{}:connect\n", l.addr.host(), l.addr.port())).expect("pub cfg");

    let probe = UdpSocket::bind("127.0.0.1:0").expect("probe socket");
    // a valid frame first, sent again until one is delivered: the
    // subscription is live before the empty datagram goes out. The socket
    // is bound before `Sub` registers its subscription, and a datagram read
    // in that window goes to the early buffer, which keeps no empty one and
    // counts none: an empty datagram sent first was then neither delivered
    // nor counted (`dropped_decode=2`, GH #2213). A frame of this window is
    // kept and delivered once a later one arrives, so it may be delivered
    // more than once here
    let ready = Instant::now();
    loop {
        l.send(&probe, &4241i64.to_le_bytes());
        if wait_for_line(&l.lines, "got n=4241", Duration::from_millis(500)) {
            break;
        }
        assert!(ready.elapsed() < Duration::from_secs(30), "no frame delivered within 30 s; stdout:\n{}", l.lines.lock().unwrap().join("\n"));
    }
    // a resent frame still in flight is delivered before the empty one
    // (loopback keeps the order), so it is counted with the first
    std::thread::sleep(Duration::from_millis(200));

    // a zero-byte datagram: an ordinary frame, too short for `Ping`
    l.send(&probe, &[]);

    // then a valid frame, from a publisher of the same type
    let pub_out = Command::new(&pub_bin)
        .env("LOTUS_BUS_CONFIG", &pub_cfg)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .expect("run publisher");
    assert!(pub_out.status.success(), "publisher: {:?}\n{}", pub_out.status, String::from_utf8_lossy(&pub_out.stderr));
    assert!(
        wait_for_line(&l.lines, "got n=4242", Duration::from_secs(10)),
        "the frame after the empty datagram was not delivered: the reader stopped on it\nstdout:\n{}",
        l.lines.lock().unwrap().join("\n")
    );

    // an empty datagram after a valid frame (it replayed the frame from
    // the stale buffer), then a one-byte one (it delivered the stale frame
    // with its first byte replaced: `n=4103`)
    l.send(&probe, &[]);
    l.send(&probe, &[0x07]);
    // then a valid frame, the sentinel: one socket and one reader, and
    // loopback keeps the probe's order, so once it is delivered the reader
    // has read (and counted) every datagram before it. A fixed sleep here
    // let SIGTERM's quiesce stop the reader with the one-byte datagram
    // still unread on a loaded runner (GH #2168)
    l.send(&probe, &4243i64.to_le_bytes());
    assert!(
        wait_for_line(&l.lines, "got n=4243", Duration::from_secs(10)),
        "the frame after the bad datagrams was not delivered\nstdout:\n{}",
        l.lines.lock().unwrap().join("\n")
    );

    // SIGTERM: main's run() sees the drain, the quiesce stops the reader
    // (the stop pipe, not a shutdown() of the socket), the program ends
    let (status, took, stderr, out) = l.stop();
    for f in [&pub_bin, &pub_cfg] {
        let _ = std::fs::remove_file(f);
    }
    assert!(status.success(), "{status:?}\nstdout:\n{out}\nstderr:\n{stderr}");
    assert!(!stderr.contains("still draining"), "the quiesce waited out its budget:\n{stderr}");
    assert!(took < Duration::from_secs(2), "the program took {took:?} to end after SIGTERM:\n{stderr}");
    assert!(out.lines().any(|l| l == "main run done"), "stdout:\n{out}");
    // exactly the valid frames reached the handler: the first once or
    // more (resent until the subscription was live), then the two after
    // the bad datagrams; nothing invented from the empty datagrams, nothing
    // replayed from the stale buffer
    let lines = got(&out);
    let first = lines.iter().take_while(|l| **l == "got n=4241").count();
    assert!(first >= 1 && lines[first..] == ["got n=4242", "got n=4243"], "stdout:\n{out}\nstderr:\n{stderr}");
    assert_eq!(counter(&stderr, "delivered"), lines.len() as u64, "{stderr}");
    assert_eq!(counter(&stderr, "dropped_decode"), 3, "two empty datagrams and a one-byte one:\n{stderr}");
}

#[test]
fn a_string_payload_whose_announced_length_runs_past_the_frame_is_dropped() {
    let l = Listener::start("str", STRING_SUBSCRIBER);
    let probe = UdpSocket::bind("127.0.0.1:0").expect("probe socket");
    // the wire form of `Msg`: the tag's 8 bytes, the name's 8-byte length, its bytes
    let frame = |tag: i64, len: i64, bytes: &[u8]| {
        let mut f = Vec::new();
        f.extend_from_slice(&tag.to_le_bytes());
        f.extend_from_slice(&len.to_le_bytes());
        f.extend_from_slice(bytes);
        f
    };
    l.first_delivered(&probe, &frame(1, 2, b"hi"), "got tag=1 name=hi");
    // a length the frame holds from its start (16 <= 20) but not after the
    // prefix (8 + 8 + 16 > 20): the old check passed it and the handler
    // read past the datagram
    l.send(&probe, &frame(2, 16, b"abcd"));
    // a negative length: the sum wraps
    l.send(&probe, &frame(2, -1, b""));
    // shorter than the type's minimum (two prefixes, 16 bytes)
    l.send(&probe, &frame(3, 0, b"")[..15]);
    // a valid frame after them is delivered
    l.send(&probe, &frame(4, 2, b"ok"));
    assert!(wait_for_line(&l.lines, "got tag=4 name=ok", Duration::from_secs(10)), "stdout:\n{}", l.lines.lock().unwrap().join("\n"));
    let (status, _, stderr, out) = l.stop();
    assert!(status.success(), "{status:?}\nstdout:\n{out}\nstderr:\n{stderr}");
    // the first frame once or more (resent until the subscription was
    // live), then the one after the bad frames
    let lines = got(&out);
    let first = lines.iter().take_while(|l| **l == "got tag=1 name=hi").count();
    assert!(first >= 1 && lines[first..] == ["got tag=4 name=ok"], "stdout:\n{out}\nstderr:\n{stderr}");
    assert_eq!(counter(&stderr, "delivered"), lines.len() as u64, "{stderr}");
    assert_eq!(counter(&stderr, "dropped_decode"), 3, "a lying length, a negative one, a short frame:\n{stderr}");
}

#[test]
fn a_bytes_length_that_wraps_its_header_sum_is_dropped() {
    // reviewer, 2026-11-07: the Bytes read summed `len + 8` before the
    // frame check, so a length of -8 made the sum zero: cursor + 0 fit,
    // a zero-byte Bytes object was allocated, and the tail was read from
    // the prefix (-8). The raw length is now held to the bytes after its
    // prefix before any sum.
    let l = Listener::start("bytes", BYTES_SUBSCRIBER);
    let probe = UdpSocket::bind("127.0.0.1:0").expect("probe socket");
    // the wire form of `Msg`: the tag's 8 bytes, the payload's 8-byte length, its bytes, the tail's 8
    let frame = |tag: i64, len: u64, bytes: &[u8], tail: i64| {
        let mut f = Vec::new();
        f.extend_from_slice(&tag.to_le_bytes());
        f.extend_from_slice(&len.to_le_bytes());
        f.extend_from_slice(bytes);
        f.extend_from_slice(&tail.to_le_bytes());
        f
    };
    l.first_delivered(&probe, &frame(1, 2, b"hi", 9), "got tag=1 size=2 tail=9");
    // the reviewer's frame: 24 bytes, tag 42, length 0xfffffffffffffff8, tail 73
    let f = frame(42, 0xffff_ffff_ffff_fff8, b"", 73);
    assert_eq!(f.len(), 24);
    l.send(&probe, &f);
    // a length of -1: the header's eight bytes would be short-copied
    l.send(&probe, &frame(43, 0xffff_ffff_ffff_ffff, b"", 74));
    // a valid frame after them is delivered
    l.send(&probe, &frame(4, 3, b"end", 5));
    assert!(wait_for_line(&l.lines, "got tag=4 size=3 tail=5", Duration::from_secs(10)), "stdout:\n{}", l.lines.lock().unwrap().join("\n"));
    let (status, _, stderr, out) = l.stop();
    assert!(status.success(), "{status:?}\nstdout:\n{out}\nstderr:\n{stderr}");
    let lines = got(&out);
    let first = lines.iter().take_while(|l| **l == "got tag=1 size=2 tail=9").count();
    assert!(first >= 1 && lines[first..] == ["got tag=4 size=3 tail=5"], "stdout:\n{out}\nstderr:\n{stderr}");
    assert_eq!(counter(&stderr, "delivered"), lines.len() as u64, "{stderr}");
    assert_eq!(counter(&stderr, "dropped_decode"), 2, "the wrapping length and the -1 length:\n{stderr}");
}

#[test]
fn the_wire_decoder_table_keeps_every_payload_type_past_a_thousand() {
    // reviewer, 2026-11-07: the runtime's local-to-wire decoder table
    // held 1,024 pairs and fell back to the UNCHECKED local decoder for
    // the 1,025th payload type, so that type's one-byte frame was
    // accepted again. The table grows, and a type with no pair is
    // refused outright, never decoded unchecked. 1,025 one-Int payload
    // types (plus the stdlib's own), the last one bound to a listener.
    // The table is filled in the serializer map's order, by type name,
    // so the names are zero-padded: `P1024` is then the 1,025th pair by
    // name, the one a 1,024-pair table left out.
    const TYPES: usize = 1025;
    let last = TYPES - 1;
    let mut src = String::new();
    for i in 0..TYPES {
        src.push_str(&format!("type P{i:04} {{ n: Int; }}\n"));
    }
    src.push_str("locus Sub {\n    bus {\n");
    for i in 0..TYPES {
        src.push_str(&format!("        subscribe \"evt{i:04}\" as on{i:04} of type P{i:04};\n"));
    }
    src.push_str("    }\n");
    for i in 0..TYPES {
        src.push_str(&format!("    fn on{i:04}(p: P{i:04}) {{ println(\"got {i:04} n=\" + to_string(p.n)); }}\n"));
    }
    src.push_str("}\n");
    src.push_str(
        "main locus App {\n    params { s: Sub = Sub { }; }\n    run() { while !self.draining { std::time::sleep(20ms); } println(\"main run done\"); }\n}\nfn main() { App { }; }\n",
    );
    let subject = format!("evt{last:04}");
    let l = Listener::start_on("many", &src, &subject);
    let probe = UdpSocket::bind("127.0.0.1:0").expect("probe socket");
    // a valid frame first, sent again until one is delivered: the
    // subscription is live before the short frame goes out. Sent once, a
    // frame that reached the bound socket before 1,025 subscriptions were
    // up could be lost (stdout empty after 10 s on a loaded runner), and a
    // short frame sent first could be counted as buffered early, not as a
    // decode drop
    let first = format!("got {last:04} n=4241");
    let ready = Instant::now();
    loop {
        l.send(&probe, &4241i64.to_le_bytes());
        if wait_for_line(&l.lines, &first, Duration::from_millis(500)) {
            break;
        }
        assert!(ready.elapsed() < Duration::from_secs(60), "no frame delivered within 60 s; stdout:\n{}", l.lines.lock().unwrap().join("\n"));
    }
    // a resent frame still in flight is delivered before the short one
    // (loopback keeps the order), so it is counted with the first
    std::thread::sleep(Duration::from_millis(200));
    // one byte: too short for `P<last>`, dropped by the wire decoder
    l.send(&probe, &[0x07]);
    // a valid frame after it: delivered (loopback keeps the order)
    l.send(&probe, &4242i64.to_le_bytes());
    let want = format!("got {last:04} n=4242");
    assert!(wait_for_line(&l.lines, &want, Duration::from_secs(10)), "stdout:\n{}", l.lines.lock().unwrap().join("\n"));
    let (status, _, stderr, out) = l.stop();
    assert!(status.success(), "{status:?}\nstdout:\n{out}\nstderr:\n{stderr}");
    // the first frame once or more (resent until the subscription was
    // live), then the last; every line printed is a frame delivered
    let lines = got(&out);
    assert!(lines.len() >= 2 && lines[lines.len() - 1] == want && lines[..lines.len() - 1].iter().all(|x| *x == first), "stdout:\n{out}\nstderr:\n{stderr}");
    assert_eq!(counter_of(&stderr, &subject, "delivered"), lines.len() as u64, "{stderr}");
    assert_eq!(counter_of(&stderr, &subject, "dropped_decode"), 1, "the one-byte frame of the last type:\n{stderr}");
}

/// GH #2244: a datagram the reader picks up in the boot window, before the
/// subscription registers, goes to the early buffer, which keeps no empty
/// one (no type's form is that short): it was dropped without a count, so
/// the dump could not account for it. It is counted in `dropped_early`,
/// and a valid frame of the same window is still buffered and delivered
/// once the subscription lands. `LOTUS_BUS_TEST_BOOT_HOLD_MS` holds the
/// window open, so both are read inside it.
#[test]
fn an_empty_datagram_in_the_boot_window_is_counted_as_an_early_drop() {
    let l = Listener::start_with("early", SUBSCRIBER, "evt", &[("LOTUS_BUS_TEST_BOOT_HOLD_MS", "1500")]);
    let probe = UdpSocket::bind("127.0.0.1:0").expect("probe socket");
    // the socket is bound and the registration is held: both are read in
    // the boot window
    l.send(&probe, &[]);
    l.send(&probe, &4242i64.to_le_bytes());
    assert!(
        wait_for_line(&l.lines, "got n=4242", Duration::from_secs(10)),
        "the frame buffered in the boot window was not delivered\nstdout:\n{}",
        l.lines.lock().unwrap().join("\n")
    );
    let (status, _, stderr, out) = l.stop();
    assert!(status.success(), "{status:?}\nstdout:\n{out}\nstderr:\n{stderr}");
    assert_eq!(got(&out), vec!["got n=4242"], "stdout:\n{out}\nstderr:\n{stderr}");
    assert_eq!(counter(&stderr, "buffered_early"), 1, "the valid frame was buffered:\n{stderr}");
    assert_eq!(counter(&stderr, "dropped_early"), 1, "the empty datagram is counted as an early drop:\n{stderr}");
    assert_eq!(counter(&stderr, "delivered"), 1, "{stderr}");
    assert_eq!(counter(&stderr, "dropped_decode"), 0, "nothing reached a deserializer to be refused:\n{stderr}");
}

/// GH #2270: one datagram, sent once, whose subscription registers while
/// the reader is between its lookup (no deserializer yet) and its buffering
/// of the datagram. The registration's flush finds the buffer still empty;
/// the reader then buffers the datagram and looks again, finds the
/// registration and delivers it. It used to wait in the buffer for the
/// binding's next datagram, which nothing sends here, so the subscriber
/// printed nothing until it exited. `LOTUS_BUS_TEST_BOOT_HOLD_MS` holds
/// the registration back past the datagram's arrival, and
/// `LOTUS_BUS_TEST_BUFFER_STALL_MS` holds the reader between its lookup and
/// its buffering past the registration.
#[test]
fn a_datagram_whose_registration_lands_while_it_is_buffered_is_delivered() {
    let l = Listener::start_with(
        "race",
        SUBSCRIBER,
        "evt",
        &[("LOTUS_BUS_TEST_BOOT_HOLD_MS", "1500"), ("LOTUS_BUS_TEST_BUFFER_STALL_MS", "3000")],
    );
    let probe = UdpSocket::bind("127.0.0.1:0").expect("probe socket");
    l.send(&probe, &4242i64.to_le_bytes());
    assert!(
        wait_for_line(&l.lines, "got n=4242", Duration::from_secs(10)),
        "the one datagram was not delivered: it stayed buffered past its registration\nstdout:\n{}",
        l.lines.lock().unwrap().join("\n")
    );
    let (status, _, stderr, out) = l.stop();
    assert!(status.success(), "{status:?}\nstdout:\n{out}\nstderr:\n{stderr}");
    assert_eq!(got(&out), vec!["got n=4242"], "stdout:\n{out}\nstderr:\n{stderr}");
    // buffered once, in the window the holds open; a send that reached
    // a slow runner's subscriber after its registration is delivered
    // directly, which is no loss either
    assert!(counter(&stderr, "buffered_early") <= 1, "{stderr}");
    assert_eq!(counter(&stderr, "dropped_early"), 0, "{stderr}");
    assert_eq!(counter(&stderr, "delivered"), 1, "{stderr}");
}
