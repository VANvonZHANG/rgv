"""Qualify the two Libiconv_jll products with a native reference and StringEncodings."""

import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
from tempfile import TemporaryDirectory
import tomllib
from unittest import TestCase

from locked import ROOT, inputs, mirror_server
from pixi import inventory, readonly
from pixi_zstd_compat import install, snapshot


PROJECT = ROOT / "tests/libiconv"
RECORD = ROOT / "src/resolver/reuse/libiconv.json"
ARTIFACT = "5acd766faaca59c3c1f3cfa67e2bf6dcf1e3e883"
LIBRARIES = {"libiconv": "2.7.0", "libcharset": "1.0.0"}
CHANNEL = "https://conda.anaconda.org/conda-forge"
ARCHIVES = {
    "julia-1.12.7-h192eb0c_0": "dc4b6ae4b0d2145447af968c802e59e826069e11a8dc4346504636228b4b8397",
    "libgcc-16.2.0-ha9f2e26_8": "95d27d2942f5fc6e381bfd5e3113476aa67e92a79f74c482685fb423cc114618",
    "libiconv-1.18-h0cb94f2_3": "f943117edb9cd4d9c61cc972eee5a34291dc55ea7a6e9e38da104995841cbcb6",
}


def installed(prefix):
    meta = prefix / "conda-meta"
    assert json.loads((meta / "pixi").read_bytes())["pixi_version"] == "0.86.0"
    lock = (prefix.parents[2] / "pixi.lock").read_text()
    records = [json.loads(file.read_bytes()) for file in meta.glob("*.json")]
    packages = []
    for archive, digest in ARCHIVES.items():
        name, version, build = archive.split("-")
        record, = [r for r in records if r["name"] == name]
        url = f"{CHANNEL}/linux-64/{archive}.conda"
        assert f"- conda: {url}\n  sha256: {digest}\n" in lock
        assert (record["version"], record["build"]) == (version, build), f"wrong build for {name}"
        assert record["url"] == url and record["sha256"] == digest and record["subdir"] == "linux-64"
        packages.append({key: record[key] for key in ("name", "version", "build", "sha256", "depends")})

    files = []
    paths = {"bin/julia": "julia", "lib/libgcc_s.so.1": "libgcc"}
    for name, version in LIBRARIES.items():
        for suffix in ("", "." + version[0], "." + version):
            paths[f"lib/{name}.so{suffix}"] = "libiconv"
    for relative, owner in paths.items():
        path = prefix / relative
        assert path.parent.resolve() == path.parent and path.is_file(), f"missing {relative}"
        owners = [r["name"] for r in records if relative in r["files"]]
        assert owners == [owner], (relative, owners)
        (package, data), = [(r["name"], entry) for r in records for entry in r["paths_data"]["paths"]
                            if entry["_path"] == relative]
        assert package == owner and "prefix_placeholder" not in data
        file = dict(path=relative, owner=owner, sha256=data["sha256"])
        if path.is_symlink():
            target = str(path.readlink())
            assert data["path_type"] == "softlink" and target == path.resolve().name
            assert path.resolve().relative_to(prefix).as_posix() in paths
            file.update(kind="link", target=target)
        else:
            assert data["path_type"] == "hardlink"
            file.update(kind="executable" if owner == "julia" else "library")
        assert hashlib.sha256(path.read_bytes()).hexdigest() == data["sha256"]
        files.append(file)
    return packages, files


def controls(root, prefix, files):
    copy = root / ".pixi/envs/zstd"
    (copy / "conda-meta").mkdir(parents=True)
    for path in (prefix / "conda-meta").glob("*.json"):
        shutil.copyfile(path, copy / "conda-meta" / path.name)
    shutil.copyfile(prefix / "conda-meta/pixi", copy / "conda-meta/pixi")
    shutil.copyfile(prefix.parents[2] / "pixi.lock", root / "pixi.lock")
    (copy / "bin").mkdir()
    (copy / "lib").mkdir()
    for file in files:
        path = file["path"]
        shutil.copyfile(prefix / path, copy / path, follow_symlinks=False)
    installed(copy)
    missing = copy / "lib/libcharset.so"
    saved = missing.rename(root / "held")
    with TestCase().assertRaisesRegex(AssertionError, "missing lib/libcharset.so"):
        installed(copy)
    saved.rename(missing)
    meta, = (copy / "conda-meta").glob("libiconv-*.json")
    record = json.loads(meta.read_bytes())
    meta.write_text(json.dumps(dict(record, build="other")))
    with TestCase().assertRaisesRegex(AssertionError, "wrong build for libiconv"):
        installed(copy)
    meta.write_text(json.dumps(record))
    installed(copy)


def readelf(option, path):
    return subprocess.check_output(["readelf", "-W", option, path], text=True, env=dict(os.environ, LC_ALL="C"))


def dynamic(path):
    entries = readelf("-d", path)
    return {tag: sorted(re.findall(rf"\({tag}\).*?\[(.*?)\]", entries))
            for tag in ("SONAME", "NEEDED", "RPATH", "RUNPATH")}


def symbols(path):
    exports, versions = {}, set()
    for line in readelf("--dyn-syms", path).splitlines():
        fields = line.split()
        if len(fields) < 8 or not fields[0].rstrip(":").isdigit() or fields[4] == "LOCAL":
            continue
        _, value, size, kind, bind, visibility, index, name = fields[:8]
        if index == "UND":
            if "@" in name:
                versions.add(name.split("@")[1])
            continue
        assert bind == "GLOBAL" and visibility == "DEFAULT" and name not in exports
        exports[name] = (kind, int(size) if kind != "FUNC" else None, int(value, 16), int(index))
    return exports, sorted(versions)


def compare_library(native, prefix, name, version):
    relative = f"lib/{name}.so"
    soname = f"{name}.so.{version[0]}"
    tags = dict(SONAME=[soname], NEEDED=["libc.so.6"], RPATH=[], RUNPATH=[])
    assert dynamic(native / relative) == tags
    assert dynamic(prefix / relative) == dict(tags, RPATH=["$ORIGIN/."])
    reference, native_versions = symbols(native / relative)
    candidate, versions = symbols(prefix / relative)
    assert native_versions == ["GLIBC_2.2.5"]
    assert versions == (["GLIBC_2.14", "GLIBC_2.2.5", "GLIBC_2.4"] if name == "libiconv" else native_versions)
    sections = {}
    for line in readelf("-S", native / relative).splitlines():
        match = re.search(r"\[\s*(\d+)\]\s+(\.data|\.bss)\s+\w+\s+(\w+)\s+\w+\s+(\w+)", line)
        if match:
            index, section, address, size = match.groups()
            sections[section] = (int(index), int(address, 16) + int(size, 16))
    data, data_end = sections[".data"]
    bss, bss_end = sections[".bss"]
    assert reference.pop("__bss_start") == ("NOTYPE", 0, data_end, bss)
    assert reference.pop("_edata") == ("NOTYPE", 0, data_end, data)
    assert reference.pop("_end") == ("NOTYPE", 0, bss_end, bss)
    assert reference.keys() == candidate.keys()
    for symbol, definition in reference.items():
        assert candidate[symbol][:2] == definition[:2], symbol
    if name == "libiconv":
        assert candidate["_libiconv_version"][:2] == ("OBJECT", 4)
    return dict(soname=soname, exports=sorted(reference), glibc=versions)


def compare_abi(root, native, prefix):
    for header in ("iconv.h", "libcharset.h", "localcharset.h"):
        assert (native / "include" / header).read_bytes() == (prefix / "include" / header).read_bytes()
    assert dynamic(native / "bin/iconv") == dict(SONAME=[], NEEDED=["libc.so.6", "libiconv.so.2"],
                                                RPATH=[], RUNPATH=["$ORIGIN/../lib"])
    assert not (prefix / "bin/iconv").exists()
    libraries = [compare_library(native, prefix, name, version) for name, version in LIBRARIES.items()]
    probe = root / "abi"
    subprocess.run(["cc", "-std=c11", "-fPIC", "-Wall", "-Wextra", "-Werror", "-I", native / "include",
                    PROJECT / "abi.c", "-L", native / "lib", "-lcharset", "-liconv", "-ldl", "-o", probe],
                   check=True)
    for provider in (native, prefix):
        lib = provider / "lib"
        subprocess.run([probe, *[lib / f"{name}.so.{version}" for name, version in LIBRARIES.items()]],
                       env=dict(os.environ, LD_LIBRARY_PATH=str(lib)), check=True)
    return libraries


def compare(root):
    env = dict(os.environ, HOME=str(root), JULIA_DEPOT_PATH=str(root / "empty"),
               RGV_CACHE_DIR=str(root / "cache"), LC_ALL="C", JULIA_PKG_OFFLINE="false")
    assert not any(env.get(key) for key in ("LD_PRELOAD", "LD_LIBRARY_PATH", "LD_AUDIT"))
    workspace = root / "workspace"
    prefix = install(workspace, env)
    env["CONDA_PREFIX"] = str(prefix)
    deps = tomllib.loads((PROJECT / "Manifest.toml").read_text())["deps"]

    def package(name):
        entry, = deps[name]
        return dict(name=name, uuid=entry["uuid"], version=entry["version"], tree=entry["git-tree-sha1"])

    mirror = root / "mirror"
    paths = [f"/artifact/{ARTIFACT}"]
    for entries in deps.values():
        entry, = entries
        if "git-tree-sha1" in entry:
            paths.append(f"/package/{entry['uuid']}/{entry['git-tree-sha1']}")
    for path in paths:
        subprocess.run(["curl", "-fsSL", "--retry", "3", "--create-dirs", "-o",
                        mirror / path[1:], f"https://storage.julialang.net{path}"], check=True)
    native = root / "native/artifacts" / ARTIFACT
    with readonly(prefix), mirror_server(mirror) as (url, requests):
        env["JULIA_PKG_SERVER"] = url
        before = snapshot(workspace), inventory(prefix)
        packages, files = installed(prefix)
        controls(root / "controls", prefix, files)
        for mode in ("native", "pixi", "mixed"):
            project = root / f"app-{mode}"
            project.mkdir()
            for name in ("Manifest.toml", "Project.toml"):
                shutil.copyfile(PROJECT / name, project / name)
            depot = root / mode
            if mode != "native":
                directory = depot / "artifacts"
                directory.mkdir(parents=True)
                (directory / "Overrides.toml").write_text(f'{ARTIFACT} = {json.dumps(str(prefix))}\n')
            if mode == "mixed":
                preference = json.dumps(str(native / "lib/libiconv.so"))
                (project / "LocalPreferences.toml").write_text(f"[Libiconv_jll]\nlibiconv_path = {preference}\n")
            original = inputs(project)
            cli = ["rgv", "--julia", prefix / "bin/julia", "--project", project, "--depot", depot]
            subprocess.run([*cli, "sync", "--locked"], env=env, check=True)
            if mode == "native":
                assert sorted(requests) == sorted(paths), requests
                libraries = compare_abi(root, native, prefix)
                wrapper, = depot.glob("packages/Libiconv_jll/*/src/wrappers/x86_64-linux-gnu.jl")
                products = [dict(name=name, path=path, kind=kind) for kind, name, path in
                            re.findall(r'@init_(\w+)_product\(\s*(\w+),\s*"([^"]+)"', wrapper.read_text())]
                assert len(products) == 2 and {p["name"] for p in products} == LIBRARIES.keys()
                for product in products:
                    assert product["kind"] == "library" and product["path"] == f"lib/{product['name']}.so"
            else:
                assert not requests and not (depot / "artifacts" / ARTIFACT).exists()
            requests.clear()
            provider = native if mode == "native" else prefix
            result = subprocess.run([*cli, "run", PROJECT / "check.jl", provider],
                                    env=env, text=True, capture_output=True)
            print(mode, result.stdout, flush=True)
            assert "StringEncodings matched all conversions and error cases" in result.stdout, result.stderr
            if mode == "mixed":
                assert result.returncode and "unexpected libiconv origin" in result.stderr, result
                assert f"libcharset {prefix}/lib/libcharset.so.1.0.0" in result.stdout
                assert f"libiconv {native}/lib/libiconv.so.2.7.0" in result.stdout
            else:
                assert result.returncode == 0, result.stderr
            assert not requests and original == inputs(project)
        assert before == (snapshot(workspace), inventory(prefix))
    evidence = dict(source="tests/pixi_libiconv.py", libraries=libraries, needed=["libc.so.6"],
                    rpath="$ORIGIN/.", linker_boundaries=["__bss_start", "_edata", "_end"],
                    encodings=["GB18030", "BIG5", "ISO-8859-1", "UTF-16LE", "SHIFT_JIS"],
                    rejected=["mixed origins", "missing libcharset", "wrong build"])
    return dict(schema=1, pixi="0.86.0", target=dict(os="linux", arch="x86_64", libc="glibc"),
                artifact=dict(name="Libiconv", tree=ARTIFACT), wrapper=package("Libiconv_jll"),
                support=[package("JLLWrappers"), package("Preferences")],
                consumers=[package("StringEncodings")], channel=CHANNEL, subdir="linux-64",
                packages=packages, files=files, products=products, evidence=evidence)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--emit", type=Path, help="Write a candidate record for review")
    args = parser.parse_args()
    if not __debug__:
        parser.error("Qualification requires Python assertions")
    with TemporaryDirectory() as tmp:
        record = compare(Path(tmp).resolve())
    data = (json.dumps(record, indent=2) + "\n").encode()
    if args.emit:
        with args.emit.open("xb") as stream:
            stream.write(data)
    else:
        assert RECORD.read_bytes() == data, "Libiconv qualification changed. Run with --emit PATH and review the diff."
