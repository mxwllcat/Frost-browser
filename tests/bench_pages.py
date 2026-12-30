"""Linux worker benchmark on local copies of HTML with live parser resources."""
import argparse
import json
import os
import statistics
import subprocess
import threading
import time
from pathlib import Path
from urllib.parse import urlparse

from memory import sample


def run(binary, request, timeout):
    start = time.perf_counter()
    with subprocess.Popen([binary, "--worker"], env=dict(os.environ, FROST_GLACIER_JS="1"),
                          stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                          stderr=subprocess.DEVNULL) as child:
        samples = []
        frames = []

        def exchange():
            child.stdin.write(request)
            child.stdin.flush()
            frames.append(child.stdout.readline())

        sender = threading.Thread(target=exchange)
        sender.start()
        try:
            while sender.is_alive():
                if time.perf_counter() - start > timeout:
                    raise TimeoutError(binary)
                samples.append(sample(child.pid))
                sender.join(.04)
            elapsed = time.perf_counter() - start
            if not frames or not frames[0]:
                raise RuntimeError(f"No response received from {binary}")
            settled = sample(child.pid)
            samples.append(settled)
            child.stdin.close()
            child.wait(timeout=5)
        finally:
            if child.poll() is None:
                child.kill()
            sender.join()

        frame = json.loads(frames[0])
        peak = [max(col) for col in zip(*samples)]
        metrics = [round(elapsed, 3), *peak, settled[1]]
        summary = [msg for msg in frame[2] if isinstance(msg, str)
                   and msg.startswith(("JS · ", "Glacier JS · "))]
        return metrics, len(frame[1]), summary


if __name__ == "__main__":
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument("url")
    cli.add_argument("document", type=Path)
    cli.add_argument("--browser", type=Path, default=Path("target/release/frost"))
    cli.add_argument("--reference", type=Path)
    cli.add_argument("-n", type=int, default=3)
    cli.add_argument("--timeout", type=int, default=90)
    args = cli.parse_args()
    if args.n < 1 or args.timeout < 1 or urlparse(args.url).scheme not in {"https", "http"}:
        cli.error("provide a web URL and positive count and timeout")
    request = json.dumps(dict(html=args.document.read_text(), url=args.url, javascript=True),
                         ensure_ascii=False).encode() + b"\n"
    print("seconds rss_peak_bytes pss_peak_bytes swap_pss_peak_bytes final_pss_bytes")
    for exe in filter(None, [args.reference, args.browser]):
        samples = []
        for _ in range(args.n):
            observation, rows, scripts = run(exe.resolve(), request, args.timeout)
            samples.append(observation)
            print(exe.name, *observation, "rows", rows, *scripts, flush=True)
        print("median", exe.name, *map(statistics.median, zip(*samples)))
