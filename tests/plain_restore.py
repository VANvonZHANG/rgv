"""Restore registered Julia packages from a project and a fixed registry."""

from pathlib import Path
import subprocess
import sys
from tempfile import TemporaryDirectory
import tomllib

from locked import COMMANDS, RGV, inputs, mirror_server, restore_env
from manifest import julia_run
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


def missing(root, julia, url, requests, snapshot):
    for command in COMMANDS:
        work = root / command
        env = restore_env(work, url, julia)
        app = work / "app"
        app.mkdir()
        config = app / "Project.toml"
        config.write_bytes(project())
        depot = work / "depot"
        requests.clear()
        run(command, app, depot, env, "--locked", *snapshot, error="missing Manifest")
        run(command, app, depot, env, "--offline", *snapshot, error=snapshot[-1])
        assert not requests and inputs(app) == {Path("Project.toml"): project()}
        run(command, app, depot, env, *snapshot)
        assert requests[0].endswith(snapshot[-1])
        assert len(requests) == 6 and len(set(requests)) == 6, requests
        lock = app / "Manifest.toml"
        manifest = tomllib.loads(lock.read_text())
        assert manifest["manifest_format"] == "2.1"
        assert manifest["deps"]["Reader"][0]["version"] == "1.0.0"
        julia_run(julia, app, depot, "using Reader; @assert pkgversion(Reader.CoreLib) == v\"1.0.0\"")
        requests.clear()
        original = inputs(app)
        stamp = lock.stat()
        run(command, app, work / "fresh", env, "--offline", "--registry", work / "absent")
        assert inputs(app) == original and not requests
        assert (lock.stat().st_ino, lock.stat().st_mtime_ns) == (stamp.st_ino, stamp.st_mtime_ns)

        other = lock.rename(app / "Manifest-v1.12.toml")
        config.write_bytes(b'manifest = "Manifest-v1.13.toml"\n' + project() + b'[rgv]\njulia = "1.13.2"\n')
        run(command, app, depot, env, "--offline", *snapshot)
        selected = app / "Manifest-v1.13.toml"
        assert selected.read_bytes() == other.read_bytes() == original[Path("Manifest.toml")]
        assert not lock.exists() and not requests


if __name__ == "__main__":
    julia = Path(sys.argv[1]).resolve()
    with TemporaryDirectory() as tmp:
        root = Path(tmp)
        mirror, registry = fixtures(root)
        _, _, uuid, tree = (mirror / "registries").read_text().strip().split("/")
        with mirror_server(mirror) as (url, requests):
            missing(root, julia, url, requests, ["--registry-uuid", uuid, "--registry-tree", tree])
