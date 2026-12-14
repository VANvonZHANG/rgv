"""Restore a Git package at the tree Julia locked before the branch moved."""

import argparse
import os
from pathlib import Path
import shutil
import subprocess
from tempfile import TemporaryDirectory
import tomllib

from locked import COMMANDS, RGV, julia_binary, mirror_server, restore, restore_env


def lock_package(root, julia, subdir=""):
    repo, project, depot = root / "git source", root / "app", root / "pkg-depot"
    project.mkdir(parents=True)
    package = repo / subdir
    (package / "src").mkdir(parents=True)
    if subdir:
        (repo / "README").write_text("outside the package")
        sibling = package.with_name("Sibling")
        sibling.mkdir()
        (sibling / "Project.toml").write_text('name = "Sibling"\n')
    (package / "Project.toml").write_text(
        'name = "GitPkg"\nuuid = "95dabf7f-107e-4122-a3c0-105f21820199"\nversion = "0.1.0"\n'
    )
    registry = depot / "registries/Empty"
    registry.mkdir(parents=True)
    (registry / "Registry.toml").write_text(
        'name = "Empty"\nuuid = "8acbc44c-5c6a-48a0-875d-150584aa806e"\n[packages]\n'
    )
    env = {k: v for k, v in os.environ.items() if not k.startswith("GIT_")}
    env.update(JULIA_DEPOT_PATH=str(depot) + os.pathsep, JULIA_PKG_SERVER="", JULIA_PKG_OFFLINE="true",
               JULIA_PKG_PRECOMPILE_AUTO="0", GIT_CONFIG_GLOBAL=os.devnull, GIT_CONFIG_NOSYSTEM="1")

    def git(*args):
        subprocess.run(["git", "-c", "user.name=Test", "-c", "user.email=test@example.org",
                        *args], cwd=repo, env=env, check=True, timeout=30)

    def commit(value):
        (package / "src/GitPkg.jl").write_text(f"module GitPkg\nvalue() = {value}\nend\n")
        git("add", ".")
        git("commit", "-qm", str(value))

    git("init", "-q", "-b", "main", "--object-format=sha1")
    commit(42)
    subprocess.run([
        julia, "--startup-file=no", "--compiled-modules=existing", "--compile=min", "-O0",
        f"--project={project}", "-e",
        'using Pkg; Pkg.add(url=ARGS[1], rev="main", subdir=isempty(ARGS[2]) ? nothing : ARGS[2])',
        repo, subdir,
    ], env=env, check=True, timeout=120)
    entry, = tomllib.loads((project / "Manifest.toml").read_text())["deps"]["GitPkg"]
    assert entry["repo-rev"] == "main" and entry.get("repo-subdir", "") == subdir, entry
    commit(99)
    (project / "main.jl").write_text("using GitPkg\nprintln(GitPkg.value())\n")
    return project, repo, entry["git-tree-sha1"]


def check_value(project, depot, env, julia, *extra):
    value = subprocess.check_output([
        RGV, "--project", project, "--depot", depot, "--julia", julia, *extra,
        "run", project / "main.jl",
    ], env=env, text=True, timeout=120)
    assert value.strip() == "42", value


def check_recovery(root, project, env, julia, tree):
    manifest = project / "Manifest.toml"
    original = manifest.read_text()
    missing = "a" * 40
    manifest.write_text(original.replace(tree, missing))
    depot = root / "retry"
    trees = root / "cache/trees"
    error = restore("sync", project, depot, env, succeeds=False)
    assert "GitPkg" in error and missing in error, error
    assert not (trees / missing).exists()
    manifest.write_text(original)

    restore("sync", project, root / "online", env)
    cached = trees / tree
    (cached / "src/GitPkg.jl").write_text("corrupt")
    error = restore("instantiate", project, depot, env, "--offline", succeeds=False)
    assert "tree mismatch" in error and tree in error, error
    assert not list(depot.glob("packages/GitPkg/*/Project.toml"))
    shutil.rmtree(cached)
    restore("sync", project, depot, env)
    check_value(project, depot, env, julia)
    installed, = depot.glob("packages/GitPkg/*/src/GitPkg.jl")
    installed.write_text("corrupt")
    error = restore("sync", project, depot, env, "--offline", succeeds=False)
    assert "GitPkg" in error and "tree mismatch" in error and tree in error, error


def check_reuse(root, project, repo, env, julia, tree):
    empty = root / "empty-cache"
    trap = root / "runtime/bin/git"
    trap.write_text('#!/bin/sh\necho git >> "$0.log"\nexit 1\n')
    trap.chmod(0o755)
    error = restore("sync", project, root / "miss", env, "--offline", "--cache-dir", empty,
                    succeeds=False)
    assert "GitPkg" in error and "offline" in error and tree in error, error
    repo.rename(root / "hidden")
    for command in COMMANDS:
        rebuilt = root / f"rebuilt-{command}"
        restore(command, project, rebuilt, env, "--offline")
        check_value(project, rebuilt, env, julia)

    shared = root / "rebuilt-sync"
    fresh = root / "fresh"
    subprocess.run(["chmod", "-R", "a-w", shared], check=True)
    try:
        restore("sync", project, fresh, env, "--offline", "--cache-dir", empty,
                "--reuse-depot", shared)
        assert not (fresh / "packages").exists()
        check_value(project, fresh, env, julia, "--reuse-depot", shared)
    finally:
        subprocess.run(["chmod", "-R", "u+w", shared], check=True)
    assert not trap.with_suffix(".log").exists(), "offline restore invoked Git"


def check_cold(root, project, env, julia):
    for command in COMMANDS:
        depot = root / command
        restore(command, project, depot, env, "--cache-dir", root / f"{command}-cache")
        check_value(project, depot, env, julia)


def check_subdir(root, url, julia):
    env = restore_env(root, url, julia)
    subdir = "packages/GitPkg"
    project, repo, tree = lock_package(root, julia, subdir)
    manifest = project / "Manifest.toml"
    original = manifest.read_text()
    depot = root / "invalid"
    for path in ("../GitPkg", "/GitPkg", "packages/../GitPkg", "packages/Sibling", "packages/Missing"):
        manifest.write_text(original.replace(subdir, path))
        error = restore("sync", project, depot, env, succeeds=False)
        assert "GitPkg" in error and ("subdir" in error or path in error), error
        assert not list(depot.glob("packages/GitPkg/*/Project.toml"))
        assert not (root / "cache/trees" / tree).exists()
    manifest.write_text(original)
    check_cold(root, project, env, julia)
    local = repo.rename(root / "team:repo")
    for label, url in [("relative", os.path.relpath(local, project)), ("file", local.as_uri())]:
        manifest.write_text(original.replace(str(repo), url))
        work = root / label
        restore("sync", project, work / "depot", env, "--cache-dir", work / "cache")
        check_value(project, work / "depot", env, julia)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("mirror", type=Path)
    args = parser.parse_args()
    julia = julia_binary()
    with mirror_server(args.mirror) as (url, requests), TemporaryDirectory() as tmp:
        root = Path(tmp)
        project, repo, tree = lock_package(root, julia)
        env = restore_env(root, url, julia)
        check_cold(root, project, env, julia)
        check_recovery(root, project, env, julia, tree)
        check_reuse(root, project, repo, env, julia, tree)
        check_subdir(root / "nested", url, julia)
        assert not requests, requests
