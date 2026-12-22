"""Restore CodecZstd with a real Juliaup channel and another Julia on PATH."""

import argparse
import json
import os
from pathlib import Path
import shutil
from tempfile import TemporaryDirectory

from codec_zstd import EXAMPLE, blocked, prepare, replay
from locked import RGV, inputs


def check(root, cache, launcher, competitor, *, online=False, compare=replay):
    project = shutil.copytree(EXAMPLE / "app", root / "app")
    before = inputs(project)
    launcher = launcher.absolute()
    depot = Path(os.environ.get("JULIAUP_DEPOT_PATH") or Path.home() / ".julia").resolve(strict=True)
    config = depot / "juliaup/juliaup.json"
    original = config.read_bytes()
    env = dict(HOME=root, PATH=str(competitor.resolve(strict=True).parent),
               JULIAUP_DEPOT_PATH=depot, RGV_CACHE_DIR=cache)
    assert blocked(["julia", "--version"], root, env).stdout.strip() == "julia version 1.13.2"
    info = blocked([launcher.with_name("juliaup"), "api", "getconfig1"], root, env)
    data = json.loads(info.stdout)
    channels = {c["Name"]: c for c in [data["DefaultChannel"], *data["OtherChannels"]]}
    assert "1.12.7" in channels, "Install Julia 1.12.7 with juliaup add 1.12.7"
    julia = Path(channels["1.12.7"]["File"]).resolve(strict=True)
    selection = ["--julia", launcher, "--channel", "1.12.7"]
    if online:
        prepare(root, env, selection)
    compare(root, [RGV, *selection], env, julia)

    missing = next(v for v in ("1.12.6", "1.12.5", "rgv-absent") if v not in channels)
    empty = root / "missing"
    cli = [RGV, "--project", project, "--depot", empty, "--julia", launcher, "--channel", missing]
    for action in (["sync", "--locked"], ["instantiate", "--locked"], ["precompile"],
                   ["run", project / "roundtrip.jl"]):
        result = blocked([*cli, *action], root, env, status=1)
        assert f"Juliaup channel {missing} is not installed" in result.stderr, result
        assert not any(empty.rglob("*"))
        assert inputs(project) == before
    assert config.read_bytes() == original
    assert not (cache / "julia-v1").exists()
    assert not (cache / "julia-archives-v1").exists()


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("launcher", type=Path)
    parser.add_argument("competitor", type=Path)
    args = parser.parse_args()
    with TemporaryDirectory() as tmp:
        root = Path(tmp).resolve()
        check(root / "juliaup", root / "cache", args.launcher, args.competitor, online=True)
