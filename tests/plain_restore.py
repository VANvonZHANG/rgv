"""Restore registered Julia packages from a project and a fixed registry."""

import argparse
from pathlib import Path
import shutil
import subprocess
from tempfile import TemporaryDirectory
import tomllib

from locked import COMMANDS, RGV, inputs, mirror_server, restore_env
from manifest import INSTANTIATE, julia_run
from manifest_refresh import fixtures, project


def run(command, app, depot, env, *args, error=None):
    result = subprocess.run(
        [RGV, "--project", app, "--depot", depot, command, *args],
        env=env, text=True, capture_output=True, timeout=90,
    )
    assert not Path(env["JULIA_LOG"]).exists(), result
    if error:
        assert result.returncode == 1 and error in result.stderr, result
    else:
        assert result.returncode == 0, result


def check_pkg(julia, app, work, registry, url, major):
    copy = shutil.copytree(app, work / "pkg")
    before = inputs(copy)
    julia_run(julia, copy, work / "pkg-depot", INSTANTIATE + f"""
        @assert Pkg.Operations.is_manifest_current(Pkg.Types.EnvCache())
        using Reader
        @assert pkgversion(Reader.CoreLib) == v"{major}.0.0"
        @assert startswith(pathof(Reader), joinpath(first(DEPOT_PATH), "packages", "Reader"))
    """, url, registry)
    assert inputs(copy) == before


def missing(root, julia, version, url, requests, snapshot, registry):
    for command in COMMANDS:
        work = root / command
        env = restore_env(work, url, julia)
        app = work / "app"
        app.mkdir()
        config = app / "Project.toml"
        config.write_bytes(project())
        depot = work / "depot"
        requests.clear()
        run(command, app, depot, dict(env, JULIA_PKG_SERVER="invalid"),
            "--locked", *snapshot, error="missing Manifest")
        assert not depot.exists() and not (work / "cache").exists()
        run(command, app, depot, env, "--offline", *snapshot, error=snapshot[-1])
        assert not requests and inputs(app) == {Path("Project.toml"): project()}
        run(command, app, depot, env, *snapshot)
        assert requests[0].endswith(snapshot[-1])
        assert len(requests) == 6 and len(set(requests)) == 6, requests
        lock = app / "Manifest.toml"
        manifest = tomllib.loads(lock.read_text())
        assert manifest["julia_version"] == version
        assert manifest["manifest_format"] == ("2.0" if version.startswith("1.12.") else "2.1")
        assert ("registries" in manifest) == version.startswith("1.13.")
        assert manifest["deps"]["Reader"][0]["version"] == "1.0.0"
        julia_run(julia, app, depot, "using Reader; @assert pkgversion(Reader.CoreLib) == v\"1.0.0\"")
        check_pkg(julia, app, work, registry, url, 1)
        requests.clear()
        original = inputs(app)
        stamp = lock.stat()
        run(command, app, work / "fresh", env, "--offline", "--registry", work / "absent")
        assert inputs(app) == original and not requests
        assert (lock.stat().st_ino, lock.stat().st_mtime_ns) == (stamp.st_ino, stamp.st_mtime_ns)

        other = lock.rename(app / "Manifest-v1.11.toml")
        selected = app / "custom.toml"
        config.write_bytes(b'manifest = "custom.toml"\n' + project() + f'[rgv]\njulia = "{version}"\n'.encode())
        run(command, app, depot, env, "--offline", *snapshot)
        assert selected.read_bytes() == other.read_bytes() == original[Path("Manifest.toml")]
        assert not lock.exists() and not requests
        selected.unlink()
        run("lock", app, depot, env, "--offline", *snapshot)
        assert selected.read_bytes() == other.read_bytes() and not requests


def refresh(root, julia, version, url, requests, registry):
    for command in COMMANDS:
        work = root / f"refresh-{command}"
        env = restore_env(work, url, julia)
        app = work / "app"
        app.mkdir()
        config = app / "Project.toml"
        config.write_bytes(project(other="1", pinned="1"))
        depot = work / "depot"
        options = ["--registry", registry]
        run(command, app, depot, env, *options)
        ordinary = app / "Manifest.toml"
        lock = app / f"Manifest-v{version.rsplit('.', 1)[0]}.toml"
        lock.write_text(ordinary.read_text().replace("[[deps.Pinned]]", "[[deps.Pinned]]\npinned = true"))
        old = lock.read_text()
        trees = work / "cache/trees"
        verified = inputs(trees)

        def reject(error, *args):
            requests.clear()
            before = inputs(app)
            stamp = lock.stat().st_ctime_ns
            run(command, app, depot, env, *args, *options, error=error)
            assert inputs(app) == before and lock.stat().st_ctime_ns == stamp
            assert verified.items() <= inputs(trees).items()
            assert not requests, requests

        config.write_bytes(project(pinned="2"))
        reject("Pinned")
        config.write_bytes(project(reader="2", writer=True))
        reject("stale", "--locked")
        for broken, error in [
            ("[", "Manifest"),
            (old.replace('project_hash = "', 'project_hash = "0'), "project_hash"),
            (old.replace(f'julia_version = "{version}"', 'julia_version = "1.11.0"'), "julia_version"),
            (old.replace('deps = ["CoreLib",', 'deps = ["Absent",'), "Absent"),
            (old.replace('git-tree-sha1 = "', 'git-tree-sha1 = "0'), "tree"),
        ]:
            assert broken != old
            lock.write_text(broken)
            reject(error)
        lock.write_text(old)
        config.write_bytes(config.read_bytes() + b'\n[sources]\nReader = {path = "../dev"}\n')
        reject("sources")
        config.write_bytes(project(reader="2", writer=True))
        reject("offline", "--offline")
        blocked = work / "broken"
        blocked.mkdir()
        (blocked / "packages").touch()
        before = inputs(app)
        run(command, app, blocked, env, *options, error="install ")
        assert inputs(app) == before
        requests.clear()
        run(command, app, depot, env, *options, "--offline")
        assert not requests and verified.items() <= inputs(trees).items()
        result = tomllib.loads(lock.read_text())
        assert result["project_hash"] != tomllib.loads(old)["project_hash"]
        deps = result["deps"]
        assert deps["Pinned"][0]["pinned"]
        assert deps["Pinned"][0]["version"] == "1.0.0+1"
        assert deps["Other"][0]["version"] == "1.0.0"
        assert deps["Reader"][0]["version"] == deps["CoreLib"][0]["version"] == "2.0.0"
        assert "Writer" in deps
        assert ordinary.read_text() == old.replace("pinned = true\n", "")
        run(command, app, depot, env, "--locked", "--offline")
        julia_run(julia, app, depot, "using Reader, Writer; @assert pkgversion(Reader.CoreLib) == v\"2.0.0\"")
        check_pkg(julia, app, work, registry, url, 2)


def check(julia):
    version = subprocess.check_output([julia, "--startup-file=no", "-e", "print(VERSION)"], text=True)
    with TemporaryDirectory() as tmp:
        root = Path(tmp)
        mirror, registry = fixtures(root)
        _, _, uuid, tree = (mirror / "registries").read_text().strip().split("/")
        with mirror_server(mirror) as (url, requests):
            snapshot = ["--registry-uuid", uuid, "--registry-tree", tree]
            missing(root, julia, version, url, requests, snapshot, registry)
            refresh(root, julia, version, url, requests, registry)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("julia", type=Path, nargs="+")
    for path in parser.parse_args().julia:
        check(path.resolve())
