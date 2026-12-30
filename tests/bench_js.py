"""Linux. Compare fresh processes on the same standalone JS files."""
import argparse
import os
import statistics
import subprocess
import threading
from pathlib import Path

from memory import sample
from test262 import ENGINES


def run(engine, path):
    with subprocess.Popen([engine, path], env=dict(os.environ, FROST_JS_BENCH="1"),
                          stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                          stderr=subprocess.PIPE) as process:
        # Keep the realm alive at the end so very short scripts have a sample.
        observed = []

        def observe():
            while True:
                try:
                    observed.append(sample(process.pid))
                except OSError:
                    return
                if stop.wait(.01):
                    return

        stop = threading.Event()
        reader = threading.Thread(target=observe)
        reader.start()
        deadline = threading.Timer(30, process.kill)
        deadline.start()
        try:
            # Both shells report timings, wait for EOF, then serialize the result.
            timing = process.stderr.readline()
            if timing.endswith(b" us\n"):
                observed.append(sample(process.pid))
            process.stdin.close()
            result = process.stdout.read()
            if process.wait() or not timing.endswith(b" us\n"):
                raise RuntimeError(timing[:160])
        finally:
            deadline.cancel()
            stop.set()
            reader.join()
        setup, execution = map(int, timing.split()[:2])
        peaks = [max(col) for col in zip(*observed)]
        return result, [setup, execution, *peaks]


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("scripts", nargs="+", type=Path)
    parser.add_argument("-n", type=int, default=5)
    args = parser.parse_args()
    if args.n < 1:
        parser.error("-n must be positive")
    print("file engine init_compile_us execute_us rss_bytes pss_bytes swap_pss_bytes")
    for path in args.scripts:
        expected = None
        for engine in ENGINES:
            try:
                samples = []
                for _ in range(args.n):
                    output, row = run(engine, path)
                    if expected is None:
                        expected = output
                    if output != expected:
                        raise RuntimeError("completion values differ")
                    samples.append(row)
                print(path.name, engine.name, *map(statistics.median, zip(*samples)))
            except (OSError, RuntimeError) as error:
                print(path.name, engine.name, "FAILED", error)
