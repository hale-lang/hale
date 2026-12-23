"""Run with python3 scripts/test_verification_staging.py. Put hale on PATH for execution."""

import os
from pathlib import Path
import runpy
import shutil
import subprocess
from tempfile import TemporaryDirectory
import unittest


class Staging(unittest.TestCase):
    def test_transitive_sibling_modules_and_seed_directory(self):
        scripts = Path(__file__).resolve().parent
        coverage = runpy.run_path(str(scripts / "verification-coverage.py"))
        with TemporaryDirectory() as tmp:
            root = Path(tmp)
            fixtures = root / "tests/lean/verification"
            (fixtures / "seed").mkdir(parents=True)
            files = {
                "entry.hl": 'import "./outer" as top { total };\n'
                            'fn main() { std::test::assert(total() == 42, "imports"); }\n',
                "outer.hl": 'import "./inner" as middle { plus };\n'
                            'fn total() -> Int { return plus(1); }\n',
                "inner.hl": 'import "./seed" as base { amount };\n'
                            'fn plus(x: Int) -> Int { return x + amount(); }\n',
                "seed/amount.hl": 'fn amount() -> Int { return 41; }\n',
                "main.hl": 'fn main() { std::test::assert(false, "wrong entry"); }\n',
            }
            for path, src in files.items():
                (fixtures / path).write_text(src)
            target = root / "model"
            coverage["stage"](fixtures / "entry.hl", target)

            # Inspect the shell script's staging before any artifact is
            # produced. The refusing compiler must stop at the build step.
            matrix = scripts / "verification-cpu-matrix.sh"
            result = subprocess.run(
                ["bash", matrix, shutil.which("false"), root / "runs", "portable"],
                cwd=root, env=dict(os.environ, JOBS="1"), check=True,
                text=True, capture_output=True,
            )
            self.assertIn("entry portable BUILD-FAIL", result.stdout)
            for work in [target, root / "runs/entry-portable"]:
                self.assertEqual((work / "main.hl").read_text(), files["entry.hl"])
                for path in ["outer.hl", "inner.hl", "seed/amount.hl"]:
                    self.assertEqual((work / path).read_text(), files[path])
                if hale := shutil.which("hale"):
                    subprocess.run([Path(hale).absolute(), "run", "main.hl"], cwd=work, check=True)


if __name__ == "__main__":
    unittest.main()
