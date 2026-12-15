"""Check a fresh JSON 0.21.4 solve against Julia Pkg and a pinned graph."""

import argparse
from collections import namedtuple
import hashlib
import json
import os
from pathlib import Path
import subprocess
import time
from tempfile import TemporaryDirectory


ROOT = Path(__file__).resolve().parents[1]
GENERAL_SHA256 = "58b525753525f78a25e5867f5f51530c28e81c7b85a2cd5583a721036c416ed8"
Package = namedtuple("Package", "name version links source")


def build_tests(*, release=True):
    profile = ["--release"] if release else []
    result = subprocess.run(
        ["cargo", "test", *profile, "--locked", "--bin", "rgv", "--no-run",
         "--message-format=json"], cwd=ROOT, stdout=subprocess.PIPE, text=True,
    )
    binaries = []
    for message in map(json.loads, result.stdout.splitlines()):
        if message["reason"] == "compiler-message":
            print(message["message"]["rendered"])
        elif (message["reason"] == "compiler-artifact" and message["target"]["name"] == "rgv"
              and message["profile"]["test"] and message["executable"]):
            binaries.append(message["executable"])
    result.check_returncode()
    binary, = binaries
    return binary


def read_graph(path):
    packages = {}
    for line in path.read_text().splitlines():
        uuid, *fields = line.split("\t")
        if uuid in packages:
            raise ValueError(f"{path} contains duplicate UUID {uuid}")
        packages[uuid] = Package(*fields)
    return packages


def solve(solver, base, project, registry, julia, binary, *, conflict=False, samples=None):
    run = base / solver
    directory = run / "project"
    directory.mkdir(parents=True)
    depot = run / "depot"
    depot.mkdir()
    project_file = directory / "Project.toml"
    project_file.write_bytes(project)
    env = dict(os.environ, JULIA_DEPOT_PATH=str(depot) + os.pathsep, JULIA_LOAD_PATH="@:@stdlib",
               JULIA_PKG_SERVER="", JULIA_PKG_OFFLINE="false", JULIA_NUM_THREADS="1")
    if solver == "pkg":
        command = [julia, "--startup-file=no", "--compiled-modules=existing",
                   f"--project={directory}", ROOT / "tests/pkg_graph.jl", registry]
    else:
        runtime = run / "runtime"
        (runtime / "bin").mkdir(parents=True)
        (runtime / "bin/julia").touch(mode=0o600)
        for name in ("share", "include"):
            (runtime / name).symlink_to(julia.parents[1] / name)
        env.update(RGV_TEST_SOLVER=solver, RGV_TEST_REGISTRY=str(registry),
                   PATH=str(runtime / "bin"))
        command = [binary, "--ignored", "--exact", "resolver::comparison::export_graph"]
    env.pop("RGV_TEST_BENCHMARK", None)
    if samples is not None:
        env["RGV_TEST_BENCHMARK"] = "1"
    before = os.times()
    start = time.monotonic()
    subprocess.run(command, cwd=run, env=env, check=True)
    process_ms = 1000 * (time.monotonic() - start)
    after = os.times()
    if samples is not None:
        cpu_ms = 1000 * (after.children_user + after.children_system
                         - before.children_user - before.children_system)
        lines = (run / "timing.tsv").read_text().splitlines()
        for phase, line in zip(("cold", "warm"), lines, strict=True):
            setup, elapsed, peak, reads = line.split("\t")
            samples.append(dict(phase=phase, setup_ms=round(float(setup), 3),
                                solve_ms=round(float(elapsed), 3), peak_kib=int(peak),
                                registry_reads=int(reads), process_ms=round(process_ms, 3),
                                cpu_ms=round(cpu_ms, 3)))
        if conflict:
            if not (run / "warm-conflict.txt").read_text().strip() or (run / "warm-graph.tsv").exists():
                raise AssertionError(f"{solver} did not repeat the conflict")
        else:
            errors = list(differences(solver, read_graph(run / "graph.tsv"), read_graph(run / "warm-graph.tsv")))
            if errors:
                raise AssertionError("\n".join(errors))
    if list(directory.iterdir()) != [project_file] or project_file.read_bytes() != project:
        raise AssertionError(f"{solver} changed the project")
    if (depot / "packages").exists():
        raise AssertionError(f"{solver} installed sources")
    error = run / "conflict.txt"
    if conflict:
        if not error.is_file() or not error.read_text().strip() or (run / "graph.tsv").exists():
            raise AssertionError(f"{solver} did not report a conflict")
        return None
    if error.exists():
        raise AssertionError(f"{solver} reported a conflict: {error.read_text()}")
    return read_graph(run / "graph.tsv")


def differences(solver, expected, actual):
    for uuid in sorted(expected.keys() | actual.keys()):
        if expected.get(uuid) != actual.get(uuid):
            yield f"{solver} {uuid} expected {expected.get(uuid)}, got {actual.get(uuid)}"


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--julia", type=Path, required=True)
    parser.add_argument("--archive", type=Path, required=True)
    args = parser.parse_args()
    digest = hashlib.sha256(args.archive.read_bytes()).hexdigest()
    if digest != GENERAL_SHA256:
        parser.error(f"expected General SHA-256 {GENERAL_SHA256}, got {digest}")
    print(f"Julia 1.13.2, General SHA-256 {digest}", flush=True)
    project = (ROOT / "profiles/2026-12-10/JSON.Project.toml").read_bytes()
    expected = read_graph(ROOT / "tests/json-1.13.2.tsv")
    binary = build_tests()
    with TemporaryDirectory() as tmp:
        base = Path(tmp).resolve()
        registry = base / "General"
        registry.mkdir()
        subprocess.run(["tar", "--zstd", "-xf", args.archive, "-C", registry], check=True)
        errors = []
        for solver in ("pkg", "pubgrub", "resolvo"):
            graph = solve(solver, base, project, registry, args.julia.resolve(), binary)
            errors.extend(differences(solver, expected, graph))
            stdlibs = sum(pkg.source == "stdlib" for pkg in graph.values())
            print(f"{solver} selected {len(graph) - stdlibs} registered packages and {stdlibs} stdlibs")
        if errors:
            raise SystemExit("\n".join(errors))


if __name__ == "__main__":
    main()
