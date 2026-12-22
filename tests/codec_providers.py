"""Compare ordinary and strict CodecZstd restores across three Julia providers."""

import argparse
import os
from pathlib import Path
import shutil
from tempfile import TemporaryDirectory
import tomllib

import codec_juliaup
import codec_official
import codec_plain
from codec_zstd import EXAMPLE, replay
from locked import RGV
import pixi


def check(root, launcher, competitor):
    workspace = shutil.copytree(
        EXAMPLE, root / "pixi", ignore=shutil.ignore_patterns(".pixi", ".julia")
    )
    prefix = pixi.install(workspace, "zstd")
    standalone = root / "standalone"
    codec_official.prepare_portable(standalone)
    cache = standalone / "cache"
    archive = (cache / "julia-archives-v1").rename(root / "archive")
    trees = cache / "trees"
    manifest = tomllib.loads((EXAMPLE / "app/Manifest.toml").read_text())
    sources = {pkg["git-tree-sha1"] for entries in manifest["deps"].values()
               for pkg in entries if "git-tree-sha1" in pkg}
    artifact = "46f066e0d9925de14f970beba5788ffad21e4adc"
    assert {p.name for p in trees.iterdir() if p.is_dir()} == sources | {artifact}
    objects = pixi.inventory(trees)

    plain = root / "ordinary-cache"

    def compare(directory, cli, env, julia):
        replay(directory, cli, env, julia)
        codec_plain.replay(directory, cli, env, julia, plain, plain / "trees" / artifact)
        assert pixi.inventory(plain / "trees") == objects

    with pixi.readonly(prefix):
        before = pixi.inventory(prefix)
        cli = ["pixi", "run", "--as-is", "-e", "zstd", RGV]
        env = dict(os.environ, RGV_CACHE_DIR=cache)
        codec_plain.prepare(workspace, cli, env, plain)
        assert pixi.inventory(plain / "trees") == objects
        compare(workspace, cli, env, prefix / "bin/julia")
        pixi.check_inputs(workspace)
        assert pixi.inventory(prefix) == before
    assert pixi.inventory(trees) == objects

    codec_juliaup.check(root / "juliaup", cache, launcher, competitor, compare=compare)
    assert pixi.inventory(trees) == objects

    archive.rename(cache / "julia-archives-v1")
    codec_official.check(standalone, compare=compare)
    assert pixi.inventory(trees) == objects


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("launcher", type=Path)
    parser.add_argument("competitor", type=Path)
    args = parser.parse_args()
    with TemporaryDirectory() as tmp:
        check(Path(tmp).resolve(), args.launcher, args.competitor)
