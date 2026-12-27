"""Linux process-tree monitor for smoke.sh. Values in bytes, including CSV."""
import csv
import sys
import time
from pathlib import Path

LIMIT = 400_000_000
# Compare settled states after warmup, allowing for allocator and GTK caches.
GROWTH = 16 * 1024 * 1024


def sample(pid, proc=Path("/proc")):
    seen, todo = set(), [pid]
    pss = swap = 0
    while todo:
        current = todo.pop()
        if current in seen:
            continue
        seen.add(current)
        root = proc / str(current)
        try:
            rows = (root / "smaps_rollup").read_text().splitlines()
            fields = {r.split()[0]: int(r.split()[1]) * 1024 for r in rows
                      if r.startswith(("Pss:", "SwapPss:"))}
            pss += fields["Pss:"]
            swap += fields["SwapPss:"]
            for task in (root / "task").iterdir():
                try:
                    todo.extend(map(int, (task / "children").read_text().split()))
                except (FileNotFoundError, ProcessLookupError):
                    continue
        except (FileNotFoundError, ProcessLookupError):
            if current == pid or (root / "smaps_rollup").exists():
                raise
    if not pss:
        raise RuntimeError("Empty PSS sample")
    return pss, swap


def check(peak, swap, closed):
    if peak > LIMIT:
        raise RuntimeError(f"PSS {peak} > {LIMIT} bytes")
    if swap:
        raise RuntimeError(f"SwapPss {swap} bytes")
    if len(closed) < 5:
        raise RuntimeError("Missing closed-tab samples")
    if min(closed[-2:]) - max(closed[:2]) > GROWTH:
        raise RuntimeError(f"Persistent PSS growth after closing tabs: {closed}")


def monitor(pid, directory):
    start = time.monotonic()
    peak = swap_peak = 0
    closed = []
    with (directory / "memory.csv").open("w", buffering=1) as out:
        log = csv.writer(out)
        log.writerow(["seconds", "pss_bytes", "swap_pss_bytes", "phase"])
        while True:
            marker = directory / "phase"
            phase = marker.read_text().strip() if marker.exists() else ""
            pss, swap = sample(pid)
            peak, swap_peak = max(peak, pss), max(swap_peak, swap)
            log.writerow([round(time.monotonic() - start, 3), pss, swap, phase])
            if phase:
                print(f"{phase}: PSS {pss}, SwapPss {swap}", flush=True)
                if phase == "closed":
                    closed.append(pss)
                marker.unlink()
                if phase == "done":
                    break
            time.sleep(.2)
    print(f"Peak PSS {peak}, peak SwapPss {swap_peak}, final PSS {pss} bytes")
    check(peak, swap_peak, closed)


if __name__ == "__main__":
    monitor(int(sys.argv[1]), Path(sys.argv[2]))
