"""Measure Julia's override scope and JLL product preferences in fresh processes."""

import json
import os
from pathlib import Path
import subprocess
from tempfile import TemporaryDirectory

from locked import mirror_server
from pixi import inventory, readonly
from pixi_zstd_compat import ARTIFACT, install, objects, prepare, snapshot


PRIMARY = "97bd239d-9b87-464b-8787-6b2ce21c9ab0"
ALIAS = "b061a4c2-46ee-4a54-b9fe-5e9a521376a4"
SHARED, ARM, CHAIN, UNRELATED = (c * 40 for c in "1234")


def probe(julia, env, code, *args):
    return subprocess.check_output(
        [julia, "--startup-file=no", "--compiled-modules=no", "-e",
         '@assert VERSION == v"1.12.7"\n' + code, *args],
        env=env, text=True, timeout=60,
    ).splitlines()


def aliases(root, julia, env):
    packages = root / "wrappers"
    for name, uuid in (("Primary", PRIMARY), ("Alias", ALIAS)):
        package = packages / f"{name}_jll"
        (package / "src").mkdir(parents=True)
        (package / "Project.toml").write_text(f"""name = "{name}_jll"
uuid = "{uuid}"
[deps]
Artifacts = "56f22d72-fd6d-98f1-02f0-08ddc0907c33"
""")
        (package / "Artifacts.toml").write_text("".join(f"""[[{name}]]
arch = "{arch}"
os = "linux"
libc = "glibc"
git-tree-sha1 = "{tree}"
""" for arch, tree in (("x86_64", SHARED), ("aarch64", ARM))))
        (package / f"src/{name}_jll.jl").write_text(f"""module {name}_jll
using Artifacts
const captured = artifact"{name}"
end
""")
    private, shared = root / "private", root / "shared"
    high, low = [depot / "artifacts/Overrides.toml" for depot in (private, shared)]
    high.parent.mkdir(parents=True)
    low.parent.mkdir(parents=True)
    env = dict(env, JULIA_LOAD_PATH=f"{packages}:@stdlib", JULIA_DEPOT_PATH=f"{private}:{shared}")
    native = low.parent / SHARED
    arm = low.parent / ARM
    replacement = root / "replacement"
    unrelated = root / "other"
    for directory in (native, arm, replacement, unrelated):
        directory.mkdir()
    low.write_text(f'{CHAIN} = "{SHARED}"\n{UNRELATED} = {json.dumps(str(unrelated))}\n')
    by_uuid = f'[{PRIMARY}]\nPrimary = {json.dumps(str(replacement))}\n'
    by_tree = f'{SHARED} = {json.dumps(str(replacement))}\n'
    for mapping, other_platform, alias_first in ((by_uuid, replacement, native), (by_tree, arm, replacement)):
        high.write_text(mapping)
        for order, expected in (("Primary_jll, Alias_jll", replacement), ("Alias_jll, Primary_jll", alias_first)):
            paths = probe(julia, env, f"""using Artifacts
import {order}
println(Primary_jll.captured)
println(Alias_jll.captured)
for hash in ARGS
    println(artifact_path(Base.SHA1(hash)))
end
""", SHARED, ARM, CHAIN, UNRELATED)
            assert list(map(Path, paths)) == [replacement, expected, replacement, other_platform,
                                               replacement, unrelated], paths
            print(mapping.splitlines()[0], order, paths, flush=True)

    low.write_text(by_tree + by_uuid)
    high.write_text(f'{SHARED} = ""\n[{PRIMARY}]\nPrimary = ""\n')
    assert probe(julia, env, "import Primary_jll; println(Primary_jll.captured)") == [str(native)]

    high.write_text(f'{SHARED} = "{CHAIN}"\n{CHAIN} = "{SHARED}"\n')
    probe(julia, env, """using Artifacts
a, b = Base.SHA1.(ARGS)
overrides = Artifacts.load_overrides()[:hash]
@assert overrides[a] == b && overrides[b] == a
""", SHARED, CHAIN)


def preferences(root, workspace, prefix, env):
    mirror = root / "mirror"
    prepare(mirror)
    depot = root / "native"
    project = workspace / "app"
    julia = prefix / "bin/julia"
    with mirror_server(mirror) as (url, requests):
        subprocess.run(["rgv", "--julia", julia, "--project", project, "--depot", depot, "sync", "--locked"],
                       env=dict(env, JULIA_PKG_SERVER=url, JULIA_PKG_OFFLINE="false"), check=True, timeout=120)
        assert sorted(requests) == sorted(objects()), requests
    native = depot / "artifacts" / ARTIFACT
    overrides = depot / "artifacts/Overrides.toml"
    overrides.write_text(f'{ARTIFACT} = {json.dumps(str(prefix))}\n')
    env = dict(env, JULIA_PROJECT=str(project), JULIA_LOAD_PATH="@:@stdlib", JULIA_DEPOT_PATH=str(depot))
    preference = project / "LocalPreferences.toml"
    for library in (prefix, native):
        if library == native:
            path = native / "lib/libzstd.so"
            preference.write_text(f'[Zstd_jll]\nlibzstd_path = {json.dumps(str(path))}\n')
        before = snapshot(workspace), overrides.read_bytes()
        paths = probe(julia, env, """using Zstd_jll, Libdl
@assert pkgversion(Zstd_jll) == v"1.5.7+2"
println(realpath(Libdl.dlpath(Zstd_jll.libzstd_handle)))
println(first(Zstd_jll.zstd()))
println(first(Zstd_jll.zstdmt()))
""")
        assert list(map(Path, paths)) == [(library / "lib/libzstd.so").resolve(), prefix / "bin/zstd",
                                           prefix / "bin/zstdmt"], paths
        assert before == (snapshot(workspace), overrides.read_bytes())
        print("Zstd_jll product paths", paths, flush=True)


if __name__ == "__main__":
    with TemporaryDirectory() as tmp:
        root = Path(tmp).resolve()
        workspace = root / "workspace"
        env = dict(os.environ, HOME=str(root), JULIA_DEPOT_PATH=str(root / "empty"),
                   RGV_CACHE_DIR=str(root / "cache"), JULIA_PKG_OFFLINE="true")
        prefix = install(workspace, env)
        with readonly(prefix):
            before = inventory(prefix)
            aliases(root, prefix / "bin/julia", env)
            preferences(root, workspace, prefix, env)
            assert before == inventory(prefix)
