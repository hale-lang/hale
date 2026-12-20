//! GH #2532: a file call or a name lookup on a `where async_io` pool parks
//! its coroutine while a helper thread makes it. A FIFO stands in for a slow
//! disk: opening one waits for the other end, for as long as the test likes.

use std::io::{BufRead, BufReader, Read};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::time::Duration;

#[path = "support/harness.rs"]
mod harness;
#[path = "support/build.rs"]
mod build_opts;

/// How long a line may take before the program counts as stuck.
const PATIENCE: Duration = Duration::from_secs(20);

struct Run {
    child: Child,
    lines: mpsc::Receiver<String>,
    bin: PathBuf,
    dir: PathBuf,
}

impl Run {
    /// Builds and starts `src` with `DIR` a fresh directory holding the
    /// FIFO `slow`.
    fn start(src: &str, tag: &str, asan: bool) -> Run {
        let bin = harness::unique_bin(tag);
        if asan {
            harness::build_source_asan(src, &bin);
        } else {
            build_opts::build_source(src, &bin, &build_opts::options()).expect("build");
        }
        let dir = bin.with_extension("d");
        std::fs::create_dir_all(&dir).expect("mkdir");
        assert!(Command::new("mkfifo").arg(dir.join("slow")).status().expect("mkfifo").success());
        let mut child = Command::new(&bin)
            .env("DIR", &dir)
            .env("ASAN_OPTIONS", harness::ASAN_LEAKS)
            .stdout(Stdio::piped())
            .spawn()
            .expect("run");
        let out = child.stdout.take().expect("stdout");
        let (tx, lines) = mpsc::channel();
        std::thread::spawn(move || {
            for l in BufReader::new(out).lines().map_while(Result::ok) {
                if tx.send(l).is_err() {
                    break;
                }
            }
        });
        Run { child, lines, bin, dir }
    }

    fn line(&self) -> String {
        self.lines.recv_timeout(PATIENCE).expect("a line before the program stuck or ended")
    }

    /// Reads lines up to one that starts with `want`, and answers it.
    fn until(&self, want: &str) -> String {
        loop {
            let l = self.line();
            if l.starts_with(want) {
                return l;
            }
        }
    }

    fn ends_well(mut self) {
        while self.lines.recv_timeout(PATIENCE).is_ok() {}
        assert!(self.child.wait().expect("wait").success());
    }
}

impl Drop for Run {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = std::fs::remove_file(&self.bin);
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

const HEAD: &str = r#"
    type Go { n: Int; }
    topic Start { payload: Go; subject: "start"; }
    topic Other { payload: Go; subject: "other"; }
    fn at(name: String) -> String { return std::env::var("DIR") + "/" + name; }
"#;

/// The pool's other work goes on while a handler waits for a file, and a
/// second waiting call does not queue behind the first.
#[test]
fn a_slow_file_holds_nobody_else_on_the_pool() {
    let src = format!(
        r#"{HEAD}
        locus Reader {{
            bus {{ subscribe Start as on_start; }}
            fn on_start(g: Go) {{
                let s = std::io::fs::read_file(at("slow")) or "failed";
                println("read ", s);
            }}
        }}
        locus Ticker {{
            bus {{ subscribe Other as on_other; }}
            fn on_other(g: Go) {{
                let here = std::io::fs::file_exists(at("slow"));
                println("tick ", g.n, " ", here);
            }}
        }}
        main locus App {{
            params {{ r: Reader = Reader {{ }}; t: Ticker = Ticker {{ }}; }}
            placement {{
                r: cooperative(pool = edge) where async_io;
                t: cooperative(pool = edge) where async_io;
            }}
            bus {{ publish Start; publish Other; }}
            run() {{
                Start <- Go {{ n: 0 }};
                std::time::sleep(50ms);
                let mut i = 1;
                while i <= 3 {{ Other <- Go {{ n: i }}; std::time::sleep(5ms); i = i + 1; }}
                std::time::sleep(200ms);
            }}
        }}
        fn main() {{ App {{ }}; }}
    "#
    );
    let run = Run::start(&src, "hale_offload_slow_file", false);
    // the read is still waiting for a writer: these came past it
    for n in 1..=3 {
        assert_eq!(run.line(), format!("tick {n} true"));
    }
    std::fs::write(run.dir.join("slow"), "late").expect("write the fifo");
    assert_eq!(run.line(), "read late");
    run.ends_well();
}

/// A call in flight when the program stops is finished, and its handler
/// goes on to its end, as when the call held the worker.
#[test]
fn a_stop_waits_for_a_file_call_in_flight() {
    stop_waits(false);
}

#[test]
fn a_stop_waits_for_a_file_call_in_flight_under_asan() {
    stop_waits(true);
}

fn stop_waits(asan: bool) {
    let src = format!(
        r#"{HEAD}
        locus Reader {{
            bus {{ subscribe Start as on_start; }}
            fn on_start(g: Go) {{
                let s = std::io::fs::read_file(at("slow")) or "failed";
                std::io::fs::write_file(at("after"), s) or discard;
                println("finished ", s);
            }}
        }}
        main locus App {{
            params {{ r: Reader = Reader {{ }}; }}
            placement {{ r: cooperative(pool = edge) where async_io; }}
            bus {{ publish Start; }}
            run() {{
                Start <- Go {{ n: 0 }};
                std::time::sleep(50ms);
                println("leaving");
            }}
        }}
        fn main() {{ App {{ }}; }}
    "#
    );
    let run = Run::start(&src, "hale_offload_stop", asan);
    run.until("leaving");
    std::thread::sleep(Duration::from_millis(200));
    std::fs::write(run.dir.join("slow"), "kept").expect("write the fifo");
    assert_eq!(run.line(), "finished kept");
    assert_eq!(std::fs::read_to_string(run.dir.join("after")).expect("the second write"), "kept");
    run.ends_well();
}

/// What a call writes, and the path its error names, are the values it was
/// given: another handler replaces both fields, in place, while it waits.
#[test]
fn a_parked_call_keeps_the_values_it_was_given() {
    keeps_values(false);
}

#[test]
fn a_parked_call_keeps_the_values_it_was_given_under_asan() {
    keeps_values(true);
}

fn keeps_values(asan: bool) {
    let src = format!(
        r#"{HEAD}
        locus Holder {{
            params {{ path: String = ""; body: String = ""; big: String = ""; }}
            bus {{ subscribe Start as on_start; subscribe Other as on_other; }}
            fn on_start(g: Go) {{
                if g.n == 0 {{
                    self.path = at("slow");
                    self.body = "first-" + to_string(1000);
                    return;
                }}
                if g.n == 1 {{
                    std::io::fs::write_file(self.path, self.body) or discard;
                    println("wrote");
                    return;
                }}
                self.path = at("slow");
                let mut big = "0123456789abcdef";
                let mut i = 0;
                while i < 14 {{ big = big + big; i = i + 1; }}
                std::io::fs::write_file(self.path, big) or self.say(err);
            }}
            fn say(e: IoError) {{ println("failed ", e.path); }}
            fn on_other(g: Go) {{
                self.path = at("none");
                self.body = "other-" + to_string(1000 + g.n);
            }}
        }}
        main locus App {{
            params {{ h: Holder = Holder {{ }}; }}
            placement {{ h: cooperative(pool = edge) where async_io; }}
            bus {{ publish Start; publish Other; }}
            run() {{
                let mut k = 1;
                while k <= 2 {{
                    Start <- Go {{ n: 0 }};
                    Start <- Go {{ n: k }};
                    std::time::sleep(100ms);
                    let mut i = 0;
                    while i < 8 {{ Other <- Go {{ n: i }}; std::time::sleep(5ms); i = i + 1; }}
                    println("replaced ", k);
                    std::time::sleep(1s);
                    k = k + 1;
                }}
            }}
        }}
        fn main() {{ App {{ }}; }}
    "#
    );
    let run = Run::start(&src, "hale_offload_values", asan);
    run.until("replaced 1");
    assert_eq!(std::fs::read_to_string(run.dir.join("slow")).expect("read the fifo"), "first-1000");
    run.until("replaced 2");
    // a reader that leaves after a byte: the rest of the write fails
    let mut f = std::fs::File::open(run.dir.join("slow")).expect("open the fifo");
    f.read_exact(&mut [0u8; 1]).expect("a byte");
    drop(f);
    let failed = run.until("failed ");
    assert_eq!(failed, format!("failed {}", run.dir.join("slow").display()));
    run.ends_well();
}

/// Every file call, and a lookup, answers on an async_io pool what it
/// answers on main, errors included.
#[test]
fn the_calls_answer_the_same_parked_or_not() {
    same_answers(false);
}

#[test]
fn the_calls_answer_the_same_parked_or_not_under_asan() {
    same_answers(true);
}

fn same_answers(asan: bool) {
    let body = r#"
        fn kind(e: IoError) -> String { return e.kind + " " + std::str::replace(e.path, std::env::var("DIR"), ""); }
        @unbounded
        fn all(d: String) -> () fallible(IoError) {
            std::io::fs::mkdir(d) or raise;
            let f = d + "/a.txt";
            std::io::fs::write_file(f, "one\ntwo\n") or raise;
            std::io::fs::write_file_append(f, "three") or raise;
            println("text ", std::io::fs::read_file(f) or raise);
            println("size ", std::io::fs::file_size(f) or raise);
            std::io::fs::write_bytes(d + "/b", b"a\x00b") or raise;
            println("bytes ", len(std::io::fs::read_bytes(d + "/b") or raise));
            std::io::fs::write_file(d + "/empty", "") or raise;
            println("empty ", len(std::io::fs::read_bytes(d + "/empty") or raise), len(std::io::fs::read_file(d + "/empty") or raise));
            println("names ", std::io::fs::list_dir_count(d) or raise);
            std::io::fs::rename(d + "/b", d + "/c") or raise;
            println("exists ", std::io::fs::file_exists(d + "/b"), " ", std::io::fs::file_exists(d + "/c"));
            std::io::fs::unlink(d + "/c") or raise;
            let t = std::io::fs::mktemp(d + "/t-", ".x") or raise;
            println("temp ", std::str::starts_with(t, d + "/t-"), " ", std::io::fs::file_exists(t));
            println("missing ", std::io::fs::read_file(d + "/none") or kind(err));
            println("missing size ", std::io::fs::file_size(d + "/none") or len(kind(err)));
            println("dir ", std::io::fs::read_file(d) or kind(err));
        }
    "#;
    let src = format!(
        r#"{HEAD}{body}
        locus Parked {{
            bus {{ subscribe Start as on_start; }}
            fn on_start(g: Go) {{ all(at("pool")) or println("raised ", kind(err)); println("end"); }}
        }}
        main locus App {{
            params {{ p: Parked = Parked {{ }}; }}
            placement {{ p: cooperative(pool = edge) where async_io; }}
            bus {{ publish Start; }}
            run() {{
                all(at("main")) or println("raised ", kind(err));
                println("end");
                Start <- Go {{ n: 0 }};
                std::time::sleep(1s);
            }}
        }}
        fn main() {{ App {{ }}; }}
    "#
    );
    let run = Run::start(&src, "hale_offload_same", asan);
    let part = |whose: &str| {
        let mut out = Vec::new();
        loop {
            let l = run.line();
            if l == "end" {
                return out;
            }
            out.push(l.replace(whose, "/D"));
        }
    };
    let on_main = part("/main");
    let on_pool = part("/pool");
    assert!(on_main.iter().any(|l| l == "missing not_found /D/none"), "{on_main:?}");
    assert!(!on_main.iter().any(|l| l.starts_with("raised")), "{on_main:?}");
    assert_eq!(on_main, on_pool);
    run.ends_well();
}
