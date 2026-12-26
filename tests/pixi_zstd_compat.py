"""Compare two locked Pixi builds with the native Zstd_jll 1.5.7+2 Artifact."""

from contextlib import ExitStack
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
from tempfile import TemporaryDirectory
import tomllib

from codec_zstd import EXAMPLE
from locked import ROOT, inputs, mirror_server
from pixi import inventory, pixi, readonly


FIXTURE = ROOT / "examples/pixi-zstd-reuse"
sys.path.insert(0, str(FIXTURE))
from verify import ARTIFACT, PACKAGES, UUID, WRAPPER


def objects():
    manifest = tomllib.loads((FIXTURE / "app/Manifest.toml").read_text())
    for entries in manifest["deps"].values():
        entry, = entries
        if "git-tree-sha1" in entry:
            yield f"/package/{entry['uuid']}/{entry['git-tree-sha1']}"
    yield f"/artifact/{ARTIFACT}"


def prepare(mirror):
    for path in objects():
        subprocess.run(["curl", "-fsSL", "--retry", "3", "--create-dirs", "-o",
                        mirror / path[1:], f"https://storage.julialang.net{path}"], check=True)


def install(workspace, env, source=FIXTURE):
    shutil.copytree(source, workspace, ignore=shutil.ignore_patterns(".pixi", ".julia", ".julia-reuse", "__pycache__"))
    config = workspace / ".pixi/config.toml"
    config.parent.mkdir()
    config.write_text("detached-environments = false\n")
    pixi(workspace, "install", "--locked", "--no-hard-links", "-e", "zstd", env=env)
    return workspace / ".pixi/envs/zstd"


def snapshot(workspace):
    return (inputs(workspace / "app"),
            {name: (workspace / name).read_bytes() for name in ("pixi.toml", "pixi.lock", ".pixi/config.toml")})


def compare_abi(root, native, candidate):
    for header in ("zstd.h", "zstd_errors.h", "zdict.h"):
        assert (native / "include" / header).read_bytes() == (candidate / "include" / header).read_bytes()
    probe = root / "abi"
    subprocess.run(["cc", "-std=c11", "-Wall", "-Wextra", "-Werror", "-I", native / "include",
                    ROOT / "tests/zstd_abi.c", "-L", native / "lib", "-lzstd", "-ldl", "-o", probe],
                   check=True)
    for origin in (native, candidate):
        lib = origin / "lib"
        dynamic = subprocess.check_output(["readelf", "-d", lib / "libzstd.so"], text=True)
        assert "(SONAME)" in dynamic and "[libzstd.so.1]" in dynamic
        assert set(re.findall(r"\(NEEDED\).*?\[(.*?)\]", dynamic)) == {"libpthread.so.0", "libc.so.6"}
        subprocess.run([probe, lib], env=dict(os.environ, LD_LIBRARY_PATH=str(lib)), check=True)


def compare(root, mirror):
    env = dict(os.environ, HOME=str(root), RGV_CACHE_DIR=str(root / "cache"),
               JULIA_DEPOT_PATH=str(root / "empty"), JULIA_PKG_OFFLINE="false", LC_ALL="C")
    workspace = root / "candidate"
    control = root / "control"
    candidate = install(workspace, env)
    assert snapshot(workspace)[0] == inputs(FIXTURE / "app")
    negative = install(control, env, EXAMPLE)
    assert (workspace / "app/Manifest.toml").read_bytes() == (control / "app/Manifest.toml").read_bytes()
    lock = (workspace / "pixi.lock").read_text()
    for package, digest in PACKAGES.items():
        assert f"/{package}.conda\n  sha256: {digest}\n" in lock
    rejected = json.loads((negative / "conda-meta/zstd-1.6.0-h5c3369b_0.json").read_bytes())
    assert rejected["sha256"] == "9be09472e95d66a2785b4cea74e7705b3da1e31202d5fcf6127aaa4d8557eb61"
    symbols = root / "native.exports"
    with ExitStack() as stack:
        for prefix in (candidate, negative):
            stack.enter_context(readonly(prefix))
        before = [(snapshot(w), inventory(p)) for w, p in ((workspace, candidate), (control, negative))]
        url, requests = stack.enter_context(mirror_server(mirror))
        env["JULIA_PKG_SERVER"] = url
        pixi(workspace, "run", "--as-is", "-e", "zstd", "python3", "verify.py", env=env)
        shutil.copyfile(FIXTURE / "verify.py", control / "verify.py")
        failure = subprocess.run(["pixi", "run", "--as-is", "-e", "zstd", "python3", "verify.py"],
                                 cwd=control, env=env, capture_output=True, text=True)
        assert failure.returncode and "unverified SHA-256" in failure.stderr, failure
        for mode, prefix in (("native", candidate), ("pixi", candidate), ("control", negative)):
            depot = root / "depots" / mode
            if mode != "native":
                directory = depot / "artifacts"
                directory.mkdir(parents=True)
                (directory / "Overrides.toml").write_text(f'[{UUID}]\nZstd = {json.dumps(str(prefix))}\n')
            cli = ["rgv", "--julia", prefix / "bin/julia", "--project", workspace / "app", "--depot", depot]
            env["CONDA_PREFIX"] = str(prefix)
            subprocess.run([*cli, "sync", "--locked"], env=env, check=True)
            if mode == "native":
                assert sorted(requests) == sorted(objects())
                assert f"/package/{UUID}/{WRAPPER}" in requests
                native = depot / "artifacts" / ARTIFACT
                compare_abi(root, native, candidate)
                exports = subprocess.check_output(["nm", "-D", "--defined-only", native / "lib/libzstd.so"],
                                                  text=True)
                names = sorted(line.split()[-1] for line in exports.splitlines())
                assert len(set(names)) == 189
                symbols.write_text("".join(f"{name}\n" for name in names))
            else:
                assert not requests, requests
            requests.clear()
            subprocess.run([*cli, "run", workspace / "app/check.jl", mode, symbols], env=env, check=True)
        assert before == [(snapshot(w), inventory(p)) for w, p in ((workspace, candidate), (control, negative))]


if __name__ == "__main__":
    with TemporaryDirectory() as tmp:
        root = Path(tmp).resolve()
        mirror = root / "mirror"
        prepare(mirror)
        compare(root, mirror)
