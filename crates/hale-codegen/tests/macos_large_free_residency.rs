//! GH #2489: on macOS a freed large block stays resident ("Malloc Large
//! (empty)") until a later allocation reuses it, and a value that grows
//! round over round never repeats a size. An agent asking a model once a
//! round, its request one conversation bigger each time, grew its resident
//! set by about the conversation every round. The two places such a value
//! lands are both covered: an arena chunk of 1 MiB or more is mapped, so
//! its release unmaps it, and a `BytesBuilder` (what `std::json::Builder`
//! writes into) grows past 1 MiB into a fresh block instead of `realloc`.
//!
//! The oracle is the program's resident set after 200 rounds of a JSON
//! request ~37 KB bigger each round: 390 MB before, about 22 MB with both.

#![cfg(target_os = "macos")]

use std::io::{BufRead, BufReader};
use std::process::{Command, Stdio};

#[path = "support/harness.rs"]
mod harness;
#[path = "support/build.rs"]
mod build_opts;

const ROUNDS: &str = r#"
    locus Agent {
        params { piece: String = ""; total: Int = 0; }

        fn round(n: Int) {
            let b = std::json::Builder { };
            b.begin_object();
            b.begin_array_field("messages");
            let mut i = 0;
            while i < n {
                b.begin_object();
                b.string_field("role", "user");
                b.string_field("content", self.piece);
                b.end_object();
                i = i + 1;
            }
            b.end_array();
            b.end_object();
            self.total = self.total + len(b.result());
        }
    }

    fn main() {
        let a = Agent { };
        let mut k = 0;
        while k < 888 {
            a.piece = a.piece + "0123456789012345678901234567890123456789";
            k = k + 1;
        }
        let mut r = 1;
        while r <= 200 {
            a.round(r);
            r = r + 1;
        }
        println("done " + to_string(a.total));
        std::time::sleep(60s);
    }
"#;

/// The child's resident set in KB, read by `ps`: a failed sample or an
/// unparsed reading is the test's failure, never a zero that would pass.
fn rss_kb(pid: u32) -> u64 {
    let out = Command::new("ps").args(["-o", "rss=", "-p", &pid.to_string()]).output().expect("ps");
    let text = String::from_utf8_lossy(&out.stdout);
    let kb: u64 = text.trim().parse().unwrap_or(0);
    assert!(
        out.status.success() && kb > 0,
        "ps sampled no resident set for {pid} ({}): stdout {:?}, stderr {:?}",
        out.status,
        text,
        String::from_utf8_lossy(&out.stderr)
    );
    kb
}

#[test]
fn a_request_that_grows_every_round_keeps_the_resident_set_flat() {
    let bin = harness::unique_bin("macos_large_free_residency");
    build_opts::build_source(ROUNDS, &bin, &build_opts::options()).expect("build");
    let mut child = Command::new(&bin).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().expect("spawn");
    let mut line = String::new();
    let _ = BufReader::new(child.stdout.take().unwrap()).read_line(&mut line);
    let rss = rss_kb(child.id());
    let _ = child.kill();
    let _ = child.wait();
    let _ = std::fs::remove_file(&bin);
    assert!(line.starts_with("done"), "the program finished its rounds: {line:?}");
    // 200 rounds kept ~390 MB resident before; flat is a few tens of MB
    assert!(rss < 120 * 1024, "resident after 200 growing rounds: {rss} KB");
}
