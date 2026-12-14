"""Prepare selected lazy Artifacts and use them from a fresh offline depot."""

import argparse
from hashlib import sha256
from pathlib import Path
import shutil
import subprocess
from tempfile import TemporaryDirectory

from locked import COMMANDS, OBJECTS, RGV, inputs, julia_binary, mirror_server, restore, restore_env
from locked_paths import MANIFEST, PACKAGE, relocate


EAGER = next(path for path in OBJECTS if path.startswith("/artifact/"))
WEIGHTS = next(path for path in OBJECTS if "21216c6a-2e73-6563-6e65-726566657250" in path)
OTHER = next(path for path in OBJECTS if "692b3bcd-3c85-4b1f-b108-f13ce0eb3210" in path)
PREFETCH = ("--prefetch-artifact", "LocalPkg:Weights")


def setup(root, mirror, url):
    app, package = relocate(root)
    artifacts = "56f22d72-fd6d-98f1-02f0-08ddc0907c33"
    (package / "Project.toml").write_text(PACKAGE + f'[deps]\nArtifacts = "{artifacts}"\n')
    (app / "Manifest.toml").write_text(MANIFEST + f"""deps = ["Artifacts"]

[[deps.Artifacts]]
uuid = "{artifacts}"
version = "1.11.0"
""")
    (package / "src/LocalPkg.jl").write_text('''module LocalPkg
using Artifacts
value() = readline(artifact"Weights/Project.toml")
end
''')
    declarations = []
    for name, path in [("Eager", EAGER), ("Weights", WEIGHTS), ("Other", OTHER)]:
        archive = root / "server/artifact" / Path(path).name
        shutil.copyfile(mirror / path[1:], archive)
        declarations.append(f"""[{name}]
lazy = {str(name != "Eager").lower()}
git-tree-sha1 = "{archive.name}"
[[{name}.download]]
url = "{url}/{name}.tar.gz"
sha256 = "{sha256(archive.read_bytes()).hexdigest()}"
""")
    declarations.append(f"""[[Foreign]]
arch = "s390x"
os = "linux"
lazy = true
git-tree-sha1 = "{Path(OTHER).name}"
""")
    (package / "Artifacts.toml").write_text("".join(declarations))
    return app, package


def check(root, mirror, julia, url, requests):
    app, package = setup(root, mirror, url)
    before = inputs(app)
    eager, weights, other = (Path(path).name for path in (EAGER, WEIGHTS, OTHER))
    env = restore_env(root, url, julia)
    for args, reason in [
        (PREFETCH, "--locked"),
        (("--locked", "--prefetch-artifact", "LocalPkg:"), "PACKAGE:NAME"),
    ]:
        result = subprocess.run([RGV, "sync", *args], env=env, text=True, capture_output=True)
        assert result.returncode == 2 and reason in result.stderr, result.stderr

    for command in COMMANDS:
        fresh = root / command
        restore(command, app, fresh, env, "--cache-dir", root / f"{command}-cache")
        assert requests == [EAGER], requests
        assert (fresh / "artifacts" / eager / "bin/zstd").is_file()
        assert not any((fresh / "artifacts" / tree).exists() for tree in [weights, other])
        requests.clear()

    depot, cache = root / "sync", root / "sync-cache"
    env["RGV_CACHE_DIR"] = str(cache)
    error = restore("sync", app, depot, env, "--offline", *PREFETCH, succeeds=False)
    assert all(s in error for s in ["LocalPkg", "Weights", "offline", "--prefetch-artifact"]), error
    error = restore("sync", app, depot, env, "--prefetch-artifact", "LocalPkg:Foreign", succeeds=False)
    assert "Foreign" in error and "no matching platform" in error, error
    for request in ["OtherPkg:Weights", "LocalPkg:Unknown"]:
        error = restore("sync", app, depot, env, "--prefetch-artifact", request, succeeds=False)
        assert all(s in error for s in request.split(":")), error
    assert not requests, requests

    installed = depot / "artifacts" / weights
    cached = cache / "trees" / weights
    archive = root / "server/artifact" / weights
    shutil.copyfile(mirror / OTHER[1:], archive)
    error = restore("instantiate", app, depot, env, *PREFETCH, succeeds=False)
    assert all(s in error for s in ["LocalPkg", "Weights", "tree mismatch"]), error
    assert not installed.exists() and not cached.exists()
    shutil.copyfile(mirror / WEIGHTS[1:], archive)
    restore("sync", app, depot, env, *PREFETCH)
    assert installed.is_dir() and cached.is_dir()
    assert requests == [f"/artifact/{weights}"] * 2, requests
    requests.clear()
    shutil.rmtree(cache / "downloads")
    restore("instantiate", app, depot, env, *PREFETCH)
    assert not requests, requests
    assert not (depot / "artifacts" / other).exists() and not (cache / "trees" / other).exists()

    fresh = root / "offline"
    restore("instantiate", app, fresh, env, "--offline", *PREFETCH)
    assert (fresh / "artifacts" / weights / "Project.toml").is_file()
    assert not (fresh / "artifacts" / other).exists()
    output = subprocess.check_output(
        [RGV, "--project", app, "--depot", fresh, "--julia", julia,
         "run", app / "main.jl", package / "src/LocalPkg.jl"], text=True, env=env, timeout=120,
    )
    assert output.strip() == 'name = "Preferences"', output
    assert not requests, requests
    assert inputs(app) == before, "Julia workload changed the project"
    print("Julia read Weights from a fresh depot, no offline requests, project unchanged", flush=True)

    both = root / "instantiate"
    restore("sync", app, both, env, "--cache-dir", root / "instantiate-cache",
            *PREFETCH, "--prefetch-artifact", "LocalPkg:Other", *PREFETCH)
    assert sorted(requests) == sorted([f"/artifact/{other}", f"/artifact/{weights}"]), requests
    assert all((both / "artifacts" / tree / "Project.toml").is_file() for tree in [weights, other])


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("mirror", type=Path)
    args = parser.parse_args()
    with TemporaryDirectory() as tmp:
        root = Path(tmp)
        (root / "server/artifact").mkdir(parents=True)
        with mirror_server(root / "server") as (url, requests):
            check(root, args.mirror, julia_binary(), url, requests)
