"""Refresh local and workspace graphs and update Git trees without moving unrelated pins."""

import argparse
from pathlib import Path
import shutil
from tempfile import TemporaryDirectory
import tomllib

from git_sources import LOAD, SUBDIR, commit, git, project
from local_sources import APP, PACKAGE, SMOKE, checkout
from locked import COMMANDS, inputs, mirror_server, restore, restore_env
from manifest import julia_run
from manifest_refresh import deps, fixtures
from plain_restore import run
from workspace_sources import workspace


def entries(lock):
    return {name: entry for name, (entry,) in tomllib.loads(lock.read_text())["deps"].items()}


def local_changes(root, julia, registry, url, requests):
    checkout(root)
    app, package = root / "App", root / "OceanTools"
    env = restore_env(root, url, julia)
    depot, lock = root / "depot", app / "Manifest.toml"
    options = ["--registry", registry]
    run("sync", app, depot, env, *options)
    original = inputs(app)
    verified = inputs(root / "cache/trees")
    assert entries(lock)["CoreLib"]["version"] == "1.0.0"

    metadata = package / "Project.toml"
    metadata.write_text(PACKAGE.replace('CoreLib = "1"', 'CoreLib = "2"'))
    requests.clear()
    for command in COMMANDS:
        restore(command, app, root / "rejected", env, succeeds=False)
    run("instantiate", app, depot, env, *options, "--offline", error="offline")
    assert not requests and inputs(app) == original and not (root / "rejected").exists()
    assert verified.items() <= inputs(root / "cache/trees").items()
    run("instantiate", app, depot, env, *options)
    assert entries(lock)["CoreLib"]["version"] == "2.0.0"
    julia_run(julia, app, depot, SMOKE.replace("1.0.0", "2.0.0"))

    metadata.write_text(metadata.read_text().replace("[compat]", deps(["Writer"]) + "[compat]"))
    restore("sync", app, depot, env, succeeds=False)
    run("sync", app, depot, env, *options)
    graph = entries(lock)
    assert "Writer" in graph["OceanTools"]["deps"] and "Shared" in graph
    alternate = shutil.copytree(package, root / "Alternate")
    (app / "Project.toml").write_text(APP.replace("../OceanTools", "../Alternate"))
    restore("instantiate", app, depot, env, succeeds=False)
    run("lock", app, depot, env, *options, "--offline")
    assert entries(lock)["OceanTools"]["path"] == "../Alternate"
    stamp = lock.stat().st_ctime_ns
    for command in COMMANDS:
        restore(command, app, depot, env, "--offline", locked=False)
    assert lock.stat().st_ctime_ns == stamp
    julia_run(julia, app, depot, f"""
        using OceanTools
        @assert realpath(pathof(OceanTools)) == realpath(raw"{alternate}/src/OceanTools.jl")
    """)

    core = shutil.copytree(root.parent / "sources/CoreLib/2.0.0", root / "Core")
    metadata = alternate / "Project.toml"
    metadata.write_text(metadata.read_text() + '[sources]\nCoreLib = {path = "../Core"}\n')
    run("sync", app, depot, env, *options)
    core.rename(root / "Moved")
    metadata.write_text(metadata.read_text().replace("../Core", "../Moved"))
    restore("sync", app, depot, env, succeeds=False)
    run("instantiate", app, depot, env, *options, "--offline")
    assert entries(lock)["CoreLib"]["path"] == "../Moved"

    (alternate / "src/OceanTools.jl").rename(alternate / "src/Ocean.jl")
    metadata.write_text('entryfile = "src/Ocean.jl"\n' + metadata.read_text())
    restore("instantiate", app, depot, env, succeeds=False)
    run("sync", app, depot, env, *options, "--offline")
    assert entries(lock)["OceanTools"]["entryfile"] == "src/Ocean.jl"
    julia_run(julia, app, depot, SMOKE.replace("1.0.0", "2.0.0"))

    (app / "Project.toml").write_text(APP.replace("../OceanTools", str(package)))
    run("lock", app, depot, env, *options, error="relative")
    (app / "Project.toml").write_text(APP.replace("[deps]", "[extras]"))
    alternate.rename(root / "Removed")
    run("lock", app, depot, env, *options)
    assert not entries(lock)
    (app / "Project.toml").write_text(APP.replace("[deps]", "[weakdeps]"))
    run("lock", app, depot, env, *options, error="[sources]")


def member_changes(root, julia, registry, url):
    workspace(root)
    app = root / "Models/App"
    env = restore_env(root, url, julia)
    depot, lock = root / "depot", root / "Manifest.toml"
    run("sync", app, depot, env, "--registry", registry)
    config = root / "Atmosphere/Project.toml"
    config.write_text(config.read_text().replace("[compat]", deps(["Writer"]) + "[compat]"))
    prior = lock.read_bytes()
    restore("instantiate", app, depot, env, succeeds=False)
    assert lock.read_bytes() == prior
    run("instantiate", app, depot, env, "--registry", registry)
    assert "Writer" in entries(lock) and not (app / "Manifest.toml").exists()
    restore("sync", root, root.parent / "fresh", env, "--offline")


def git_changes(root, julia, registry, url):
    env = restore_env(root, url, julia)
    app, repo, depot = root / "App", root / "repo", root / "depot"
    app.mkdir()
    (repo / SUBDIR / "src").mkdir(parents=True)
    (repo / SUBDIR / "Project.toml").write_text(PACKAGE)
    git(repo, "init", "-q", "-b", "my-fix", "--object-format=sha1")
    first = commit(repo, 42)
    config, lock = app / "Project.toml", app / "Manifest.toml"
    options = ["--registry", registry]
    source = project("../repo", first).replace("[sources]", deps(["Other", "Pinned"]) + "[sources]")
    config.write_text(source + '[compat]\nOther = "1"\nPinned = "1"\n')
    run("sync", app, depot, env, *options)
    lock.write_text(lock.read_text().replace("[[deps.Pinned]]", "[[deps.Pinned]]\npinned = true"))
    pin = entries(lock)["Pinned"]
    assert pin["pinned"] and pin["version"] == "1.0.0+1"
    config.write_text(source)
    run("lock", app, depot, env, *options)
    commit(repo, 43)
    config.write_text(source.replace(first, "my-fix"))
    restore("sync", app, depot, env, succeeds=False)
    run("sync", app, depot, env, *options)
    assert entries(lock)["OceanTools"]["repo-rev"] == "my-fix"
    julia_run(julia, app, depot, LOAD.replace("42", "43"))

    for value, target, other in [(44, ["OceanTools"], "1.0.0"), (45, [], "2.0.0")]:
        commit(repo, value)
        tree = git(repo, "rev-parse", f"HEAD:{SUBDIR}")
        restore("instantiate", app, depot, env, locked=False)
        assert entries(lock)["OceanTools"]["git-tree-sha1"] != tree
        run("update", app, root / "review", env, *target, *options)
        graph = entries(lock)
        assert graph["OceanTools"]["git-tree-sha1"] == tree
        assert graph["OceanTools"]["version"] == "0.2.0"
        assert graph["Other"]["version"] == other and graph["Pinned"] == pin
        assert not inputs(root / "review")
        restore("sync", app, depot, env, "--offline")
        julia_run(julia, app, depot, LOAD.replace("42", str(value)))

    original = lock.read_text()
    for broken in (original.replace(tree, "0" * 40),
                   original.replace('deps = ["CoreLib", "Libdl"]', 'deps = ["Libdl"]')):
        assert broken != original
        lock.write_text(broken)
        restore("sync", app, depot, env, succeeds=False)
        run("update", app, depot, env, "OceanTools", *options, error="OceanTools")
        run("lock", app, depot, env, *options, error="OceanTools")
        assert lock.read_text() == broken
    lock.write_text(original)
    (repo / SUBDIR / "Project.toml").write_text(PACKAGE.replace("Libdl", "WrongLib"))
    commit(repo, 46)
    prior = lock.read_bytes()
    run("update", app, depot, env, "OceanTools", *options, error="WrongLib")
    assert lock.read_bytes() == prior
    lock.unlink()
    config.write_text(project("../repo", "my-fix"))
    (repo / SUBDIR / "Project.toml").write_text(PACKAGE.replace("OceanTools", "WrongName"))
    commit(repo, 47)
    run("resolve", app, depot, env, *options, error="package name")
    repo.rename(root / "hidden")
    run("lock", app, depot, env, *options, "--offline")
    assert entries(lock)["OceanTools"]["git-tree-sha1"] == tree


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("julia", type=Path, nargs="+")
    for path in parser.parse_args().julia:
        julia = path.resolve()
        with TemporaryDirectory() as tmp:
            root = Path(tmp)
            mirror, registry = fixtures(root)
            with mirror_server(mirror) as (url, requests):
                local_changes(root / "local", julia, registry, url, requests)
                member_changes(root / "members", julia, registry, url)
                git_changes(root / "git", julia, registry, url)
