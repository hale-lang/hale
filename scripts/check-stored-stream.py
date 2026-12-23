#!/usr/bin/env python3
"""Check ordinary Hale stored streams against the host zlib in both directions."""

from pathlib import Path
import subprocess
import tempfile
import zlib

ROOT = Path(__file__).resolve().parents[1]
HALE = ROOT / "target/release/hale"
SOURCE = ROOT / "tests/lean/verification/stored.hl"

DRIVER = """
fn showOctets(xs: Octets) {
    match xs.node {
        Cell::End -> println(-1),
        Cell::Next(x, rest) -> { println(x); showOctets(rest); },
    }
}
fn copies(n: Int, value: Int, xs: Octets) -> Octets {
    if n == 0 { return xs; }
    return put(value, copies(n - 1, value, xs));
}
fn main() {
    let end = Octets { };
    showOctets(encode(end));
    showOctets(encode(abc(end)));
    showOctets(encode(copies(260, 255, end)));
    let tail = put(14, put(54, put(3, put(12, end))));
    let stream = header(put(1, put(4, put(1, put(251, put(254, copies(260, 255, tail)))))));
    std::test::assert(status(read(stream)) == 0, "block with high length and checksum wrap");
}
"""


def check(name, output):
    blocks = output.strip().split("-1")
    if len(blocks) != 4 or blocks[-1].strip():
        raise ValueError(f"{name} emitted an unexpected number of streams")
    for block, expected in zip(blocks, [b"", b"abc", b"\xff" * 260]):
        encoded = bytes(map(int, block.split()))
        parser = zlib.decompressobj()
        if (parser.decompress(encoded) != expected or not parser.eof
                or parser.unused_data or parser.unconsumed_tail):
            raise ValueError(f"{name} produced an invalid stream for {len(expected)} bytes")
        if encoded[-4:] != zlib.adler32(expected).to_bytes(4, "big"):
            raise ValueError(f"{name} produced an incorrect checksum")
        print(name, len(expected), len(encoded), encoded[-4:].hex())


def main():
    # Cross-check the independently supplied multi-byte test vector too.
    vector = bytes([120, 1, 1, 4, 1, 251, 254]) + b"\xff" * 260 + bytes([14, 54, 3, 12])
    if zlib.decompress(vector) != b"\xff" * 260:
        raise ValueError("invalid reference vector")
    with tempfile.TemporaryDirectory() as path:
        source, _ = SOURCE.read_text().rsplit("fn main()", 1)
        (Path(path) / "main.hl").write_text(source + DRIVER)
        check("native", subprocess.check_output([HALE, "run", "main.hl"], cwd=path, text=True))
        subprocess.run([HALE, "build", "main.hl", "--target", "wasm32", "-o", "main.wasm"],
                       cwd=path, check=True)
        check("wasm", subprocess.check_output(["node", "main.mjs"], cwd=path, text=True))


if __name__ == "__main__":
    main()
