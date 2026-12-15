"""Build registered and Git packages without changing shared sources."""

import os
from pathlib import Path
import shutil
import subprocess
from tempfile import TemporaryDirectory

from locked import COMMANDS, RGV, inputs, julia_binary, mirror_server
from locked_paths import MANIFEST, UUID, relocate

BUILD = 'open(io -> println(io, " "), "../src/LocalPkg.jl", "a")\n'
BUILD += 'write("deps.jl", "value() = " * ENV["RGV_BUILD_VALUE"])\n'


def prepare(root, git=False, script=BUILD):
    app, repo = relocate(root)
    (repo / "deps").mkdir()
    (repo / "deps/build.jl").write_text(script)
    (repo / "src/LocalPkg.jl").write_text(
        'module LocalPkg\ninclude("../deps/deps.jl")\nend\n')
    (app / "main.jl").write_text(
        'using LocalPkg\nprintln(LocalPkg.value())\nprintln(realpath(pathof(LocalPkg)))\n')
    env = {k: v for k, v in os.environ.items() if not k.startswith("GIT_")}
    env.update(GIT_CONFIG_GLOBAL=os.devnull, GIT_CONFIG_NOSYSTEM="1")

    def command(*args):
        return subprocess.check_output(["git", *args], cwd=repo, env=env, text=True,
                                       timeout=30).strip()

    command("init", "-q", "-b", "main", "--object-format=sha1")
    command("add", ".")
    command("-c", "user.name=Test", "-c", "user.email=test@example.org", "commit", "-qm", "build")
    tree = command("rev-parse", "HEAD^{tree}")
    source = f'git-tree-sha1 = "{tree}"'
    if git:
        source += f'\nrepo-url = "{repo}"\nrepo-rev = "main"'
    else:
        archive = root / "mirror/package" / UUID / tree
        archive.parent.mkdir(parents=True)
        command("archive", "--format=tar.gz", "-o", archive, "HEAD")
    (app / "Manifest.toml").write_text(MANIFEST.replace('path = "../LocalPkg"', source))
    return app, tree


def check(root, julia, git):
    app, tree = prepare(root, git)
    cache, shared = root / "cache", root / "shared"
    before = inputs(app)
    with mirror_server(root / "mirror") as (url, requests):
        env = dict(os.environ, RGV_CACHE_DIR=str(cache), JULIA_PKG_SERVER=url,
                   JULIA_PKG_OFFLINE="false")
        cli = [RGV, "--julia", julia]
        flags = ["--locked", "--allow-build-scripts"]
        subprocess.run([*cli, "--project", app, "--depot", shared, "sync", *flags],
                       env=dict(env, RGV_BUILD_VALUE="0"), check=True, timeout=90)
        assert requests == ([] if git else [f"/package/{UUID}/{tree}"]), requests
        requests.clear()
        source, = shared.glob("packages/LocalPkg/*/src/LocalPkg.jl")
        pristine = inputs(cache / "trees" / tree)
        assert pristine == inputs(source.parents[1]) and Path("deps/deps.jl") not in pristine
        shared_files = inputs(shared)
        subprocess.run(["chmod", "-R", "a-w", shared], check=True)
        try:
            projects = []
            for i, command in enumerate(COMMANDS, 1):
                project = shutil.copytree(app, root / command)
                depot = root / f"depot-{command}"
                args = [*cli, "--project", project, "--depot", depot, "--reuse-depot", shared]
                restore = [*args, command, *flags, "--offline"]
                for _ in range(2):
                    subprocess.run(restore, env=dict(env, RGV_BUILD_VALUE=str(i)),
                                   check=True, timeout=90)
                projects.append((args, project, depot, str(i)))
            for args, project, depot, expected in projects:
                output = subprocess.check_output([*args, "run", project / "main.jl"],
                                                 env=env, text=True, timeout=120)
                value, loaded = output.splitlines()
                assert value == expected and depot in Path(loaded).parents, output
                assert inputs(project) == before
            assert inputs(shared) == shared_files and inputs(cache / "trees" / tree) == pristine
        finally:
            subprocess.run(["chmod", "-R", "u+w", shared], check=True)
        source.write_text("corrupt")
        error = subprocess.run(restore, env=env, text=True, capture_output=True, timeout=90)
        assert error.returncode and "tree mismatch" in error.stderr and tree in error.stderr, error
        assert not requests, requests


if __name__ == "__main__":
    julia = julia_binary()
    with TemporaryDirectory() as tmp:
        check(Path(tmp) / "registered", julia, False)
        check(Path(tmp) / "git", julia, True)
