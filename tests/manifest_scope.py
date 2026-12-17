"""Compare named updates with Pkg before and after a shared dependency is renamed."""

import shutil
import tomllib
from uuid import UUID

from locked import inputs, mirror_server, restore, restore_env
from manifest import generate, julia_run, run_writer
from manifest_refresh import update
from manifest_twins import archive


def fixtures(root, other):
    releases = {
        "Anchor": [{other: "1-2"}, {other: "1-2"}],
        "Reader": [{other: "1", "Shared": "1"}, {"Fork": "1-2"}],
        "Shared": [{}, {}],
        other: [{}, {"Shared": "2"}],
        "Fork": [{other: "1-2", "Shared": "2"}, {other: "2"}],
    }
    ids = {name: UUID(int=i) for i, name in enumerate(releases, 900)}
    mirror = root / "mirror"
    registry = root / "fixture/registries/Diamond"
    registry.mkdir(parents=True)
    rid = UUID(int=899)
    index = f'name = "Diamond"\nuuid = "{rid}"\n[packages]\n'
    for name, versions in releases.items():
        package = registry / name
        package.mkdir()
        index += f'{ids[name]} = {{name = "{name}", path = "{name}"}}\n'
        identity = f'name = "{name}"\nuuid = "{ids[name]}"\n'
        (package / "Package.toml").write_text(identity + 'repo = "file:///unused"\n')
        records = deps = compat = ""
        for major, links in enumerate(versions, 1):
            source = root / "sources" / name / str(major)
            (source / "src").mkdir(parents=True)
            names = "".join(f'{dep} = "{ids[dep]}"\n' for dep in links)
            specs = "".join(f'{dep} = "{spec}"\n' for dep, spec in links.items())
            if links:
                deps += f'["{major}"]\n' + names
                compat += f'["{major}"]\n' + specs
            project = identity + f'version = "{major}.0.0"\n[deps]\n{names}[compat]\n'
            (source / "Project.toml").write_text(project + specs.replace("1-2", "1, 2"))
            imports = "".join(f"import {dep}\n" for dep in links)
            (source / f"src/{name}.jl").write_text(f"module {name}\n{imports}end\n")
            tree = archive(source, mirror / "package" / str(ids[name]))
            records += f'["{major}.0.0"]\ngit-tree-sha1 = "{tree}"\n'
        (package / "Versions.toml").write_text(records)
        if deps:
            (package / "Deps.toml").write_text(deps)
            (package / "Compat.toml").write_text(compat)
    (registry / "Registry.toml").write_text(index)
    tree = archive(registry, mirror / "registry" / str(rid))
    (mirror / "registries").write_text(f"/registry/{rid}/{tree}\n")
    initial = shutil.copytree(registry, root / "initial")
    for name in ("Reader", "Anchor"):
        versions = initial / name / "Versions.toml"
        versions.write_text(versions.read_text().split('["2.0.0"]')[0])
    return ids, mirror, initial, registry


def selections(directory):
    entries = tomllib.loads((directory / "Manifest.toml").read_text())["deps"]
    return {UUID(entry["uuid"]): entry["version"] for group in entries.values() for entry in group}


def check_scope(root, julia, binary, other):
    ids, mirror, initial, registry = fixtures(root, other)
    native = root / "native"
    native.mkdir()
    project = "[deps]\n" + "".join(f'{name} = "{ids[name]}"\n' for name in ("Reader", "Anchor"))
    (native / "Project.toml").write_text(project)
    with mirror_server(mirror) as (url, requests):
        env = restore_env(root, url, julia)
        env["JULIA_DEPOT_PATH"] = str(root / "unused")
        generate(binary, native, initial, env)
        assert selections(native) == {uid: "1.0.0" for name, uid in ids.items() if name != "Fork"}
        reference = shutil.copytree(native, root / "pkg")
        julia_run(julia, reference, root / "pkg-depot", update("Reader"), url, registry)
        expected = selections(reference)
        assert expected == {uid: "1.0.0" if name == "Anchor" else "2.0.0" for name, uid in ids.items()}

        result = run_writer(binary, native, registry, env, "update", "Reader")
        assert result.returncode == 0, result.stdout
        actual = selections(native)
        print(f"{other}: rgv Fork {actual[ids['Fork']]}, Pkg Fork {expected[ids['Fork']]}", flush=True)
        assert actual == expected, result.stdout
        changes = [line for line in result.stdout.splitlines() if line.startswith(("~ ", "+ ", "- "))]
        assert changes == [f'+ Fork [{ids["Fork"]}] 2.0.0'] + [
            f"~ {name} [{ids[name]}] 1.0.0 -> 2.0.0"
            for name in sorted(("Reader", "Shared", other))
        ], changes
        assert (native / "Project.toml").read_text() == project
        assert not (root / "unused").exists()
        lock = native / "Manifest.toml"
        prior, stamp = inputs(native), lock.stat()
        requests.clear()
        repeat = run_writer(binary, native, registry, env, "update", "Reader")
        assert repeat.returncode == 0 and not requests, repeat.stdout
        assert inputs(native) == prior and lock.stat().st_mtime_ns == stamp.st_mtime_ns
        assert lock.stat().st_ino == stamp.st_ino
        depot = root / "strict"
        restore("sync", native, depot, env, "--offline")
        julia_run(julia, native, depot, f"""
            using Reader, Anchor
            @assert pkgversion(Reader) == pkgversion(Reader.Fork) == v"2"
            @assert pkgversion(Anchor) == v"1"
            @assert Anchor.{other} === Reader.Fork.{other}
            @assert pkgversion(Anchor.{other}) == pkgversion(Anchor.{other}.Shared) == v"2"
        """)

        direct = root / "direct"
        direct.mkdir()
        (direct / "Project.toml").write_text(project + f'{other} = "{ids[other]}"\n')
        generate(binary, direct, initial, env)
        result = run_writer(binary, direct, registry, env, "update", "Reader")
        assert result.returncode == 0, result.stdout
        assert selections(direct) == {**expected, ids[other]: "1.0.0", ids["Fork"]: "1.0.0"}
