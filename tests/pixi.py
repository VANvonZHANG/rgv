"""Replay the Pixi Zstd example with an empty Julia depot."""

import json
import os
from pathlib import Path
import shutil
import subprocess
from tempfile import TemporaryDirectory


EXAMPLE = Path(__file__).resolve().parents[1] / "examples/pixi-zstd"


def check(root):
    workspace = shutil.copytree(
        EXAMPLE, root / "workspace", ignore=shutil.ignore_patterns(".pixi", ".julia")
    )
    env = dict(os.environ, RGV_CACHE_DIR=str(root / "cache"))

    def pixi(*args, status=0):
        result = subprocess.run(["pixi", *args], cwd=workspace, env=env, text=True,
                                stdout=subprocess.PIPE, timeout=600)
        print(result.stdout, end="", flush=True)
        assert result.returncode == status, (args, result.returncode)
        return result.stdout.splitlines()

    pixi("install", "--locked", "-e", "zstd")
    run = ["run", "--as-is", "-e", "zstd"]
    prefix, = pixi(*run, "printenv", "CONDA_PREFIX")
    prefix = Path(prefix).resolve()
    depot = workspace / ".julia"
    assert not depot.exists() and not depot.is_relative_to(prefix)
    pixi(*run, "restore")

    codec, = depot.glob("packages/CodecZstd/*/src/CodecZstd.jl")
    library, = depot.glob("artifacts/*/lib/libzstd.so.1.5.7")
    for args, status in [(["two words", "sample"], 0), (["--exit", "23", "two words"], 23)]:
        lines = pixi(*run, "roundtrip", *args, status=status)
        assert f"Julia 1.12.7 at {prefix / 'bin'}" in lines
        assert f"Project {workspace / 'app/Project.toml'}" in lines
        assert f"CodecZstd 0.8.7 at {codec}" in lines
        assert f"Zstd 10507 at {library}" in lines
        assert "Round trip matched all 256 bytes" in lines
        assert f"ARGS = {json.dumps(args)}" in lines


if __name__ == "__main__":
    with TemporaryDirectory() as tmp:
        check(Path(tmp).resolve())
