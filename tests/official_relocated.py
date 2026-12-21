"""Rebuild Julia and run the relocated Zstd project with network sockets blocked."""

import argparse
from pathlib import Path
import shutil
import subprocess
from tempfile import TemporaryDirectory

from locked import COMMANDS, RGV, ZSTD_TREE, inputs
from official_manifest import RELEASE, check_run


def replay(root, command):
    project, cache, depot = root / "project", root / "cache", root / "depot"
    before = inputs(project)
    assert not depot.exists() and not (cache / "julia-v1").exists()
    julia = cache / "julia-v1" / RELEASE / "bin/julia"
    env = dict(HOME=root, PATH="", RGV_CACHE_DIR=cache, HTTPS_PROXY="http://127.0.0.1:9")
    trace = root / "sockets"
    strace = shutil.which("strace")
    assert strace, "Install strace to check offline network access"

    def run(*args, control=False):
        result = subprocess.run([
            strace, "-f", "-qq", "--seccomp-bpf", "-e", "trace=socket", "-e",
            "inject=socket:error=ENETUNREACH", "-o", trace, RGV, "--project", project, *args,
        ], cwd=root, env=env, text=True, capture_output=True, timeout=240)
        attempts = [line for line in trace.read_text().splitlines() if "socket(AF_INET" in line]
        print(*args, "network attempts:", len(attempts), flush=True)
        assert inputs(project) == before
        if control:
            assert result.returncode == 1 and attempts, result
            assert any("INJECTED" in line for line in attempts), attempts
        else:
            assert not attempts, attempts
            assert result.returncode == 0, result.stderr
        return result.stdout

    run("julia", "install", control=True)
    assert not (cache / "julia-v1").exists()
    installed = run("julia", "install", "--offline")
    assert installed.strip() == str(julia), installed
    assert julia.is_file() and julia.resolve() == julia
    run("--depot", depot, command, "--locked", "--offline")
    output = run("--depot", depot, "run", project / "smoke.jl")
    print(output, end="")
    check_run(output, julia, project)
    assert f"Executable: {depot / 'artifacts' / ZSTD_TREE / 'bin/zstd'}" in output.splitlines()


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("portable", type=Path)
    args = parser.parse_args()
    for command in COMMANDS:
        with TemporaryDirectory() as tmp:
            root = Path(tmp).resolve() / command
            shutil.copytree(args.portable, root, symlinks=True)
            replay(root, command)
