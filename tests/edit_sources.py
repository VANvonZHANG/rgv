"""Edit local, Git and workspace dependencies with the selected Julia release."""

from pathlib import Path
import shutil
import subprocess
import tomllib

from add import suite
from git_sources import LOAD, SUBDIR, commit, git
from local_sources import SMOKE, checkout
from locked import RGV, inputs, restore_env
from locked_paths import UUID
from manifest import julia_run
from manifest_refresh import IDS
from plain_restore import run
from workspace_sources import workspace


def read(directory, file="Project.toml"):
    return tomllib.loads((directory / file).read_text())


def check(root, julia, _mirror, registry, url, requests):
    env = restore_env(root, url, julia)
    depot = root / "depot"

    def edit(active, *args, cwd=root, fail=False):
        before = inputs(active) if fail else None
        result = subprocess.run(
            [RGV.resolve(), "--project", active, "--depot", depot, *args, "--registry", registry],
            cwd=cwd, env=env, text=True, capture_output=True, timeout=90,
        )
        assert not Path(env["JULIA_LOG"]).exists(), result
        assert result.returncode == (1 if fail else 0), result
        if fail:
            assert inputs(active) == before, args
        return result.stderr

    original = root / "original"
    checkout(original)
    app, package = original / "App", original / "OceanTools"
    (app / "Project.toml").write_text("[deps]\n")
    sources = inputs(package)
    bad = root / "bad"
    bad.mkdir()
    (bad / "Project.toml").write_text('name = "Bad"\n')
    edit(app, "add", "--path", bad, fail=True)
    (bad / "Project.toml").write_bytes((package / "Project.toml").read_bytes())
    assert "entry file" in edit(app, "add", "--path", bad, fail=True)
    (bad / "src").mkdir()
    for name in ("julia", "Bad Name"):
        (bad / "Project.toml").write_text(f'name = "{name}"\nuuid = "{UUID}"\n')
        (bad / f"src/{name}.jl").write_text("")
        edit(app, "add", "--path", bad, fail=True)
    edit(app, "add", "--path", "../OceanTools", cwd=app)
    project = read(app)
    assert project["deps"] == {"OceanTools": UUID}
    assert project["sources"]["OceanTools"] == {"path": "../OceanTools"}
    assert read(app, "Manifest.toml")["deps"]["OceanTools"][0]["path"] == "../OceanTools"
    assert not (depot / "packages/OceanTools").exists()
    moved = original.rename(root / "moved")
    app, package = moved / "App", moved / "OceanTools"
    before = inputs(moved)
    edit(app, "add", "--path", "moved/OceanTools", "--offline")
    assert inputs(moved) == before
    julia_run(julia, app, depot, SMOKE + f"""
        @assert realpath(pathof(OceanTools)) == realpath(raw"{package}/src/OceanTools.jl")
    """)
    config = app / "Project.toml"
    with config.open("a") as stream:
        stream.write('[compat]\n# Runtime requirements\nOceanTools = "0.2"\njulia = "1"\n')
    hidden_path = package.rename(moved / "hidden-path")
    edit(app, "remove", "OceanTools", "--offline")
    assert '# Runtime requirements\njulia = "1"' in config.read_text()
    hidden_path.rename(package)
    assert inputs(package) == sources and not read(app).get("sources")

    shared = root / "shared"
    child = shared / "child"
    child.mkdir(parents=True)
    (shared / "Project.toml").write_text('[workspace]\nprojects = ["child"]\n')
    (child / "Project.toml").write_text("[deps]\n")
    for active in (shared, child):
        edit(active, "add", "--path", package, "--offline")
    before = inputs(shared)
    hidden_path = package.rename(moved / "out-of-reach")
    edit(child, "remove", "OceanTools", "--offline", fail=True)
    assert inputs(shared) == before
    hidden_path.rename(package)
    edit(child, "remove", "OceanTools", "--offline")
    assert "OceanTools" in read(shared, "Manifest.toml")["deps"]

    repo = moved / "models"
    shutil.copytree(package, repo / SUBDIR)
    git(repo, "init", "-q", "-b", "main", "--object-format=sha1")
    commit(repo, 42)
    tree = git(repo, "rev-parse", f"HEAD:{SUBDIR}")
    trap = root / "runtime/bin/git"
    trap.write_text('#!/bin/sh\necho git >> "$0.log"\nexit 1\n')
    trap.chmod(0o755)
    stderr = edit(app, "add", "--git", "https://user:fake-token@127.0.0.1/repo", "--rev", "main", fail=True)
    assert "fake-token" not in stderr
    edit(app, "add", "--git", repo, "--rev", "main", "--subdir", "../bad", fail=True)
    assert not trap.with_suffix(".log").exists()
    trap.unlink()
    add = ["add", "--git", "../models", "--rev", "main", "--subdir", SUBDIR]
    edit(app, *add, cwd=app)
    source = read(app)["sources"]["OceanTools"]
    assert source == {"url": "../models", "rev": "main", "subdir": SUBDIR}
    entry, = read(app, "Manifest.toml")["deps"]["OceanTools"]
    assert entry["git-tree-sha1"] == tree and entry["repo-subdir"] == SUBDIR
    commit(repo, 99)
    assert git(repo, "rev-parse", f"HEAD:{SUBDIR}") != tree
    before = inputs(app)
    edit(app, *add, cwd=app)
    assert inputs(app) == before
    hidden = repo.rename(moved / "hidden")
    requests.clear()
    edit(app, *add, "--offline", cwd=app)
    assert inputs(app) == before
    fresh = root / "fresh"
    run("sync", app, fresh, env, "--locked", "--offline")
    julia_run(julia, app, fresh, LOAD)
    edit(app, "remove", "OceanTools", "--offline")
    assert git(hidden, "rev-parse", "HEAD") and not requests

    git(package, "init", "-q", "-b", "main", "--object-format=sha1")
    git(package, "add", ".")
    git(package, "commit", "-qm", "package root")
    edit(app, "add", "--git", package, "--rev", "main")
    entry, = read(app, "Manifest.toml")["deps"]["OceanTools"]
    assert entry["git-tree-sha1"] == git(package, "rev-parse", "HEAD^{tree}")
    assert "repo-subdir" not in entry
    edit(app, "remove", "OceanTools", "--offline")

    work = root / "workspace"
    workspace(work)
    app = work / "Models/App"
    member = work / "Models/OceanTools"
    (app / "Project.toml").write_text("[deps]\n")
    before = inputs(work)
    edit(app, "add", "OceanTools")
    assert read(app)["deps"] == {"OceanTools": UUID}
    assert inputs(work) == {**before, Path("Models/App/Project.toml"): (app / "Project.toml").read_bytes(),
                            Path("Manifest.toml"): (work / "Manifest.toml").read_bytes()}
    julia_run(julia, app, depot, SMOKE)
    before = inputs(work)
    edit(app, "add", "CoreLib@2", fail=True)
    assert inputs(work) == before
    edit(member, "add", "Other")
    assert read(member)["deps"]["Other"] == str(IDS["Other"])
    graph = read(work, "Manifest.toml")["deps"]
    assert "Other" in graph["OceanTools"][0]["deps"]
    edit(member, "remove", "Other", "--offline")
    graph = read(work, "Manifest.toml")["deps"]
    assert "Other" not in graph["OceanTools"][0]["deps"] and "Other" in graph
    assert (work / "Project.toml").read_bytes() == before[Path("Project.toml")]
    run("sync", member, depot, env, "--locked", "--offline")
    print(f"{julia} edited local, Git and workspace dependencies", flush=True)


if __name__ == "__main__":
    suite(check, __doc__)
