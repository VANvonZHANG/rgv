"""Rebuild official Julia and run the relocated CodecZstd project offline."""

import os
from pathlib import Path
import shutil
import subprocess
from tempfile import TemporaryDirectory

from codec_zstd import EXAMPLE, blocked, prepare, replay
from locked import RGV, inputs
from official_manifest import RELEASE, SAVED


def prepare_portable(root):
    destination = root / "cache"
    destination.mkdir(parents=True)
    with TemporaryDirectory(dir=root.parent) as tmp:
        stage = Path(tmp).resolve()
        project = shutil.copytree(EXAMPLE / "app", stage / "app")
        before = inputs(project)
        cache = stage / "cache"
        env = dict(HOME=stage, PATH="", RGV_CACHE_DIR=cache)
        if "HTTPS_PROXY" in os.environ:
            env["HTTPS_PROXY"] = os.environ["HTTPS_PROXY"]
        installed = subprocess.check_output(
            [RGV, "--project", project, "julia", "install", "--keep-archive"],
            cwd=stage, env=env, text=True, timeout=660,
        )
        assert installed.strip() == str(cache / "julia-v1" / RELEASE / "bin/julia"), installed
        assert inputs(project) == before
        prepare(stage, env)
        assert inputs(project) == before
        project.rename(root / "app")
        for name in ("trees", "julia-archives-v1"):
            (cache / name).rename(destination / name)


def check(root, compare=replay):
    project, cache = root / "app", root / "cache"
    before = inputs(EXAMPLE / "app")
    assert inputs(project) == before
    assert not (cache / "julia-v1").exists()
    assert (cache / SAVED / "archive.tar.gz").is_file()
    assert (cache / SAVED / "metadata.json").is_file()
    env = dict(HOME=root, PATH="", RGV_CACHE_DIR=cache, HTTPS_PROXY="http://127.0.0.1:9")
    install = [RGV, "--project", project, "julia", "install"]
    blocked(install, root, env, status=1, control=True)
    assert not (cache / "julia-v1").exists()
    assert inputs(project) == before
    installed = blocked([*install, "--offline"], root, env)
    julia = cache / "julia-v1" / RELEASE / "bin/julia"
    assert installed.stdout.strip() == str(julia), installed
    assert julia.is_file() and julia.resolve() == julia
    assert inputs(project) == before
    compare(root, [RGV], env, julia)


if __name__ == "__main__":
    with TemporaryDirectory() as tmp:
        root = Path(tmp).resolve()
        prepare_portable(root)
        check(root)
