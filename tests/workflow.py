"""Run the public Julia 1.13.5 workflow against a local package server."""

import os
from pathlib import Path
import shutil
import subprocess
from tempfile import TemporaryDirectory
import tomllib

from locked import RGV, inputs, mirror_server, restore, restore_env
from manifest import julia_run
from manifest_refresh import IDS, fixtures, project


GENERAL = "23338594-aafe-5451-b93e-139f81909106"


def versions(directory):
    entries = tomllib.loads((directory / "Manifest.toml").read_text())["deps"]
    return {name: rows[0]["version"] for name, rows in entries.items()}


def check(root, julia, mirror, url, requests):
    registry_path = (mirror / "registries").read_text().strip()
    _, _, uuid, tree = registry_path.split("/")
    snapshot = ["--registry-uuid", uuid, "--registry-tree", tree]
    cache, depot = root / "cache", root / "shared"
    env = restore_env(root, url, julia)
    env["JULIA_DEPOT_PATH"] = str(depot)
    active = root / "active"
    active.mkdir()
    config, lock = active / "Project.toml", active / "Manifest.toml"
    config.write_bytes(project(other="1", pinned="1"))

    def run(*args, options=snapshot, error=None):
        requests.clear()
        before = inputs(active)
        installed = inputs(depot)
        result = subprocess.run(
            [RGV, "--project", active, "--julia", env["JULIA"], "--depot", depot,
             *args, *options], env=env, text=True, capture_output=True, timeout=90,
        )
        output = result.stdout + result.stderr
        assert (result.returncode == 0) == (error is None), (args, output)
        if error:
            assert error in output, output
        if error or args[0] == "resolve":
            assert inputs(active) == before, args
        else:
            assert inputs(active) == {**before, Path("Manifest.toml"): lock.read_bytes()}
        assert not Path(env["JULIA_LOG"]).exists()
        assert inputs(depot) == installed, args
        if "--offline" in args:
            assert not requests, requests

    run("resolve", "--offline", options=[], error="--registry-tree")
    run("resolve", "--offline", error=tree)
    wrong_uuid = str(IDS["Reader"])
    other = mirror / "registry" / wrong_uuid / tree
    other.parent.mkdir()
    shutil.copyfile(mirror / registry_path.lstrip("/"), other)
    run("resolve", options=["--registry-uuid", wrong_uuid, "--registry-tree", tree],
        error="registry UUID mismatch")
    assert not (cache / "registries-v1" / wrong_uuid / tree).exists()
    run("resolve", options=[])
    assert requests == ["/registries", registry_path], requests
    cached = cache / "registries-v1" / uuid / tree
    index = cached / "Registry.toml"
    assert tomllib.loads(index.read_text())["uuid"] == uuid
    run("resolve")
    assert not requests
    index.write_text("corrupt")
    run("resolve", "--offline", error=tree)
    run("resolve")
    assert requests == [registry_path] and tomllib.loads(index.read_text())["uuid"] == uuid
    run("resolve", "--offline")

    run("lock")
    assert requests and all(path.startswith("/package/") for path in requests)
    initial = versions(active)
    assert initial == dict(Reader="1.0.0", CoreLib="1.0.0", Other="1.0.0",
                           Shared="1.0.0", Pinned="1.0.0+1")
    config.write_bytes(project(reader="1,2", pinned="1"))
    run("lock", "--offline")
    assert versions(active) == initial
    for flags, tip in (
        (["--update", "Reader"], "rgv update NAME"),
        (["--update=Reader"], "write the Manifest"),
        (["--fetch"], "sync --locked"),
        (["--add", "Writer"], "Project.toml"),
        (["--github-general", "1" * 40], "--registry-tree"),
        (["--no-registry-cache"], "--registry DIR"),
        (["--profile"], "benchmark.py"),
        (["--registry", mirror / registry_path.lstrip("/")], "unpacked registry"),
    ):
        run("resolve", *flags, options=[], error=tip)
        assert not requests, flags

    original = shutil.copytree(active, root / "original")
    old_files = inputs(original)
    assert not depot.exists()
    reader = mirror / "package" / str(IDS["Reader"])
    expected = tomllib.loads((cached / "Reader/Versions.toml").read_text())["2.0.0"]
    archive = reader / expected["git-tree-sha1"]
    run("update", "Reader", "--offline", error=archive.name)
    archive.rename(root / "missing")
    run("update", "Reader", error=archive.name)
    assert f"/package/{IDS['Reader']}/{archive.name}" in requests
    requests.clear()
    restore("sync", original, depot, env, "--offline")
    assert not requests
    (root / "missing").rename(archive)
    run("update", "Reader")
    assert versions(active) == {**initial, "Reader": "2.0.0", "CoreLib": "2.0.0"}
    stamp = lock.stat()
    run("update", "Reader", "--offline")
    assert (lock.stat().st_ino, lock.stat().st_mtime_ns) == (stamp.st_ino, stamp.st_mtime_ns)
    restore("instantiate", active, depot, env, "--offline")
    for directory, major in [(original, 1), (active, 2)]:
        julia_run(julia, directory, depot, f"""
            using Reader, Other
            @assert pkgversion(Reader) == pkgversion(Reader.CoreLib) == v"{major}.0.0"
            @assert pkgversion(Reader.Shared) == pkgversion(Other) == v"1.0.0"
        """)
    assert inputs(original) == old_files and not requests
    run("update")
    assert versions(active) == {**initial, "Reader": "2.0.0", "CoreLib": "2.0.0", "Other": "2.0.0"}
    run("update", "--offline")
    assert {entry.name for entry in cache.iterdir()} == {"registries-v1", "trees", "downloads"}

    config.write_bytes(project(reader="3"))
    cold = [*snapshot, "--cache-dir", root / "conflict-cache"]
    run("lock", options=cold, error="Reader")
    assert requests == [registry_path], requests
    run("resolve", "--offline", options=cold, error="Reader")
    for error, edit in (
        ("sources", b'\n[sources]\nReader = {path = "../dev"}\n'),
        ("workspace", b'\n[workspace]\nprojects = ["sub"]\n'),
    ):
        config.write_bytes(project(reader="1,2", pinned="1") + edit)
        for action in ("lock", "update"):
            run(action, "--offline", error=error)
    print("Public resolve, lock, update, offline recovery and shared depot passed")


def main():
    julia = Path(subprocess.check_output([
        os.environ.get("JULIA", "julia"), "--startup-file=no", "-e",
        '@assert VERSION == v"1.13.5"; print(joinpath(Sys.BINDIR, Base.julia_exename()))',
    ], text=True))
    with TemporaryDirectory() as tmp:
        root = Path(tmp).resolve()
        mirror, _ = fixtures(root, rid=GENERAL)
        with mirror_server(mirror) as (url, requests):
            check(root, julia, mirror, url, requests)


if __name__ == "__main__":
    main()
