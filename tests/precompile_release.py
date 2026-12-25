"""Check a release CLI against Julia's Pkg and replay StaticArrays without a network."""

import argparse
from hashlib import sha256
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
from tempfile import TemporaryDirectory
import tomllib

from codec_zstd import blocked
from locked import RGV, ROOT, inputs
from pixi import inventory


GENERAL = "23338594-aafe-5451-b93e-139f81909106"
TREE = "5468eb9bc237fd36a0b9f767c0c79c0ff7ba87db"
SNAPSHOT = ["--registry-uuid", GENERAL, "--registry-tree", TREE]
FIXTURE = Path(__file__).resolve().parent / "fixtures/precompile/StaticArrays"
SMOKE = [ROOT / "profiles/precompile/StaticArrays/smoke.jl", "hello world", "--flag"]
VERSIONS = {"StaticArrays": "1.9.24", "StaticArraysCore": "1.4.4",
            "PrecompileTools": "1.3.4", "Preferences": "1.6.1"}


def project(app):
    app.mkdir(parents=True)
    shutil.copyfile(FIXTURE / "Project.toml", app / "Project.toml")


def prepare(seed, julia):
    project(seed / "app")
    env = dict(os.environ, JULIA_PKG_OFFLINE="false", JULIA_PKG_SERVER="https://storage.julialang.net")
    subprocess.run([RGV, "--project", seed / "app", "--julia", julia, "--depot", seed / "depot",
                    "sync", "--cache-dir", seed / "cache", *SNAPSHOT],
                   env=env, check=True, timeout=600)


def reference(root, julia, env, version, seed):
    minor = version.rsplit(".", 1)[0]
    app, depot = root / "pkg", root / "pkg-depot"
    project(app)
    (depot / "registries").mkdir(parents=True)
    (depot / "registries/General").symlink_to(seed / "cache/registries-v1" / GENERAL / TREE)
    settings = dict(env, JULIA_DEPOT_PATH=f"{depot}:{seed / 'depot'}:", JULIA_PKG_PRECOMPILE_AUTO="0")
    blocked([julia, "--startup-file=no", f"--project={app}", "-e",
             "using Pkg; Pkg.resolve(); @assert Pkg.Operations.is_manifest_current(Pkg.Types.EnvCache())"],
            root, settings)
    lock = (app / "Manifest.toml").read_bytes()
    data = tomllib.loads(lock.decode())
    assert data["julia_version"] == version
    assert {name: pkg["version"] for name, (pkg,) in data["deps"].items()
            if "git-tree-sha1" in pkg} == VERSIONS
    fixture = FIXTURE / f"Manifest-v{minor}.toml"
    if version in ("1.12.7", "1.13.2"):
        assert fixture.read_bytes() == lock, fixture
    return fixture.name, lock


def replay(root, cli, julia, env, seed, manifest, locked):
    name, expected = manifest
    app, depot = root / "app", root / "depot"
    project(app)
    lock = app / name if locked else app / "Manifest.toml"
    if locked:
        lock.write_bytes(expected)
    assert not depot.exists()
    args = [*cli, "--project", app, "--depot", depot]
    blocked([*args, "sync", "--offline", "--cache-dir", seed / "cache",
             *(["--locked"] if locked else SNAPSHOT)], root, env)
    assert lock.read_bytes() == expected and not (depot / "compiled").exists()
    original = inputs(app)
    assert original[Path("Project.toml")] == (FIXTURE / "Project.toml").read_bytes()

    def strict(status):
        check = blocked([julia, "--startup-file=no", "--compiled-modules=strict", f"--project={app}",
                         "--", *SMOKE], root, dict(env, JULIA_DEPOT_PATH=f"{depot}:"),
                        status=status, julia=julia)
        if status:
            assert "StaticArrays" in check.stderr and "cache" in check.stderr.lower(), check.stderr
        else:
            assert check.stdout.strip() == "verified", check.stdout

    strict(1)
    blocked([*args, "precompile", "--offline", "--jobs", "2"], root, env, julia=julia)
    assert inputs(app) == original
    assert list(depot.glob("compiled/*/StaticArrays/*.ji"))
    cache = inputs(depot / "compiled")
    strict(0)
    blocked([*args, "precompile", "--offline", "--jobs", "2"], root, env, julia=julia)
    assert inputs(depot / "compiled") == cache
    run = blocked([*args, "run", *SMOKE], root, env, julia=julia)
    assert run.stdout.strip() == "verified" and inputs(app) == original
    assert inputs(depot / "compiled") == cache


def check(root, args):
    env = dict(os.environ, HOME=str(root), JULIA_DEPOT_PATH=f"{root / 'empty'}:",
               JULIA_LOAD_PATH="@:@stdlib", JULIA_PKG_OFFLINE="true")
    env.pop("JULIA", None)
    blocked([sys.executable, "-c", "import socket; socket.create_connection(('127.0.0.1', 9))"],
            root, env, status=1, control=True)
    if args.pixi:
        workspace = args.pixi.resolve(strict=True)
        prefix = workspace / ".pixi/envs/zstd"
        julia = (prefix / "bin/julia").resolve(strict=True)
        assert not prefix.stat().st_mode & 0o222
        before = inventory(prefix)
        pixi_lock = (workspace / "pixi.lock").read_bytes()
        cli = ["pixi", "run", "--manifest-path", workspace / "pixi.toml", "--as-is", "-e", "zstd", RGV]
        backend = "Pixi"
    elif args.juliaup:
        launcher, channel = args.juliaup
        launcher = Path(launcher).absolute()
        env["JULIAUP_DEPOT_PATH"] = os.environ.get("JULIAUP_DEPOT_PATH") or str(Path.home() / ".julia")
        config = Path(env["JULIAUP_DEPOT_PATH"]) / "juliaup/juliaup.json"
        before = config.read_bytes()
        info = blocked([launcher.with_name("juliaup"), "api", "getconfig1"], root, env)
        data = json.loads(info.stdout)
        matches = [data["DefaultChannel"], *data["OtherChannels"]]
        julia, = [Path(c["File"]).resolve(strict=True) for c in matches if c["Name"] == channel]
        cli = [RGV, "--julia", launcher, "--channel", channel]
        backend = "Juliaup"
    else:
        julia = args.official.resolve(strict=True)
        cli = [RGV, "--julia", julia]
        backend = "RGV"
    version = blocked([julia, "--startup-file=no", "-e", "print(VERSION)"], root, env).stdout
    if args.pixi or args.juliaup:
        assert version == "1.12.7", version
    manifest = reference(root, julia, env, version, args.seed)
    print(backend, julia, version, manifest[0], sha256(manifest[1]).hexdigest(), flush=True)
    for mode in ("solve", "locked"):
        replay(root / mode, cli, julia, env, args.seed, manifest, mode == "locked")
    if args.pixi:
        assert inventory(prefix) == before and (workspace / "pixi.lock").read_bytes() == pixi_lock
    elif args.juliaup:
        assert config.read_bytes() == before


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--seed", type=Path, required=True)
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument("--prepare", type=Path, metavar="JULIA")
    mode.add_argument("--pixi", type=Path, metavar="WORKSPACE")
    mode.add_argument("--juliaup", nargs=2, metavar=("LAUNCHER", "CHANNEL"))
    mode.add_argument("--official", type=Path, metavar="JULIA")
    args = parser.parse_args()
    args.seed = args.seed.resolve()
    if args.prepare:
        prepare(args.seed, args.prepare)
    else:
        with TemporaryDirectory() as tmp:
            check(Path(tmp).resolve(), args)
