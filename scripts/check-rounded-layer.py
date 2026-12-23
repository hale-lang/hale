#!/usr/bin/env python3
"""Compare repeated calls to the packed layer with an integer reference."""
import argparse
from pathlib import Path
import random
import subprocess
import tempfile

ROOT = Path(__file__).resolve().parents[1]


def cases():
    # Include both rounding ties and opposite signs, then repeat them
    # after changing all the inputs. The upper half of each word is
    # arbitrary and should have no effect on the decoded lanes.
    edges = [
        (0, 0x04040404, 0x08080808),
        (0xffffffff, 0x04040404, 0x08080808),
        (-1, 0, 0),
        (-1, -1, -1),
        (2567042311, 2103824397, 4043596793),
    ]
    yield from edges
    rng = random.Random(2555)
    for _ in range(30):
        yield tuple(rng.randrange(-(2**62), 2**62) for _ in range(3))
    yield from edges


def lanes(word):
    return [((word >> (8 * j)) & 255) - 128 for j in range(4)]


def nearest(value, step):
    # Python floor division gives a nonnegative remainder on both
    # sides of zero. Select the higher multiple at the midpoint.
    q, r = divmod(value, step)
    return (q + int(2 * r >= step)) * step


def channel(data, weights, step):
    exact = rounded = 0
    for x, w in zip(lanes(data), lanes(weights)):
        exact += x * w
        rounded += x * nearest(w, step)
    return rounded, exact - rounded


def program(samples):
    source = (ROOT / "tests/lean/verification/rounded_layer.hl").read_text()
    prefix, _ = source.split("fn main()", 1)
    lines = [prefix, "fn main() {", "let mut out = [5, 0, 7, 0, 11];"]
    expected = []
    for i, (data, first, second) in enumerate(samples):
        a, low = channel(data, first, 8)
        b, high = channel(data, second, 16)
        if not (-2032 <= low <= 2048 and -4064 <= high <= 4096):
            raise ValueError("reference outside the component bounds")
        expected.extend([low + high, 5, a, 7, b, 11, data, first, second])
        lines.extend([
            f"let x{i} = [{data}];",
            f"let w{i} = [{first}, {second}];",
            f"println(apply(x{i}, w{i}, out));",
        ])
        lines.extend(f"println(out[{j}]);" for j in range(5))
        lines.extend([f"println(x{i}[0]);", f"println(w{i}[0]);", f"println(w{i}[1]);"])
    return "\n".join([*lines, "}", ""]), expected


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--hale", type=Path, default=ROOT / "target/release/hale")
    hale = parser.parse_args().hale.resolve()
    samples = list(cases())
    source, expected = program(samples)
    with tempfile.TemporaryDirectory() as path:
        (Path(path) / "main.hl").write_text(source)
        for target, args, output, command in [
            ("native", ["--target-cpu", "portable"], "app", ["./app"]),
            ("wasm32", ["--target", "wasm32"], "app.wasm", ["node", "app.mjs"]),
        ]:
            subprocess.run([hale, "build", "main.hl", *args, "-o", output], cwd=path, check=True)
            result = subprocess.check_output(command, cwd=path, text=True)
            actual = list(map(int, result.split()))
            if actual != expected:
                j = next((j for j, pair in enumerate(zip(actual, expected)) if pair[0] != pair[1]),
                         min(len(actual), len(expected)))
                raise ValueError(f"{target} word {j} got {actual[j:j+1]}, expected {expected[j:j+1]}")
            print(target, len(samples), "consecutive calls,", len(actual), "words matched")


if __name__ == "__main__":
    main()
