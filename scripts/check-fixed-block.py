#!/usr/bin/env python3
"""Compare both DEFLATE readers with host zlib on two targets."""
import argparse
from pathlib import Path
import shutil
import subprocess
import tempfile
import zlib

ROOT = Path(__file__).resolve().parents[1]
LIBRARY = ROOT / "tests/lean/verification/deflate"

# Words 0..255 are octets. A larger word terminates one observation.
DRIVER = """
import "./deflate" as wire {
    Octets, Item, put, Output, ResultCode, status, scalar, decode, baseline, inflate, encode, compress
};
fn show(xs: Output) {
    match xs.node {
        ResultCode::Byte(x, t) -> { println(x); show(t); },
        _ -> println(256 + status(xs)),
    }
}
fn outputBytes(xs: Octets) {
    match xs.node {
        Item::End -> println(-1),
        Item::More(x, rest) -> { println(x); outputBytes(rest); },
    }
}
fn checkBlock(xs: Octets, n: Int) {
    show(scalar(xs, n));
    show(decode(xs, n));
}
fn checkFrame(xs: Octets, n: Int) {
    show(baseline(xs, n));
    show(inflate(xs, n));
}
"""


def vectors():
    # The host chooses the actual literal and distance codes. Z_FIXED
    # permits stored blocks, so check that each vector has a final fixed
    # block at its start and that the reference consumes the entire input.
    for payload in (b"", b"abc", bytes([143, 144, 255, 0]), b"A" * 6,
                    b"xyz" * 20, b"abcdefghij" * 11, b"B" * 525):
        encoder = zlib.compressobj(9, zlib.DEFLATED, -15, 8, zlib.Z_FIXED)
        block = encoder.compress(payload) + encoder.flush()
        if block[0] & 7 != 3:
            raise ValueError(f"expected one final fixed block for {len(payload)} bytes")
        decoder = zlib.decompressobj(-15)
        if (decoder.decompress(block) != payload or not decoder.eof
                or decoder.unused_data or decoder.unconsumed_tail):
            raise ValueError("host block failed independent decoding")
        for room in sorted({0, len(payload) // 2, len(payload), len(payload) + 1}):
            yield block, room, payload[:room], 5 if room < len(payload) else 0
        # A cut may still have produced bytes. Preserve the entire
        # prefix and distinguish truncated input from output exhaustion.
        for stop in range(len(block)):
            decoder = zlib.decompressobj(-15)
            prefix = decoder.decompress(block[:stop])
            if decoder.eof:
                raise ValueError("unexpected complete truncated stream")
            yield block[:stop], len(payload) + 1, prefix, 1
    # Reserved symbols 286 and 287, reserved distance codes 30 and 31,
    # and a distance-one copy without any previous output.
    for block, status in [(bytes([27, 3]), 3), (bytes([27, 7]), 3),
                          (bytes([3, 62]), 3), (bytes([3, 126]), 3),
                          (bytes([3, 2]), 4)]:
        try:
            zlib.decompress(block, -15)
        except zlib.error:
            yield block, 0, b"", status
        else:
            raise ValueError(f"host accepted invalid fixed block {block!r}")
    yield bytes([0]), 0, b"", 2


def frames():
    # The buffered API reserves four terminal bytes before decoding.
    # Exercise every short cut, including incomplete checksums.
    for payload in (b"", b"abc", bytes([143, 144, 255, 0]), b"A" * 6,
                    b"xyz" * 20, b"abcdefghij" * 11, b"B" * 525):
        encoder = zlib.compressobj(9, zlib.DEFLATED, 15, 8, zlib.Z_FIXED)
        encoded = encoder.compress(payload) + encoder.flush()
        if encoded[2] & 7 != 3 or zlib.decompress(encoded) != payload:
            raise ValueError("expected a complete fixed block in a zlib frame")
        end = len(payload)
        for room in sorted({0, end // 2, end, end + 1}):
            yield encoded, room, payload[:room], 5 if room < end else 0
        for stop in range(len(encoded)):
            part = encoded[:stop]
            decoder = zlib.decompressobj(-15)
            prefix = decoder.decompress(part[2:-4])
            if decoder.eof:
                raise ValueError("short frame had a complete reserved payload")
            yield part, end, prefix, 1
        for bad, status in [
            (encoded[:-1] + bytes([encoded[-1] ^ 1]), 6),
            (encoded[:-4] + b"\x5a" + encoded[-4:], 8),
        ]:
            try:
                zlib.decompress(bad)
            except zlib.error:
                yield bad, end, payload, status
                if end:
                    yield bad, end - 1, payload[:-1], 5
            else:
                raise ValueError("host accepted damaged frame")
    yield bytes([120, 2]), 0, b"", 2
    yield bytes([136, 28]), 0, b"", 2
    yield bytes([120, 32]), 0, b"", 7


def mixed():
    # A fixed block can end in the middle of an octet. Z_BLOCK
    # preserves that position, Z_SYNC_FLUSH inserts a stored block,
    # and level zero forces stored payloads with LEN and NLEN.
    skewed = bytes.fromhex("010101010101020000000001010000020002010002010001000200010102"
                           "000001010100000201020001010100010000010200010101000100000102"
                           "0001010100010000")
    for level, flush, pieces, first in [
        (0, zlib.Z_BLOCK, [b"stored", b"", b"raw"], 0),
        (0, zlib.Z_SYNC_FLUSH, [b"z", b"y", b"x"], 0),
        (9, zlib.Z_BLOCK, [b"first", b"firstfirst", b"first"], 1),
        (9, zlib.Z_SYNC_FLUSH, [b"xyzxyz", b"xyz" * 5], 1),
        (6, zlib.Z_BLOCK, [skewed, skewed[:23]], 2),
        (6, zlib.Z_SYNC_FLUSH, [skewed, b"tail"], 2),
        (6, zlib.Z_BLOCK, [skewed], 2),
        (0, zlib.Z_BLOCK, [b""], 0),
    ]:
        encoder = zlib.compressobj(level)
        stream = b"".join(encoder.compress(x) + encoder.flush(flush) for x in pieces[:-1])
        stream += encoder.compress(pieces[-1]) + encoder.flush()
        payload = b"".join(pieces)
        if ((stream[2] >> 1) & 3 != first or (stream[2] & 1) != (len(pieces) == 1)
                or zlib.decompress(stream) != payload):
            raise ValueError(f"unexpected block selection {stream!r}")
        end = len(payload)
        for room in sorted({0, end // 2, end, end + 1}):
            yield stream, room, payload[:room], 5 if room < end else 0
        # Walk truncated block transitions independently of the wrapper.
        for n in sorted({3, len(stream) // 2, len(stream) - 5}):
            prefix = zlib.decompressobj(-15).decompress(stream[2:n])
            yield stream[:n] + stream[-4:], end, prefix, 1
    # A failing block must preserve bytes from earlier blocks. A bad
    # length pair is rejected before accepting any stored payload.
    stored = b"\x00\x01\x00\xfe\xffQ"
    for raw, status in [(b"\x07", 2), (b"\x01\x01\x00\xff\xffx", 9),
                        (b"\x01\x00\x00\xff\xfe", 9), (b"\x1b\x03", 3)]:
        stream = b"\x78\x01" + stored + raw + zlib.adler32(b"Q").to_bytes(4, "big")
        try:
            zlib.decompress(stream)
        except zlib.error:
            yield stream, 4, b"Q", status
        else:
            raise ValueError("host accepted a damaged second block")

    # This final dynamic block starts with a match of length three at
    # distance one. Its only available history was the preceding stored
    # block. A per-block reset would incorrectly reject it.
    first = b"\x78\x01" + stored
    copy = bytes.fromhex("0dc0b70d00000cc3b0ffbf2619")
    stream = first + copy + zlib.adler32(b"QQQQ").to_bytes(4, "big")
    if zlib.decompress(stream) != b"QQQQ":
        raise ValueError("host did not carry history across the stored/dynamic boundary")
    for room in range(6):
        yield stream, room, b"QQQQ"[:room], 5 if room < 4 else 0
    for damaged, code in [
        (stream[:-1] + bytes([stream[-1] ^ 1]), 6),
        (stream[:-4] + b"\x00" + stream[-4:], 8),
    ]:
        try:
            zlib.decompress(damaged)
        except zlib.error:
            yield damaged, 4, b"QQQQ", code
            yield damaged, 2, b"QQ", 5
        else:
            raise ValueError("host accepted a damaged mixed frame")

    # The same first byte survives malformed trees, a repeat without
    # a previous width, an empty distance alphabet used for a match
    # and a distance beyond all prior blocks. No bytes are available
    # when capacity ran out before that first byte.
    for raw, code in [
        ("05009200", 2),                     # oversubscribed code-length tree
        ("05000004", 2),                     # incomplete code-length tree
        ("05c0b70d00000cc3b002", 2),         # repeat 16 at position zero
        ("05c0b70d00000cc3b0ffff07", 2),     # repeat exceeds both alphabets
        ("05c0b70d00000cc330f2ffab01", 2),   # absent end symbol
        ("0dc0b70d00000cc3b0ffbf2611", 3),   # empty distance alphabet
        ("0dc1b70d00000cc3b0ffbf26c100", 4), # only one prior byte, distance two
    ]:
        stream = first + bytes.fromhex(raw) + zlib.adler32(b"Q").to_bytes(4, "big")
        try:
            zlib.decompress(stream)
        except zlib.error:
            yield stream, 0, b"", 5
            yield stream, 1, b"Q", code
            yield stream, 4, b"Q", code
        else:
            raise ValueError("host accepted a damaged dynamic continuation")


def windows():
    # Two fixed blocks. The first emits X and then a run of Y via
    # length-255 overlapping copies. The second copies three bytes
    # across the boundary. Moving the source by one changes the result.
    for history_size, distance, encoded in [
        (257, 256, "8a881ce10030a0ff01"),
        (257, 257, "8a881ce1003060000000"),
        (513, 512, "8a888c1ce1608403c080f10f00"),
        (513, 513, "8a888c1ce1608403c080090000"),
    ]:
        history = b"X" + b"Y" * (history_size - 1)
        message = history + history[-distance:][:3]
        raw = bytes.fromhex(encoded)
        if zlib.decompress(raw, -15) != message:
            raise ValueError("host rejected the cross-block copy")
        for cinfo in range(8):
            cmf = (cinfo << 4) | 8
            header = bytes([cmf, (-cmf * 256) % 31])
            stream = header + raw + zlib.adler32(message).to_bytes(4, "big")
            # Host zlib's strict distance check is optional. Use the
            # advertised bound itself for rejected wrappers.
            if distance > (256 << cinfo):
                yield stream, history_size - 1, history[:-1], 5
                yield stream, history_size, history, 4
                yield stream, len(message), history, 4
                damaged = stream[:-1] + bytes([stream[-1] ^ 1])
                yield damaged, len(message), history, 4
            else:
                if zlib.decompress(stream) != message:
                    raise ValueError("host rejected an in-window copy")
                yield stream, len(message), message, 0
                if cinfo <= 2:
                    yield stream, history_size, history, 5
                    yield stream, len(message) - 1, message[:-1], 5


def octets(data):
    xs = "Octets { }"
    for b in reversed(data):
        xs = f"put({b}, {xs})"
    return xs


def writer_frames(hale, source, name, inputs, dependencies=()):
    # Execute the same source with every law present. Add only a byte
    # observer and calls to the public compressor to the existing entry.
    src = (LIBRARY.parent / source).read_text()
    observer = DRIVER[DRIVER.index("fn outputBytes"):DRIVER.index("fn checkBlock")]
    calls = "\n".join(f"    outputBytes({name}({octets(m)}));" for m in inputs)
    if src.count("fn main() {") != 1:
        raise ValueError(f"missing writer entry in {source}")
    driver = src.replace("fn main() {", observer + "\nfn main() {\n" + calls)
    with tempfile.TemporaryDirectory() as path:
        shutil.copytree(LIBRARY, Path(path) / "deflate")
        for file in dependencies:
            shutil.copyfile(LIBRARY.parent / file, Path(path) / file)
        (Path(path) / "main.hl").write_text(driver)
        subprocess.run([hale, "build", "--lean-derive", "main.hl", "--target", "wasm32",
                        "-o", "main.wasm"], cwd=path, check=True)
        for target, cmd in [("native", [hale, "run", "--lean-derive", "main.hl"]),
                            ("wasm", ["node", "main.mjs"])]:
            writes = subprocess.check_output(cmd, cwd=path, text=True).strip().split("-1")
            if len(writes) != len(inputs) + 1 or writes[-1].strip():
                raise ValueError(f"{target} emitted an unexpected number of frames")
            yield target, [bytes(map(int, text.split())) for text in writes[:-1]]


def check_writer(hale):
    messages = [b"", b"abc", b"aaaa" * 5, b"bbbba", b"abbbbc" * 2,
                bytes([143, 144, 255, 0]) * 2, bytes(range(12))]
    for b in [0, 143, 144, 255]:
        messages.extend(bytes([b]) * n for n in range(1, 10))
    for target, frames in writer_frames(hale, "distance_writer.hl", "compact", messages):
        for frame, message in zip(frames, messages):
            decoder = zlib.decompressobj()
            if (decoder.decompress(frame) != message or not decoder.eof
                    or decoder.unused_data or decoder.unconsumed_tail or frame[2] & 7 != 3):
                raise ValueError(f"{target} emitted an invalid run for {message!r}")
            # Four equal octets require 8 or 9 literal bits, 7 length
            # bits, 5 distance bits and 10 header/end bits. Four
            # uncompressed literal codes cannot meet this bound.
            if len(message) == 4 and len(frame) > 10:
                raise ValueError(f"{target} failed to compact {message!r}")
        print(target, len(messages), "coalescing writer frames decoded by host zlib")


def check_interleaved(hale):
    # The first byte comes from a stored block. A fixed block must be
    # able to copy it three times, including two reads of its own output.
    inputs = [[], [-1], [256], [321, 66], [0, 143, 144, 255], list(range(12))]
    inputs.extend([b] * n for b in [0, 255] for n in range(1, 6))
    # The second writer switches to a dynamic code for the final match.
    writers = [("interleaved_runs.hl", ()), ("dynamic_runs.hl", ("interleaved_runs.hl",))]
    for source, imports in writers:
        for target, frames in writer_frames(hale, source, "send", inputs, imports):
            for frame, xs in zip(frames, inputs):
                expected = bytes(x & 255 for x in xs for _ in range(4))
                decoder = zlib.decompressobj()
                if (decoder.decompress(frame) != expected or not decoder.eof
                        or decoder.unused_data or decoder.unconsumed_tail):
                    raise ValueError(f"{target} emitted an invalid frame from {source} for {xs!r}")
            print(target, len(inputs), source, "cross-block frames decoded by host zlib")

    # A mixed payload can switch between literals and copies in either
    # order. Decode the original low bytes regardless of the grouping.
    inputs = [[], [321] * 4, [1] + [321] * 4 + [-1], list(range(8))]
    inputs.extend([65] * n + [66] * (10 - n) for n in range(11))
    for source in ("grouped_blocks.hl", "dynamic_groups.hl"):
        for target, frames in writer_frames(hale, source, "send", inputs,
                                            dependencies=("distance_writer.hl",)):
            for frame, xs in zip(frames, inputs):
                decoder = zlib.decompressobj()
                if (decoder.decompress(frame) != bytes(x & 255 for x in xs) or not decoder.eof
                        or decoder.unused_data or decoder.unconsumed_tail):
                    raise ValueError(f"{target} emitted an invalid frame from {source} for {xs!r}")
            print(target, len(inputs), source, "grouped frames decoded by host zlib")


def check_overlap_and_single_pass(hale):
    observer = DRIVER[DRIVER.index("fn show"):DRIVER.index("fn checkBlock")]
    overlap_src = (LIBRARY.parent / "overlap_codec.hl").read_text()
    if overlap_src.count("fn main() {") != 1:
        raise ValueError("missing overlap codec entry")
    messages = [
        b"",
        b"AB" * 3,
        b"AB" * 9,
        b"XY" * 4 + b"Z",
        bytes([143, 144]) * 6,
        bytes([255, 0]) * 5 + b"QQQQ",
        b"A" * 12 + b"BC" * 6,
    ]
    frame_checks = [
        (zlib.compress(b"AB" * 20), 40, b"AB" * 20, 0),
        (zlib.compress(b"AB" * 20), 11, (b"AB" * 20)[:11], 5),
        (bytes([0x08, 0x1D]) + zlib.compressobj(9, zlib.DEFLATED, -9).compress(b"XY" * 16)
         + zlib.compressobj(9, zlib.DEFLATED, -9).flush(), 32, b"", None),
        (bytes([120, 32]), 4, b"", 7),
        (bytes([136, 28]), 4, b"", 2),
    ]
    # Build valid 256-byte CINFO=0 stream and an out-of-window distance=257 stream.
    enc_small = zlib.compressobj(9, zlib.DEFLATED, -9)
    raw_small = enc_small.compress(b"AB" * 24) + enc_small.flush()
    cmf0 = 0x08
    flg0 = (-cmf0 * 256) % 31
    cinfo0_ok = bytes([cmf0, flg0]) + raw_small + zlib.adler32(b"AB" * 24).to_bytes(4, "big")
    cinfo0_bad_crc = cinfo0_ok[:-1] + bytes([cinfo0_ok[-1] ^ 1])
    raw_257 = bytes.fromhex("8a881ce1003060000000")
    msg_257 = b"X" + b"Y" * 256 + b"XYY"
    cinfo0_dist = bytes([cmf0, flg0]) + raw_257 + zlib.adler32(msg_257).to_bytes(4, "big")
    cinfo1_ok = bytes([0x18, (-0x18 * 256) % 31]) + raw_257 + zlib.adler32(msg_257).to_bytes(4, "big")
    single_pass_vectors = [
        (frame_checks[0][0], 40, b"AB" * 20, 0),
        (frame_checks[1][0], 11, (b"AB" * 20)[:11], 5),
        (cinfo0_ok, 48, b"AB" * 24, 0),
        (cinfo0_bad_crc, 48, b"AB" * 24, 6),
        (cinfo0_bad_crc, 10, (b"AB" * 24)[:10], 5),
        (cinfo0_dist, 260, b"X" + b"Y" * 256, 4),
        (cinfo0_dist, 257, b"X" + b"Y" * 256, 4),
        (cinfo1_ok, 260, msg_257, 0),
        (bytes([120, 32]), 4, b"", 7),
        (bytes([136, 28]), 4, b"", 2),
        (bytes([120, 1]), 4, b"", 1),
    ]
    calls = [f"    outputBytes(compactOverlap({octets(m)}));" for m in messages]
    expected_reads = []
    for frame, room, prefix, code in single_pass_vectors:
        calls.append(f"    show(inflateSinglePass({octets(frame)}, {room}));")
        expected_reads.extend([*prefix, 256 + code])
    driver = overlap_src.replace("fn main() {", observer + "\nfn main() {\n" + "\n".join(calls))
    with tempfile.TemporaryDirectory() as path:
        shutil.copytree(LIBRARY, Path(path) / "deflate")
        (Path(path) / "main.hl").write_text(driver)
        subprocess.run([hale, "build", "--lean-derive", "main.hl", "--target", "wasm32",
                        "-o", "main.wasm"], cwd=path, check=True)
        for target, cmd in [("native", [hale, "run", "--lean-derive", "main.hl"]),
                            ("wasm", ["node", "main.mjs"])]:
            parts = subprocess.check_output(cmd, cwd=path, text=True).strip().split("-1")
            if len(parts) != len(messages) + 1:
                raise ValueError(f"{target} emitted an unexpected number of overlap sections")
            for text, message in zip(parts[:-1], messages):
                frame = bytes(map(int, text.split()))
                decoder = zlib.decompressobj()
                if (decoder.decompress(frame) != message or not decoder.eof
                        or decoder.unused_data or decoder.unconsumed_tail or frame[2] & 7 != 3):
                    raise ValueError(f"{target} emitted an invalid overlap frame for {message!r}")
                # Six alternating octets ("ABABAB") use two literal codes,
                # 7 length bits, 5 distance bits and 10 header/end bits:
                # at most 5 raw block bytes + 6 wrapper bytes = 11 bytes.
                if message == b"ABABAB" and len(frame) > 11:
                    raise ValueError(f"{target} failed to compact periodic overlap {message!r}")
            actual_reads = list(map(int, parts[-1].split()))
            if actual_reads != expected_reads:
                raise ValueError(
                    f"{target} single-pass mismatch: got {actual_reads}, expected {expected_reads}"
                )
            print(target, len(messages), "periodic overlap frames and",
                  len(single_pass_vectors), "single-pass bounded-window checks passed")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--hale", type=Path, default=ROOT / "target/release/hale")
    hale = parser.parse_args().hale.resolve()
    # Zero through seven nine-bit symbols exercise every possible
    # amount of terminal padding in the literal writer.
    messages = [b"", b"hello", bytes(range(13))]
    messages += [bytes([0, 143, 144, 255]) + bytes([200]) * i for i in range(8)]
    check_writer(hale)
    check_interleaved(hale)
    check_overlap_and_single_pass(hale)
    check(hale, vectors(), [*frames(), *mixed()], messages)
    # A fresh process bounds retained Wasm arena space for the long
    # cross-block copies. Exercise all cases on both targets.
    long_copies = list(windows())
    for i in range(0, len(long_copies), 8):
        check(hale, [], long_copies[i:i + 8], [])


def check(hale, blocks, wrappers, messages):
    calls = []
    expected = []
    for block, room, prefix, status in blocks:
        calls.append(f"    checkBlock({octets(block)}, {room});")
        expected.extend([*prefix, 256 + status] * 2)
    num_reads = len(calls)
    for frame, room, prefix, status in wrappers:
        calls.append(f"    checkFrame({octets(frame)}, {room});")
        expected.extend([*prefix, 256 + status] * 2)
    num_frames = len(calls) - num_reads
    calls.append("    println(-1);")
    calls.extend(f"    outputBytes(encode({octets(m)}));" for m in messages)
    calls.extend(f"    outputBytes(compress({octets(m)}));" for m in messages)
    with tempfile.TemporaryDirectory() as path:
        shutil.copytree(LIBRARY, Path(path) / "deflate")
        (Path(path) / "main.hl").write_text(
            DRIVER + "\nfn main() {\n" + "\n".join(calls) + "\n}\n")
        subprocess.run([hale, "build", "main.hl", "--target", "wasm32", "-o", "main.wasm"],
                       cwd=path, check=True)
        for target, command in [("native", [hale, "run", "main.hl"]), ("wasm", ["node", "main.mjs"])]:
            result = subprocess.check_output(command, cwd=path, text=True)
            reads, *writes = result.strip().split("-1")
            actual = list(map(int, reads.split()))
            if actual != expected:
                n = next((i for i, (a, b) in enumerate(zip(actual, expected)) if a != b),
                         min(len(actual), len(expected)))
                raise ValueError(f"{target} at word {n} got {actual[n:n+5]}, expected {expected[n:n+5]}")
            if len(writes) != 2 * len(messages) + 1 or writes[-1].strip():
                raise ValueError(f"{target} emitted an unexpected number of blocks")
            for text, message in zip(writes, messages):
                block = bytes(map(int, text.split()))
                decoder = zlib.decompressobj(-15)
                if (not block or block[0] & 7 != 3 or decoder.decompress(block) != message
                        or not decoder.eof or decoder.unused_data or decoder.unconsumed_tail):
                    raise ValueError(f"{target} emitted an invalid block for {message!r}")
            for text, message in zip(writes[len(messages):], messages):
                stream = bytes(map(int, text.split()))
                decoder = zlib.decompressobj()
                if (decoder.decompress(stream) != message or not decoder.eof
                        or decoder.unused_data or decoder.unconsumed_tail
                        or int.from_bytes(stream[-4:], "big") != zlib.adler32(message)):
                    raise ValueError(f"{target} emitted an invalid zlib stream for {message!r}")
            print(target, num_reads, "blocks,", num_frames, "frames passed for both readers and",
                  len(messages) * 2, "writes")


if __name__ == "__main__":
    main()
