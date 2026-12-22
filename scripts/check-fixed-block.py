#!/usr/bin/env python3
"""Compare both packed fixed-block readers with host zlib on two targets."""
import argparse
from pathlib import Path
import subprocess
import tempfile
import zlib

ROOT = Path(__file__).resolve().parents[1]
SOURCE = ROOT / "tests/lean/verification/fixed_block.hl"

# Words 0..255 are octets. A larger word terminates one observation.
DRIVER = """
fn show(xs: Output) {
    match xs.node {
        ResultCode::Byte(x, t) -> { println(x); show(t); },
        _ -> println(256 + status(xs)),
    }
}
fn checkBlock(xs: Octets, n: Int) {
    show(scalar(xs, n));
    show(decode(xs, n));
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


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--hale", type=Path, default=ROOT / "target/release/hale")
    hale = parser.parse_args().hale.resolve()
    calls = []
    expected = []
    for block, room, prefix, status in vectors():
        data = "Octets { }"
        for b in reversed(block):
            data = f"put({b}, {data})"
        calls.append(f"    checkBlock({data}, {room});")
        expected.extend([*prefix, 256 + status] * 2)
    source, _ = SOURCE.read_text().rsplit("fn main()", 1)
    with tempfile.TemporaryDirectory() as path:
        (Path(path) / "main.hl").write_text(
            source + DRIVER + "\nfn main() {\n" + "\n".join(calls) + "\n}\n")
        subprocess.run([hale, "build", "main.hl", "--target", "wasm32", "-o", "main.wasm"],
                       cwd=path, check=True)
        for target, command in [("native", [hale, "run", "main.hl"]), ("wasm", ["node", "main.mjs"])]:
            result = subprocess.check_output(command, cwd=path, text=True)
            actual = list(map(int, result.split()))
            if actual != expected:
                n = next((i for i, (a, b) in enumerate(zip(actual, expected)) if a != b),
                         min(len(actual), len(expected)))
                raise ValueError(f"{target} at word {n} got {actual[n:n+5]}, expected {expected[n:n+5]}")
            print(target, len(calls), "cases passed for both readers")


if __name__ == "__main__":
    main()
