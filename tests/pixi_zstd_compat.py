"""Compare two locked Pixi builds with the native Zstd_jll 1.5.7+2 Artifact."""

import argparse
from contextlib import ExitStack
import hashlib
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
from verify import ARTIFACT, FILES, LINKS, PACKAGES, UUID, WRAPPER


RECORD = ROOT / "src/resolver/reuse/zstd.json"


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
    shutil.copytree(source, workspace, ignore=shutil.ignore_patterns(".pixi", ".julia", ".julia-reuse", ".rgv", "__pycache__"))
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
        soname, = re.findall(r"\(SONAME\).*?\[(.*?)\]", dynamic)
        needed = sorted(re.findall(r"\(NEEDED\).*?\[(.*?)\]", dynamic))
        assert soname == "libzstd.so.1" and needed == ["libc.so.6", "libpthread.so.0"]
        subprocess.run([probe, lib], env=dict(os.environ, LD_LIBRARY_PATH=str(lib)), check=True)
    command = subprocess.check_output(["readelf", "-d", candidate / "bin/zstd"], text=True)
    command_needed = sorted(re.findall(r"\(NEEDED\).*?\[(.*?)\]", command))
    assert command_needed == [*needed, "libz.so.1", "libzstd.so.1"]
    return dict(soname=soname, needed=needed, command_needed=command_needed)


def exports(prefix):
    output = subprocess.check_output(["nm", "-D", "--defined-only", prefix / "lib/libzstd.so"],
                                     text=True)
    return {line.split()[-1] for line in output.splitlines()}


def qualification(workspace, depot, prefix, evidence):
    deps = tomllib.loads((workspace / "app/Manifest.toml").read_text())["deps"]

    def package(name):
        entry, = deps[name]
        return dict(name=name, uuid=entry["uuid"], version=entry["version"], tree=entry["git-tree-sha1"])

    artifacts, = depot.glob("packages/Zstd_jll/*/Artifacts.toml")
    bindings = tomllib.loads(artifacts.read_text())["Zstd"]
    binding, = [b for b in bindings if b["git-tree-sha1"] == ARTIFACT]
    target = {key: binding[key] for key in ("os", "arch", "libc")}
    source = (artifacts.parent / "src/wrappers/x86_64-linux-gnu.jl").read_text()
    products = [dict(name=name, path=path, kind=kind) for kind, name, path in
                re.findall(r'@init_(\w+)_product\(\s*(\w+),\s*"([^"]+)"', source)]
    assert len(products) == 3 and {p["name"] for p in products} == {"libzstd", "zstd", "zstdmt"}

    meta = prefix / "conda-meta"
    pixi_info = json.loads((meta / "pixi").read_bytes())
    assert pixi_info["pixi_version"] == "0.86.0"
    packages = []
    for archive in sorted(PACKAGES):
        record = json.loads((meta / f"{archive}.json").read_bytes())
        packages.append({k: record[k] for k in ("name", "version", "build", "sha256", "depends")})
    files = []
    for relative in sorted(FILES.keys() | LINKS.keys()):
        path = prefix / relative
        owner, digest = FILES[str(path.resolve(strict=True).relative_to(prefix))]
        assert hashlib.sha256(path.read_bytes()).hexdigest() == digest
        entry = dict(path=relative, owner=owner, sha256=digest)
        if path.is_symlink():
            entry.update(kind="link", target=str(path.readlink()))
        else:
            entry.update(kind="executable" if relative.startswith("bin/") else "library")
        files.append(entry)

    return dict(schema=1, pixi=pixi_info["pixi_version"], target=target,
                artifact=dict(name="Zstd", tree=ARTIFACT), wrapper=package("Zstd_jll"),
                support=[package(name) for name in ("JLLWrappers", "Preferences", "TranscodingStreams")],
                consumers=[package("CodecZstd")], channel="https://conda.anaconda.org/conda-forge",
                subdir=pixi_info["resolved_platform"]["subdir"], packages=packages, files=files,
                products=products, evidence=evidence)


def compare(root, mirror):
    env = dict(os.environ, HOME=str(root), RGV_CACHE_DIR=str(root / "cache"),
               JULIA_DEPOT_PATH=str(root / "empty"), JULIA_PKG_OFFLINE="false", LC_ALL="C")
    workspace = root / "candidate"
    control = root / "control"
    candidate = install(workspace, env)
    expected = {Path(p.name): p.read_bytes() for p in (FIXTURE / "app").iterdir() if p.is_file()}
    assert snapshot(workspace)[0] == expected
    negative = install(control, env, EXAMPLE)
    assert (workspace / "app/Manifest.toml").read_bytes() == (control / "app/Manifest.toml").read_bytes()
    lock = (workspace / "pixi.lock").read_text()
    for package, digest in PACKAGES.items():
        assert f"/{package}.conda\n  sha256: {digest}\n" in lock
    rejected = json.loads((negative / "conda-meta/zstd-1.6.0-h5c3369b_0.json").read_bytes())
    assert (rejected["name"], rejected["version"], rejected["build"]) == ("zstd", "1.6.0", "h5c3369b_0")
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
                evidence = compare_abi(root, native, candidate)
                names = exports(native)
                assert len(names) == 189 and names <= exports(candidate)
                missing = sorted(names - exports(negative))
                assert missing == ["ZSTD_copyCCtx", "ZSTD_copyDCtx"]
                symbols.write_text("".join(f"{name}\n" for name in sorted(names)))
                evidence.update(source="tests/pixi_zstd_compat.py", symbols=len(names),
                                exports_sha256=hashlib.sha256(symbols.read_bytes()).hexdigest(),
                                rejected=dict(version=rejected["version"], build=rejected["build"],
                                              sha256=rejected["sha256"], missing=missing))
            else:
                assert not requests, requests
            requests.clear()
            output = subprocess.check_output([*cli, "run", workspace / "app/check.jl", mode, symbols],
                                             env=env, text=True)
            print(output, end="", flush=True)
            assert "CodecZstd, zstd and zstdmt matched all 256 bytes" in output.splitlines()
        from reuse_prefix import activation, traced
        active = activation(workspace, "zstd", dict(env, CONDA_PREFIX=str(candidate)))
        report = traced([shutil.which("rgv"), "--project", workspace / "app", "--depot", root / "empty",
                         "reuse", "inspect"], root, active)
        assert report.returncode == 0 and "native tree already available" in report.stdout, report
        assert "Potential downloads avoided: 0 unique trees" in report.stdout
        evidence["roundtrip_bytes"] = 256
        record = qualification(workspace, root / "depots/native", candidate, evidence)
        assert before == [(snapshot(w), inventory(p)) for w, p in ((workspace, candidate), (control, negative))]
        return record


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--emit", type=Path, help="Write a new candidate record for review")
    args = parser.parse_args()
    if not __debug__:
        parser.error("Qualification requires Python assertions")
    with TemporaryDirectory() as tmp:
        root = Path(tmp).resolve()
        mirror = root / "mirror"
        prepare(mirror)
        record = compare(root, mirror)
    data = (json.dumps(record, indent=2) + "\n").encode()
    if args.emit:
        with args.emit.open("xb") as stream:
            stream.write(data)
    else:
        assert RECORD.read_bytes() == data, "Zstd qualification changed. Run with --emit PATH and review the diff."
