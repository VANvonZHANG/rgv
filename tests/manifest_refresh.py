"""Refresh an existing Manifest beside an independent Julia 1.13.5 Pkg project."""

import os
import tomllib
from uuid import UUID

from locked import inputs, mirror_server, restore, restore_env
from manifest import INSTANTIATE, compare, generate, julia_run, run_writer
from manifest_twins import archive


NAMES = ("Reader", "CoreLib", "Writer", "Pinned", "Other", "Shared")
IDS = {name: UUID(int=i) for i, name in enumerate(NAMES, 800)}
DEPS = {"Reader": ("CoreLib", "Shared"), "Writer": ("Shared",)}
RESOLVE = "using Pkg; Pkg.resolve(; skip_writing_project=true)"


def update(name):
    return (f'using Pkg; Pkg.update("{name}"; preserve=Pkg.PRESERVE_DIRECT, '
            'update_registry=false, skip_writing_project=true)')


def deps(names):
    return "".join(f'{name} = "{IDS[name]}"\n' for name in names)


def fixtures(root):
    mirror = root / "mirror"
    registry = root / "fixture/registries/Refresh"
    registry.mkdir(parents=True)
    rid = UUID(int=880)
    index = f'name = "Refresh"\nuuid = "{rid}"\n[packages]\n'
    for name, uuid in IDS.items():
        index += f'{uuid} = {{name = "{name}", path = "{name}"}}\n'
        package = registry / name
        package.mkdir()
        header = f'name = "{name}"\nuuid = "{uuid}"\n'
        (package / "Package.toml").write_text(header + 'repo = "file:///unused"\n')
        links = DEPS.get(name, ())
        if links:
            (package / "Deps.toml").write_text('["1-2"]\n' + deps(links))
        if name == "Reader":
            (package / "Compat.toml").write_text('["1"]\nCoreLib = "1"\n["2"]\nCoreLib = "2"\n')
        versions = ""
        for major in (1, 2) if name != "Shared" else (1,):
            version = f"{major}.0.0" + ("+1" if name == "Pinned" else "")
            source = root / "sources" / name / version
            (source / "src").mkdir(parents=True)
            project = header + f'version = "{version}"\n[deps]\n' + deps(links)
            (source / "Project.toml").write_text(project)
            imports = "".join(f"import {dep}\n" for dep in links)
            (source / f"src/{name}.jl").write_text(f"module {name}\n{imports}end\n")
            tree = archive(source, mirror / "package" / str(uuid))
            versions += f'["{version}"]\ngit-tree-sha1 = "{tree}"\n'
        (package / "Versions.toml").write_text(versions)
    (registry / "Registry.toml").write_text(index)
    tree = archive(registry, mirror / "registry" / str(rid))
    (mirror / "registries").write_text(f"/registry/{rid}/{tree}\n")
    return mirror, registry


def project(reader="1", other="1,2", pinned="1,2", writer=False):
    direct = ["Reader", "Other", "Pinned"]
    if writer:
        direct.append("Writer")
    return (f'[deps]\n{deps(direct)}[compat]\nReader = "{reader}"\n'
            f'Other = "{other}"\nPinned = "{pinned}"\n').encode()


def check_upgrade(root, julia, binary, artifacts, registry, prior, url, requests):
    reference, native = root / "pkg", root / "native"
    reference.mkdir(parents=True)
    native.mkdir()
    config = project(reader="1,2")
    for directory in (reference, native):
        (directory / "Project.toml").write_bytes(config)
    baseline = reference / "Manifest.toml"
    baseline.write_bytes(prior)
    julia_run(julia, reference, root / "pkg-depot", RESOLVE, url, registry)
    current = baseline.read_bytes()
    before = tomllib.loads(current.decode())["deps"]
    assert all(before[name][0]["version"] == "1.0.0" for name in ("Reader", "Other"))
    assert before["Pinned"][0]["pinned"]

    lock = native / "Manifest-v1.13.toml"
    lock.write_bytes(current)
    (native / "Manifest.toml").write_bytes(prior)
    env = restore_env(root, url, julia)
    depot = root / "writer-depot"
    env.update(JULIA_DEPOT_PATH=str(depot), RUST_TEST_NOCAPTURE="1")

    def unchanged(diagnostic="", *, fails=True, downloads=False, **settings):
        requests.clear()
        os.utime(lock, (1, 1))
        original = inputs(native)
        result = run_writer(binary, native, registry, dict(env, **settings))
        assert (result.returncode != 0) == fails and diagnostic in result.stdout, result.stdout
        assert "~ Other" not in result.stdout, result.stdout
        assert downloads or not requests, requests
        assert inputs(native) == original and lock.stat().st_mtime_ns == 1_000_000_000
        assert not depot.exists()

    unchanged(fails=False, RGV_TEST_REUSE_ONLY="1")
    for name in ("Missing", "CoreLib"):
        unchanged(f"{name} is not a direct dependency", RGV_TEST_UPGRADE=name)
    unchanged("Pinned is pinned to 1.0.0+1", RGV_TEST_UPGRADE="Pinned")
    other = f'uuid = "{IDS["Other"]}"'.encode()
    lock.write_bytes(current.replace(b'registries = "Refresh"\n' + other, b'repo-url = "../repo"\n' + other))
    unchanged("cannot refresh path or Git dependencies", RGV_TEST_UPGRADE="Other")
    lock.write_bytes(prior)
    unchanged("requires a current Manifest", RGV_TEST_UPGRADE="Other")
    lock.write_bytes(current)
    unchanged("injected replace failure", downloads=True, RGV_TEST_UPGRADE="Other",
              RGV_TEST_FAIL="replace")

    original = inputs(native)
    result = run_writer(binary, native, registry, dict(env, RGV_TEST_UPGRADE="Other"))
    assert result.returncode == 0, result.stdout
    changes = [line for line in result.stdout.splitlines() if line.startswith(("~ ", "+ ", "- "))]
    assert changes == [f'~ Other [{IDS["Other"]}] 1.0.0 -> 2.0.0'], result.stdout
    actual = lock.read_bytes()
    assert inputs(native) == {**original, lock.relative_to(native): actual}
    assert not depot.exists()
    julia_run(julia, reference, root / "pkg-depot", update("Other"), url, registry)
    compare(baseline.read_bytes(), actual, artifacts / "upgrade")
    after = tomllib.loads(actual.decode())["deps"]
    assert after["Other"][0]["version"] == "2.0.0"
    assert after == {**before, "Other": after["Other"]}

    strict = root / "strict"
    restore("sync", native, strict, dict(env, RGV_CACHE_DIR=str(root / "strict-cache")))
    julia_run(julia, native, strict, 'using Other, Reader, Pinned\n'
              '@assert pkgversion(Other) == v"2.0.0"\n@assert pkgversion(Reader) == v"1.0.0"\n'
              '@assert pkgversion(Pinned) == v"1.0.0+1"')
    unchanged("Other is already up to date", fails=False, RGV_TEST_UPGRADE="Other")
    lock.write_bytes(b"# local notes\n" + actual.replace(b" = ", b"  =  "))
    unchanged("Other is already up to date", fails=False, RGV_TEST_UPGRADE="Other")
    print(f"upgrade Other matched Pkg, {len(actual)} bytes", flush=True)
    return current


def check_refresh(root, julia, binary, artifacts):
    from manifest_targeted import check_targeted

    mirror, registry = fixtures(root)
    reference, native = root / "pkg", root / "native"
    reference.mkdir()
    native.mkdir()
    baseline = reference / "Manifest.toml"
    lock = native / "Manifest.toml"
    with mirror_server(mirror) as (url, requests):
        env = restore_env(root, url, julia)
        env["JULIA_DEPOT_PATH"] = str(root / "writer-depot")

        def reuse():
            requests.clear()
            os.utime(lock, (1, 1))
            before = inputs(native)
            for _ in range(2):
                generate(binary, native, registry, dict(env, RGV_TEST_REUSE_ONLY="1"))
                assert not requests and inputs(native) == before, requests
                assert lock.stat().st_mtime_ns == 1_000_000_000, "rewrote a valid lock"

        initial = project(other="1", pinned="1")
        (reference / "Project.toml").write_bytes(initial)
        julia_run(julia, reference, root / "pkg-depot", INSTANTIATE, url, registry)
        (native / "Project.toml").write_bytes(initial)
        lock.write_bytes(baseline.read_bytes())
        reuse()
        lock.write_bytes(b"# local notes\n\n" + baseline.read_bytes().replace(b" = ", b"  =  "))
        reuse()
        julia_run(julia, reference, root / "pkg-depot", 'using Pkg; Pkg.pin("Pinned")', url, registry)
        prior = baseline.read_bytes()
        pinned = tomllib.loads(prior.decode())["deps"]["Pinned"][0]
        assert pinned["pinned"] and pinned["version"] == "1.0.0+1"
        lock.write_bytes(prior)
        current = check_upgrade(root / "upgrade", julia, binary, artifacts, registry, prior, url, requests)
        check_targeted(root / "targeted", julia, binary, artifacts, registry, current, url, requests)

        for name, edit, operation in [
            ("widen", project(), RESOLVE),
            ("add", project(writer=True), RESOLVE),
            ("remove", project(), RESOLVE),
            ("move", project(reader="2"), update("Reader")),
        ]:
            assert baseline.read_bytes() == lock.read_bytes()
            for directory in (native, reference):
                (directory / "Project.toml").write_bytes(edit)
            actual = generate(binary, native, registry, env)
            julia_run(julia, reference, root / "pkg-depot", operation, url, registry)
            compare(baseline.read_bytes(), actual, artifacts / name)
            assert (native / "Project.toml").read_bytes() == edit
            entries = tomllib.loads(actual.decode())["deps"]
            assert entries["Pinned"] == [pinned]
            assert entries["Other"][0]["version"] == "1.0.0"
            assert ("Writer" in entries) == (name == "add") and "Shared" in entries
            expected = "2.0.0" if name == "move" else "1.0.0"
            assert all(entries[p][0]["version"] == expected for p in ("Reader", "CoreLib"))
            reuse()

            depot = root / f"strict-{name}"
            restore("sync", native, depot, dict(env, RGV_CACHE_DIR=str(root / f"cache-{name}")))
            smoke = "using Reader, Other, Pinned\n@assert pkgversion(Pinned) == v\"1.0.0+1\""
            julia_run(julia, native, depot, smoke)
            before = inputs(native)
            julia_run(julia, native, root / f"pkg-{name}", INSTANTIATE + "\n" + smoke, url, registry)
            assert inputs(native) == before, "Pkg rewrote the native lock"
            print(f"refresh {name} matched Pkg, {len(actual)} bytes", flush=True)

        def reject(edit, original, diagnostic):
            requests.clear()
            (native / "Project.toml").write_bytes(edit)
            lock.write_bytes(original)
            before = inputs(native)
            modified = lock.stat().st_mtime_ns
            result = run_writer(binary, native, registry, env)
            assert result.returncode != 0 and diagnostic in result.stdout.lower(), result.stdout
            assert inputs(native) == before and not requests, requests
            assert lock.stat().st_mtime_ns == modified, "rewrote the lock after a failure"

        good = lock.read_bytes()
        tree = pinned["git-tree-sha1"].encode()
        git_pin = good.replace(b'pinned = true\nregistries = "Refresh"',
                               b'pinned = true\nrepo-url = "../repo"')
        bad_link = good.replace(b'deps = ["CoreLib", "Shared"]', b'deps = ["Other", "Shared"]')
        for edit, original, diagnostic in [
            (project(reader="2", pinned="2"), good, "pinned to 1.0.0+1"),
            (project(), good.replace(tree, b"f" * 40), "tree"),
            (project(reader="3"), good, "no compatible"),
            (project(), git_pin, "unsupported pin"),
            (project(), good.replace(b'project_hash = "', b'project_hash = "x'), "project_hash"),
            (project(), good.replace(b'"1.13.5"', b'"1.12.7"'), "julia"),
            (project(reader="2"), bad_link, "reader"),
        ]:
            reject(edit, original, diagnostic)

        for bad in [b'42', b'{Ext = 42}', b'{Ext = "Undeclared"}']:
            invalid = good.replace(b'[[deps.Reader]]', b'[[deps.Reader]]\nextensions = ' + bad)
            for edit in (project(reader="2"), project()):
                reject(edit, invalid, "extension")

        (registry / "Reader/Versions.toml").write_text('["2.0.0"]\ngit-tree-sha1 = [')
        reject(project(), good, "versions.toml")
