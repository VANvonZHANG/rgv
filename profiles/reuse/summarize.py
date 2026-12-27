"""Check paired samples and print medians with observed ranges."""

from collections import defaultdict
import csv
from pathlib import Path
from statistics import median
import sys


def spread(series):
    return f"{median(series):,.1f} ({min(series):,.1f}–{max(series):,.1f})"


def summarize(path):
    groups = defaultdict(list)
    installs = {}
    with path.open() as data:
        for row in csv.DictReader(data):
            pair = int(row["pair"])
            side = row["side"]
            setup = tuple(row[key] for key in ("pixi_requests", "pixi_bytes", "pixi_disk", "pixi_ms"))
            assert installs.setdefault((pair, side), setup) == setup
            assert row["requests"] == row["trees"]
            if row["state"] == "warm":
                assert int(row["requests"]) == int(row["bytes"]) == 0
            row["total_ms"] = float(row["restore_ms"]) + float(row["run_ms"])
            row["empty_ms"] = row["total_ms"] + float(row["pixi_ms"])
            groups[row["project"], side, row["state"]].append(row)
    assert len(groups) == 10
    pairs = len(installs) // 2
    assert pairs >= 5
    print(f"{pairs} pairs. Independent Pixi installations, counted once per side")
    for i, label in enumerate(("requests", "payload B", "disk B", "ms")):
        print(label, spread([float(v[i]) for v in installs.values()]))
    for key, rows in sorted(groups.items()):
        assert [int(row["pair"]) for row in rows] == list(range(1, pairs + 1))
        assert len({(row["provider"], row["requests"], row["artifacts"],
                     row["bytes"], row["artifact_bytes"]) for row in rows}) == 1
        print(*key)
        for field in ("requests", "bytes", "disk", "inspect_ms", "restore_ms", "run_ms",
                      "total_ms", "empty_ms"):
            if key[2] == "warm" and field == "empty_ms":
                continue
            print(" ", field, spread([float(row[field]) for row in rows]))


if __name__ == "__main__":
    summarize(Path(sys.argv[1]))
