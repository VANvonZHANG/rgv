"""Remove a direct dependency without deleting packages still in use."""

import shutil
import tomllib

from add import suite
from locked import inputs, restore_env
from manifest import julia_run
from manifest_refresh import deps
from plain_restore import run


def check(root, julia, _mirror, registry, url, requests):
    env = restore_env(root, url, julia)
    app, depot = root / "App", root / "depot"
    app.mkdir()
    config, lock = app / "Project.toml", app / "Manifest.toml"
    config.write_text("[deps]\n")
    options = ["--registry", registry, "--offline"]
    run("add", app, depot, env, "Reader@1", "CoreLib@1", "--registry", registry)
    sibling = shutil.copytree(app, root / "Sibling")
    original = inputs(sibling)
    installed, cached = inputs(depot / "packages"), inputs(root / "cache/trees")
    assert installed and cached
    requests.clear()

    def reject(name):
        before = inputs(app)
        run("remove", app, depot, env, name, *options, error=name)
        assert inputs(app) == before

    reject("Unknown")
    reject("Shared")
    run("remove", app, depot, env, "CoreLib", *options)
    project = tomllib.loads(config.read_text())
    assert set(project["deps"]) == {"Reader"} and project["compat"] == {"Reader": "1"}
    graph = tomllib.loads(lock.read_text())["deps"]
    assert set(graph) == {"Reader", "CoreLib", "Shared"}
    reject("CoreLib")
    julia_run(julia, app, depot, """
        @assert Base.find_package("CoreLib") === nothing
        using Reader
        @assert pkgversion(Reader.CoreLib) == v"1.0.0"
    """)
    run("remove", app, depot, env, "Reader", *options)
    assert not tomllib.loads(config.read_text()).get("deps")
    assert not tomllib.loads(lock.read_text())["deps"]
    run("sync", app, depot, env, "--locked", "--offline")
    assert inputs(sibling) == original
    assert installed.items() <= inputs(depot / "packages").items()
    assert cached.items() <= inputs(root / "cache/trees").items()
    julia_run(julia, sibling, depot, "using Reader, CoreLib; @assert Reader.CoreLib === CoreLib")

    config.write_text("[deps]\n" + deps(["Reader", "CoreLib", "Shared"]) +
                      "[weakdeps]\n" + deps(["Other"]) + "[extras]\n" + deps(["Shared"]) +
                      '[compat]\nReader = "1"\nOther = "1"\nShared = "1"\n'
                      '[targets]\ntest = ["Reader", "Shared"]\n'
                      '[extensions]\nExampleExt = ["CoreLib", "Other"]\n')
    original = tomllib.loads(config.read_text())
    reject("Reader")
    reject("CoreLib")
    reject("Other")
    run("remove", app, depot, env, "Shared", *options)
    del original["deps"]["Shared"]
    assert tomllib.loads(config.read_text()) == original
    run("sync", app, depot, env, "--locked", "--offline")
    assert not requests, requests
    print(f"{julia} remove preserved indirect packages and project metadata", flush=True)


if __name__ == "__main__":
    suite(check, __doc__)
