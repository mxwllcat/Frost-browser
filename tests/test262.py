"""Run classic Test262 expressions in fresh processes.

Use the upstream sta.js for Test262Error. This positive subset does not
use assert.js helpers. Run classic scripts in sloppy mode only.
"""
import argparse
import os
import re
import subprocess
import tempfile
from collections import Counter
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]


def shells():
    yield ROOT / "glacier-js/target/release/glacier-js"
    # Optional external reference executable. No reference runtime is linked
    # or shipped by the browser.
    if reference := os.getenv("FROST_REFERENCE_JS"):
        yield Path(reference).resolve()


ENGINES = tuple(shells())


def cases(root):
    groups = [
        "addition", "subtraction", "multiplication", "division", "modulus",
        "unary-minus", "unary-plus", "bitwise-and", "bitwise-or", "bitwise-xor",
        "bitwise-not", "left-shift", "right-shift", "unsigned-right-shift",
        "less-than", "greater-than", "less-than-or-equal", "greater-than-or-equal",
        "equals", "does-not-equals", "strict-equals", "strict-does-not-equals",
        "logical-not", "logical-and", "logical-or", "typeof", "void", "conditional",
    ]
    for group in groups:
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


# Equivalent assertions in the syntax supported by the interpreter. These
# run in the same realm as the original test. A failed assertion rejects
# the case even when the runner would otherwise exit successfully.
ASYNC_HARNESS = """
function assert(flag) { if (flag !== true) throw new Test262Error('failed assertion'); }
assert.sameValue = function (a, b) {
    if (a !== b) {
        if (a !== a && b !== b) return;
        throw new Test262Error('sameValue failed');
    }
    if (a === 0 && 1/a !== 1/b) throw new Test262Error('different zero signs');
};
assert.notSameValue = function (a, b) {
    if (a === b) {
        if (a === 0 && 1/a !== 1/b) return;
        throw new Test262Error('notSameValue failed');
    }
    if (a !== a && b !== b) throw new Test262Error('both NaN');
};
assert.throws = function (kind, fn) {
    try { fn(); } catch (e) {
        assert.sameValue(e.constructor, kind);
        return;
    }
    throw new Test262Error('missing exception');
};
assert.compareArray = function (got, expected) {
    assert.sameValue(got.length, expected.length);
    for (let i=0; i<expected.length; i++) assert.sameValue(got[i], expected[i]);
};
function asyncTest(test) { test().then(()=>$DONE(), e=>$DONE(e)); }
"""


def async_cases(root, promises):
    directory = root / ("test/built-ins/Promise" if promises else "test/language/expressions/await")
    for path in sorted(directory.rglob("*.js")):

        meta = path.read_text().split("/*---", 1)[-1].split("---*/", 1)[0]
        if "flags: [async]" not in meta or "negative:" in meta:
            continue
        if promises and "includes:" in meta:
            continue
        yield path


def builtin_cases(root):
    # Positive synchronous cases using just sta.js and assert.js. Keep this
    # list fixed across runs, including groups with unsupported semantics.
    groups = [
        "built-ins/parseInt", "built-ins/parseFloat", "built-ins/Date/parse",
        "built-ins/Object/fromEntries", "built-ins/Object/getOwnPropertyDescriptors",
        "built-ins/Array/prototype/splice", "built-ins/Array/prototype/some",
        "built-ins/Array/prototype/findIndex", "built-ins/Array/prototype/values",
        "built-ins/AggregateError", "intl402/Collator", "intl402/Intl/getCanonicalLocales",
    ]
    for group in groups:
        directory = root / "test" / group
        if not directory.is_dir():
            raise SystemExit(f"Missing Test262 directory {directory}")
        for path in sorted(directory.rglob("*.js")):
            source = path.read_text()
            metadata = source.split("/*---", 1)[-1].split("---*/", 1)[0]
            if re.search(r"negative:|includes:|onlyStrict|module|async|generated|raw", metadata):
                continue
            yield path


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("suite", type=Path)
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--await", dest="asynchronous", action="store_true",
                        help="run the positive async await expression group with Glacier JS")
    mode.add_argument("--promises", action="store_true",
                      help="run positive async Promise tests without extra harness files")
    mode.add_argument("--builtins", action="store_true",
                      help="test selected positive built-ins and Intl cases using the upstream assert.js")
    args = parser.parse_args()
    args.asynchronous |= args.promises
    if args.builtins:
        tests = list(builtin_cases(args.suite))
    elif args.asynchronous:
        tests = list(async_cases(args.suite, args.promises))
    else:
        tests = list(cases(args.suite))
    if not tests:
        raise SystemExit("No tests selected")
    with tempfile.TemporaryDirectory() as workdir:
        prelude = (args.suite / "harness/sta.js").read_text()
        if args.builtins:
            prelude += "\n" + (args.suite / "harness/assert.js").read_text()
        if args.asynchronous:
            prelude += "\n" + ASYNC_HARNESS
        scripts = []
        for test in tests:
            path = Path(workdir) / "-".join(test.relative_to(args.suite / "test").parts[1:])
            path.write_text(prelude + "\n" + test.read_text())
            scripts.append(path)
        for engine in (ENGINES[:1] if args.asynchronous else ENGINES):
            counts = Counter()
            for test in scripts:
                try:
                    command = [engine, "--async-test", test] if args.asynchronous else [engine, test]
                    result = subprocess.run(command, timeout=5, capture_output=True)
                except subprocess.TimeoutExpired:
                    counts["timeout"] += 1
                    continue
                if result.returncode == 0:
                    counts["pass"] += 1
                else:
                    counts["fail"] += 1
                    print(engine.name, test.name, result.stderr[:100])
            print(engine.name, len(tests), dict(counts))
