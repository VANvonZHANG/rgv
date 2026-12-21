"""Replay the locked Pixi Zstd example before and after moving the workspace."""

import hashlib
import json
import os
from pathlib import Path
import shutil
import stat
import subprocess
from tempfile import TemporaryDirectory


EXAMPLE = Path(__file__).resolve().parents[1] / "examples/pixi-zstd"
INPUTS = ["pixi.toml", "pixi.lock", "app/Project.toml", "app/Manifest.toml", "app/roundtrip.jl"]


def pixi(workspace, *args, env=None, status=0, trace=None):
    command = ["pixi", *args]
    if trace:
        command = ["strace", "-f", "-qq", "-e", "trace=socket", "-e",
                   "inject=socket:error=ENETUNREACH", "-o", trace, *command]
    result = subprocess.run(command, cwd=workspace, env=env, text=True,
                            stdout=subprocess.PIPE, timeout=600)
    print(result.stdout, end="", flush=True)
    if trace:
        attempts = [line for line in trace.read_text().splitlines() if "socket(AF_INET" in line]
        assert not attempts, attempts
    assert result.returncode == status, (args, result.returncode)
    return result.stdout.splitlines()


def check_inputs(workspace):
    for name in INPUTS:
        assert (workspace / name).read_bytes() == (EXAMPLE / name).read_bytes(), name


def inventory(prefix):
    files = {}
    for path in [prefix, *prefix.rglob("*")]:
        mode = path.lstat().st_mode
        value = None
        if stat.S_ISLNK(mode):
            value = path.readlink()
        elif stat.S_ISREG(mode):
            with path.open("rb") as stream:
                value = hashlib.file_digest(stream, "sha256").digest()
        files[path.relative_to(prefix)] = (mode, value)
    return files


def install(workspace, name, detached=None):
    config = workspace / ".pixi/config.toml"
    config.parent.mkdir()
    location = json.dumps(str(detached)) if detached else "false"
    config.write_text(f"detached-environments = {location}\n")
    pixi(workspace, "install", "--locked", "-e", name)
    check_inputs(workspace)
    selected, path = pixi(workspace, "run", "--as-is", "-e", name,
                          "printenv", "PIXI_ENVIRONMENT_NAME", "CONDA_PREFIX")
    prefix = Path(path).resolve()
    assert selected == name == prefix.name
    assert prefix.is_relative_to(detached or workspace)
    assert any((prefix / "conda-meta").glob("*.json"))
    cache_links = prefix.rename(config.parent / "cache-links")
    shutil.copytree(cache_links, prefix, symlinks=True)
    return prefix


def replay(workspace, name, prefix, case, *, offline=False):
    before = inventory(prefix)

    def run(cache, *command, status=0):
        lines = pixi(workspace, "run", "--as-is", "-e", name, *command,
                     env=dict(os.environ, RGV_CACHE_DIR=str(cache),
                              JULIA_PKG_OFFLINE=str(offline).lower()), status=status,
                     trace=case / "sockets" if offline else None)
        check_inputs(workspace)
        after = inventory(prefix)
        changed = [p for p in before.keys() | after.keys() if before.get(p) != after.get(p)]
        assert not changed, changed
        return lines

    depot = workspace / ".julia"
    for task, args, status in [
        ("restore", ["two words", "sample"], 0),
        ("instantiate", ["--exit", "23", "two words"], 23),
    ]:
        cache = case / task / "cache"
        assert not depot.exists()
        assert not depot.is_relative_to(prefix) and not cache.is_relative_to(prefix)

        if offline:
            (cache / "downloads").rename(cache.parent / "downloads")
            run(cache, task, "--offline")
            assert not (depot / "compiled").exists()
            run(cache, "rgv", "--project", "app", "--depot", ".julia", "precompile", "--jobs", "2")
            assert list(depot.glob("compiled/v1.12/CodecZstd/*.ji"))
        else:
            assert not cache.exists()
            run(cache, task)
            assert any(cache.iterdir())
        codec, = depot.glob("packages/CodecZstd/*/src/CodecZstd.jl")
        library, = depot.glob("artifacts/*/lib/libzstd.so.1.5.7")
        lines = run(cache, "roundtrip", *args, status=status)
        assert f"Julia 1.12.7 at {prefix / 'bin'}" in lines
        assert f"Project {workspace / 'app/Project.toml'}" in lines
        assert f"Task directory {workspace}" in lines
        assert f"CodecZstd 0.8.7 at {codec}" in lines
        assert f"Zstd 10507 at {library}" in lines
        assert "Round trip matched all 256 bytes" in lines
        assert f"ARGS = {json.dumps(args)}" in lines
        depot.rename(cache.parent / ("offline" if offline else "depot"))


def replay_readonly(workspace, name, prefix, case):
    try:
        subprocess.run(["chmod", "-R", "a-w", prefix], check=True)
        for path in [prefix, prefix / "bin/julia", prefix / "conda-meta"]:
            assert not os.access(path, os.W_OK), "Run this test as an unprivileged user"
        replay(workspace, name, prefix, case)
        replay(workspace, name, prefix, case, offline=True)
    finally:
        subprocess.run(["chmod", "-R", "u+w", prefix], check=True)


def check(root):
    workspace = shutil.copytree(
        EXAMPLE, root / "workspace", ignore=shutil.ignore_patterns(".pixi", ".julia")
    )
    prefix = install(workspace, "zstd")
    replay(workspace, "zstd", prefix, root / "writable")
    replay_readonly(workspace, "zstd", prefix, root / "readonly")

    (workspace / ".pixi").rename(root / "original-install")
    moved = workspace.rename(root / "moved")
    external = install(moved, "shared", root / "external")
    replay_readonly(moved, "shared", external, root / "relocated")


if __name__ == "__main__":
    with TemporaryDirectory() as tmp:
        check(Path(tmp).resolve())
