"""Profile both registry paths against fixed inputs using fresh processes."""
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
parser.add_argument("--rgv", "--jv", type=Path, required=True)
for name in ("before", "julia", "fixtures", "github_tree", "json_project", "pkg_preview", "output"):
    parser.add_argument("--" + name.replace("_", "-"), type=Path, required=True)
parser.add_argument("--commit", required=True)
args = parser.parse_args()

ROW = re.compile(rb"^\+ \S+ \[([0-9a-f-]{36})\] (\S+)$", re.M)
PROFILE = re.compile(rb"^(?:rgv|jv)-profile (\{.*\})$", re.M)
rows = []
env = dict(os.environ, JULIA_NUM_THREADS="1", OPENBLAS_NUM_THREADS="1",
           JULIA_LOAD_PATH="@:@stdlib", JULIA_PKG_PRECOMPILE_AUTO="0",
           JULIA_PKG_OFFLINE="false", JULIA_PKG_RESOLVE_MAX_TIME="75")
env.pop("JULIA_PROJECT", None)
env.pop("JULIA_PKG_SERVER", None)


def digest(content):
    return hashlib.sha256(content).hexdigest()


def run(command, depot, cache):
    settings = dict(env, JULIA_DEPOT_PATH=f"{depot}{os.pathsep}", RGV_CACHE_DIR=str(cache), JV_CACHE_DIR=str(cache))
    with tempfile.TemporaryFile() as out, tempfile.TemporaryFile() as err:
        begin = time.perf_counter_ns()
        proc = subprocess.Popen(command, env=settings, stdout=out, stderr=err)
        _, status, usage = os.wait4(proc.pid, 0)
        elapsed = (time.perf_counter_ns() - begin) / 1e6
        proc.returncode = os.waitstatus_to_exitcode(status)
        out.seek(0)
        err.seek(0)
        stdout, stderr = out.read(), err.read()
        profile = PROFILE.search(stderr)
        sample = dict(wall_ms=elapsed, exit=proc.returncode,
                      max_rss_kib=usage.ru_maxrss, cpu_ms=(usage.ru_utime + usage.ru_stime) * 1000,
                      stderr_bytes=len(stderr), stdout_bytes=len(stdout))
        if profile:
            sample["profile"] = json.loads(profile[1])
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
    return sample, stdout


def cli(binary, project):
    return [binary, "--julia", args.julia, "--project", project, "resolve"]


archive = args.fixtures / "general/General.toml"
inputs = dict(commit=args.commit, snapshot_sha256=digest((archive.parent / "General.tar.zst").read_bytes()),
              before_sha256=digest(args.before.read_bytes()), jv_sha256=digest(args.rgv.read_bytes()),
              julia=subprocess.check_output([args.julia, "--version"], text=True).strip())
with tempfile.TemporaryDirectory(prefix="rgv-profile-") as temp:
    base = Path(temp)
    depot = base / "depot"
    depot.mkdir()
    for case, project, registry, count in [
        ("StochParticles", args.fixtures / "stoch", archive, 304),
        ("8-to-7", args.fixtures / "hard8", args.fixtures / "hard8/registry", None),
    ]:
        previous = cli(args.before, project) + ["--registry", registry]
        current = cli(args.rgv, project) + ["--registry", registry, "--profile"]
        pkg = [args.julia, "--startup-file=no", f"--project={project}", args.pkg_preview, registry]
        if count:
            configs = {"old jv": previous, "cache disabled": current + ["--no-registry-cache"],
                       "cache miss": current, "cache hit": current, "Pkg.jl": pkg}
        else:
            configs = {"old jv": previous, "directory": current, "Pkg.jl": pkg}
        expected = None
        for trial in range(6):
            variants = list(configs)
            for variant in variants[trial % len(variants):] + variants[:trial % len(variants)]:
                if variant == "Pkg.jl" and trial > 3:
                    continue
                cache = base / (f"one-use-{trial}" if variant == "cache miss" else "shared")
                sample, _ = invoke(case, variant, trial, configs[variant], project, depot, cache, count)
                if count:
                    if expected is None:
                        expected = sample["selection_sha256"]
                    assert sample["selection_sha256"] == expected
                    if variant == "cache hit":
                        assert sample["profile"]["registry_storage"] == ("archive" if trial == 0 else "snapshot-cache")
                    if variant in ("cache miss", "cache disabled"):
                        assert sample["profile"]["registry_storage"] == "archive"

    project = args.json_project
    base_cmd = cli(args.rgv, project) + ["--profile"]
    remote = base_cmd + ["--github-general", args.commit]
    baseline, _ = invoke("JSON", "same-commit directory", 0,
                         base_cmd + ["--registry", args.github_tree], project, depot, base / "none", 4)
    expected = baseline["selection_sha256"]
    for trial in range(1, 4):
        cache = base / f"github-{trial}"
        for variant, flags in [("GitHub cold", []), ("GitHub warm offline", ["--offline"])]:
            sample, _ = invoke("JSON", variant, trial, remote + flags, project, depot, cache, 4)
            assert sample["selection_sha256"] == expected
            assert bool(sample["profile"]["metadata_requests"]) == (variant == "GitHub cold")

    cache = base / "github-3"
    fetched, stdout = invoke("JSON", "package server source fetch", 1, remote + ["--fetch"],
                             project, depot, cache, 4)
    assert fetched["selection_sha256"] == expected and b"Fetched 4 " in stdout
    assert len(list((depot / "packages").glob("*/*/src"))) == 4
    _, stdout = invoke("JSON", "cached sources offline", 1, remote + ["--fetch", "--offline"],
                       project, depot, cache, 4)
    assert b"Fetched 0 " in stdout
