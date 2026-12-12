//! GH #2397: what `http::Rest`'s fallback keeps of a large request body
//! while the handler runs, counted in arena bytes, not resident pages.
//!
//! RSS cannot tell the shapes apart: the receive buffer grows by doubling
//! and glibc keeps the freed intermediate buffers resident (Linux reads a
//! body more than macOS for the same live copies), and once a first upload
//! has warmed the allocator a slice copy reuses freed pages and shows no
//! growth at all. The arenas are exact: the residency dump
//! (`LOTUS_ARENA_RESIDENCY=1`, `std::process::dump_arena_residency`)
//! reports the bytes live in every arena's chunks (`chunk_bytes_live`), and
//! the handler takes one while the request is live. The fallback hands the receive buffer over as
//! `body_bytes` (one arena copy) and `body` is its String view (one more):
//! two bodies. The shape before held a slice copy beside the buffer:
//! three. v0.42.0 held five.
use std::process::Command;
#[path = "support/harness.rs"]
mod harness;
#[path = "support/build.rs"]
mod build_opts;

const MIB: usize = 1024 * 1024;

const PROGRAM: &str = r#"
    type Health { status: String; }
    type Done { ok: Bool; }
    api Shop { rpc Probe::live at "GET /healthz"; }
    locus Tokens {
        fn principal(token: String) -> std::api::Principal {
            return std::api::Principal { mode: "bearer", name: "user" };
        }
        fn refused() -> String { return "no such token"; }
    }
    locus Probe { fn live() -> Health { return Health { status: "live" }; } }
    // the fallback dumps the arenas while the body is live, then answers
    // with its length
    locus Front {
        fn handle(req: std::http::Request) -> std::http::Response {
            if len(req.body_bytes) > 1000000 {
                let _ = std::process::dump_arena_residency();
            }
            return std::http::Response { status: 200, body: to_string(len(req.body_bytes)) };
        }
    }
    fn post_bytes(url: String, body: Bytes) -> std::http::ClientResponse {
        let u = std::http::parse_url(url) or std::http::Url { };
        let req = std::http::ClientRequest { method: "POST", url: u, body: body };
        return std::http::request(req) or std::http::ClientResponse { status: -1, headers: "", body: b"" };
    }
    fn big(mib: Int) -> Bytes {
        let mut piece = "";
        let mut j = 0;
        while j < 1024 {
            piece = piece + "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
            j = j + 1;
        }
        let mut b = std::bytes::BytesBuilder { };
        let mut i = 0;
        while i < mib * 16 { b.append(std::bytes::from_string(piece)); i = i + 1; }
        return b.finish() or std::bytes::from_string("");
    }
    locus Driver {
        params { web: String = ""; }
        bus { publish "rest.done" of type Done; }
        run() {
            let base = "http://" + self.web;
            let warm = post_bytes(base + "/upload", std::bytes::from_string("warm"));
            std::test::assert_eq_int(warm.status, 200, "the fallback answers");
            let body = big(SIZE_MIB);
            // the arenas before the upload, from the client's side
            let _ = std::process::dump_arena_residency();
            let r = post_bytes(base + "/upload", body);
            std::test::assert_eq_int(r.status, 200, "the upload is answered");
            println("body ", std::str::from_bytes(r.body));
            "rest.done" <- Done { ok: true };
        }
    }
    main locus App {
        params {
            tokens: Tokens = Tokens { };
            probe: Probe = Probe { };
            front: Front = Front { };
            web: api::Exposure = api::serve(
                Shop,
                http::Rest { bind: "127.0.0.1:0", codec: json, principals: self.tokens, fallback: self.front, max_request_bytes: 33554432 },
                as: "web",
                bound: 8,
                on_full: refuse
            );
            driver: Driver = Driver { web: std::str::clone(self.web.address) };
            finished: Bool = false;
        }
        bus { subscribe "rest.done" as on_done of type Done; }
        placement {
            web: cooperative(pool = edge) where async_io;
            front: cooperative(pool = edge) where async_io;
            probe: cooperative(pool = work) where async_io;
            driver: cooperative(pool = client) where async_io;
        }
        run() {
            let mut i = 0;
            while !self.finished && i < 3000 { std::time::sleep(10ms); i = i + 1; }
            std::test::assert(self.finished, "the client ran to its end");
            self.web.stop();
            std::process::exit(0);
        }
        fn on_done(d: Done) { self.finished = d.ok; }
    }
    fn main() { App { }; }
"#;

/// The bytes live in the arenas' chunks at each dump, in the order the
/// dumps came: one `[arena_residency peak] … chunk_bytes_live=N` line per
/// dump, read in file order (it is printed beside the dump's header).
fn live_per_dump(stderr: &str) -> Vec<usize> {
    stderr
        .lines()
        .filter(|l| l.contains("[arena_residency peak]"))
        .filter_map(|l| l.rsplit("chunk_bytes_live=").next()?.split_whitespace().next()?.parse::<usize>().ok())
        .collect()
}

#[test]
fn the_fallback_holds_a_large_body_twice_while_the_handler_runs() {
    let size_mib = 8;
    let src = PROGRAM.replace("SIZE_MIB", &size_mib.to_string());
    let bin = harness::unique_bin("api_rest_body_residency");
    build_opts::build_source(&src, &bin, &build_opts::options()).expect("build");
    let out = Command::new(&bin).env("LOTUS_ARENA_RESIDENCY", "1").output().expect("run");
    let _ = std::fs::remove_file(&bin);
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{:?}\n{stdout}\n{stderr}", out.status);
    let n = size_mib * MIB;
    assert!(stdout.contains(&format!("body {n}")), "the handler saw every byte:\n{stdout}");
    let used = live_per_dump(&stderr);
    // the client's dump before the upload, the handler's during it (and
    // any the runtime adds at exit)
    assert!(used.len() >= 2, "a dump before the upload and one in the handler:\n{stderr}");
    let grew = used[1].saturating_sub(used[0]);
    let bodies = grew as f64 / n as f64;
    assert!(
        bodies < 2.5,
        "the fallback keeps {bodies:.2} bodies of arena live through the handler ({} -> {} live, body {n}): \
         the receive buffer handed over as body_bytes and its String view are two; a slice copy beside them \
         would be three",
        used[0],
        used[1]
    );
    assert!(
        bodies > 1.5,
        "the handler's dump should see the two live copies, got {bodies:.2} bodies ({} -> {} live):\n{stderr}",
        used[0],
        used[1]
    );
}
