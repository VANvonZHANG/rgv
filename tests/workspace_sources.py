"""Solve a nested Julia workspace from the root or a member and check its shared lock."""

import argparse
from pathlib import Path
from tempfile import TemporaryDirectory
import tomllib

from local_sources import PACKAGE, SMOKE, SOURCE
from locked import COMMANDS, inputs, mirror_server, restore, restore_env
from locked_paths import UUID
from manifest import julia_run
from manifest_refresh import IDS, fixtures
from plain_restore import run


def workspace(root):
    models = root / "Models"
    package = models / "OceanTools"
    (package / "src").mkdir(parents=True)
    (models / "App").mkdir()
    (root / "Atmosphere").mkdir()
    (root / "Project.toml").write_text(
        f'[deps]\nOther = "{IDS["Other"]}"\n[workspace]\nprojects = ["Models", "Atmosphere"]\n'
    )
    (root / "Atmosphere/Project.toml").write_text(
        f'[deps]\nCoreLib = "{IDS["CoreLib"]}"\n[compat]\nCoreLib = "1"\n'
    )
    (models / "Project.toml").write_text('[workspace]\nprojects = ["OceanTools", "App"]\n')
    (models / "App/Project.toml").write_text(f'[deps]\nOceanTools = "{UUID}"\n')
    (package / "Project.toml").write_text(PACKAGE.replace('CoreLib = "1"', 'CoreLib = "1,2"'))
    (package / "src/OceanTools.jl").write_text(SOURCE)


def check(julia, root, registry, url, requests):
    reference = root / "reference"
    workspace(reference)
    julia_run(julia, reference, root / "pkg-depot", """
        using Pkg
        Pkg.instantiate(; workspace=true, update_registry=false, allow_autoprecomp=false)
        @assert Pkg.Operations.is_manifest_current(Pkg.Types.EnvCache())
    """, url, registry)
    expected = tomllib.loads((reference / "Manifest.toml").read_text())
    assert expected["deps"]["CoreLib"][0]["version"] == "1.0.0"
    assert expected["deps"]["OceanTools"][0]["path"] == "Models/OceanTools"

    for command in COMMANDS:
        for start in ("root", "member"):
            work = root / command / start
            env = restore_env(work, url, julia)
            depot, project = work / "depot", work / "workspace"
            workspace(project)
            app = project / "Models/App"
            active, other = (project, app) if start == "root" else (app, project)
            before = inputs(project)
            run("resolve", active, depot, env, "--registry", registry)
            assert inputs(project) == before and not depot.exists()
            run(command, active, depot, env, "--registry", registry)
            lock = project / "Manifest.toml"
            actual = tomllib.loads(lock.read_text())
            assert actual == expected, (actual, expected)
            after = {**before, Path("Manifest.toml"): lock.read_bytes()}
            assert inputs(project) == after
            requests.clear()
            fresh = work / "fresh"
            restore(command, other, fresh, env, "--offline")
            assert inputs(project) == after and not requests
            assert (fresh / "packages/Other").is_dir()
            julia_run(julia, app, fresh, SMOKE + f"""
                @assert realpath(pathof(OceanTools)) == realpath(raw"{project}/Models/OceanTools/src/OceanTools.jl")
            """)

            (project / "Models/OceanTools/Project.toml").write_text(
                PACKAGE.replace('CoreLib = "1"', 'CoreLib = "2"')
            )
            changed = inputs(project)
            error = restore(command, active, depot, env, "--registry", registry,
                            locked=False, succeeds=False)
            assert all(name in error for name in ("Atmosphere", "OceanTools", "CoreLib")), error
            assert inputs(project) == changed and not requests


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("julia", type=Path, nargs="+")
    for path in parser.parse_args().julia:
        with TemporaryDirectory() as tmp:
            root = Path(tmp)
            mirror, registry = fixtures(root)
            with mirror_server(mirror) as (url, requests):
                check(path.resolve(), root, registry, url, requests)
