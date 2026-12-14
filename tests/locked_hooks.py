"""Compare a package's dynamic Artifact selection with Julia 1.12."""

import argparse
import os
from pathlib import Path
import subprocess
import tarfile
from tempfile import TemporaryDirectory

from locked import COMMANDS, RGV, inputs, julia_binary, mirror_server
from locked_paths import UUID, relocate
from locked_platform import ZSTD, variant
from locked_reuse import tree_hashes


SELECTOR = """using Base.BinaryPlatforms, Artifacts, TOML
include("platform_augmentation.jl")
platform = augment_platform!(HostPlatform(parse(Platform, only(ARGS))))
TOML.print(select_downloadable_artifacts("../Artifacts.toml"; platform))
"""
AUGMENT = """function augment_platform!(platform)
    if ENV["RGV_TEST_FLAVOR"] == "custom"
        platform["flavor"] = "custom"
    end
    return platform
end
"""
PROBE = """using Artifacts, Base.BinaryPlatforms
include(joinpath(ARGS[1], ".pkg", "platform_augmentation.jl"))
platform = augment_platform!(HostPlatform())
tree = artifact_hash("Tool", joinpath(ARGS[1], "Artifacts.toml"); platform)
dir = artifact_path(tree)
if ENV["RGV_TEST_FLAVOR"] == "custom"
    @assert read(joinpath(dir, "flavor"), String) == "custom"
else
    @assert occursin("1.5.7", read(`$(joinpath(dir, "bin", "zstd")) --version`, String))
end
println(tree)
"""


def prepare(root, mirror, julia):
    objects = root / "mirror/artifact"
    objects.mkdir(parents=True)
    (objects / ZSTD).symlink_to(mirror.resolve() / "artifact" / ZSTD)
    build = root / "custom"
    build.mkdir()
    (build / "flavor").write_text("custom")
    tree, = tree_hashes(julia, [build])
    with tarfile.open(objects / tree, "w:gz") as archive:
        archive.add(build / "flavor", arcname="flavor")
    return tree


def check(root, julia, command, url, requests, flavor, expected, custom):
    app, package = relocate(root)
    (package / "Artifacts.toml").write_text(
        variant(url, ZSTD) + variant(url, custom, 'flavor = "custom"'))
    hook = package / ".pkg/select_artifacts.jl"
    hook.parent.mkdir()
    hook.with_name("platform_augmentation.jl").write_text(AUGMENT)
    probe = app / "probe.jl"
    probe.write_text(PROBE)
    env = dict(os.environ, JULIA_PKG_SERVER=url, JULIA_PKG_OFFLINE="false",
               RGV_TEST_FLAVOR=flavor, RGV_CACHE_DIR=str(root / "cache"))
    cli = [RGV, "--project", app, "--julia", julia, "--depot"]
    allow = "--allow-artifact-hooks"
    depot = root / "depot"
    requests.clear()

    if flavor == "custom":
        marker = root / "ran"
        for script, flags, reason in [
            (f'touch("{marker}")', [], allow),
            ('error("broken selector")', [allow], "broken selector"),
            ('print("[")', [allow], "toml"),
            ('print("")', [allow], "match"),
        ]:
            hook.write_text(script)
            before = inputs(app.parent)
            result = subprocess.run([*cli, depot, command, "--locked", *flags], env=env,
                                    capture_output=True, text=True, timeout=90)
            assert result.returncode == 1, result.stderr
            for detail in ("localpkg", UUID, hook.name, reason):
                assert detail in result.stderr.lower(), result.stderr
            assert inputs(app.parent) == before
            assert not marker.exists() and not requests, requests
            assert not list((depot / "artifacts").glob("*"))

    hook.write_text(SELECTOR)
    before = inputs(app.parent)
    oracle = subprocess.check_output([
        julia, "--startup-file=no", "--compiled-modules=existing", "--compile=min", "-O0",
        f"--project={app}", "-e",
        'using Pkg; print(only(Pkg.Operations.collect_artifacts(ARGS[1]))[2]["Tool"]["git-tree-sha1"])',
        package,
    ], env=env, text=True, timeout=120)
    assert oracle == expected, oracle
    for target, flags in [(depot, []), (root / "offline", ["--offline"])]:
        subprocess.run([*cli, target, command, "--locked", allow, *flags],
                       env=env, check=True, timeout=90)
        assert requests == ([] if flags else [f"/artifact/{oracle}"]), requests
        requests.clear()
        tree = subprocess.check_output([*cli, target, "run", probe, package],
                                       env=env, text=True, timeout=120).strip()
        assert tree == oracle and not requests, (tree, requests)
        assert inputs(app.parent) == before
        print(command, target.name, flavor, "Julia selected", oracle, flush=True)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("mirror", type=Path)
    args = parser.parse_args()
    julia = julia_binary()
    with TemporaryDirectory() as tmp:
        root = Path(tmp)
        custom = prepare(root, args.mirror, julia)
        with mirror_server(root / "mirror") as (url, requests):
            for command in COMMANDS:
                for flavor, tree in [("generic", ZSTD), ("custom", custom)]:
                    check(root / command / flavor, julia, command, url, requests, flavor, tree, custom)
