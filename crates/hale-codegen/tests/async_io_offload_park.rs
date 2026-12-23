//! GH #2532: a file call or a name lookup on a `where async_io` pool parks
//! its coroutine while a helper thread makes it. A FIFO stands in for a slow
//! disk: opening one waits for the other end, for as long as the test likes.

use std::io::{BufRead, BufReader, Read};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::time::Duration;

#[path = "../../hale-types/tests/support/entries.rs"]
mod entries;
#[path = "support/harness.rs"]
mod harness;
#[path = "support/build.rs"]
mod build_opts;

/// How long a line may take before the program counts as stuck.
const PATIENCE: Duration = Duration::from_secs(20);

/// A built program and the directory, `DIR` to it, that holds the FIFO
/// `slow`. Both go with it.
struct Prog {
    bin: PathBuf,
    dir: PathBuf,
}

impl Prog {
    fn build(src: &str, tag: &str, asan: bool) -> Prog {
        let bin = harness::unique_bin(tag);
        if asan {
            harness::build_source_asan(src, &bin);
        } else {
            let program = hale_syntax::parse_source(src).expect("parse");
            let bundle = hale_types::Bundle::new([(tag.to_string(), &program)].into_iter().collect());
            // a recording is replayed only by the model that made it
            let options = hale_codegen::BuildOptions {
                model_hash: Some(entries::model_shape_hash(&bundle)),
                ..build_opts::options()
            };
            build_opts::build_source(src, &bin, &options).expect("build");
        }
        let dir = bin.with_extension("d");
        std::fs::create_dir_all(&dir).expect("mkdir");
        assert!(Command::new("mkfifo").arg(dir.join("slow")).status().expect("mkfifo").success());
        Prog { bin, dir }
    }

    /// Starts it, its stderr to the file `err` of its directory.
    fn run(&self, env: &[(&str, PathBuf)]) -> Run {
        self.run_fed(env, false)
    }

    /// As `run`, with a stdin the test writes to (`Run::stdin`).
    fn run_fed(&self, env: &[(&str, PathBuf)], fed: bool) -> Run {
        let err = std::fs::File::create(self.dir.join("err")).expect("stderr file");
        let mut child = Command::new(&self.bin)
            .env("DIR", &self.dir)
            .env("ASAN_OPTIONS", harness::ASAN_LEAKS)
            .envs(env.iter().map(|(k, v)| (k, v)))
            .stdin(if fed { Stdio::piped() } else { Stdio::null() })
            .stdout(Stdio::piped())
            .stderr(err)
            .spawn()
            .expect("run");
        let stdin = child.stdin.take();
        let out = child.stdout.take().expect("stdout");
        let (tx, lines) = mpsc::channel();
        std::thread::spawn(move || {
            for l in BufReader::new(out).lines().map_while(Result::ok) {
                if tx.send(l).is_err() {
                    break;
                }
            }
        });
        Run { child, lines, err: self.dir.join("err"), stdin }
    }

    /// Answers whoever waits on the FIFO.
    fn answer(&self, text: &str) {
        std::fs::write(self.dir.join("slow"), text).expect("write the fifo");
    }
}

impl Drop for Prog {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.bin);
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

struct Run {
    stdin: Option<std::process::ChildStdin>,
    child: Child,
    lines: mpsc::Receiver<String>,
    err: PathBuf,
}

impl Run {
    fn line(&self) -> String {
        self.lines.recv_timeout(PATIENCE).unwrap_or_else(|e| panic!("no line ({e}); stderr:\n{}", self.stderr()))
    }

    fn stderr(&self) -> String {
        std::fs::read_to_string(&self.err).unwrap_or_default()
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
        let status = self.child.wait().expect("wait");
        assert!(status.success(), "{status}; stderr:\n{}", self.stderr());
    }
}

impl Drop for Run {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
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
    let prog = Prog::build(&src, "hale_offload_slow_file", false);
    let run = prog.run(&[]);
    // the read is still waiting for a writer: these came past it
    for n in 1..=3 {
        assert_eq!(run.line(), format!("tick {n} true"));
    }
    prog.answer("late");
    assert_eq!(run.line(), "read late");
    run.ends_well();
}

/// A handler whose read is still out when the program ends, and that writes
/// a file after it.
fn reader_past_the_end() -> String {
    format!(
        r#"{HEAD}
        locus Reader {{
            params {{ dir: String = ""; }}
            bus {{ subscribe Start as on_start; }}
            fn on_start(g: Go) {{
                let s = std::io::fs::read_file(self.dir + "/slow") or "failed";
                std::io::fs::write_file(self.dir + "/after", s) or discard;
                println("finished ", s);
            }}
        }}
        main locus App {{
            params {{ r: Reader = Reader {{ dir: std::env::var("DIR") }}; }}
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
    )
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
    let src = reader_past_the_end();
    let prog = Prog::build(&src, "hale_offload_stop", asan);
    let run = prog.run(&[]);
    run.until("leaving");
    std::thread::sleep(Duration::from_millis(200));
    prog.answer("kept");
    assert_eq!(run.line(), "finished kept");
    assert_eq!(std::fs::read_to_string(prog.dir.join("after")).expect("the second write"), "kept");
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
    let prog = Prog::build(&src, "hale_offload_values", asan);
    let run = prog.run(&[]);
    run.until("replaced 1");
    assert_eq!(std::fs::read_to_string(prog.dir.join("slow")).expect("read the fifo"), "first-1000");
    run.until("replaced 2");
    // a reader that leaves after a byte: the rest of the write fails
    let mut f = std::fs::File::open(prog.dir.join("slow")).expect("open the fifo");
    f.read_exact(&mut [0u8; 1]).expect("a byte");
    drop(f);
    let failed = run.until("failed ");
    assert_eq!(failed, format!("failed {}", prog.dir.join("slow").display()));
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
            // a regular file is no directory: listing it fails (it counted 0)
            println("not dir ", std::io::fs::list_dir_count(f) or -1, " ", std::io::fs::list_dir_at(f, 0) or kind(err));
            std::io::fs::mkdir(d + "/e") or raise;
            println("empty dir ", std::io::fs::list_dir_count(d + "/e") or -1);
            println("kinds ", std::io::fs::is_dir(d), " ", std::io::fs::is_file(d), " ", std::io::fs::is_dir(f), " ", std::io::fs::is_file(f), " ", std::io::fs::is_dir(d + "/none"));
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
    let prog = Prog::build(&src, "hale_offload_same", asan);
    let run = prog.run(&[]);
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
    assert!(on_main.iter().any(|l| l == "not dir -1 not_dir /D/a.txt"), "{on_main:?}");
    assert!(on_main.iter().any(|l| l == "empty dir 0"), "{on_main:?}");
    assert!(on_main.iter().any(|l| l == "kinds true false false true false"), "{on_main:?}");
    assert!(!on_main.iter().any(|l| l.starts_with("raised")), "{on_main:?}");
    assert_eq!(on_main, on_pool);
    run.ends_well();
}

/// A replay waits for the call too, at its shutdown and at the recorded
/// resume, though its disk is slower than the recording's by more than the
/// replay holds any other step for.
#[test]
fn a_replay_waits_for_a_file_call_in_flight() {
    let prog = Prog::build(&reader_past_the_end(), "hale_offload_replay", false);
    let rec = prog.dir.join("rec");
    let recorded = prog.run(&[("LOTUS_OBS_RECORD", rec.clone())]);
    recorded.until("leaving");
    prog.answer("kept");
    assert_eq!(recorded.line(), "finished kept");
    recorded.ends_well();
    std::fs::remove_file(prog.dir.join("after")).expect("the recording's second write");

    let replayed = prog.run(&[("LOTUS_REPLAY", rec)]);
    replayed.until("leaving");
    std::thread::sleep(Duration::from_millis(1800));
    prog.answer("kept");
    assert_eq!(replayed.line(), "finished kept");
    assert!(prog.dir.join("after").exists(), "the handler went on to its second write");
    while replayed.lines.recv_timeout(PATIENCE).is_ok() {}
    let err = replayed.stderr();
    // (the environment's values are withheld from a recording, and named)
    assert!(err.contains("hale replay: 1 divergences") && err.contains("env.var"), "{err}");
    assert!(!err.contains("async-"), "every recorded step was met: {err}");
    replayed.ends_well();
}

/// A `getaddrinfo` that waits for the FIFO and then knows no such name, put
/// before the system's in the program it is loaded into.
const SLOW_RESOLVER: &str = r#"
#include <fcntl.h>
#include <netdb.h>
#include <stdio.h>
#include <stdlib.h>
#include <unistd.h>
int slow_getaddrinfo(const char *h, const char *p, const struct addrinfo *i, struct addrinfo **r) {
    char path[4096], b;
    (void)h; (void)p; (void)i;
    snprintf(path, sizeof path, "%s/slow", getenv("DIR"));
    int fd = open(path, O_RDONLY);
    while (read(fd, &b, 1) > 0) {}
    close(fd);
    *r = 0;
    return EAI_NONAME;
}
#ifdef __APPLE__
__attribute__((used, section("__DATA,__interpose"))) static struct { const void *now, *was; }
    put = { (const void *)slow_getaddrinfo, (const void *)getaddrinfo };
#else
int getaddrinfo(const char *h, const char *p, const struct addrinfo *i, struct addrinfo **r) {
    return slow_getaddrinfo(h, p, i, r);
}
#endif
"#;

/// A slow name server holds nobody else on the pool, for a lookup and for a
/// dial by name, and a failed lookup names the host it was asked for though
/// its field has since been replaced in place.
#[test]
fn a_slow_name_server_holds_nobody_else_on_the_pool() {
    let src = format!(
        r#"{HEAD}
        locus Holder {{
            params {{ host: String = ""; }}
            bus {{ subscribe Start as on_start; subscribe Other as on_other; }}
            fn on_start(g: Go) {{
                self.host = "a" + to_string(1000) + ".invalid";
                if g.n == 1 {{
                    let none: bounded[String; 32] = [];
                    let a = std::net::resolve(self.host) or self.say(err, none);
                    println("looked up ", a.count());
                    return;
                }}
                let fd = std::io::tcp::connect(self.host, 80) or -1;
                println("dialled ", fd);
            }}
            fn say(e: IoError, none: bounded[String; 32]) -> bounded[String; 32] {{
                println("failed ", e.kind, " ", e.path);
                return none;
            }}
            fn on_other(g: Go) {{
                self.host = "b" + to_string(1000 + g.n) + ".invalid";
                println("tick ", g.n);
            }}
        }}
        main locus App {{
            params {{ h: Holder = Holder {{ }}; }}
            placement {{ h: cooperative(pool = edge) where async_io; }}
            bus {{ publish Start; publish Other; }}
            run() {{
                let mut k = 1;
                while k <= 2 {{
                    Start <- Go {{ n: k }};
                    std::time::sleep(50ms);
                    let mut i = 1;
                    while i <= 3 {{ Other <- Go {{ n: i }}; std::time::sleep(5ms); i = i + 1; }}
                    std::time::sleep(500ms);
                    k = k + 1;
                }}
            }}
        }}
        fn main() {{ App {{ }}; }}
    "#
    );
    let prog = Prog::build(&src, "hale_offload_lookup", false);
    let (c, lib) = (prog.dir.join("slow.c"), prog.dir.join("slow.so"));
    std::fs::write(&c, SLOW_RESOLVER).expect("write the shim");
    let cc = Command::new("cc").args(["-shared", "-fPIC", "-o"]).arg(&lib).arg(&c).status().expect("cc");
    assert!(cc.success());
    let preload = if cfg!(target_os = "macos") { "DYLD_INSERT_LIBRARIES" } else { "LD_PRELOAD" };
    let run = prog.run(&[(preload, lib)]);
    for done in ["failed not_found a1000.invalid", "dialled -1"] {
        for n in 1..=3 {
            assert_eq!(run.line(), format!("tick {n}"), "before the resolver answers");
        }
        prog.answer("x");
        assert_eq!(run.line(), done);
        if done.starts_with("failed") {
            assert_eq!(run.line(), "looked up 0");
        }
    }
    run.ends_well();
}

/// A local read from a field before a held-open file's open or write is the
/// value it was bound to after it, though another handler replaced the field
/// in place while the call was out (#2533 review).
#[test]
fn a_local_read_before_a_parked_open_or_write_keeps_its_value() {
    let src = format!(
        r#"{HEAD}
        locus Holder {{
            params {{ tag: String = ""; }}
            bus {{ subscribe Start as on_start; subscribe Other as on_other; }}
            fn on_start(g: Go) {{
                let slow = at("slow");
                let big = std::bytes::from_string(std::str::repeat("0123456789abcdef", 16384));
                self.tag = "first-" + to_string(1000);
                let before_open = self.tag;
                let f = std::io::file::open(slow, "w") or {{ println("no open"); return; }};
                println("opened ", before_open);
                self.tag = "first-" + to_string(2000);
                let before_write = self.tag;
                std::io::file::write_bytes(f, big) or discard;
                println("written ", before_write);
            }}
            fn on_other(g: Go) {{
                self.tag = "other-" + to_string(1000 + g.n);
                println("replaced ", g.n);
            }}
        }}
        main locus App {{
            params {{ h: Holder = Holder {{ }}; }}
            placement {{ h: cooperative(pool = edge) where async_io; }}
            bus {{ publish Start; publish Other; }}
            run() {{
                Start <- Go {{ n: 0 }};
                std::time::sleep(100ms);
                Other <- Go {{ n: 1 }};
                std::time::sleep(600ms);
                Other <- Go {{ n: 2 }};
                std::time::sleep(600ms);
            }}
        }}
        fn main() {{ App {{ }}; }}
    "#
    );
    let prog = Prog::build(&src, "hale_offload_local", false);
    let run = prog.run(&[]);
    assert_eq!(run.line(), "replaced 1");
    // the open ends here, the write once this end reads
    let mut f = std::fs::File::open(prog.dir.join("slow")).expect("open the fifo");
    assert_eq!(run.line(), "opened first-1000");
    assert_eq!(run.line(), "replaced 2");
    let mut all = Vec::new();
    f.read_to_end(&mut all).expect("read the fifo");
    assert_eq!(all.len(), 16 * 16384);
    assert_eq!(run.line(), "written first-2000");
    run.ends_well();
}

/// GH #2532, the second part: starting a process and waiting for one, and a
/// stdin read, park on an async_io pool; GH #2535: so does `yield`. Each
/// handler below waits while `Ticker`, on the same pool, keeps answering.
const WAITS: &str = r#"
    type Go { n: Int; }
    topic Start { payload: Go; subject: "start"; }
    topic Tick { payload: Go; subject: "tick"; }
    topic Answer { payload: Go; subject: "answer"; }
    locus Waiter {
        params { answered: Bool = false; }
        bus { subscribe Start as on_start; subscribe Answer as on_answer; }
        fn on_answer(g: Go) { self.answered = true; }
        @unbounded
        fn on_start(g: Go) {
            if g.n == 1 {
                let o = std::process::run("sleep\n0.4") or { println("run failed"); return; };
                println("done run ", o.code);
            } else if g.n == 2 {
                let c = std::process::spawn("sleep\n0.4") or { println("spawn failed"); return; };
                let code = std::process::wait(c) or -9;
                println("done wait ", code);
            } else if g.n == 3 {
                println("done stdin ", std::io::stdin::read_line());
            } else {
                while !self.answered { yield; }
                println("done yield");
            }
        }
    }
    locus Ticker {
        bus { subscribe Tick as on_tick; }
        fn on_tick(g: Go) { println("tick ", g.n); }
    }
    main locus App {
        params { w: Waiter = Waiter { }; t: Ticker = Ticker { }; }
        placement {
            w: cooperative(pool = edge) where async_io;
            t: cooperative(pool = edge) where async_io;
        }
        bus { publish Start; publish Tick; publish Answer; }
        run() {
            let mut k = 1;
            while k <= 4 {
                Start <- Go { n: k };
                std::time::sleep(30ms);
                let mut i = 1;
                while i <= 3 { Tick <- Go { n: k * 10 + i }; std::time::sleep(30ms); i = i + 1; }
                if k == 4 { Answer <- Go { n: 0 }; }
                std::time::sleep(600ms);
                k = k + 1;
            }
        }
    }
    fn main() { App { }; }
"#;

#[test]
fn a_process_a_wait_stdin_and_yield_hold_nobody_else_on_the_pool() {
    let prog = Prog::build(WAITS, "hale_offload_waits", false);
    let mut run = prog.run_fed(&[], true);
    for (k, done) in [(1, "done run 0"), (2, "done wait 0"), (3, "done stdin a typed line"), (4, "done yield")] {
        // the ticks come while the handler waits, and its end after them
        for i in 1..=3 {
            assert_eq!(run.line(), format!("tick {}", k * 10 + i), "while {done:?} waits");
        }
        if k == 3 {
            use std::io::Write;
            let mut w = run.stdin.take().expect("stdin");
            writeln!(w, "a typed line").expect("write stdin");
        }
        assert_eq!(run.line(), done);
    }
    run.ends_well();
}

/// A process started from a helper thread gets the signal mask of the
/// handler that asked for it, not the helper's, which blocks every signal:
/// a child that signals itself ends by that signal.
#[test]
fn a_child_started_while_parked_can_be_signalled() {
    let src = r#"
        type Go { n: Int; }
        topic Start { payload: Go; subject: "start"; }
        locus R {
            bus { subscribe Start as on_start; }
            fn on_start(g: Go) {
                let o = std::process::run("sh\n-c\nkill -TERM $$; echo still here") or { println("run failed"); return; };
                println("signal ", o.signal, " out [", std::str::trim(o.stdout), "]");
            }
        }
        main locus App {
            params { r: R = R { }; }
            placement { r: cooperative(pool = edge) where async_io; }
            bus { publish Start; }
            run() { Start <- Go { n: 0 }; std::time::sleep(500ms); }
        }
        fn main() { App { }; }
    "#;
    let prog = Prog::build(src, "hale_offload_signal", false);
    let run = prog.run(&[]);
    assert_eq!(run.line(), "signal 15 out []");
    run.ends_well();
}

/// #2540 review: a process call that fails before it starts its child
/// (a working directory that does not exist) answers its error, and two
/// process calls at once do not hold each other's output open: the quick
/// one is answered while the slow one still runs.
#[test]
fn process_calls_fail_cleanly_and_overlap() {
    let src = r#"
        type Go { n: Int; }
        topic Start { payload: Go; subject: "start"; }
        locus R {
            bus { subscribe Start as on_start; }
            fn on_start(g: Go) {
                if g.n == 0 {
                    let o = std::process::run_with("true", std::process::SpawnOptions { cwd: "/no/such/dir" }) or {
                        println("refused ", err.kind);
                        return;
                    };
                    println("ran ", o.code);
                } else if g.n == 1 {
                    let o = std::process::run("sleep\n1") or { println("slow failed"); return; };
                    println("slow ", o.code);
                } else {
                    let o = std::process::run("echo\nquick") or { println("quick failed"); return; };
                    println("quick ", std::str::trim(o.stdout));
                }
            }
        }
        main locus App {
            params { r: R = R { }; }
            placement { r: cooperative(pool = edge) where async_io; }
            bus { publish Start; }
            run() {
                Start <- Go { n: 0 };
                std::time::sleep(200ms);
                Start <- Go { n: 1 };
                std::time::sleep(50ms);
                Start <- Go { n: 2 };
                std::time::sleep(1500ms);
            }
        }
        fn main() { App { }; }
    "#;
    let prog = Prog::build(src, "hale_offload_process_errors", false);
    let run = prog.run(&[]);
    assert_eq!(run.line(), "refused not_found");
    assert_eq!(run.line(), "quick quick", "answered before the slow one ends");
    assert_eq!(run.line(), "slow 0");
    run.ends_well();
}

/// #2540 review: a child past its deadline that ignores TERM is stopped
/// (TERM, the grace, KILL, the reap) off the pool's worker: a locus on the
/// same pool keeps answering through it.
#[test]
fn stopping_an_overdue_child_holds_nobody_else_on_the_pool() {
    let src = r#"
        type Go { n: Int; }
        topic Start { payload: Go; subject: "start"; }
        topic Tick { payload: Go; subject: "tick"; }
        locus Waiter {
            bus { subscribe Start as on_start; }
            fn on_start(g: Go) {
                let c = std::process::spawn_with("sh\n-c\ntrap '' TERM; sleep 5", std::process::SpawnOptions { timeout: 50ms }) or { println("spawn failed"); return; };
                std::time::sleep(100ms);
                let code = std::process::wait(c) or -9;
                println("stopped ", code);
            }
        }
        locus Ticker {
            bus { subscribe Tick as on_tick; }
            fn on_tick(g: Go) { println("tick ", g.n); }
        }
        main locus App {
            params { w: Waiter = Waiter { }; t: Ticker = Ticker { }; }
            placement {
                w: cooperative(pool = edge) where async_io;
                t: cooperative(pool = edge) where async_io;
            }
            bus { publish Start; publish Tick; }
            run() {
                Start <- Go { n: 0 };
                std::time::sleep(130ms);
                let mut i = 1;
                while i <= 3 { Tick <- Go { n: i }; std::time::sleep(15ms); i = i + 1; }
                std::time::sleep(600ms);
            }
        }
        fn main() { App { }; }
    "#;
    let prog = Prog::build(src, "hale_offload_overdue", false);
    let run = prog.run(&[]);
    for n in 1..=3 {
        assert_eq!(run.line(), format!("tick {n}"), "the ticks come while the child is stopped");
    }
    assert!(run.line().starts_with("stopped "));
    run.ends_well();
}

/// #2540 review: a line read (on a helper) and a timed byte read (parked on
/// the worker) on one pool, and one newline on a stdin whose writer stays
/// open. Every in-process stdin read takes one lock and reads only what
/// is there, so whichever reader misses the newline waits on: the byte
/// reader to its deadline, the line reader to the next line. Neither
/// holds the pool.
#[test]
fn a_line_reader_and_a_byte_reader_share_stdin_without_holding_the_pool() {
    let src = r#"
        type Go { n: Int; }
        topic Start { payload: Go; subject: "start"; }
        topic Tick { payload: Go; subject: "tick"; }
        locus Lines {
            bus { subscribe Start as on_start; }
            fn on_start(g: Go) { println("line [", std::io::stdin::read_line(), "]"); }
        }
        locus OneByte {
            bus { subscribe Start as on_start; }
            fn on_start(g: Go) { println("byte ", std::io::stdin::read_byte(400)); }
        }
        locus Ticker {
            bus { subscribe Tick as on_tick; }
            fn on_tick(g: Go) { println("tick ", g.n); }
        }
        main locus App {
            params { l: Lines = Lines { }; b: OneByte = OneByte { }; t: Ticker = Ticker { }; }
            placement {
                l: cooperative(pool = edge) where async_io;
                b: cooperative(pool = edge) where async_io;
                t: cooperative(pool = edge) where async_io;
            }
            bus { publish Start; publish Tick; }
            run() {
                Start <- Go { n: 0 };
                let mut i = 1;
                while i <= 12 { std::time::sleep(50ms); Tick <- Go { n: i }; i = i + 1; }
                std::time::sleep(300ms);
            }
        }
        fn main() { App { }; }
    "#;
    use std::io::Write;
    let prog = Prog::build(src, "hale_offload_stdin_mix", false);
    let mut run = prog.run_fed(&[], true);
    let mut w = run.stdin.take().expect("stdin");
    assert_eq!(run.line(), "tick 1");
    w.write_all(b"\n").expect("write stdin");
    w.flush().expect("flush");
    let (mut ticks, mut byte, mut line) = (1, None::<String>, None::<String>);
    while ticks < 12 {
        let l = run.line();
        if l.starts_with("tick ") {
            ticks += 1;
            assert_eq!(l, format!("tick {ticks}"), "the ticks keep coming");
            if ticks == 10 && line.is_none() {
                w.write_all(b"x\n").expect("write stdin");
                w.flush().expect("flush");
            }
        } else if l.starts_with("byte ") {
            byte = Some(l);
        } else if l.starts_with("line ") {
            line = Some(l);
        }
    }
    while byte.is_none() || line.is_none() {
        let l = run.line();
        if l.starts_with("byte ") {
            byte = Some(l);
        } else if l.starts_with("line ") {
            line = Some(l);
        }
    }
    let (byte, line) = (byte.unwrap(), line.unwrap());
    // one of the two took the newline; the other waited on, and ended
    assert!(
        (byte == "byte 10" && line == "line [x]") || (byte == "byte -1" && line == "line []"),
        "{byte} / {line}"
    );
    drop(w);
    run.ends_well();
}

/// #2540 review: the process ends while a handler's deadline stop is in
/// its grace. The child's leader ends on TERM; a descendant ignores it and
/// would write `alive` a second later. The stop finishes before the pool
/// goes (its KILL reaches the group), so nothing is left to write it.
#[test]
fn a_stop_in_its_grace_finishes_when_the_process_ends() {
    let src = r#"
        type Go { n: Int; }
        topic Start { payload: Go; subject: "start"; }
        locus Waiter {
            bus { subscribe Start as on_start; }
            fn on_start(g: Go) {
                let cmd = "sh\n-c\n(trap '' TERM; sleep 1; echo alive > " + std::env::var("DIR") + "/alive) & sleep 30";
                let c = std::process::spawn_with(cmd, std::process::SpawnOptions { timeout: 50ms }) or { println("spawn failed"); return; };
                let code = std::process::wait(c) or -9;
                println("stopped ", code);
            }
        }
        main locus App {
            params { w: Waiter = Waiter { }; }
            placement { w: cooperative(pool = edge) where async_io; }
            bus { publish Start; }
            run() {
                Start <- Go { n: 0 };
                // ends while the stop (from 50 ms, a 100 ms grace) is in its grace
                std::time::sleep(90ms);
            }
        }
        fn main() { App { }; }
    "#;
    let prog = Prog::build(src, "hale_offload_stop_at_exit", false);
    let run = prog.run(&[("DIR", prog.dir.clone())]);
    run.ends_well();
    std::thread::sleep(Duration::from_millis(1500));
    assert!(!prog.dir.join("alive").exists(), "the TERM-ignoring descendant outlived the program");
}

/// #2546 review: a call run inline on its caller's coroutine, its handler
/// parked untimed (a UDP receive no one sends to) when the program ends.
/// The pool abandons the coroutine; what its inline frame owned (the
/// running cell's payload, the hold the receiver's replaced, the cells
/// still kept) is released with it: the program ends, with nothing leaked
/// or read after free (LeakSanitizer is Linux's).
#[test]
fn an_inline_call_abandoned_parked_releases_its_frame_under_asan() {
    let src = r#"
        type Work { key: Int; }
        type Answer { value: Int; }
        locus Store {
            fn run_one(w: Work) -> Answer {
                let u = std::io::udp::bind("127.0.0.1", 0) or -1;
                let d = std::io::udp::recv_with_source(u, 64) or b"";
                return Answer { value: w.key };
            }
        }
        api Stored { rpc Store::run_one; }
        locus Server {
            params {
                store: Store = Store { };
                api: api::Exposure = api::serve(Stored, intra_process::Rpc { }, as: "stored", bound: 4, on_full: wait);
            }
        }
        type Go { n: Int; }
        topic Start { payload: Go; subject: "start"; }
        locus Asker {
            params { db: api::Client = api::client(Stored, intra_process::Client { exposure: "stored" }); }
            bus { subscribe Start as on_start; }
            fn on_start(g: Go) { let o = self.db.store_run_one(Work { key: 1 }); println("answered"); }
        }
        main locus App {
            params { server: Server = Server { }; a: Asker = Asker { }; }
            placement {
                server: cooperative(pool = db) where async_io;
                a: cooperative(pool = db) where async_io;
            }
            bus { publish Start; }
            run() { Start <- Go { n: 0 }; std::time::sleep(100ms); println("main done"); }
        }
        fn main() { App { }; }
    "#;
    let prog = Prog::build(src, "hale_offload_inline_abandoned_asan", true);
    let run = prog.run(&[]);
    assert_eq!(run.line(), "main done");
    let err = run.stderr();
    assert!(!err.contains("Sanitizer"), "{err}");
    run.ends_well();
}
