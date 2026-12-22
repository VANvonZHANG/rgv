"""Solve a local Julia package on its own and as a relative path dependency."""

import argparse
from pathlib import Path
import shutil
from tempfile import TemporaryDirectory
import tomllib

from locked import COMMANDS, inputs, mirror_server, restore, restore_env
from locked_paths import UUID
from manifest import INSTANTIATE, julia_run
from manifest_refresh import IDS, fixtures
from plain_restore import run


APP = f"""[deps]
OceanTools = "{UUID}"
[sources]
OceanTools = {{path = "../OceanTools"}}
"""
PACKAGE = f"""name = "OceanTools"
uuid = "{UUID}"
version = "0.2.0"
[deps]
CoreLib = "{IDS['CoreLib']}"
Libdl = "8f399da3-3557-5675-b5ff-fb832c97cbdb"
[compat]
CoreLib = "1"
"""
SOURCE = """module OceanTools
using CoreLib, Libdl
value() = 42
end
"""
SMOKE = """
using OceanTools
@assert pkgversion(OceanTools.CoreLib) == v"1.0.0"
@assert OceanTools.value() == 42
"""


def checkout(root):
    app, package = root / "App", root / "OceanTools"
    app.mkdir(parents=True)
    (package / "src").mkdir(parents=True)
    (app / "Project.toml").write_text(APP)
    (package / "Project.toml").write_text(PACKAGE)
    (package / "src/OceanTools.jl").write_text(SOURCE)


def check(julia, root, registry, url, requests):
    reference = root / "reference"
    checkout(reference)
    for name in ("App", "OceanTools"):
        julia_run(julia, reference / name, root / "pkg-depot", INSTANTIATE + SMOKE, url, registry)
        expected = tomllib.loads((reference / name / "Manifest.toml").read_text())
        for command in COMMANDS:
            work = root / name / command
            env = restore_env(work, url, julia)
            depot = work / "depot"
            checkout(work)
            project = work / name
            restore(command, reference / name, work / "from-pkg", env)
            before = inputs(project)
            run(command, project, depot, env, "--locked", error="missing Manifest")
            assert inputs(project) == before and not depot.exists()
            run(command, project, depot, env, "--registry", registry)
            lock = project / "Manifest.toml"
            actual = tomllib.loads(lock.read_text())
            assert actual == expected, (actual, expected)
            assert inputs(project) == {**before, Path("Manifest.toml"): lock.read_bytes()}
            assert not (depot / "packages/OceanTools").exists()
            julia_run(julia, project, depot, SMOKE)
            requests.clear()
            restore(command, project, work / "fresh", env, "--offline")
            assert not requests


def check_custom(julia, work, registry, url, requests):
    env = restore_env(work, url, julia)
    depot = work / "depot"
    original = work / "original"
    checkout(original)
    app = original / "App"
    selected = Path("locks/nested/selected.toml")
    (original / selected).parent.mkdir(parents=True)
    (app / "Project.toml").write_text(f'manifest = "../{selected}"\n' + APP)
    before = inputs(original)
    run("resolve", app, depot, env, "--registry", registry)
    assert inputs(original) == before and not depot.exists()
    run("lock", app, depot, env, "--registry", registry)
    lock = original / selected
    assert inputs(original) == {**before, selected: lock.read_bytes()} and not depot.exists()
    assert tomllib.loads(lock.read_text())["deps"]["OceanTools"][0]["path"] == "../../OceanTools"

    moved = original.rename(work / "moved")
    app = moved / "App"
    requests.clear()
    for command in COMMANDS:
        restore(command, app, depot, env, "--offline")
    source = moved / "OceanTools/src/OceanTools.jl"
    source.write_text(SOURCE.replace("42", "123"))
    before = inputs(moved)
    for command in COMMANDS:
        restore(command, app, depot, env, "--offline", locked=False)
    assert inputs(moved) == before and not requests
    julia_run(julia, app, depot, SMOKE.replace("42", "123") + f"""
        using Pkg
        @assert Pkg.Operations.is_manifest_current(Pkg.Types.EnvCache())
        @assert realpath(pathof(OceanTools)) == realpath(raw"{source}")
    """)

    shutil.copytree(moved / "OceanTools", moved / "Other")
    lock = moved / selected
    lock.write_text(lock.read_text().replace("../../OceanTools", "../../Other"))
    mismatched = lock.read_bytes()
    for command in COMMANDS:
        restore(command, app, work / "rejected", env, "--offline", succeeds=False)
        assert lock.read_bytes() == mismatched
    assert not (work / "rejected").exists()
    lock.write_bytes(before[selected])
    hidden = (moved / "OceanTools").rename(moved / "hidden")
    for command in COMMANDS:
        restore(command, app, work / "rejected", env, "--offline", succeeds=False)
    hidden.rename(moved / "OceanTools")
    assert lock.read_bytes() == before[selected] and not (work / "rejected").exists()
    lock.unlink()
    metadata = moved / "OceanTools/Project.toml"
    for bad in (PACKAGE.replace("OceanTools", "Other"), PACKAGE.replace(UUID, str(IDS["Other"]))):
        metadata.write_text(bad)
        for command in COMMANDS:
            run(command, app, depot, env, "--registry", registry, error="OceanTools")
            assert not lock.exists()


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("julia", type=Path, nargs="+")
    for path in parser.parse_args().julia:
        with TemporaryDirectory() as tmp:
            root = Path(tmp)
            mirror, registry = fixtures(root)
            with mirror_server(mirror) as (url, requests):
                check(path.resolve(), root, registry, url, requests)
                check_custom(path.resolve(), root / "custom", registry, url, requests)
