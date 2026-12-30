"""Run synchronous, self-checking Test262 scripts in fresh processes.

Use the upstream sta.js for Test262Error. This positive subset does not
use assert.js helpers. Run classic scripts in sloppy mode only.
"""
import argparse
import re
import subprocess
import tempfile
from collections import Counter
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
ENGINES = [ROOT / "glacier-js/target/release/glacier-js", ROOT / "target/release/examples/boa_js"]


def cases(root):
    for group in ("addition", "subtraction", "multiplication", "division", "modulus"):
        directory = root / "test/language/expressions" / group
        if not directory.is_dir():
            raise SystemExit(f"Missing Test262 directory {directory}")
        for path in sorted(directory.glob("*.js")):
            source = path.read_text()
            metadata = source.split("/*---", 1)[-1].split("---*/", 1)[0]
            if re.search(r"negative:|includes:|onlyStrict|module|async|generated", metadata):
                continue
            if "throw new Test262Error" in source and "assert" not in source:
                yield path


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("suite", type=Path)
    args = parser.parse_args()
    tests = list(cases(args.suite))
    if not tests:
        raise SystemExit("No tests selected")
    with tempfile.TemporaryDirectory() as workdir:
        prelude = (args.suite / "harness/sta.js").read_text()
        scripts = []
        for test in tests:
            path = Path(workdir) / test.name
            path.write_text(prelude + "\n" + test.read_text())
            scripts.append(path)
        for engine in ENGINES:
            counts = Counter()
            for test in scripts:
                try:
                    result = subprocess.run([engine, test], timeout=5, capture_output=True)
                except subprocess.TimeoutExpired:
                    counts["timeout"] += 1
                    continue
                if result.returncode == 0:
                    counts["pass"] += 1
                else:
                    counts["fail"] += 1
                    print(engine.name, test.name, result.stderr[:100])
            print(engine.name, len(tests), dict(counts))
