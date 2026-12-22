"""Solve a Git subdirectory and restore its verified tree after the branch moves."""

import argparse
import os
from pathlib import Path
import subprocess
from tempfile import TemporaryDirectory
import tomllib

from local_sources import PACKAGE, SMOKE, SOURCE
from locked import COMMANDS, inputs, mirror_server, restore, restore_env
from locked_paths import UUID
from manifest import INSTANTIATE, julia_run
from manifest_refresh import fixtures
from plain_restore import run


SUBDIR = "packages/OceanTools"
LOAD = SMOKE + """
@assert startswith(pathof(OceanTools), joinpath(first(DEPOT_PATH), "packages", "OceanTools"))
"""


def git(repo, *args):
    env = {k: v for k, v in os.environ.items() if not k.startswith("GIT_")}
    env.update(GIT_CONFIG_GLOBAL=os.devnull, GIT_CONFIG_NOSYSTEM="1")
    return subprocess.check_output(
        ["git", "-c", "user.name=Test", "-c", "user.email=test@example.org", *args],
        cwd=repo, env=env, text=True, timeout=30,
    ).strip()


def commit(repo, value):
    source = repo / SUBDIR / "src/OceanTools.jl"
    source.write_text(SOURCE.replace("42", str(value)))
    git(repo, "add", ".")
    git(repo, "commit", "-qm", str(value))
    return git(repo, "rev-parse", "HEAD")


def project(url, rev):
    return f"""[deps]
OceanTools = "{UUID}"
[sources]
OceanTools = {{url = "{url}", rev = "{rev}", subdir = "{SUBDIR}"}}
"""


def check(julia, root, registry, url, requests):
    env = restore_env(root, url, julia)
    repo = root / "source"
    package = repo / SUBDIR
    (package / "src").mkdir(parents=True)
    (repo / "README").write_text("outside the selected package")
    (package / "Project.toml").write_text(PACKAGE)
    git(repo, "init", "-q", "-b", "my-fix", "--object-format=sha1")
    first = commit(repo, 42)
    tree = git(repo, "rev-parse", f"HEAD:{SUBDIR}")
    for command, remote, rev in (
        ("sync", "../source", "my-fix"),
        ("instantiate", repo.as_uri(), first),
    ):
        app, reference = root / command, root / f"pkg-{command}"
        config = project(remote, rev)
        for directory in (app, reference):
            directory.mkdir()
            (directory / "Project.toml").write_text(config)
        julia_run(julia, reference, root / "pkg-depot", INSTANTIATE + LOAD, url, registry)
        expected = tomllib.loads((reference / "Manifest.toml").read_text())
        assert expected["deps"]["OceanTools"][0]["git-tree-sha1"] == tree

        depot = root / f"depot-{command}"
        before = inputs(app)
        run("resolve", app, depot, env, "--registry", registry)
        assert before == inputs(app) and not depot.exists()
        run(command, app, depot, env, "--registry", registry)
        lock = app / "Manifest.toml"
        actual = tomllib.loads(lock.read_text())
        assert actual == expected, (actual, expected)
        assert (app / "Project.toml").read_text() == config
        julia_run(julia, app, depot, LOAD)
        if rev == "my-fix":
            commit(repo, 99)
            assert git(repo, "rev-parse", f"HEAD:{SUBDIR}") != tree
        restore(command, app, depot, env, locked=False)
        (app / "Project.toml").write_text(project(remote, "other"))
        restore(command, app, root / "rejected", env, succeeds=False)
        (app / "Project.toml").write_text(config)

    assert not (root / "rejected").exists()
    invalid = root / "invalid"
    invalid.mkdir()
    for rev in ("--help", "HEAD~1", "missing-branch"):
        (invalid / "Project.toml").write_text(project("../source", rev))
        error = restore("sync", invalid, root / "rejected", env, "--registry", registry,
                        locked=False, succeeds=False)
        assert "OceanTools" in error and rev in error, error
    assert not inputs(root / "rejected")
    repo.rename(root / "hidden")
    requests.clear()
    trap = root / "runtime/bin/git"
    trap.write_text('#!/bin/sh\necho git >> "$0.log"\nexit 1\n')
    trap.chmod(0o755)
    for command in COMMANDS:
        app = root / command
        depot = root / f"offline-{command}"
        restore(command, app, depot, env, "--offline")
        julia_run(julia, app, depot, LOAD)
        lock = app / "Manifest.toml"
        old = lock.read_bytes()
        lock.unlink()
        run(command, app, depot, env, "--offline", "--registry", registry)
        assert lock.read_bytes() == old
    assert not requests and not trap.with_suffix(".log").exists()


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("julia", type=Path, nargs="+")
    for path in parser.parse_args().julia:
        with TemporaryDirectory() as tmp:
            root = Path(tmp)
            mirror, registry = fixtures(root)
            with mirror_server(mirror) as (url, requests):
                check(path.resolve(), root, registry, url, requests)
