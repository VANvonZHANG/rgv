"""Measure independent Julia precompile and first-run commands on Linux."""

import argparse
import csv
from hashlib import sha256
import os
from pathlib import Path
import shutil
import subprocess
import sys
from tempfile import TemporaryDirectory, TemporaryFile
from time import monotonic, sleep


def snapshot(depot):
    return {p.relative_to(depot): (p.stat().st_size, sha256(p.read_bytes()).digest())
            for p in (depot / "compiled").rglob("*") if p.is_file()}


def measure(cmd, env, julia):
    seen = set()
    start = monotonic()
    peak = 0
    with TemporaryFile() as log, subprocess.Popen(
            cmd, env=env, stdout=log, stderr=subprocess.STDOUT, start_new_session=True) as proc:
        while proc.poll() is None:
            if monotonic() - start > 240:
                os.killpg(proc.pid, 9)
                raise TimeoutError(cmd)
            pending = [proc.pid]
            rss = 0
            while pending:
                pid = pending.pop()
                path = Path("/proc") / str(pid)
                try:
                    if path.joinpath("exe").readlink() == julia:
                        seen.add(pid)
                    rss += int((path / "statm").read_text().split()[1]) * os.sysconf("SC_PAGE_SIZE")
                    for children in path.glob("task/*/children"):
                        pending.extend(map(int, children.read_text().split()))
                except (FileNotFoundError, ProcessLookupError, PermissionError):
                    pass
            peak = max(peak, rss)
            sleep(0.01)
        elapsed = monotonic() - start
        log.seek(0)
        output = log.read()
        assert proc.returncode == 0 and seen, (cmd, output)
    return round(elapsed, 4), peak, len(seen), output


def trace_processes(cmd, env, julia, trace):
    result = subprocess.run(
        ["strace", "-f", "-qq", "--seccomp-bpf", "-e", "trace=execve,execveat", "-o", trace, *cmd],
        env=env, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, check=True, timeout=240)
    calls = trace.read_text()
    assert "execveat(" not in calls and "+++ killed" not in calls
    count = calls.count(f'execve("{julia}",')
    assert count, calls
    return "", "", count, result.stdout


def benchmark(args, root):
    project = root / "project"
    shutil.copytree(args.project, project)
    smoke = Path(__file__).resolve().parent / "StaticArrays/smoke.jl"
    inputs = {p: p.read_bytes() for p in project.glob("*.toml")}
    sources = root / "sources"
    shutil.copytree(args.sources / "packages", sources / "packages")
    shared = root / "shared"
    env = dict(os.environ, JULIA_LOAD_PATH="@:@stdlib", JULIA_PKG_OFFLINE="true",
               JULIA_CPU_TARGET="generic", JULIA_NUM_PRECOMPILE_TASKS="4",
               OPENBLAS_NUM_THREADS="1", JULIA_NUM_THREADS="1", HOME=str(root))
    env.pop("PIXI_ENVIRONMENT_NAME", None)
    julia = args.julia.resolve()
    base = [julia, "--startup-file=no", f"--project={project}"]
    version = subprocess.check_output([julia, "--version"], text=True).strip().split()[-1]
    reference = ["-e", "using Pkg; Pkg.precompile(; strict=true, timing=true, already_instantiated=true)"]
    run = [smoke, "hello world", "--flag"]
    env["JULIA_DEPOT_PATH"] = f"{shared}:{sources}:"
    subprocess.run([*base, *reference], env=env, check=True)
    seed = snapshot(shared)
    assert any("StaticArrays" in p.parts and p.suffix == ".ji" for p in seed)
    fields = ("julia", "trial", "backend", "cache", "command", "seconds", "peak_rss_bytes",
              "julia_processes", "new_cache_bytes")
    rows = csv.writer(sys.stdout, lineterminator="\n")
    rows.writerow(fields)
    sides = [("Pkg", None), ("main", args.previous), ("F1", args.f1), ("rgv", args.rgv)]
    for trial in range(args.first_trial - 1, args.first_trial - 1 + args.trials):
        for state in ("cold", "warm", "shared"):
            for command in ("precompile", "run"):
                first = trial % len(sides)
                for name, binary in sides[first:] + sides[:first]:
                    with TemporaryDirectory(dir=root) as tmp:
                        depot = Path(tmp)
                        if state == "warm":
                            shutil.copytree(shared / "compiled", depot / "compiled")
                        reuse = [shared, sources] if state == "shared" else [sources]
                        env["JULIA_DEPOT_PATH"] = ":".join(map(str, [depot, *reuse, ""]))
                        if binary:
                            cmd = [binary, "--project", project, "--julia", julia, "--depot", depot]
                            for path in reuse:
                                cmd.extend(["--reuse-depot", path])
                            cmd.extend(["run", *run] if command == "run" else ["precompile", "--jobs", "4"])
                        else:
                            cmd = [*base, *(["--", *run] if command == "run" else reference)]
                        before = snapshot(depot)
                        if args.trace:
                            result = trace_processes(cmd, env, julia, root / "execs")
                        else:
                            result = measure(cmd, env, julia)
                        elapsed, peak, count, output = result
                        if command == "run":
                            assert b"verified" in output, output
                        after = snapshot(depot)
                        if state == "cold":
                            assert any("StaticArrays" in p.parts and p.suffix == ".ji" for p in after), output
                        else:
                            assert after == before and snapshot(shared) == seed, output
                        assert inputs == {p: p.read_bytes() for p in project.glob("*.toml")}
                        added = sum(size for p, (size, _) in after.items() if p not in before)
                        rows.writerow([version, trial + 1, name, state, command, elapsed, peak, count, added])
                        sys.stdout.flush()


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    for arg in ("julia", "project", "sources", "previous", "f1", "rgv"):
        parser.add_argument(arg, type=Path)
    parser.add_argument("--trace", action="store_true",
                        help="Count Julia launches with strace in a separate, untimed replay")
    parser.add_argument("--first-trial", type=int, default=1, help="Starting index for the rotation")
    parser.add_argument("--trials", type=int, default=5)
    with TemporaryDirectory() as tmp:
        benchmark(parser.parse_args(), Path(tmp))
