"""Replay StochParticles and the eight-to-seven conflict with Julia Pkg and the native solver."""

import argparse
import csv
from hashlib import sha256
import os
from pathlib import Path
import subprocess
from tempfile import TemporaryDirectory

from solvers import GENERAL_SHA256, ROOT, build_tests, comparison_solvers, differences, solve


REPLAY = ROOT / "profiles/2026-12-09/replay.tar.gz"
REPLAY_SHA256 = "233a886bdf414de3917061ab5098c99fc9a9fcda498e31807d9177c7e4f14eef"
SELECTION_SHA256 = "37b352cc64aee476ab9086b5ae6365772150624b32eb169aaec5c156365ff5b6"
GRAPH_SHA256 = "2269416c94f088da30d68e695fd5b9b92986a94bb0c1d93e41154291f3e3983d"
FIELDS = ("trial", "case", "solver", "phase", "setup_ms", "solve_ms", "peak_kib",
          "registry_reads", "process_ms", "cpu_ms")


def check_reference(graph):
    rows = sorted(graph.items())
    versions = [f"{uuid} {pkg.version}" for uuid, pkg in rows if pkg.source != "stdlib"]
    selection = sha256("\n".join(versions).encode()).hexdigest()
    tsv = "".join("\t".join((uuid, *pkg)) + "\n" for uuid, pkg in rows)
    digest = sha256(tsv.encode()).hexdigest()
    print(f"Pkg selected {len(versions)} registered packages and {len(rows) - len(versions)} stdlibs"
          f"\nSelection SHA-256 {selection}\nGraph SHA-256 {digest}", flush=True)
    if (len(versions) != 304 or len(rows) - len(versions) != 50
            or selection != SELECTION_SHA256 or digest != GRAPH_SHA256):
        raise SystemExit("Pkg differs from the pinned StochParticles solution")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--julia", type=Path, required=True)
    parser.add_argument("--archive", type=Path, required=True)
    parser.add_argument("--output", type=Path, required=True, help="raw samples CSV")
    parser.add_argument("--trials", type=int, default=5, help="fresh processes per case and solver")
    args, solvers = comparison_solvers(parser)
    if args.trials < 1:
        parser.error("--trials must be positive")
    for path, expected in ((args.archive, GENERAL_SHA256), (REPLAY, REPLAY_SHA256)):
        digest = sha256(path.read_bytes()).hexdigest()
        if digest != expected:
            parser.error(f"{path} expected SHA-256 {expected}, got {digest}")
        print(f"{path.name} SHA-256 {digest}", flush=True)

    os.environ.update(OPENBLAS_NUM_THREADS="1", JULIA_PKG_RESOLVE_MAX_TIME="75")
    julia = args.julia.resolve()
    binary = build_tests()
    with TemporaryDirectory() as tmp, args.output.open("w", newline="") as output:
        base = Path(tmp).resolve()
        general = base / "General"
        general.mkdir()
        subprocess.run(["tar", "--zstd", "-xf", args.archive, "-C", general], check=True)
        subprocess.run(["tar", "-xzf", REPLAY, "-C", base, "replay/inputs"], check=True)
        inputs = base / "replay/inputs"
        writer = csv.DictWriter(output, FIELDS, lineterminator="\n")
        writer.writeheader()
        for case, registry in (("stoch", general), ("hard8", inputs / "hard8/registry")):
            project = (inputs / case / "Project.toml").read_bytes()
            print(f"{case} Project.toml SHA-256 {sha256(project).hexdigest()}", flush=True)
            reference = None
            for trial in range(1, args.trials + 1):
                start = (trial - 1) % len(solvers)
                for solver in solvers[start:] + solvers[:start]:
                    print(f"{case} {trial}/{args.trials} {solver}", flush=True)
                    samples = []
                    graph = solve(solver, base / case / str(trial), project, registry, julia,
                                  binary, conflict=case == "hard8", samples=samples)
                    if case == "stoch":
                        if reference is None:
                            check_reference(graph)
                            reference = graph
                        errors = list(differences(solver, reference, graph))
                        if errors:
                            raise SystemExit("\n".join(errors))
                    for sample in samples:
                        writer.writerow(dict(trial=trial, case=case, solver=solver, **sample))
                    output.flush()


if __name__ == "__main__":
    main()
