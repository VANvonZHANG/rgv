"""Check Julia Artifact overrides with both locked commands and fresh Julia processes."""

import argparse
from pathlib import Path
import shutil
import subprocess
import tarfile
from tempfile import TemporaryDirectory

from locked import (COMMANDS, OBJECTS, RGV, copy_project, inputs, julia_binary,
                    mirror_server, restore, restore_env)
from locked_paths import UUID as LOCAL_UUID, relocate
from locked_reuse import tree_hashes


UUID = "3161d3a3-bdf6-5164-811a-617609db77b4"
ORIGINAL = next(path for path in OBJECTS if path.startswith("/artifact/"))
TREE = Path(ORIGINAL).name
OTHER = "1" * 40


def check_aliases(root, julia, url, requests):
    app, package = relocate(root)
    env = restore_env(root, url, julia)
    local = root / "local"
    local.mkdir()
    (local / "marker").write_text("replacement")
    declaration = package / "Artifacts.toml"
    declaration.write_text("".join(f"""[{name}]
git-tree-sha1 = "{tree}"
[[{name}.download]]
url = "{url}/artifact/{tree}"
sha256 = "{'0' * 64}"
""" for name, tree in [("Alias", TREE), ("Chained", OTHER), ("Primary", TREE)]))
    probe = app / "aliases.jl"
    probe.write_text("""using Artifacts
bindings = Artifacts.load_artifacts_toml(ARGS[1]; pkg_uuid=Base.UUID(ARGS[2]))
for name in ("Alias", "Chained", "Primary")
    dir = artifact_path(Base.SHA1(bindings[name]["git-tree-sha1"]))
    @assert dir == ARGS[3]
    @assert read(joinpath(dir, "marker"), String) == "replacement"
end
""")
    for command in COMMANDS:
        depot = root / command
        overrides = depot / "artifacts/Overrides.toml"
        overrides.parent.mkdir(parents=True)
        overrides.write_text(f'{OTHER} = "{TREE}"\n[{LOCAL_UUID}]\nPrimary = "{local}"\n')
        requests.clear()
        subprocess.run([RGV, "--project", app, "--julia", julia, "--depot", depot,
                        "run", probe, declaration, LOCAL_UUID, local], check=True, timeout=120,
                       env=dict(env, JULIA_PKG_OFFLINE="true"))
        restore(command, app, depot, env, "--offline")
        restore(command, app, depot, env)
        assert not requests, requests


def check(root, command, mirror, julia, url, requests):
    project, depot, shared = root / "project", root / "depot", root / "shared"
    copy_project(project)
    env = restore_env(root, url, julia)
    local = root / "local zstd"
    local.mkdir()
    subprocess.run(["tar", "-xzf", mirror / ORIGINAL[1:], "-C", local], check=True)
    (local / "marker").write_text("replacement")
    replacement, = tree_hashes(julia, [local])
    assert replacement != TREE
    with tarfile.open(mirror / "artifact" / replacement, "w:gz") as archive:
        for child in local.iterdir():
            archive.add(child, arcname=child.name)

    probe = root / "probe.jl"
    probe.write_text("""using Artifacts, Libdl, Zstd_jll
expected = realpath(ARGS[1])
@assert realpath(artifact_path(Base.SHA1(ARGS[2]))) == expected
library = realpath(Libdl.dlpath(Zstd_jll.libzstd_handle))
zstd = Zstd_jll.zstd()
@assert startswith(library, expected * "/")
@assert startswith(realpath(first(zstd.exec)), expected * "/")
version = ccall((:ZSTD_versionNumber, Zstd_jll.libzstd), Cuint, ())
@assert version == 10507
data = collect(typemin(UInt8):typemax(UInt8))
compressed = read(pipeline(`$zstd -q -c`, stdin=IOBuffer(data)))
@assert read(pipeline(`$zstd -q -d -c`, stdin=IOBuffer(compressed))) == data
println(library, " version ", version, " round trip matched ", length(data), " bytes")
""")
    high, low = [p / "artifacts/Overrides.toml" for p in (depot, shared)]
    for path in (high, low):
        path.parent.mkdir(parents=True)
    missing = root / "missing"
    low.write_text(f'{TREE} = "{missing}"\n[{UUID}]\nZstd = "{missing}"\n')
    reuse = ["--reuse-depot", shared]

    def run(*flags, error=None):
        requests.clear()
        before = [path.read_bytes() for path in (high, low)]
        message = restore(command, project, depot, env, *reuse, *flags, succeeds=error is None)
        assert before == [path.read_bytes() for path in (high, low)]
        if error:
            for detail in ("Zstd_jll", UUID, "Artifact Zstd", *error):
                assert detail in message, message
            assert not requests, requests

    def loaded(expected):
        subprocess.run([RGV, "--project", project, "--julia", julia, "--depot", depot,
                        *reuse, "run", probe, expected, TREE], check=True, timeout=120,
                       env=dict(env, JULIA_PKG_OFFLINE="true"))

    before = inputs(local)
    high.write_text(f'[{UUID}]\nZstd = "{local}"\n')
    run()
    assert sorted(requests) == sorted(set(OBJECTS) - {ORIGINAL}), requests
    low.write_text(f'{TREE} = "{missing}"\n[{UUID}]\nZstd = "{local}"\n')
    high.write_text(f'{TREE} = "{missing}"\n')
    run("--offline")
    assert not requests, requests
    loaded(local)
    assert inputs(local) == before and tree_hashes(julia, [local]) == [replacement]

    reset_name = f'[{UUID}]\nZstd = ""\n'
    high.write_text(f'{TREE} = "{OTHER}"\n{OTHER} = "{replacement}"\n' + reset_name)
    run()
    assert requests == [f"/artifact/{replacement}"], requests
    installed = depot / "artifacts" / replacement
    assert tree_hashes(julia, [installed]) == [replacement]
    assert not (depot / "artifacts" / TREE).exists()
    installed.rename(shared / "artifacts" / replacement)
    run("--cache-dir", root / "empty-cache")
    assert not requests and not installed.exists()
    run("--offline")
    assert not requests and not installed.exists()
    loaded(shared / "artifacts" / replacement)
    (shared / "artifacts" / replacement / "extra").touch()
    run("--offline", error=("tree mismatch", replacement))

    high.write_text(reset_name)
    run(error=(str(missing),))
    high.write_text(f'{TREE} = "{OTHER}"\n{OTHER} = "{TREE}"\n' + reset_name)
    run(error=("cycle", TREE))
    high.write_text(f'[{UUID}]\nZstd = "{OTHER}"\n')
    run("--offline", error=(OTHER, "offline"))

    high.write_text(f'{TREE} = ""\n' + reset_name)
    run()
    assert requests == [ORIGINAL], requests
    loaded(depot / "artifacts" / TREE)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("mirror", type=Path)
    args = parser.parse_args()
    julia = julia_binary()
    with TemporaryDirectory() as tmp:
        root = Path(tmp)
        mirror = root / "mirror"
        for path in OBJECTS:
            target = mirror / path[1:]
            target.parent.mkdir(parents=True, exist_ok=True)
            shutil.copyfile(args.mirror / path[1:], target)
        with mirror_server(mirror) as (url, requests):
            check_aliases(root / "aliases", julia, url, requests)
            for command in COMMANDS:
                check(root / command, command, mirror, julia, url, requests)
