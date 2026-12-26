//! The compression programs of milestone 3, followed through their linked
//! code on one input each: valid and malformed zlib frames, copies whose
//! source overlaps what they write, an encoder with its decoder, and two
//! programs that have nothing to do with compression.
#![cfg(any(
    all(target_os = "linux", target_arch = "x86_64"),
    all(target_os = "macos", target_arch = "aarch64")
))]
use super::programs::{edit, execute, foreign, verify};
use super::*;

/// A fixture in a directory of its own, with the modules it can import.
fn with_modules(name: &str, tag: &str) -> PathBuf {
    let dir = fixture(name, tag);
    let modules = repo().join("tests/lean/verification/deflate");
    fs::create_dir(dir.join("deflate")).unwrap();
    for entry in fs::read_dir(modules).unwrap() {
        let file = entry.unwrap();
        fs::copy(file.path(), dir.join("deflate").join(file.file_name())).unwrap();
    }
    dir
}

/// The same, and the text of the fixture without its `main`.
fn library(name: &str, tag: &str) -> (PathBuf, String) {
    let dir = with_modules(name, tag);
    let text = fs::read_to_string(dir.join("main.hl")).unwrap();
    let end = text.find("\nfn main()").unwrap();
    let text = text[..=end].to_owned();
    (dir, text)
}

fn with_main(library: &str, body: &str) -> String {
    format!("{library}fn main() {{\n{body}}}\n")
}

/// Link `main.hl`. Most of its claims need the search for a derivation.
fn link(dir: &Path) {
    let mut args = vec!["build", "--lean-derive", "main.hl", "-o", "app"];
    args.extend(tuning(true));
    let (code, out, err) = run(&args, dir);
    assert_eq!(code, 0, "{out} {err}");
}

/// Build the program, run it, and have Lean follow the linked file.
fn accepts(dir: &Path, source: &str, line: &str) {
    fs::write(dir.join("main.hl"), source).unwrap();
    link(dir);
    assert_eq!(execute(dir, "app"), (Some(0), format!("{line}\n")));
    let (code, text) = verify(dir, "app", true);
    assert_eq!(code, 0, "{text}");
    let m = manifest(dir);
    let c = &m["artifact"]["command"];
    assert_eq!(m["artifact"]["profile"], "hale-command-v1", "{m}");
    assert_eq!(c["calls"], "command_calls", "{c}");
    assert_eq!(c["prints"], "command_prints", "{c}");
}

/// The folded audit of the package that is there now.
fn audited(dir: &Path) {
    let _ = fs::remove_dir_all(dir.join("graph"));
    let (code, out, err) = run(
        &[
            "ingest-lean",
            "--fold-imports",
            "--package",
            "pkg",
            "--artifact",
            "app",
            "-o",
            "graph",
        ],
        dir,
    );
    assert_eq!(code, 0, "{out} {err}");
    assert!(format!("{out}{err}").contains(" 0 flagged"), "{out} {err}");
}

/// Link other source that prints the same line. The claims and `main.hl`
/// stay as they are, so Lean has to refuse the file.
fn refuses(dir: &Path, name: &str, source: &str, line: &str) {
    let (code, text) = foreign(dir, name, source);
    assert_eq!(execute(dir, name), (Some(0), format!("{line}\n")), "{name}");
    assert_ne!(code, 0, "{name}: {text}");
    assert!(text.contains("Artifact.lean"), "{name}: {text}");
}

fn list(bytes: &[u8]) -> String {
    bytes
        .iter()
        .rev()
        .fold("end".into(), |rest, x| format!("put({x}, {rest})"))
}

/// `status` of the single-pass decoder on these bytes, with this much room.
fn frame(library: &str, bytes: &[u8], room: u32) -> String {
    with_main(
        library,
        &format!(
            "    let end = Octets {{ node: Item::End }};
    println(status(inflateSinglePass({}, {room})));\n",
            list(bytes)
        ),
    )
}

/// zlib's own encoding of "a".
const ONE: [u8; 9] = [120, 1, 75, 4, 0, 0, 98, 0, 98];
/// "AAAA" as a literal and a copy of length 3 at distance 1.
const RUN: [u8; 10] = [120, 1, 115, 4, 2, 0, 2, 142, 1, 5];

// Each linked file gets its own kernel check against the same source.
fn decoder_command(tag: &str) -> (PathBuf, String) {
    let (dir, library) = library("sliding_window.hl", tag);
    // Four bytes from distance two: the last two are read back from
    // what the copy wrote. The malformed frames are checked in the same
    // command: header bytes that are no multiple of 31, a dictionary
    // request, and an end inside the trailer.
    let mut body = String::from("    let end = Octets { node: Item::End };\n");
    for (bytes, status) in [(&[120, 2][..], 2), (&[120, 32], 7), (&[120, 1, 75], 1)] {
        body += &format!(
            "    std::test::assert(status(inflateSinglePass({}, 4)) == {status}, \"malformed\");\n",
            list(bytes)
        );
    }
    body += "    let ab = put(66, put(65, end));
    let four = tick(tick(tick(tick(Span { node: Steps::End }))));
    println(status(copyRunFromWindow(four, 4, ab, 2, 2)));\n";
    (dir, with_main(&library, &body))
}

#[test]
fn a_linked_decoder_copies_over_its_own_output_and_refuses_malformed_frames() {
    if lake().is_none() {
        return;
    }
    let (dir, copy) = decoder_command("compression-frames");
    accepts(&dir, &copy, "0");
    assert_eq!(manifest(&dir)["artifact"]["command"]["assertions"], 3);
    audited(&dir);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_linked_decoder_with_wrong_bytes_is_refused_despite_matching_status() {
    if lake().is_none() {
        return;
    }
    let (dir, copy) = decoder_command("compression-wrong-bytes");
    fs::write(dir.join("main.hl"), &copy).unwrap();
    let load = "if d == 1 { b & 255 } else { windowLoad(t, d - 1, rem - 1) }";
    let bytes = edit(&copy, &[(load, &load.replace("b & 255", "(b + 1) & 255"))]);
    refuses(&dir, "bytes", &bytes, "0");
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_linked_decoder_that_skips_copy_feedback_is_refused_despite_matching_status() {
    if lake().is_none() {
        return;
    }
    let (dir, copy) = decoder_command("compression-stale-history");
    fs::write(dir.join("main.hl"), &copy).unwrap();
    let push = "pushBounded(windowLoad(h, d, window), h, window),
                                    d,
                                    window,
                                ),
                            ),
                        }
                    }
                }";
    let stale = edit(
        &copy,
        &[(
            push,
            &push.replace("pushBounded(windowLoad(h, d, window), h, window)", "h"),
        )],
    );
    refuses(&dir, "stale", &stale, "0");
    fs::remove_dir_all(dir).unwrap();
}

#[test]
#[ignore = "the kernel follows up to 25,000 steps for a frame, which takes up to 17 GB"]
fn a_linked_decoder_is_followed_through_whole_frames() {
    if lake().is_none() {
        return;
    }
    let (dir, library) = library("sliding_window.hl", "compression-whole-frames");
    let mut checksum = ONE;
    checksum[8] = 99;
    let mut trailing = ONE.to_vec();
    trailing.push(0);
    for (bytes, room, status) in [
        (&ONE[..], 1, "0"),
        (&RUN, 4, "0"),
        (&RUN, 2, "5"),
        (&ONE, 0, "5"),
        (&checksum, 1, "6"),
        (&trailing, 1, "8"),
        // The third block type, a copy before there is any output, and a
        // distance code that the format reserves.
        (&[120, 1, 7, 0, 0, 0, 1], 4, "2"),
        (&[120, 1, 3, 2, 0, 0, 0, 0, 1], 4, "4"),
        (&[120, 1, 3, 62, 0, 0, 0, 0, 1], 4, "3"),
        // A stored block whose length is not the complement beside it.
        (&[120, 1, 1, 1, 0, 0, 0, 0, 0, 0, 1], 1, "9"),
    ] {
        accepts(&dir, &frame(&library, bytes, room), status);
    }
    audited(&dir);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
#[ignore = "the kernel follows 15,000 steps after 20 claims of the codec, which takes 9 GB"]
fn a_linked_encoder_and_decoder_agree_on_a_frame() {
    if lake().is_none() {
        return;
    }
    let (dir, library) = library("overlap_codec.hl", "compression-round-trip");
    let source = with_main(
        &library,
        "    let end = Runs { node: MatchBatch::End };
    println(status(singlePassFrameRuns(Runs { node: MatchBatch::One(65, end) }, 4)));\n",
    );
    accepts(&dir, &source, "0");
    audited(&dir);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_linked_history_ring_keeps_its_bound_and_reports_each_failure() {
    if lake().is_none() {
        return;
    }
    let (dir, library) = library("ring_telemetry.hl", "compression-ring");
    let replay = |quota: u32, horizon: u32, seal: u32| {
        with_main(
            &library,
            &format!(
                "    let end = Events {{ node: EventStep::Done }};
    let ev2 = Events {{ node: EventStep::Echo(2, end) }};
    let ev1 = Events {{ node: EventStep::Record(20, ev2) }};
    let ev0 = Events {{ node: EventStep::Record(10, ev1) }};
    println(traceDigest(singlePassTelemetry(ev0, {quota}, {horizon}, {seal})));\n"
            ),
        )
    };
    let good = replay(4, 2, 6567);
    // A lag beyond the horizon, no room for the third sample, and a
    // seal that is one off.
    for (source, line) in [
        (&replay(4, 1, 6567), "322"),
        (&replay(2, 2, 6567), "323"),
        (&replay(4, 2, 6568), "434"),
        (&good, "430"),
    ] {
        accepts(&dir, source, line);
    }
    audited(&dir);
    // Both print the right line. The first keeps more history than the
    // horizon allows, and the second computes another seal.
    let unbounded = edit(
        &good,
        &[(
            "        pushReading(x, dropOldest(log, horizon))",
            "        pushReading(x, dropOldest(log, horizon + 1))",
        )],
    );
    let seal = [10, 20, 10]
        .iter()
        .fold(7u32, |acc, x| (acc * 137 + x + 1) % 65521);
    let sealed = edit(
        &good,
        &[
            ("(acc * 131 + ", "(acc * 137 + "),
            ("(ev0, 4, 2, 6567)", &format!("(ev0, 4, 2, {seal})")),
        ],
    );
    refuses(&dir, "unbounded", &unbounded, "430");
    refuses(&dir, "sealed", &sealed, "430");
    fs::remove_dir_all(dir).unwrap();
}

/// Packets as cells, by hand: 32 is a sample, 48 a pair of nibbles.
fn cells(words: &[u32]) -> String {
    words
        .iter()
        .rev()
        .fold("WireCells { node: CellNode::Stop }".into(), |rest, w| {
            format!("WireCells {{ node: CellNode::Cell({w}, {rest}) }}")
        })
}

#[test]
fn a_linked_packet_parser_is_held_to_each_sample() {
    if lake().is_none() {
        return;
    }
    let (dir, library) = library("packet_bursts.hl", "compression-packets");
    let parse = |words: &[u32]| {
        with_main(
            &library,
            &format!(
                "    let end = Bursts {{ node: BurstItem::End }};
    std::test::assert(scoreDecoded(parsedBursts(end)) == 0, \"no packets\");
    println(scoreDecoded(parseWire({}, 0, 0)));\n",
                cells(words)
            ),
        )
    };
    // High bits in the low nibble, and a wire that ends in a packet.
    accepts(&dir, &parse(&[1, 48, 31]), "-1");
    accepts(&dir, &parse(&[16, 32]), "0");
    let good = parse(&[1, 16, 32, 19, 1, 63, 1, 0]);
    accepts(&dir, &good, "281");
    audited(&dir);
    // Two errors that cancel in the score.
    let shifted = edit(
        &good,
        &[
            (
                "Decoded { node: DecodedNode::Sample(w & 255, parseWire(rest, 0, 0)) }",
                "Decoded { node: DecodedNode::Sample((w & 255) + 1, parseWire(rest, 0, 0)) }",
            ),
            (
                "DecodedNode::Ping(rest) -> 1 + scoreDecoded(rest)",
                "DecodedNode::Ping(rest) -> scoreDecoded(rest)",
            ),
        ],
    );
    refuses(&dir, "shifted", &shifted, "281");
    fs::remove_dir_all(dir).unwrap();
}

#[test]
#[ignore = "the kernel follows 23,000 steps for the idle cells of one packet, which takes 10 GB"]
fn a_linked_packet_serializer_and_parser_agree() {
    if lake().is_none() {
        return;
    }
    let (dir, library) = library("packet_bursts.hl", "compression-bursts");
    let source = with_main(
        &library,
        "    let end = Bursts { node: BurstItem::End };
    println(scoreDecoded(parsedBursts(Bursts { node: BurstItem::Ping(end) })));\n",
    );
    accepts(&dir, &source, "1");
    audited(&dir);
    fs::remove_dir_all(dir).unwrap();
}

/// The length and distance tables of RFC 1951 as the compiler links them:
/// packed words in read-only data behind a bound. These entries are proved
/// for every input, not for one run.
#[test]
fn the_linked_length_and_distance_tables_hold_the_formats_words() {
    if lake().is_none() {
        return;
    }
    let dir = with_modules("rfc_tables.hl", "compression-tables");
    link(&dir);
    let (code, text) = verify(&dir, "app", true);
    assert_eq!(code, 0, "{text}");
    let m = manifest(&dir);
    let a = &m["artifact"];
    let bound = a["bindings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|b| b["ordinal"].as_u64().unwrap())
        .collect::<std::collections::BTreeSet<_>>();
    assert_eq!(bound, (0..6).collect(), "{a}");
    // The last claim is about a recursive map over a list.
    assert_eq!(
        a["coverage"]["model_only_ordinals"],
        serde_json::json!([6]),
        "{a}"
    );
    audited(&dir);

    // Length code 265 has base 11 and one extra bit. ARM64 keeps the
    // packed word. x86-64 keeps the bases of codes 265 to 271 in a table
    // of their own. Each is in the file once. A base of 12 is refused at
    // the entries that return a base or a match length, and at no other.
    let original = fs::read(dir.join("app")).unwrap();
    let words: &[u64] = if cfg!(target_arch = "aarch64") {
        &[1_114_123]
    } else {
        &[11, 13, 15, 17, 19, 23, 27]
    };
    let words = words
        .iter()
        .flat_map(|w| w.to_le_bytes())
        .collect::<Vec<_>>();
    let places = (0..original.len() - words.len())
        .filter(|&i| original[i..i + words.len()] == words[..])
        .collect::<Vec<_>>();
    assert_eq!(places.len(), 1, "the base of code 265");
    let mut bytes = original.clone();
    bytes[places[0]] += 1;
    fs::write(dir.join("app"), &bytes).unwrap();
    let (code, text) = verify(&dir, "app", true);
    assert_ne!(code, 0, "{text}");
    let refused = refused_entries(&dir, &text);
    assert_eq!(
        refused,
        ["unpackedLengthBase", "unpackedLengthMatch"]
            .map(String::from)
            .into(),
        "{text}"
    );
    fs::remove_dir_all(dir).unwrap();
}

/// The symbols of the entries whose comparison Lean refused, by the line
/// each error names.
fn refused_entries(dir: &Path, text: &str) -> std::collections::BTreeSet<String> {
    let artifact = fs::read_to_string(dir.join("pkg/Artifact.lean")).unwrap();
    let lines = artifact.lines().collect::<Vec<_>>();
    let m = manifest(dir);
    text.lines()
        .filter(|l| l.contains("differs from the body on some value of the input bits"))
        .filter_map(|l| {
            l.split("Artifact.lean:")
                .nth(1)?
                .split(':')
                .next()?
                .parse()
                .ok()
        })
        .filter_map(|n: usize| {
            let theorem = lines[..n]
                .iter()
                .rev()
                .find_map(|l| l.strip_prefix("theorem "))?;
            let function = theorem
                .split(|c: char| !c.is_alphanumeric() && c != '_')
                .next()?
                .rsplit('_')
                .next()?
                .parse::<u64>()
                .ok()?;
            m["artifact"]["entries"]
                .as_array()?
                .iter()
                .find(|e| e["function"] == function)
                .map(|e| e["symbol"].as_str().unwrap().to_owned())
        })
        .collect()
}
