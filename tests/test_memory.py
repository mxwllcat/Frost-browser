import tempfile
import unittest
from pathlib import Path

from memory import check, sample, LIMIT, GROWTH


class MemoryTest(unittest.TestCase):
    def test_limit_in_bytes(self):
        check(LIMIT, 0, [0]*5)
        for peak in (LIMIT + 1, 700_000_000):
            with self.assertRaises(RuntimeError):
                check(peak, 0, [0]*5)

    def test_swap_and_growth(self):
        with self.assertRaises(RuntimeError):
            check(1, 1024, [1]*5)
        with self.assertRaises(RuntimeError):
            check(100_000_000, 0, [i*GROWTH for i in range(5)])
        check(100_000_000, 0, [1, 2, 3, GROWTH*2, 4])

    def test_worker_spawned_by_thread(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            for pid, children in [(1, "2"), (2, "3"), (3, "")]:
                task = root / str(pid) / "task" / str(pid+10)
                task.mkdir(parents=True)
                (task / "children").write_text(children)
                (root / str(pid) / "smaps_rollup").write_text(
                    "Rss: 170 kB\nPss: 100 kB\nSwapPss: 2 kB\n")
            self.assertEqual(sample(1, root), (510*1024, 300*1024, 6*1024))
            with self.assertRaises(FileNotFoundError):
                sample(4, root)


if __name__ == "__main__":
    unittest.main()
