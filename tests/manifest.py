"""Compare native Manifest 2.1 bytes with Julia 1.13.5 Pkg and restore both locks."""

import argparse
import difflib
import hashlib
import os
from pathlib import Path
import subprocess
from tempfile import TemporaryDirectory

import manifest_extensions as extensions
import manifest_twins
from locked import FIXTURE, RGV, ROOT, inputs, mirror_server, restore, restore_env
from solvers import build_tests


ZSTD = """
using Zstd_jll
data = collect(UInt8(0):UInt8(255))
compressed = read(pipeline(`$(Zstd_jll.zstd()) -q -c`, stdin=IOBuffer(data)))
@assert read(pipeline(`$(Zstd_jll.zstd()) -q -d -c`, stdin=IOBuffer(compressed))) == data
println("Zstd round trip matched all 256 bytes")
"""
WRAPPERS = b'JLLWrappers = "692b3bcd-3c85-4b1f-b108-f13ce0eb3210"\n'
INSTANTIATE = "using Pkg; Pkg.instantiate(; update_registry=false, allow_autoprecomp=false)"


def compare(reference, actual, artifacts):
    if reference == actual:
        return
    artifacts.mkdir(parents=True, exist_ok=True)
    (artifacts / "pkg.toml").write_bytes(reference)
    (artifacts / "rgv.toml").write_bytes(actual)
    diff = b"".join(difflib.diff_bytes(
        difflib.unified_diff, reference.splitlines(True), actual.splitlines(True),
        fromfile=b"pkg.toml", tofile=b"rgv.toml",
    ))
    (artifacts / "manifest.diff").write_bytes(diff)
    raise AssertionError(f"Manifest mismatch in {artifacts}\n{diff.decode(errors='replace')}")


def julia_run(julia, project, depot, code, url="", registry=None):
    depots = [str(depot)]
    if registry:
        depots.append(str(registry.parents[1]))
    env = dict(os.environ, JULIA_DEPOT_PATH=os.pathsep.join(depots) + os.pathsep,
               JULIA_LOAD_PATH="@:@stdlib", JULIA_PKG_SERVER=url, JULIA_PKG_OFFLINE="false",
               JULIA_PKG_PRECOMPILE_AUTO="0")
    subprocess.run([julia, "--startup-file=no", "--compiled-modules=existing", "--compile=min",
                    "-O0", f"--project={project}", "-e", code], env=env, check=True, timeout=180)


def fault_writer(binary, registry, env, command, **fault):
    settings = dict(env, RGV_TEST_REGISTRY=str(registry), **fault)
    if command == ("update",):
        settings["RGV_TEST_UPGRADE_ALL"] = "1"
    elif command:
        settings["RGV_TEST_UPGRADE"] = command[1]
    return [binary, "--ignored", "--exact", "resolver::manifest::tests::generate", "--nocapture"], settings


def run_writer(binary, project, registry, env, *command, fail=None):
    if fail:
        args, env = fault_writer(binary, registry, env, command, RGV_TEST_FAIL=fail)
    else:
        args = [RGV.resolve(), "--julia", env["JULIA"], *(command or ("lock",)), "--registry", registry]
    result = subprocess.run(args, cwd=project, env=env, stdout=subprocess.PIPE,
                            stderr=subprocess.STDOUT, text=True, timeout=120)
    assert not Path(env["JULIA_LOG"]).exists(), "native writer launched Julia"
    return result


def generate(binary, project, registry, env):
    result = run_writer(binary, project, registry, env)
    assert result.returncode == 0, result.stdout
    return (project / "Manifest.toml").read_bytes()


def check_case(root, julia, binary, mirror, registry, project, smoke, artifacts, expected_ids=None):
    reference, native, repeat = (root / name for name in ("pkg", "rgv", "repeat"))
    for directory in (reference, native, repeat):
        directory.mkdir(parents=True)
        (directory / "Project.toml").write_bytes(project)
    with mirror_server(mirror) as (url, requests):
        env = restore_env(root, url, julia)
        env["JULIA_DEPOT_PATH"] = str(root / "writer-depot")
        actual = generate(binary, native, registry, env)
        repeated = generate(binary, repeat, registry, env)
        assert all(path.startswith("/package/") for path in requests), requests
        if expected_ids is not None:
            assert {path.split("/")[2] for path in requests} == expected_ids, requests
        julia_run(julia, reference, root / "pkg-depot", INSTANTIATE, url, registry)
        expected = (reference / "Manifest.toml").read_bytes()
        assert b'manifest_format = "2.1"' in expected
        compare(expected, actual, artifacts / root.name)
        compare(expected, repeated, artifacts / root.name)
        requests.clear()
        reused = generate(binary, native, registry, env)
        assert reused == actual and not requests, requests
        print(f"{root.name} matched Pkg twice, {len(expected)} bytes", flush=True)
        for directory in (reference, native, repeat):
            assert inputs(directory) == {Path("Project.toml"): project, Path("Manifest.toml"): expected}
        for directory in (reference, native):
            depot = root / f"restore-{directory.name}"
            requests.clear()
            cache = root / f"cache-{directory.name}"
            restore("sync", directory, depot, dict(env, RGV_CACHE_DIR=str(cache)))
            assert all(path.startswith("/package/") for path in requests), requests
            julia_run(julia, directory, depot, smoke)
        before = inputs(native)
        depot = root / "pkg-restore"
        julia_run(julia, native, depot, INSTANTIATE, url, registry)
        julia_run(julia, native, depot, smoke)
        assert before == inputs(native), "Pkg changed the native lock"


def check_extensions(root, julia, binary, artifacts):
    mirror, registry = extensions.fixtures(root / "optional")
    pkg = b'[deps]\nPkg = "44cfe95a-1eb2-52ea-b672-e2afdf69b78f"\n'
    check_case(root / "stdlib", julia, binary, mirror, registry, pkg, "using Pkg", artifacts, set())
    for count, name in enumerate(("absent", "partial", "complete"), 1):
        expected = {str(extensions.IDS[n]) for n in extensions.NAMES[:count]}
        check_case(root / name, julia, binary, mirror, registry, *extensions.case(count),
                   artifacts, expected)

    conflict = root / "conflict"
    conflict.mkdir()
    prior = (root / "absent/rgv/Manifest.toml").read_bytes()
    (conflict / "Manifest.toml").write_bytes(prior)
    project, _ = extensions.case(2)
    (conflict / "Project.toml").write_bytes(project)
    (registry / "Palette/WeakCompat.toml").write_text('["1"]\nInk = "2"\n')
    before = inputs(conflict)
    with mirror_server(mirror) as (url, requests):
        env = restore_env(conflict.parent / "conflict-runtime", url, julia)
        result = run_writer(binary, conflict, registry, env)
        assert result.returncode != 0 and "no compatible dependency resolution" in result.stdout, result
        assert inputs(conflict) == before and not requests, requests


def general(root, mirror):
    inventory = (FIXTURE / "objects.sha256").read_text().splitlines()
    digest, name = next(line.split() for line in inventory if "  registry/" in line)
    archive = mirror / name
    assert hashlib.sha256(archive.read_bytes()).hexdigest() == digest
    registry = root / "fixture/registries/General"
    registry.mkdir(parents=True)
    subprocess.run(["tar", "-xf", archive, "-C", registry], check=True)
    return registry


def main():
    from manifest_full import check_full
    from manifest_publish import check_publish
    from manifest_refresh import check_refresh
    from manifest_scope import check_scope

    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("mirror", type=Path)
    parser.add_argument("--julia", default=os.environ.get("JULIA", "julia"))
    args = parser.parse_args()
    julia = Path(subprocess.check_output([
        args.julia, "--startup-file=no", "-e",
        '@assert VERSION == v"1.13.5"; print(joinpath(Sys.BINDIR, Base.julia_exename()))',
    ], text=True))
    binary = build_tests(release=False)
    artifacts = ROOT / "target/manifest-diffs"
    with TemporaryDirectory() as tmp:
        root = Path(tmp).resolve()
        try:
            compare(b"# A\n", b"# A \n", root / "negative")
        except AssertionError:
            assert (root / "negative/manifest.diff").stat().st_size
        else:
            raise AssertionError("byte comparison accepted a one-byte mutation")
        mirror = args.mirror.resolve()
        registry = general(root, mirror)
        zstd = (FIXTURE / "Project.toml").read_bytes()
        check_case(root / "bundled", julia, binary, mirror, registry, zstd, ZSTD, artifacts)
        check_case(root / "registered", julia, binary, mirror, registry, zstd + WRAPPERS,
                   "using JLLWrappers\n" + ZSTD, artifacts)
        check_extensions(root, julia, binary, artifacts)
        for other in ("Other", "ZOther"):
            check_scope(root / other, julia, binary, other)
        check_refresh(root / "refresh", julia, binary, artifacts)
        check_full(root / "full", julia, binary, artifacts)
        check_publish(root / "publish", julia, binary, artifacts)
        twins = root / "twins"
        twins.mkdir()
        check_case(twins, julia, binary, *manifest_twins.fixtures(twins), artifacts)


if __name__ == "__main__":
    main()
