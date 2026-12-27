"""Verify installed products offline, without running Julia or the selected binaries."""

from contextlib import contextmanager
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
from tempfile import TemporaryDirectory

from pixi import inventory, pixi, readonly
from pixi_zstd_compat import install, snapshot


WRITES = re.compile(
    r"O_(WRONLY|RDWR|CREAT|TRUNC|TMPFILE)|"
    r"\b(?:creat|mkdir|rmdir|unlink|link|rename|symlink|truncate|chmod|chown|utime)\w*\("
)


def traced(command, cwd, env, *, control=False):
    trace = cwd / "trace"
    result = subprocess.run([
        "strace", "-f", "-qq", "-e", "trace=%file,%network", "-e",
        "inject=socket:error=ENETUNREACH", "-o", trace, *command,
    ], cwd=cwd, env=env, text=True, capture_output=True, timeout=60)
    calls = trace.read_text().splitlines()
    sockets = [line for line in calls if "socket(" in line]
    writes = [line for line in calls if WRITES.search(line)]
    launches = [line for line in calls if "execve(" in line or "execveat(" in line]
    assert len(launches) == 1 and f'execve("{command[0]}",' in launches[0], launches
    if control:
        assert result.returncode and any("INJECTED" in line for line in sockets), result
        assert any('"probe"' in line for line in writes), writes
    else:
        assert not sockets, sockets
        assert not writes, writes
    return result


def activation(workspace, name, env):
    output = subprocess.check_output(
        ["pixi", "run", "--as-is", "-e", name, "env", "-0"], cwd=workspace, env=env, text=True
    )
    active = dict(item.split("=", 1) for item in output.split("\0") if item)
    assert active["PIXI_ENVIRONMENT_NAME"] == name
    assert active["CONDA_PREFIX"] == str(workspace / ".pixi/envs" / name)
    return active


def verify(workspace, env, error=None):
    before = snapshot(workspace)
    command = [shutil.which("rgv"), "reuse", "verify", "Zstd"]
    result = traced(command, workspace, env)
    assert snapshot(workspace) == before
    if error:
        assert result.returncode == 1 and error.lower() in result.stderr.lower(), (error, result)
        print(result.stderr.strip(), flush=True)
    else:
        assert result.returncode == 0, result
        assert "Verified Zstd" in result.stdout and env["CONDA_PREFIX"] in result.stdout, result
        print(result.stdout.strip(), flush=True)


@contextmanager
def removed(path, root):
    saved = path.rename(root / "saved")
    try:
        yield saved
    finally:
        saved.replace(path)


def files(workspace, env, other):
    root = workspace.parent
    prefix = Path(env["CONDA_PREFIX"])
    meta = prefix / "conda-meta"
    with removed(prefix / "bin/zstd", root):
        verify(workspace, env, "bin/zstd")
        verify(workspace, other)
    with removed(prefix / "bin/zstdmt", root):
        (prefix / "bin/zstdmt").symlink_to(Path(other["CONDA_PREFIX"]) / "bin/zstd")
        verify(workspace, env, "bin/zstdmt")
    with removed(prefix / "lib/libzstd.so.1.5.7", root):
        shutil.copy2(prefix / "lib/libz.so.1", prefix / "lib/libzstd.so.1.5.7")
        verify(workspace, env, "libzstd.so.1.5.7")
    with removed(prefix / "bin/julia", root):
        shutil.copy2(prefix / "bin/zstd", prefix / "bin/julia")
        verify(workspace, env, "julia")
    with removed(prefix / "bin/zstd", root) as saved:
        shutil.copy2(saved, prefix / "bin/zstd")
        (prefix / "bin/zstd").chmod(0o444)
        verify(workspace, env, "bin/zstd")

    zstd = meta / "zstd-1.5.7-hb78ec9c_7.json"
    zlib = meta / "libzlib-1.3.2-hc0fcb76_4.json"
    data = json.loads(zstd.read_bytes())
    entry, = [p for p in data["paths_data"]["paths"] if p["_path"] == "bin/zstd"]
    with removed(zlib, root) as saved:
        owner = json.loads(saved.read_bytes())
        owner["files"].append("bin/zstd")
        owner["paths_data"]["paths"].append(entry)
        zlib.write_text(json.dumps(owner))
        verify(workspace, env, "bin/zstd")
    with removed(zlib, root) as saved:
        zlib.write_text(json.dumps(dict(json.loads(saved.read_bytes()), build="other")))
        verify(workspace, env, "libzlib")
    with removed(zstd, root):
        entry.update(prefix_placeholder="/original", file_mode="binary")
        zstd.write_text(json.dumps(data))
        verify(workspace, env, "bin/zstd")
    verify(workspace, env)


def locks(workspace, env, other):
    lock = workspace / "pixi.lock"
    before, active = lock.read_text().split("  zstd:\n")
    package, = [line for line in active.splitlines(keepends=True)
                if line.startswith("      - conda:") and "/zstd-1.5.7-" in line]
    with removed(lock, workspace.parent):
        lock.write_text(before + "  zstd:\n" + active.replace(package, ""))
        verify(workspace, env, "lock")
        verify(workspace, other)
    with removed(lock, workspace.parent):
        platforms = before.replace("platforms:\n", "platforms:\n- name: linux-aarch64\n")
        lock.write_text(platforms + "  zstd:\n" + active.replace("      linux-64:", "      linux-aarch64:"))
        verify(workspace, env, "linux-64")
    digest = "47d682b9f6d6ec9eb1a6e6c3e75ea6273e899e78fb7fc59f81d39745009fbc60"
    assert digest in active
    for field in ("build_number: 9", "noarch: python"):
        with removed(lock, workspace.parent):
            old = f"  sha256: {digest}"
            lock.write_text(before + "  zstd:\n" + active.replace(old, f"  {field}\n{old}"))
            verify(workspace, env, "unverified zstd")
    with removed(lock, workspace.parent):
        lock.write_text(before + "  zstd:\n" + active.replace(digest, "0" * 64))
        verify(workspace, env, "SHA-256")
    with removed(lock, workspace.parent):
        conflict = package.strip() + "\n  sha256: " + "0" * 64 + "\n"
        lock.write_text(before + "  zstd:\n" + active.replace("\npackages:\n", "\npackages:\n" + conflict))
        verify(workspace, env, "ambiguous")
    with removed(lock, workspace.parent):
        unrelated, = [line for line in active.splitlines(keepends=True)
                      if line.startswith("      - conda:") and "/ca-certificates-" in line]
        lock.write_text(before + "  zstd:\n" + active.replace(unrelated, ""))
        verify(workspace, env, "stale")
    verify(workspace, env)


def check(root):
    env = dict(os.environ, HOME=str(root), JULIA_DEPOT_PATH=str(root / "empty"),
               RGV_CACHE_DIR=str(root / "cache"), JULIA_PKG_OFFLINE="true")
    traced([sys.executable, "-B", "-c", "import socket; open('probe', 'w').close(); socket.socket()"],
           root, env, control=True)
    workspace = root / "workspace A"
    prefix = install(workspace, env)
    pixi(workspace, "install", "--locked", "--no-hard-links", "-e", "shared", env=env)
    active = activation(workspace, "zstd", env)
    other = activation(workspace, "shared", env)
    shared = Path(other["CONDA_PREFIX"])
    initial = snapshot(workspace)
    with readonly(prefix), readonly(shared):
        before = inventory(prefix), inventory(shared)
        verify(workspace, active)
        verify(workspace, other)
        verify(workspace, dict(active, CONDA_PREFIX=str(shared)), "attached Pixi")
        locks(workspace, active, other)
        assert before == (inventory(prefix), inventory(shared))
    before = inventory(prefix), inventory(shared)
    files(workspace, active, other)
    moved = workspace.rename(root / "moved")
    relocated = dict(active, PIXI_PROJECT_ROOT=str(moved), PIXI_PROJECT_MANIFEST=str(moved / "pixi.toml"),
                     PIXI_WORKSPACE_ROOT=str(moved), PIXI_WORKSPACE_MANIFEST=str(moved / "pixi.toml"),
                     CONDA_PREFIX=str(moved / ".pixi/envs/zstd"))
    verify(moved, relocated, "moved")
    moved.rename(workspace)
    verify(workspace, active)
    assert before == (inventory(prefix), inventory(shared))
    assert snapshot(workspace) == initial
    assert not (root / "empty").exists() and not (root / "cache").exists()


if __name__ == "__main__":
    with TemporaryDirectory() as tmp:
        check(Path(tmp).resolve())
