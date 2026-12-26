"""Exercise cold, offline and failed Zstd tasks with read-only Pixi prefixes."""

from contextlib import contextmanager
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
from tempfile import TemporaryDirectory
import tomllib

from codec_zstd import blocked
from locked import inputs, mirror_server
from pixi import inventory, readonly
from pixi_zstd_compat import ARTIFACT, UUID, install, objects, prepare, snapshot


TASKS = ("reuse-sync", "restore", "reuse-instantiate", "instantiate")
SOURCES = sorted(p for p in objects() if p.startswith("/package/"))
UNRELATED = f'{"1" * 40} = "/unused"\n'


class Project:
    def __init__(self, workspace, env, requests):
        self.workspace = workspace
        self.env = env
        self.requests = requests
        self.prefix = workspace / ".pixi/envs/zstd"
        self.private = workspace / ".julia-reuse"
        self.native = workspace / ".julia"
        self.user = Path(env["JULIA_DEPOT_PATH"])
        self.settings = self.user / "artifacts/Overrides.toml"

    @contextmanager
    def frozen(self):
        with readonly(self.prefix):
            self.before = inventory(self.prefix)
            yield

    def run(self, task, cache, *, offline=False, error=None, expected=()):
        self.requests.clear()
        before = snapshot(self.workspace), inputs(self.user)
        if error:
            local = inventory(self.private) if self.private.exists() else None
        env = dict(self.env, RGV_CACHE_DIR=str(cache), JULIA_PKG_OFFLINE=str(offline).lower())
        command = ["pixi", "run", "--as-is", "-e", "zstd", task]
        if offline:
            check = task in ("check", "reuse-check")
            if not check:
                command.append("--offline")
            julia = self.prefix / "bin/julia" if check and not error else None
            result = blocked(command, self.workspace, env, status=1 if error else 0, julia=julia)
            if error:
                calls = (self.workspace / "trace").read_text()
                assert f'execve("{shutil.which("rgv")}",' not in calls, calls
        else:
            result = subprocess.run(command, cwd=self.workspace, env=env, text=True,
                                    capture_output=True, timeout=240)
        print(self.workspace.name, task, self.requests, result.stdout, flush=True)
        assert before == (snapshot(self.workspace), inputs(self.user))
        assert self.before == inventory(self.prefix)
        assert sorted(self.requests) == sorted(expected), self.requests
        if error:
            assert result.returncode and error in result.stderr, result
            assert local == (inventory(self.private) if self.private.exists() else None)
            print("Rejected", error, flush=True)
        else:
            assert result.returncode == 0, result.stderr
        return result.stdout

    def check(self, cache, mapped, offline=False):
        if mapped:
            root = self.prefix
            mapping, = [path for path in self.private.glob("*/artifacts/Overrides.toml")
                        if tomllib.loads(path.read_text()) == {UUID: {"Zstd": str(root)}}]
            assert not (mapping.parent / ARTIFACT).exists()
        else:
            root = self.native / "artifacts" / ARTIFACT
            assert not (root.parent / "Overrides.toml").exists()
        output = self.run("reuse-check" if mapped else "check", cache, offline=offline)
        assert f"Zstd 10507 at {root}/lib/libzstd.so.1.5.7" in output
        for name in ("zstd", "zstdmt"):
            assert f"{root}/bin/{name} 1.5.7" in output
        assert "matched all 256 bytes" in output


def cold(project, root):
    project.settings.write_text(f'[{UUID}]\nZstd = "/other"\n')
    project.run("reuse-sync", root / "empty", error="conflicting Zstd override")
    project.settings.write_text(UNRELATED)
    manifest = project.workspace / "app/Manifest.toml"
    missing = manifest.rename(root / "saved.toml")
    project.run("reuse-sync", root / "empty", error="Manifest.toml")
    missing.rename(manifest)
    assert not project.private.exists()
    for task in TASKS:
        mapped = task.startswith("reuse-")
        depot = project.private if mapped else project.native
        cache = root / task
        assert not depot.exists() and not cache.exists()
        project.run(task, cache, expected=SOURCES if mapped else objects())
        project.check(cache, mapped)
        depot.rename(root / f"{task}-online")


def offline(a, b, root):
    blocked([sys.executable, "-c", "import socket; socket.socket()"],
            root, a.env, status=1, control=True)
    for task in TASKS:
        cache = root / task
        (cache / "downloads").rename(root / f"{task}-downloads")
        mapped = task.startswith("reuse-")
        depot = a.private if mapped else a.native
        assert not depot.exists()
        a.run(task, cache, offline=True)
        a.check(cache, mapped, offline=True)
        depot.rename(root / f"{task}-offline")

    shared = root / "instantiate"
    inputs_before = snapshot(a.workspace), snapshot(b.workspace)
    for project, task in ((a, "reuse-sync"), (b, "instantiate"), (a, "reuse-instantiate")):
        project.run(task, shared, offline=True)
        assert inputs_before == (snapshot(a.workspace), snapshot(b.workspace))
        project.check(shared, project is a, offline=True)
        assert inputs_before == (snapshot(a.workspace), snapshot(b.workspace))
        assert not b.private.exists()
    a.run("restore", shared, offline=True)
    a.check(shared, False, offline=True)
    a.check(shared, True, offline=True)


def failures(project, root):
    cache = root / "reuse-sync"
    prefix = project.prefix
    mapping, = project.private.glob("*/artifacts/Overrides.toml")
    with project.frozen():
        saved = mapping.rename(root / "mapping")
        alias = project.native.rename(root / "ordinary")
        project.native.mkdir()
        link = project.native / "artifacts"
        link.symlink_to(mapping.parent)
        project.run("reuse-sync", cache, offline=True, error="private override also visible")
        link.unlink()
        project.native.rmdir()
        alias.rename(project.native)
        mapping.write_text(UNRELATED)
        project.run("reuse-sync", cache, offline=True, error=f"conflicting {mapping}")
        saved.replace(mapping)
        project.settings.write_text(f'{ARTIFACT} = ""\n')
        project.run("reuse-check", cache, offline=True, error="conflicting Zstd override")
        project.settings.write_text(UNRELATED)
        project.run("reuse-sync", cache, offline=True)

    shutil.copy2(prefix / "bin/zstd", root / "ordinary-command")
    record = prefix / "conda-meta/zstd-1.5.7-hb78ec9c_7.json"
    for path, error in (
        (prefix / "bin/zstd", "bin/zstd"),
        (prefix / "bin/zstdmt", "bin/zstdmt"),
        (prefix / "lib/libzstd.so", "lib/libzstd.so"),
        (prefix / "lib/libzstd.so.1.5.7", "unverified SHA-256"),
        (prefix / "lib/libz.so.1", "lib/libz.so.1"),
        (record, "requires build"),
    ):
        saved = path.rename(root / "saved")
        if path == record:
            path.write_text(json.dumps(dict(json.loads(saved.read_bytes()), build="other")))
        elif path.name == "libzstd.so.1.5.7":
            path.write_bytes((prefix / "lib/libz.so.1").read_bytes())
        elif path.name == "zstdmt":
            path.symlink_to(root / "ordinary-command")
        with project.frozen():
            project.run("reuse-check", cache, offline=True, error=error)
        saved.replace(path)
        with project.frozen():
            project.run("reuse-sync", cache, offline=True)
    with project.frozen():
        project.check(cache, True, offline=True)


def check(root):
    mirror = root / "mirror"
    prepare(mirror)
    user = root / "user"
    (user / "artifacts").mkdir(parents=True)
    env = dict(os.environ, HOME=str(root), JULIA_DEPOT_PATH=str(user))
    with mirror_server(mirror) as (url, requests):
        env["JULIA_PKG_SERVER"] = url
        a = Project(root / "workspace A", env, requests)
        b = Project(root / "workspace B", env, requests)
        for project in (a, b):
            install(project.workspace, env)
        missing = (a.prefix / "bin/zstdmt").rename(root / "missing")
        with a.frozen():
            a.run("reuse-sync", root / "empty", offline=True, error="bin/zstdmt")
            assert not a.private.exists() and not (root / "empty").exists()
        missing.rename(a.prefix / "bin/zstdmt")
        with a.frozen(), b.frozen():
            cold(a, root)
            offline(a, b, root)
        failures(a, root)
        moved = Project(a.workspace.rename(root / "moved"), env, requests)
        cache = root / "reuse-sync"
        with moved.frozen():
            moved.run("reuse-sync", cache, offline=True, error="environment directory has moved")
        old, = moved.private.glob("*/artifacts/Overrides.toml")
        original = old.read_bytes()
        assert str(a.prefix) in original.decode()
        moved.prefix.rename(root / "previous-prefix")
        subprocess.run(["pixi", "install", "--locked", "--no-hard-links", "-e", "zstd"],
                       cwd=moved.workspace, env=env, check=True)
        with moved.frozen():
            moved.run("reuse-sync", cache, offline=True)
            moved.check(cache, True, offline=True)
            assert old.read_bytes() == original
            assert len(list(moved.private.iterdir())) == 2


if __name__ == "__main__":
    with TemporaryDirectory() as tmp:
        check(Path(tmp).resolve())
