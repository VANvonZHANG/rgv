"""Install Julia from a locked project and print the executable for subsequent tests."""

import argparse
import hashlib
import json
from pathlib import Path
import shutil
import subprocess
from tempfile import TemporaryDirectory

from locked import COMMANDS, FIXTURE, OBJECTS, RGV, ZSTD_TREE, copy_project, inputs, mirror_server
from official_recovery import SHA256, SIZE
from runtime import juliaup


RELEASE = Path("1.12.7/x86_64-linux-gnu") / SHA256
SAVED = Path("julia-archives-v1") / RELEASE


def copy_portable(project, cache, destination):
    destination.mkdir()
    shutil.copytree(project, destination / "project")
    saved = destination / "cache" / SAVED
    saved.mkdir(parents=True)
    for name in ("archive.tar.gz", "metadata.json"):
        shutil.copyfile(cache / SAVED / name, saved / name)
    record, = json.loads((saved / "metadata.json").read_text())["1.12.7"]["files"]
    assert record["triplet"] == "x86_64-linux-gnu"
    assert (saved / "archive.tar.gz").stat().st_size == record["size"] == SIZE
    with (saved / "archive.tar.gz").open("rb") as archive:
        assert hashlib.file_digest(archive, "sha256").hexdigest() == record["sha256"] == SHA256
    for obj in OBJECTS:
        tree = Path("trees") / Path(obj).name
        shutil.copytree(cache / tree, destination / "cache" / tree, symlinks=True)


def check_selection(root, proxy, requests):
    env = dict(HOME=root, PATH="", RGV_CACHE_DIR=root / "cache", HTTPS_PROXY=proxy)

    def check(project, args, *details, contacts=0, **settings):
        before = inputs(project)
        requests.clear()
        result = subprocess.run([RGV, "--project", project, *args], env=env | settings,
                                text=True, capture_output=True, timeout=15)
        assert result.returncode == 1 and not result.stdout, result
        assert all(text in result.stderr for text in details), result
        assert requests == ["julialang-s3.julialang.org:443"] * contacts, (result, requests)
        assert inputs(project) == before

    project = root / "app"
    copy_project(project)
    install = ["julia", "install"]
    metadata = "official Julia release metadata"
    hint = "julia install VERSION"
    empty = root / "empty"
    empty.mkdir()
    check(empty, [*install, "1.12.7"], metadata, contacts=1)
    check(empty, install, hint)
    launcher = juliaup(root, root / "old", root / "new")
    run = ["run", project / "smoke.jl"]
    check(project, ["--julia", root / "missing", *run], "cannot locate Julia executable")
    check(project, ["--julia", launcher, "--channel", "absent", *run],
          "channel absent is not installed", JULIAUP_DEPOT_PATH=root)
    check(project, run, "missing Julia in Pixi environment", PIXI_ENVIRONMENT_NAME="absent",
          CONDA_PREFIX=root)

    toml = (FIXTURE / "Project.toml").read_text()
    lock = (FIXTURE / "Manifest.toml").read_text()
    member = project / "member"
    member.mkdir()
    (member / "Project.toml").write_text("")
    (project / "Project.toml").write_text(toml + '\n[workspace]\nprojects = ["member"]\n')
    check(member, install, "1.12.7", metadata, contacts=1)

    old = lock.replace("1.12.7", "1.12.6")
    other = lock.replace("1.12.7", "1.13.2").replace('"2.0"', '"2.1"')
    explicit = 'manifest = "custom.toml"\n' + toml
    for name, project_text, files, diagnostics in [
        ("missing", toml, {}, [hint]),
        ("no-version", toml, {"Manifest.toml": lock.replace('julia_version = "1.12.7"', "")}, [hint]),
        ("inexact", toml, {"Manifest.toml": lock.replace("1.12.7", "1.12")}, [hint]),
        ("mismatch", toml, {"Manifest-v1.13.toml": lock}, [hint]),
        ("ambiguous", toml, {"Manifest-v1.12.toml": lock, "Manifest-v1.13.toml": other},
         ["ambiguous", hint]),
        ("mixed", toml, {"Manifest.toml": lock, "Manifest-v1.13.toml": other}, ["ambiguous", hint]),
        ("patch-threshold", toml, {"Manifest.toml": lock,
                                   "Manifest-v1.10.toml": lock.replace("1.12.7", "1.10.8")},
         ["ambiguous", hint]),
        ("stale", toml + '\n[compat]\nZstd_jll = "1.5"\n', {"Manifest.toml": lock}, ["stale"]),
        ("incompatible", toml + '\n[compat]\njulia = "~1.13"\n', {"Manifest.toml": lock},
         ["[compat]", "1.12.7"]),
        ("missing-explicit", explicit, {"Manifest.toml": lock}, [hint, "custom.toml"]),
        ("explicit", explicit, {"custom.toml": old, "Manifest-v1.12.toml": lock}, []),
        ("ordinary", toml, {"JuliaManifest.toml": old, "Manifest.toml": lock}, []),
        ("app-manifest", toml, {"AppManifest.toml": old}, []),
        ("versioned", toml, {"Manifest.toml": lock, "Manifest-v1.12.toml": old}, []),
        ("julia-versioned", toml, {"Manifest-v1.12.toml": lock, "JuliaManifest-v1.12.toml": old}, []),
    ]:
        case = root / name
        case.mkdir()
        (case / "Project.toml").write_text(project_text)
        for filename, content in files.items():
            (case / filename).write_text(content)
        if diagnostics:
            check(case, install, *diagnostics)
        else:
            check(case, install, "1.12.6", metadata, contacts=1)


def install_and_run(root, mirror, cache, portable=None):
    project = root / "zstd"
    copy_project(project)
    before = inputs(project)
    cli = [RGV, "--project", project]
    initial = root / "online-cache" if portable else cache
    install = [*cli, "julia", "install", "--cache-dir", initial]
    if portable:
        install.append("--keep-archive")
    output = subprocess.check_output(install, env=dict(HOME=root, PATH=""), text=True, timeout=660)
    julia = Path(output.strip())
    assert julia.is_file() and julia == julia.resolve() and julia.is_relative_to(initial), output
    assert inputs(project) == before
    script = root / "check.jl"
    script.write_text('''@assert VERSION == v"1.12.7"
@assert realpath(Sys.BINDIR) == ARGS[1]
@assert realpath(Base.active_project()) == ARGS[2]
include(ARGS[3])
''')
    with mirror_server(mirror) as (url, requests):
        for command in COMMANDS:
            requests.clear()
            work = root / command
            prepare = portable is not None and command == "sync"
            env = dict(HOME=root, PATH="", JULIA_PKG_SERVER=url, JULIA_PKG_OFFLINE="false",
                       RGV_CACHE_DIR=initial if prepare else work / "cache")
            args = [*cli, "--depot", work / "depot"]
            if not prepare:
                args.extend(["--julia", julia])
            subprocess.run([*args, command, "--locked"], env=env, check=True, timeout=90)
            assert sorted(requests) == sorted(OBJECTS), requests
            assert inputs(project) == before
            output = subprocess.check_output([
                *args, "run", script, julia.parent, project / "Project.toml", project / "smoke.jl",
            ], env=env, text=True, timeout=120)
            assert f"Zstd tree: {ZSTD_TREE}" in output.splitlines(), output
            assert "Zstd version 10507; round trip matched all 256 bytes" in output, output
            assert inputs(project) == before
    if portable:
        assert julia == initial / "julia-v1" / RELEASE / "bin/julia"
        copy_portable(project, initial, portable)
        cache.mkdir(parents=True)
        shutil.move(initial / "julia-v1", cache / "julia-v1")
        return cache / julia.relative_to(initial)
    return julia


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("mirror", type=Path)
    parser.add_argument("cache", type=Path)
    parser.add_argument("--portable", type=Path, help="Copy the offline inputs to a new directory")
    args = parser.parse_args()
    with TemporaryDirectory() as tmp:
        root = Path(tmp).resolve()
        with mirror_server(root) as (proxy, requests):
            check_selection(root, proxy, requests)
        print(install_and_run(root, args.mirror, args.cache.resolve(), args.portable))
