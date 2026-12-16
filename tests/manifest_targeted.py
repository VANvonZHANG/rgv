"""Upgrade Reader from the same current Manifest used by the Other test."""

import os
import shutil
import tomllib

from locked import inputs, restore, restore_env
from manifest import compare, julia_run, run_writer
from manifest_refresh import IDS, deps, project, update
from manifest_twins import archive


def extended_registry(root, registry):
    extra = shutil.copytree(registry, root / "registry")

    def release(name, version, metadata=""):
        source = root / "sources" / name / version
        (source / "src").mkdir(parents=True)
        header = f'name = "{name}"\nuuid = "{IDS[name]}"\nversion = "{version}"\n'
        (source / "Project.toml").write_text(header + metadata)
        (source / f"src/{name}.jl").write_text(f"module {name}\nend\n")
        tree = archive(source, root.parent / "mirror/package" / str(IDS[name]))
        with (extra / name / "Versions.toml").open("a") as file:
            file.write(f'["{version}"]\ngit-tree-sha1 = "{tree}"\n')

    release("Shared", "2.0.0")
    shared, weak = deps(["Shared"]), deps(["Writer"])
    for version in ("2.1.0", "2.2.0"):
        release("CoreLib", version, f"[deps]\n{shared}[weakdeps]\n{weak}")
    (extra / "CoreLib/Deps.toml").write_text('["2.1-2"]\n' + shared)
    (extra / "CoreLib/WeakDeps.toml").write_text('["2.1-2"]\n' + weak)
    (extra / "CoreLib/Compat.toml").write_text('["2.2"]\nShared = "2"\n')
    release("Reader", "2.1.0", "[deps]\n" + deps(["CoreLib", "Shared", "Pinned"]))
    with (extra / "Reader/Deps.toml").open("a") as file:
        file.write('["2.1"]\n' + deps(["Pinned"]))
    with (extra / "Reader/Compat.toml").open("a") as file:
        file.write('["2.1"]\nPinned = "2"\n')
    return extra


def check_targeted(root, julia, binary, artifacts, registry, current, url, requests):
    reference, native = root / "pkg", root / "native"
    config = project(reader="1,2")
    for directory in (reference, native):
        directory.mkdir(parents=True)
        (directory / "Project.toml").write_bytes(config)
        (directory / "Manifest.toml").write_bytes(current)
    lock = native / "Manifest.toml"
    before = tomllib.loads(current.decode())["deps"]
    ordinary = ("Reader", "CoreLib", "Other", "Shared")
    assert all(before[name][0]["version"] == "1.0.0" for name in ordinary)
    assert before["Pinned"][0]["pinned"] and before["Pinned"][0]["version"] == "1.0.0+1"
    env = restore_env(root, url, julia)
    depot = root / "writer-depot"
    env.update(JULIA_DEPOT_PATH=str(depot), RUST_TEST_NOCAPTURE="1", RGV_TEST_UPGRADE="Reader")

    def upgrade(snapshot, core):
        result = run_writer(binary, native, snapshot, env)
        assert result.returncode == 0, result.stdout
        actual = lock.read_bytes()
        after = tomllib.loads(actual.decode())["deps"]
        assert after == {**before, "Reader": after["Reader"], "CoreLib": after["CoreLib"]}
        assert after["Reader"][0]["version"] == "2.0.0" and after["CoreLib"][0]["version"] == core
        changes = [line for line in result.stdout.splitlines() if line.startswith(("~ ", "+ ", "- "))]
        assert changes == [
            f'~ {name} [{IDS[name]}] 1.0.0 -> {after[name][0]["version"]}'
            for name in ("CoreLib", "Reader")
        ], result.stdout
        assert (native / "Project.toml").read_bytes() == config and not depot.exists()
        return actual

    def unchanged(snapshot, *details, fails=True, settings=env):
        requests.clear()
        os.utime(lock, (1, 1))
        original = inputs(native)
        result = run_writer(binary, native, snapshot, settings)
        assert (result.returncode != 0) == fails, result.stdout
        assert all(detail in result.stdout for detail in details), result.stdout
        assert "~ " not in result.stdout and not requests and not depot.exists(), result.stdout
        assert inputs(native) == original and lock.stat().st_mtime_ns == 1_000_000_000
        return result.stdout

    def load(major, case):
        strict = root / f"strict-{case}"
        restore("sync", native, strict, dict(env, RGV_CACHE_DIR=str(root / f"cache-{case}")))
        julia_run(julia, native, strict, 'using Reader, Other, Pinned\n'
                  f'@assert pkgversion(Reader) == pkgversion(Reader.CoreLib) == v"{major}.0.0"\n'
                  '@assert pkgversion(Other) == pkgversion(Reader.Shared) == v"1.0.0"\n'
                  '@assert pkgversion(Pinned) == v"1.0.0+1"')

    actual = upgrade(registry, "2.0.0")
    julia_run(julia, reference, root / "pkg-depot", update("Reader"), url, registry)
    compare((reference / "Manifest.toml").read_bytes(), actual, artifacts / "targeted")
    load(2, "upgraded")
    unchanged(registry, "Reader is already up to date", fails=False)
    print(f"upgrade Reader matched Pkg, {len(actual)} bytes", flush=True)

    lock.write_bytes(current.replace(b"[[deps.CoreLib]]", b"[[deps.CoreLib]]\npinned = true"))
    message = unchanged(registry, "pin blocks", "Reader", "2.0.0", "CoreLib", str(IDS["CoreLib"]),
                        "pinned to 1.0.0")
    assert "no compatible dependency resolution" not in message, message
    load(1, "pinned")

    (native / "Project.toml").write_bytes(project(reader="2"))
    refresh = env.copy()
    del refresh["RGV_TEST_UPGRADE"]
    message = unchanged(registry, "no compatible dependency resolution", "Reader", "CoreLib",
                        "pinned to 1.0.0", settings=refresh)
    assert "pin blocks upgrading" not in message, message
    (native / "Project.toml").write_bytes(config)
    load(1, "unsatisfiable")

    lock.write_bytes(current)
    incompatible = shutil.copytree(registry, root / "incompatible")
    with (incompatible / "Reader/Compat.toml").open("a") as file:
        file.write('julia = "2"\n')
    unchanged(incompatible, "Reader is already up to date", fails=False)

    extra = extended_registry(root, registry)
    extended = upgrade(extra, "2.1.0")
    assert "Writer" in tomllib.loads(extended.decode())["deps"]["CoreLib"][0]["weakdeps"]
    lock.write_bytes(current)
    (extra / "Writer/Versions.toml").write_text("invalid")
    unchanged(extra, "Writer/Versions.toml", "TOML")
    load(1, "metadata")
