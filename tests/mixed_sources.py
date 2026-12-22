"""Compare a mixed Julia workspace with Pkg, then relocate and replay it offline."""

import argparse
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
from tempfile import TemporaryDirectory
import tomllib

from codec_plain import assert_native
from codec_zstd import blocked
from git_sources import SUBDIR, commit, git, project
from local_sources import PACKAGE
from locked import COMMANDS, RGV, inputs, mirror_server
from locked_paths import UUID
from manifest import julia_run
from manifest_refresh import deps, fixtures
from pixi import inventory


WAVE = "061515d4-24e4-4436-acd0-cec34f5bdbed"
COUPLER = "3809853a-4e22-4c97-a643-62f6f6b5c310"
INSTANTIATE = """
using Pkg
Pkg.instantiate(; workspace=true, update_registry=false, allow_autoprecomp=false)
@assert Pkg.Operations.is_manifest_current(Pkg.Types.EnvCache())
"""


def source_packages(root):
    repo = root / "models"
    (repo / SUBDIR / "src").mkdir(parents=True)
    (repo / SUBDIR / "Project.toml").write_text(PACKAGE)
    git(repo, "init", "-q", "-b", "my-fix", "--object-format=sha1")
    commit(repo, 42)
    wave = root / "Wave"
    (wave / "src").mkdir(parents=True)
    (wave / "Project.toml").write_text(
        f'name = "Wave"\nuuid = "{WAVE}"\nversion = "1.0.0"\n[deps]\n' + deps(["Reader"])
    )
    (wave / "src/Wave.jl").write_text("module Wave\nusing Reader\nvalue() = 8\nend\n")


def checkout(root, version):
    source_packages(root)
    workspace = root / "Climate"
    coupler = workspace / "Coupler"
    (coupler / "src").mkdir(parents=True)
    (coupler / "Project.toml").write_text(
        f'name = "Coupler"\nuuid = "{COUPLER}"\nversion = "1.0.0"\n'
        f'[deps]\nOceanTools = "{UUID}"\nWave = "{WAVE}"\n'
    )
    (coupler / "src/Coupler.jl").write_text(
        "module Coupler\nusing OceanTools, Wave\nvalue() = OceanTools.value() + Wave.value()\nend\n"
    )
    config = project("../models", "my-fix").replace("[sources]", f'Wave = "{WAVE}"\n[sources]')
    (workspace / "Project.toml").write_text(
        config + 'Wave = {path = "../Wave"}\n[workspace]\nprojects = ["Coupler", "App"]\n'
        f'[rgv]\njulia = "{version}"\n'
    )
    app = workspace / "App"
    app.mkdir()
    (app / "Project.toml").write_text(f'[deps]\nCoupler = "{COUPLER}"\n')
    return workspace


def edit(workspace):
    with (workspace / "App/Project.toml").open("a") as config:
        config.write(deps(["Writer"]))


def reference(root, julia, version, url, registry):
    workspace = checkout(root / "reference", version)
    depot = root / "pkg-depot"
    julia_run(julia, workspace, depot, INSTANTIATE, url, registry)
    lock = workspace / "Manifest.toml"
    initial = tomllib.loads(lock.read_text())
    edit(workspace)
    julia_run(julia, workspace, depot, "using Pkg; Pkg.resolve()" + INSTANTIATE, url, registry)
    julia_run(julia, workspace / "App", depot, """
        using Coupler, Writer
        @assert Coupler.value() == 50
        @assert pkgversion(Writer) == v"2.0.0"
    """)
    return initial, tomllib.loads(lock.read_text())


def online(args, work, env):
    trace = work / "online.trace"
    subprocess.run([
        shutil.which("strace"), "-f", "-qq", "--seccomp-bpf", "-e", "trace=execve,execveat", "-o", trace,
        *args,
    ], cwd=work, env=env, check=True, timeout=120)
    calls = trace.read_text()
    _, start, children = calls.partition(f'execve("{RGV}",')
    assert start and "execveat(" not in children, calls
    for path in re.findall(r'execve\("([^"]+)"', children):
        name = Path(path).name
        assert name in ("git", "sh") or name.startswith("git-"), children


def run(work, cli, env, julia, workspace, depot, value):
    script = work / "check.jl"
    script.write_text("""
using Coupler, Writer
@assert pkgversion(Writer) == v"2.0.0"
@assert pkgversion(Coupler.Wave.Reader) == v"1.0.0"
@assert Coupler.OceanTools.CoreLib === Coupler.Wave.Reader.CoreLib
println(realpath(Sys.BINDIR))
println(realpath(Base.active_project()))
println(realpath(pathof(Coupler)))
println(realpath(pathof(Coupler.Wave)))
println(realpath(pathof(Coupler.OceanTools)))
println(Coupler.value())
""")
    app = workspace / "App"
    result = blocked([*cli, "--project", app, "--depot", depot, "run", script],
                     work, env, julia=julia)
    git_file, = depot.glob("packages/OceanTools/*/src/OceanTools.jl")
    expected = [julia.parent, app / "Project.toml", workspace / "Coupler/src/Coupler.jl",
                workspace.parent / "Wave/src/Wave.jl", git_file, value]
    assert result.stdout.splitlines() == list(map(str, expected)), result
    assert all(not (depot / "packages" / name).exists() for name in ("Wave", "Coupler"))


def check(work, cli, env, julia, registry, requests, expected, command):
    version = expected[0]["julia_version"]
    workspace = checkout(work / "original", version)
    cache, depot = work / "cache", work / "depot"
    app = workspace / "App"
    active = workspace if command == "sync" else app
    lock = workspace / "Manifest.toml"
    options = ["--cache-dir", cache, "--registry", registry]
    offline = dict(env, JULIA_PKG_OFFLINE="true")

    def disconnected(project, target, *flags, status=0, control=False):
        args = [*cli, "--project", project, "--depot", target, command, *options, *flags]
        if not control:
            args.append("--offline")
        compiled = inputs(target / "compiled")
        result = blocked(args, work, env if control else offline, status=status, control=control)
        assert_native(work / "trace")
        assert inputs(target / "compiled") == compiled
        return result.stderr

    args = [*cli, "--project", active, "--depot", depot, command, *options]
    before = inputs(workspace)
    assert "missing Manifest" in disconnected(active, depot, "--locked", status=1)
    assert not lock.exists() and not depot.exists()
    requests.clear()
    online(args, work, env)
    assert requests
    assert inputs(workspace) == {**before, Path("Manifest.toml"): lock.read_bytes()}
    assert tomllib.loads(lock.read_text()) == expected[0]
    assert not (depot / "compiled").exists()
    for name in ("CoreLib", "Reader", "Shared", "OceanTools"):
        source, = depot.glob(f"packages/{name}/*/src/{name}.jl")
        assert source.is_file()
    commit(workspace.parent / "models", 99)
    requests.clear()
    stamp = lock.stat().st_ctime_ns
    online(args, work, env)
    assert not requests and stamp == lock.stat().st_ctime_ns
    edit(workspace)
    prior = inputs(workspace)
    trees = inventory(cache / "trees")
    assert "stale" in disconnected(app, depot, "--locked", status=1)
    assert "offline" in disconnected(active, depot, status=1)
    disconnected(active, depot, status=1, control=True)
    assert not requests and inputs(workspace) == prior and stamp == lock.stat().st_ctime_ns
    assert trees.items() <= inventory(cache / "trees").items()
    online(args, work, env)
    assert requests and tomllib.loads(lock.read_text()) == expected[1]
    assert inputs(workspace) == {**prior, Path("Manifest.toml"): lock.read_bytes()}

    run(work, cli, offline, julia, workspace, depot, 50)
    (workspace.parent / "models").rename(work / "hidden")
    relocated = workspace.parent.rename(work / "relocated")
    moved = relocated / workspace.name
    requests.clear()
    fresh = work / "offline-depot"
    stamp = (moved / lock.name).stat().st_ctime_ns
    original = inputs(relocated)
    disconnected(moved / "App", fresh, "--locked")
    run(work, cli, offline, julia, moved, fresh, 50)
    disconnected(moved, fresh)
    assert inputs(relocated) == original
    wave = relocated / "Wave/src/Wave.jl"
    wave.write_text(wave.read_text().replace("= 8", "= 9"))
    disconnected(moved, fresh, "--locked")
    run(work, cli, offline, julia, moved, fresh, 51)
    assert inputs(relocated) == {**original, wave.relative_to(relocated): wave.read_bytes()}
    assert not requests and stamp == (moved / lock.name).stat().st_ctime_ns
    print(f"{version} {command} matched Pkg twice and loaded relocated sources", flush=True)


def compare(root, cli, env, julia, registry, requests, version):
    expected = reference(root, julia, version, env["JULIA_PKG_SERVER"], registry)
    for command in COMMANDS:
        check(root / command, cli, env, julia, registry, requests, expected, command)


def suite(root, args, scenario):
    env = dict(os.environ)
    env.pop("JULIA", None)
    if args.pixi:
        workspace = args.pixi.resolve(strict=True)
        prefix = workspace / ".pixi/envs/zstd"
        julia = (prefix / "bin/julia").resolve(strict=True)
        original = inventory(prefix)
        pixi_inputs = {path: (workspace / path).read_bytes() for path in ("pixi.toml", "pixi.lock")}
        cli = ["pixi", "run", "--manifest-path", workspace / "pixi.toml",
               "--as-is", "-e", "zstd", RGV]
    elif args.juliaup:
        launcher, channel = args.juliaup
        launcher = Path(launcher).absolute()
        cli = [RGV, "--julia", launcher, "--channel", channel]
        depot = Path(os.environ.get("JULIAUP_DEPOT_PATH") or Path.home() / ".julia")
        config = depot / "juliaup/juliaup.json"
        original_config = config.read_bytes()
        info = blocked([launcher.with_name("juliaup"), "api", "getconfig1"], root, env)
        data = json.loads(info.stdout)
        channels = [data["DefaultChannel"], *data["OtherChannels"]]
        julia, = [Path(c["File"]).resolve(strict=True) for c in channels if c["Name"] == channel]
    else:
        cli = [RGV]
        julia = args.official.resolve(strict=True)
        tools = root / "bin"
        tools.mkdir()
        for name in ("git", "git-upload-pack"):
            (tools / name).symlink_to(shutil.which(name))
        env = dict(HOME=root, PATH=str(tools), RGV_CACHE_DIR=os.environ["RGV_CACHE_DIR"], TMPDIR=root)
    version = subprocess.check_output(
        [julia, "--startup-file=no", "-e", "print(VERSION)"], text=True, timeout=60,
        env=dict(os.environ, JULIA_DEPOT_PATH=str(root / "version-depot") + os.pathsep),
    )
    mirror, registry = fixtures(root)
    with mirror_server(mirror) as (url, requests):
        env.update(JULIA_PKG_SERVER=url, JULIA_PKG_OFFLINE="false")
        scenario(root, cli, env, julia, registry, requests, version)
        if args.pixi:
            for path, data in pixi_inputs.items():
                assert (workspace / path).read_bytes() == data
            assert inventory(prefix) == original
        elif args.juliaup:
            assert config.read_bytes() == original_config


def provider_test(description, scenario):
    parser = argparse.ArgumentParser(description=description)
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument("--pixi", type=Path, metavar="WORKSPACE")
    mode.add_argument("--juliaup", nargs=2, metavar=("LAUNCHER", "CHANNEL"))
    mode.add_argument("--official", type=Path, metavar="JULIA")
    with TemporaryDirectory() as tmp:
        suite(Path(tmp).resolve(), parser.parse_args(), scenario)


if __name__ == "__main__":
    provider_test(__doc__, compare)
