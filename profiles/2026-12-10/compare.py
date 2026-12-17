"""Compare rgv and Julia Pkg previews against local registries in fresh processes."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import subprocess
import tempfile
import time

parser = argparse.ArgumentParser(description=__doc__)
for name in ("rgv", "julia", "fixtures", "output"):
    parser.add_argument("--" + name, type=Path, required=True)
parser.add_argument("--trials", type=int, default=5)
args = parser.parse_args()
if args.trials < 1:
    parser.error("--trials must be positive")

ROW = re.compile(rb"^\+ \S+ \[([0-9a-f-]{36})\] (\S+)$", re.M)
rows = []
env = dict(os.environ, JULIA_NUM_THREADS="1", OPENBLAS_NUM_THREADS="1",
           JULIA_LOAD_PATH="@:@stdlib", JULIA_PKG_PRECOMPILE_AUTO="0",
           JULIA_PKG_OFFLINE="false", JULIA_PKG_RESOLVE_MAX_TIME="75")
env.pop("JULIA_PROJECT", None)
env["JULIA_PKG_SERVER"] = ""


def digest(content):
    return hashlib.sha256(content).hexdigest()


def run(command, depot, cache):
    settings = dict(env, JULIA_DEPOT_PATH=f"{depot}{os.pathsep}", RGV_CACHE_DIR=str(cache))
    with tempfile.TemporaryFile() as out, tempfile.TemporaryFile() as err:
        begin = time.perf_counter_ns()
        proc = subprocess.Popen(command, env=settings, stdout=out, stderr=err)
        _, status, usage = os.wait4(proc.pid, 0)
        elapsed = (time.perf_counter_ns() - begin) / 1e6
        proc.returncode = os.waitstatus_to_exitcode(status)
        out.seek(0)
        err.seek(0)
        stdout, stderr = out.read(), err.read()
        sample = dict(wall_ms=elapsed, exit=proc.returncode,
                      max_rss_kib=usage.ru_maxrss, cpu_ms=(usage.ru_utime + usage.ru_stime) * 1000,
                      stderr_bytes=len(stderr), stdout_bytes=len(stdout))
        return sample, stdout, stderr


def invoke(case, variant, trial, command, project, depot, cache, expected_count):
    project_state = {f.name: digest(f.read_bytes()) for f in project.glob("*.toml")}
    sample, stdout, stderr = run(command, depot, cache)
    assert project_state == {f.name: digest(f.read_bytes()) for f in project.glob("*.toml")}
    if expected_count:
        selected = sorted(ROW.findall(stdout))
        assert sample["exit"] == 0 and len(selected) == expected_count, (sample, stderr[:1500])
        sample["selection_sha256"] = digest(b"\n".join(b" ".join(pair) for pair in selected))
    else:
        assert sample["exit"] == 1 and all(word in stderr for word in
             (b"no compatible dependency resolution", b"Job", b"Pair")), (sample, stderr[:1500])
    sample.update(case=case, variant=variant, trial=trial)
    rows.append(sample)
    print(case, variant, trial, f'{sample["wall_ms"]:.1f} ms', flush=True)
    args.output.write_text(json.dumps({"inputs": inputs, "runs": rows}, indent=2) + "\n")
    return sample


here = Path(__file__).resolve().parent
archive = args.fixtures / "general/General.tar.zst"
inputs = dict(snapshot_sha256=digest(archive.read_bytes()), rgv_sha256=digest(args.rgv.read_bytes()),
              julia=subprocess.check_output([args.julia, "--version"], text=True).strip())
with tempfile.TemporaryDirectory(prefix="rgv-profile-") as temp:
    base = Path(temp)
    general = base / "General"
    general.mkdir()
    subprocess.run(["tar", "--zstd", "-xf", archive, "-C", general], check=True)
    for case, source, registry, count in [
        ("StochParticles", args.fixtures / "stoch/Project.toml", general, 304),
        ("8-to-7", args.fixtures / "hard8/Project.toml", args.fixtures / "hard8/registry", None),
        ("JSON", here / "JSON.Project.toml", general, 4),
    ]:
        project = base / case
        project.mkdir()
        (project / "Project.toml").write_bytes(source.read_bytes())
        configs = {
            "rgv": [args.rgv, "--julia", args.julia, "--project", project,
                    "resolve", "--registry", registry, "--offline"],
            "Pkg.jl": [args.julia, "--startup-file=no", f"--project={project}",
                       here / "pkg_preview.jl", registry],
        }
        expected = None
        for trial in range(args.trials):
            for variant in (reversed(configs) if trial % 2 else configs):
                depot = base / variant
                depot.mkdir(exist_ok=True)
                sample = invoke(case, variant, trial, configs[variant], project, depot,
                                base / "cache", count)
                if count:
                    if expected is None:
                        expected = sample["selection_sha256"]
                    assert sample["selection_sha256"] == expected
