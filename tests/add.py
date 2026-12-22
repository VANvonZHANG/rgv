"""Add registered dependencies by name without losing existing project data."""

import argparse
from concurrent.futures import ThreadPoolExecutor
import subprocess
from pathlib import Path
from tempfile import TemporaryDirectory
import tomllib

from locked import RGV, inputs, mirror_server, restore_env
from manifest import julia_run
from manifest_refresh import IDS, deps, fixtures
from manifest_twins import fixtures as twins
from plain_restore import run


def check(root, julia, mirror, registry, url, requests):
    env = restore_env(root, url, julia)
    app, depot = root / "App", root / "depot"
    app.mkdir()
    config, ordinary = app / "Project.toml", app / "Manifest.toml"
    bound = 'Other  =  "=1.0.0"  # keep this bound\n'
    settings = "# user settings\n[tool.example]\nmode = 'custom'\n"
    config.write_text("[deps]\n")
    local = ["--registry", registry]

    def reject(error, *args, options=local, target=depot):
        before = inputs(app)
        run("add", app, target, env, *args, *options, error=error)
        assert inputs(app) == before, args

    _, ambiguous, *_ = twins(root / "twins")
    reject("Twin", "Left", "Twin", options=["--registry", ambiguous])
    reject("Missing", "Reader", "Missing")
    config.write_text(f'[deps]\nReader = "{IDS["Other"]}"\n')
    reject("Reader", "Reader")
    config.write_text("[deps]\n" + deps(["Other"]) + "[compat]\n" + bound + settings)
    reject("offline", "Reader", "--offline")
    assert not requests, requests

    blocked = root / "blocked"
    blocked.mkdir()
    (blocked / "packages").touch()
    reject("install", "Pinned@1", target=blocked)
    assert requests
    requests.clear()
    run("add", app, depot, env, "Pinned@1", *local, "--offline")
    assert not requests
    initial = ordinary.read_bytes()
    version = tomllib.loads(initial.decode())["julia_version"]
    lock = app / f"Manifest-v{version.rsplit('.', 1)[0]}.toml"
    lock.write_text(ordinary.read_text().replace("[[deps.Pinned]]", "[[deps.Pinned]]\npinned = true"))
    assert tomllib.loads(config.read_text())["compat"]["Pinned"] == "1"
    config.write_text("[deps]\n" + deps(["Other", "Pinned"]) + "[compat]\n" +
                      bound + 'Pinned = "1, 2"\n' + settings)
    reject("Pinned", "Writer", "Pinned@2")

    _, _, uuid, tree = (mirror / "registries").read_text().strip().split("/")
    snapshot = ["--registry-uuid", uuid, "--registry-tree", tree]
    run("add", app, depot, env, "Reader@1", "Writer", *snapshot)
    assert any(path.endswith(tree) for path in requests)
    assert bound in config.read_text() and settings in config.read_text()
    project = tomllib.loads(config.read_text())
    direct = {"Reader", "Writer", "Pinned", "Other"}
    assert project["deps"] == {name: str(IDS[name]) for name in direct}
    assert project["compat"]["Reader"] == "1"
    graph = tomllib.loads(lock.read_text())["deps"]
    assert graph["Pinned"][0]["pinned"] and graph["Pinned"][0]["version"] == "1.0.0+1"
    assert graph["Other"][0]["version"] == graph["CoreLib"][0]["version"] == "1.0.0"
    assert ordinary.read_bytes() == initial
    julia_run(julia, app, depot, 'using Reader, Writer, Pinned; @assert pkgversion(Reader) == v"1.0.0"')

    requests.clear()
    before = inputs(app)
    run("add", app, depot, env, "Reader", "Other@1", *snapshot, "--offline")
    assert inputs(app) == before and not requests
    reject("Reader", "Writer", "Reader@2")
    reject("CoreLib", "CoreLib@2")
    run("add", app, depot, env, "Reader@=1.0.0", *local, "--offline")
    assert tomllib.loads(config.read_text())["compat"]["Reader"] == "=1.0.0"
    run("sync", app, depot, env, "--locked", "--offline")
    parallel = root / "parallel"
    parallel.mkdir()
    project = parallel / "Project.toml"
    project.write_bytes(b"# user note\r\n[deps]\r\n")

    def add(name):
        return subprocess.run(
            [RGV, "--project", parallel, "--depot", depot, "add", name, *local, "--offline"],
            env=env, capture_output=True, text=True, timeout=90,
        )

    names = ["Reader@1", "Writer"]
    with ThreadPoolExecutor(2) as workers:
        results = list(workers.map(add, names))
    assert any(result.returncode == 0 for result in results), results
    for name, result in zip(names, results):
        if result.returncode == 0:
            assert name.split("@")[0] in tomllib.loads(project.read_text())["deps"]
        else:
            assert "changed" in result.stderr, result
            assert add(name).returncode == 0
    assert set(tomllib.loads(project.read_text())["deps"]) == {"Reader", "Writer"}
    assert project.read_bytes().startswith(b"# user note\r\n[deps]\r\n")
    run("sync", parallel, depot, env, "--locked", "--offline")
    print(f"{version} add preserved user settings, pins and the unselected lock", flush=True)


def suite(test, description):
    parser = argparse.ArgumentParser(description=description)
    parser.add_argument("julia", type=Path, nargs="+")
    for julia in parser.parse_args().julia:
        with TemporaryDirectory() as tmp:
            root = Path(tmp)
            mirror, registry = fixtures(root)
            with mirror_server(mirror) as (url, requests):
                test(root, julia.resolve(), mirror, registry, url, requests)


if __name__ == "__main__":
    suite(check, __doc__)
