"""Compare a full native update against Julia 1.13.5 Pkg from the same pinned lock."""

import os
import tomllib
from uuid import UUID

from locked import inputs, mirror_server, restore, restore_env
from manifest import INSTANTIATE, compare, generate, julia_run, run_writer
from manifest_publish import paused
from manifest_refresh import IDS, RESOLVE, deps, fixtures, project
from manifest_twins import archive


UPDATE = "using Pkg; Pkg.update(; update_registry=false, skip_writing_project=true)"
SMOKE = """
using Reader, Other, Pinned
@assert pkgversion(Reader) == pkgversion(Reader.CoreLib) == pkgversion(Other) == v"2.0.0"
@assert pkgversion(Reader.Shared) == v"1.0.0"
@assert pkgversion(Pinned) == v"1.0.0+1"
"""


def changes(result):
    return [line for line in result.stdout.splitlines() if line.startswith(("~ ", "+ ", "- "))]


def check_full(root, julia, binary, artifacts):
    mirror, registry = fixtures(root)
    reference, native = root / "pkg", root / "native"
    reference.mkdir()
    native.mkdir()
    baseline = reference / "Manifest.toml"
    lock = native / "Manifest-v1.13.toml"
    with mirror_server(mirror) as (url, requests):
        pkg_depot = root / "pkg-depot"
        (reference / "Project.toml").write_bytes(project(other="1", pinned="1"))
        julia_run(julia, reference, pkg_depot, INSTANTIATE + '\nPkg.pin("Pinned")', url, registry)
        config = project(reader="1,2")
        for directory in (reference, native):
            (directory / "Project.toml").write_bytes(config)
        julia_run(julia, reference, pkg_depot, RESOLVE, url, registry)
        prior = baseline.read_bytes()
        before = tomllib.loads(prior.decode())["deps"]
        moved = ("CoreLib", "Other", "Reader")
        assert all(before[name][0]["version"] == "1.0.0" for name in (*moved, "Shared"))
        pin = before["Pinned"][0]
        assert pin["pinned"] and pin["version"] == "1.0.0+1"
        lock.write_bytes(prior)
        (native / "Manifest.toml").write_bytes(b"unselected")
        julia_run(julia, reference, pkg_depot, UPDATE, url, registry)

        depot = root / "writer-depot"
        env = restore_env(root, url, julia)
        env.update(JULIA_DEPOT_PATH=str(depot), RUST_TEST_NOCAPTURE="1", RGV_TEST_UPGRADE_ALL="1")

        def unchanged(message, *, success=False, downloads=False, **settings):
            requests.clear()
            os.utime(lock, (1, 1))
            original = inputs(native)
            result = run_writer(binary, native, registry, dict(env, **settings))
            assert (result.returncode == 0) == success and message in result.stdout, result.stdout
            assert not changes(result) and not depot.exists(), result.stdout
            assert inputs(native) == original and lock.stat().st_mtime_ns == 1_000_000_000
            assert downloads or not requests, requests

        unchanged("either a named or a full upgrade", RGV_TEST_UPGRADE="Reader")
        (native / "Project.toml").write_bytes(project())
        unchanged("requires a current Manifest")
        (native / "Project.toml").write_bytes(config)
        lock.write_bytes(prior.replace(b'registries = "Refresh"', b'repo-url = "../repo"', 1))
        unchanged("cannot refresh path or Git dependencies")
        lock.write_bytes(prior)
        compat = registry / "Reader/Compat.toml"
        original = compat.read_bytes()
        compat.write_text('["1-2"]\nCoreLib = "3"\n')
        unchanged("Reader: incompatible locked dependency CoreLib")
        compat.write_bytes(original)

        versions = registry / "Other/Versions.toml"
        original = versions.read_text()
        trees = tomllib.loads(original)
        versions.write_text(original.replace(trees["2.0.0"]["git-tree-sha1"],
                                             trees["1.0.0"]["git-tree-sha1"]))
        unchanged("source version mismatch for Other", downloads=True)
        versions.write_text(original)
        unchanged("injected replace failure", downloads=True, RGV_TEST_FAIL="replace")

        restore("sync", native, root / "prior-depot", dict(env, RGV_CACHE_DIR=str(root / "prior-cache")))
        original = inputs(native)
        with paused(binary, native, registry, env, "staged") as proc:
            proc.kill()
            assert proc.wait(timeout=10) < 0
        assert lock.read_bytes() == prior and not depot.exists()
        assert list(native.glob(".rgv-manifest-*.tmp"))
        result = run_writer(binary, native, registry, env)
        assert result.returncode == 0, result.stdout
        assert changes(result) == [f"~ {name} [{IDS[name]}] 1.0.0 -> 2.0.0" for name in moved]
        actual = lock.read_bytes()
        assert inputs(native) == {**original, lock.relative_to(native): actual}
        assert not depot.exists()
        compare(baseline.read_bytes(), actual, artifacts / "full")
        after = tomllib.loads(actual.decode())["deps"]
        assert all(after[name][0]["version"] == "2.0.0" for name in moved)
        assert after["Shared"] == before["Shared"] and after["Pinned"] == [pin]
        unchanged("All packages are already up to date", success=True)
        lock.write_bytes(b"# local notes\n" + actual.replace(b" = ", b"  =  "))
        unchanged("All packages are already up to date", success=True, RGV_CACHE_DIR=str(root / "cold"))

        lock.write_bytes(actual)
        strict = root / "strict"
        restore("sync", native, strict, dict(env, RGV_CACHE_DIR=str(root / "strict-cache")))
        julia_run(julia, native, strict, SMOKE)
        print(f"full update matched Pkg, {len(actual)} bytes", flush=True)
        check_constraints(root / "constraints", binary, mirror, registry, env, prior)
        assert not depot.exists()


def check_constraints(root, binary, mirror, registry, env, prior):
    root.mkdir()
    codec = UUID(int=820)
    package = registry / "Codec_jll"
    package.mkdir()
    with (registry / "Registry.toml").open("a") as index:
        index.write(f'{codec} = {{name = "Codec_jll", path = "Codec_jll"}}\n')
    (package / "Package.toml").write_text(f'name = "Codec_jll"\nuuid = "{codec}"\n')

    def release(name, uuid, version, metadata="", *, yanked=False):
        source = root / "sources" / name / version
        (source / "src").mkdir(parents=True)
        (source / f"src/{name}.jl").write_text(f"module {name}\nend\n")
        (source / "Project.toml").write_text(
            f'name = "{name}"\nuuid = "{uuid}"\nversion = "{version}"\n' + metadata)
        tree = archive(source, mirror / "package" / str(uuid))
        with (registry / name / "Versions.toml").open("a") as versions:
            versions.write(f'["{version}"]\ngit-tree-sha1 = "{tree}"\n')
            if yanked:
                versions.write("yanked = true\n")

    release("Codec_jll", codec, "1.0.0+2")
    config = project().replace(b"[deps]\n", f'[deps]\nCodec_jll = "{codec}"\n'.encode())
    (root / "Project.toml").write_bytes(config)
    lock = root / "Manifest.toml"
    lock.write_bytes(prior)
    refresh = env.copy()
    del refresh["RGV_TEST_UPGRADE_ALL"]
    initial = generate(binary, root, registry, refresh)
    before = tomllib.loads(initial.decode())["deps"]

    release("Codec_jll", codec, "1.0.0+10")
    release("Codec_jll", codec, "1.0.0+11", yanked=True)
    (registry / "Other/Compat.toml").write_text('["2"]\njulia = "1.14"\n')
    result = run_writer(binary, root, registry, env)
    assert result.returncode == 0, result.stdout
    assert changes(result) == [f"~ Codec_jll [{codec}] 1.0.0+2 -> 1.0.0+10"], result.stdout
    built = tomllib.loads(lock.read_text())["deps"]
    assert built["Codec_jll"][0]["version"] == "1.0.0+10"
    assert built == {**before, "Codec_jll": built["Codec_jll"]}

    weak = deps(("Pinned", "Writer"))
    (registry / "Shared/WeakDeps.toml").write_text('["2-3"]\n' + weak)
    (registry / "Shared/WeakCompat.toml").write_text('["2"]\nPinned = "1"\n["3"]\nPinned = "2"\n')
    for version in ("2.0.0", "3.0.0"):
        release("Shared", IDS["Shared"], version, "[weakdeps]\n" + weak)

    result = run_writer(binary, root, registry, env)
    assert result.returncode == 0, result.stdout
    assert changes(result) == [f'~ Shared [{IDS["Shared"]}] 1.0.0 -> 2.0.0'], result.stdout
    after = tomllib.loads(lock.read_text())["deps"]
    assert after["Shared"][0]["version"] == "2.0.0"
    assert after == {**built, "Shared": after["Shared"]}
    assert "Writer" not in after
