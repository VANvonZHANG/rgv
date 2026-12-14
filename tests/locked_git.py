"""Restore a Git package at the tree Julia locked before the branch moved."""

import argparse
import os
from pathlib import Path
import subprocess
from tempfile import TemporaryDirectory
import tomllib

from locked import COMMANDS, RGV, julia_binary, mirror_server, restore, restore_env


def lock_package(root, julia):
    repo, project, depot = root / "git source", root / "app", root / "pkg-depot"
    project.mkdir(parents=True)
    (repo / "src").mkdir(parents=True)
    (repo / "Project.toml").write_text(
        'name = "GitPkg"\nuuid = "95dabf7f-107e-4122-a3c0-105f21820199"\nversion = "0.1.0"\n'
    )
    registry = depot / "registries/Empty"
    registry.mkdir(parents=True)
    (registry / "Registry.toml").write_text(
        'name = "Empty"\nuuid = "8acbc44c-5c6a-48a0-875d-150584aa806e"\n[packages]\n'
    )
    env = {k: v for k, v in os.environ.items() if not k.startswith("GIT_")}
    env.update(JULIA_DEPOT_PATH=str(depot), JULIA_PKG_SERVER="", JULIA_PKG_OFFLINE="true",
               JULIA_PKG_PRECOMPILE_AUTO="0", GIT_CONFIG_GLOBAL=os.devnull, GIT_CONFIG_NOSYSTEM="1")

    def git(*args):
        subprocess.run(["git", "-c", "user.name=Test", "-c", "user.email=test@example.org",
                        *args], cwd=repo, env=env, check=True, timeout=30)

    def commit(value):
        (repo / "src/GitPkg.jl").write_text(f"module GitPkg\nvalue() = {value}\nend\n")
        git("add", ".")
        git("commit", "-qm", str(value))

    git("init", "-q", "-b", "main", "--object-format=sha1")
    commit(42)
    subprocess.run([
        julia, "--startup-file=no", "--compiled-modules=existing", "--compile=min", "-O0",
        f"--project={project}", "-e", 'using Pkg; Pkg.add(url=ARGS[1], rev="main")', repo,
    ], env=env, check=True, timeout=120)
    entry, = tomllib.loads((project / "Manifest.toml").read_text())["deps"]["GitPkg"]
    assert entry["repo-rev"] == "main", entry
    commit(99)
    (project / "main.jl").write_text("using GitPkg\nprintln(GitPkg.value())\n")
    return project, repo, entry["git-tree-sha1"]


def check_value(project, depot, env, julia, *extra):
    value = subprocess.check_output([
        RGV, "--project", project, "--depot", depot, "--julia", julia, *extra,
        "run", project / "main.jl",
    ], env=env, text=True, timeout=120)
    assert value.strip() == "42", value


def check_cold(root, project, env, julia):
    for command in COMMANDS:
        depot = root / command
        restore(command, project, depot, env, "--cache-dir", root / f"{command}-cache")
        check_value(project, depot, env, julia)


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
        assert not requests, requests
