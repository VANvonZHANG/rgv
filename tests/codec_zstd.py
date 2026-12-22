"""Run the locked CodecZstd app with an explicit Julia outside Pixi."""

import argparse
import json
from pathlib import Path
import shutil
import subprocess
from tempfile import TemporaryDirectory

from locked import COMMANDS, RGV, ROOT, inputs


EXAMPLE = ROOT / "examples/pixi-zstd"


def check_roundtrip(lines, julia, project, depot, cwd, args):
    codec, = depot.glob("packages/CodecZstd/*/src/CodecZstd.jl")
    wrapper, = depot.glob("packages/Zstd_jll/*/src/Zstd_jll.jl")
    library, = depot.glob("artifacts/*/lib/libzstd.so.1.5.7")
    assert f"Julia 1.12.7 at {julia.parent}" in lines
    assert f"Project {project / 'Project.toml'}" in lines
    assert f"Task directory {cwd}" in lines
    assert f"CodecZstd 0.8.7 at {codec}" in lines
    assert f"Zstd_jll 1.5.7+2 at {wrapper}" in lines
    assert f"Zstd 10507 at {library}" in lines
    assert "Round trip matched all 256 bytes" in lines
    assert f"ARGS = {json.dumps(args)}" in lines


def blocked(command, cwd, env, *, status=0, control=False, julia=None):
    strace = shutil.which("strace")
    assert strace, "Install strace to check offline network access"
    trace = cwd / "trace"
    result = subprocess.run([
        strace, "-f", "-qq", "--seccomp-bpf", "-e", "trace=socket,execve,execveat", "-e",
        "inject=socket:error=ENETUNREACH", "-o", trace, *command,
    ], cwd=cwd, env=env, text=True, capture_output=True, timeout=240)
    calls = trace.read_text()
    attempts = [line for line in calls.splitlines() if "socket(AF_INET" in line]
    print(*command, "network attempts:", len(attempts), flush=True)
    assert result.returncode == status, result.stderr
    if control:
        assert any("INJECTED" in line for line in attempts), attempts
    else:
        assert not attempts, attempts
    if julia:
        assert f'execve("{julia}",' in calls, calls
    return result


def prepare(root, env, selection=()):
    project = root / "app"
    cli = [RGV, *selection, "--project", project, "--depot", root / "online"]
    subprocess.run([*cli, "sync", "--locked"], cwd=root, env=env, check=True, timeout=600)
    assert inputs(project) == inputs(EXAMPLE / "app")


def replay(root, cli, env, julia):
    project = root / "app"
    before = inputs(EXAMPLE / "app")
    assert inputs(project) == before
    offline = dict(env, JULIA_PKG_OFFLINE="true")
    for command in COMMANDS:
        depot = root / command
        assert not depot.exists()
        args = [*cli, "--project", project, "--depot", depot]
        blocked([*args, command, "--locked", "--offline"], root, offline)
        assert inputs(project) == before
        assert not (depot / "compiled").exists()
        blocked([*args, "precompile", "--jobs", "2"], root, offline, julia=julia)
        assert inputs(project) == before
        assert list(depot.glob("compiled/v1.12/CodecZstd/*.ji"))
        script_args = ["two words", "sample"]
        output = blocked([*args, "run", project / "roundtrip.jl", *script_args],
                         root, offline, julia=julia).stdout
        print(output, end="", flush=True)
        check_roundtrip(output.splitlines(), julia, project, depot, root, script_args)
        assert inputs(project) == before


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("julia", type=Path)
    julia = parser.parse_args().julia.resolve(strict=True)
    with TemporaryDirectory() as tmp:
        root = Path(tmp).resolve()
        shutil.copytree(EXAMPLE / "app", root / "app")
        env = dict(HOME=root, PATH="", RGV_CACHE_DIR=root / "cache")
        selection = ["--julia", julia]
        prepare(root, env, selection)
        replay(root, [RGV, *selection], env, julia)
