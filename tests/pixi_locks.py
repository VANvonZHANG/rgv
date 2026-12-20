"""Check which command rejects each stale lock in the Pixi Zstd example."""

import hashlib
import os
from pathlib import Path
import shutil
import subprocess
from tempfile import TemporaryDirectory

from locked import COMMANDS, mirror_server
from pixi import EXAMPLE


INSTALL = ["pixi", "install", "--locked", "-e", "zstd"]
RUN = ["pixi", "run", "--as-is", "-e", "zstd"]
RESTORE = ["sh", "-ec", "pixi install --locked -e zstd && pixi run --as-is -e zstd restore"]


def copy_example(root):
    workspace = shutil.copytree(
        EXAMPLE, root / "workspace", ignore=shutil.ignore_patterns(".pixi", ".julia")
    )
    (workspace / ".pixi").mkdir()
    (workspace / ".pixi/config.toml").write_text("detached-environments = false\n")
    wrapper = root / "rgv"
    wrapper.write_text('#!/bin/sh\necho "$@" >> "$RGV_LOG"\nexec "$REAL_RGV" "$@"\n')
    wrapper.chmod(0o755)
    return workspace


def run(workspace, args, status=0, **env):
    root = workspace.parent
    rgv = shutil.which("rgv")
    assert rgv, "Put the built rgv executable on PATH"
    result = subprocess.run(
        args, cwd=workspace, text=True, capture_output=True, timeout=600,
        env=dict(os.environ, PATH=f"{root}:{os.environ['PATH']}", REAL_RGV=os.path.abspath(rgv),
                 RGV_LOG=str(root / "launches"), RGV_CACHE_DIR=str(root / "cache"),
                 NO_COLOR="1", JULIA_PKG_OFFLINE="false", **env),
    )
    print(*args, "exit", result.returncode, flush=True)
    print(result.stderr, result.stdout, flush=True)
    assert result.returncode == status, result.stderr
    return result


def replace(path, old, new):
    source = path.read_text()
    assert source.count(old) == 1
    path.write_text(source.replace(old, new))


def inputs(workspace):
    names = ("pixi.toml", "pixi.lock", "app/Project.toml", "app/Manifest.toml")
    return {name: (workspace / name).read_bytes() for name in names}


def prefix_digest(workspace):
    prefix = workspace / ".pixi/envs/zstd"
    assert any((prefix / "conda-meta").glob("*.json"))
    with subprocess.Popen(["tar", "--sort=name", "-C", prefix, "-cf", "-", "."],
                          stdout=subprocess.PIPE) as archive:
        digest = hashlib.file_digest(archive.stdout, "sha256").digest()
        assert archive.wait() == 0
    return digest


def control(root):
    workspace = copy_example(root)
    before = inputs(workspace)
    run(workspace, RESTORE)
    assert "--depot .julia sync --locked" in (root / "launches").read_text()
    result = run(workspace, [*RUN, "roundtrip"])
    assert "Round trip matched all 256 bytes" in result.stdout
    assert inputs(workspace) == before


def stale_pixi(root):
    workspace = copy_example(root)
    run(workspace, INSTALL)
    replace(workspace / "pixi.toml", "==1.12.7", "==1.13.4")
    before = inputs(workspace)
    prefix = prefix_digest(workspace)
    result = run(workspace, RESTORE, status=1)
    assert "lock file not up-to-date with the workspace" in result.stderr
    assert not (root / "launches").exists()
    assert inputs(workspace) == before
    assert prefix_digest(workspace) == prefix
    assert not (workspace / ".julia").exists()
    assert not (root / "cache").exists()


def stale_manifest(root, command):
    workspace = copy_example(root)
    replace(workspace / "app/Project.toml", 'CodecZstd = "0.8"', 'CodecZstd = "0.8.7"')
    before = inputs(workspace)
    run(workspace, INSTALL)
    assert inputs(workspace) == before
    prefix = prefix_digest(workspace)
    with mirror_server(root / "empty") as (url, requests):
        result = run(workspace, [*RUN, "rgv", "--project", "app", "--depot", ".julia",
                                 command, "--locked"], status=1, JULIA_PKG_SERVER=url)
        assert not requests, requests
    assert "Manifest.toml: stale project_hash" in result.stderr
    assert f"{command} --locked" in (root / "launches").read_text()
    assert inputs(workspace) == before
    assert prefix_digest(workspace) == prefix
    assert not any((workspace / ".julia").rglob("*"))
    assert not any((root / "cache").rglob("*"))


if __name__ == "__main__":
    with TemporaryDirectory() as tmp:
        root = Path(tmp).resolve()
        control(root / "control")
        stale_pixi(root / "pixi")
        for command in COMMANDS:
            stale_manifest(root / command, command)
