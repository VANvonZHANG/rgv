"""Check offline rebuilds, shared depot hits and independent locked versions."""

import argparse
from pathlib import Path
import shutil
import subprocess
import tarfile
from tempfile import TemporaryDirectory

from locked import (COMMANDS, OBJECTS, RGV, ZSTD_TREE, copy_project, inputs, julia_binary,
                    mirror_server, restore, restore_env, smoke)


def tree_hashes(julia, paths):
    result = subprocess.check_output([
        julia, "--startup-file=no", "--compiled-modules=existing", "--compile=min", "-O0", "-e",
        "using Pkg; for p in ARGS; println(bytes2hex(Pkg.GitTools.tree_hash(p))); end",
        *paths,
    ], text=True, timeout=120)
    return result.splitlines()


def check_offline(root, env, julia, requests):
    original, moved = root / "original", root / "moved"
    online = root / "online"
    copy_project(original)
    defaults = dict(env, XDG_CACHE_HOME=str(root / "xdg"))
    for key in ("RGV_CACHE_DIR", "JV_CACHE_DIR"):
        defaults.pop(key, None)
    cache = root / "xdg/rgv"
    restore("sync", original, online, defaults)
    assert sorted(requests) == sorted(OBJECTS), requests
    requests.clear()
    shutil.rmtree(cache / "downloads")
    shutil.copytree(original, moved)
    installs = [(original, online)]
    for command in COMMANDS:
        fresh = root / command
        restore(command, moved, fresh, env, "--offline", "--cache-dir", cache)
        installs.append((moved, fresh))
    assert not Path(env["RGV_CACHE_DIR"]).exists()
    shutil.rmtree(cache / "trees" / ZSTD_TREE)
    for command in COMMANDS:
        error = restore(command, moved, root / f"missing-{command}", env,
                        "--offline", "--cache-dir", cache, succeeds=False)
        assert "Zstd" in error and ZSTD_TREE in error, error
    assert not requests, requests
    shutil.rmtree(cache)
    expected = sorted(Path(p).name for p in OBJECTS)
    for project, depot in installs:
        trees = [p for pattern in ("packages/*/*", "artifacts/*")
                 for p in depot.glob(pattern) if p.is_dir()]
        assert sorted(tree_hashes(julia, trees)) == expected, depot
        smoke(project, depot, env, julia)
    assert not requests, requests
    return online


def second_version(root, shared, julia, mirror, project):
    wrapper, = [p for p in (shared / "packages/Zstd_jll").iterdir() if p.is_dir()]
    source = shutil.copytree(wrapper, root / "wrapper")
    metadata = source / "Project.toml"
    metadata.chmod(0o644)
    metadata.write_text(metadata.read_text().replace("1.5.7+1", "1.5.7+2"))
    previous, tree = tree_hashes(julia, [wrapper, source])
    old, = [p for p in OBJECTS if p.endswith(previous)]
    new = str(Path(old).with_name(tree))
    with tarfile.open(mirror / new.lstrip("/"), "w:gz") as archive:
        for child in source.iterdir():
            archive.add(child, arcname=child.name)
    manifest = project / "Manifest.toml"
    manifest.write_text(manifest.read_text().replace(previous, tree)
                        .replace("1.5.7+1", "1.5.7+2"))
    return new


def check_shared(root, shared, env, julia, mirror, requests):
    probe = root / "loaded.jl"
    probe.write_text("""using Libdl, Zstd_jll
@assert DEPOT_PATH[2:3] == ARGS[1:2]
@assert ARGS[3:end] == ["--reuse-depot", "script-argument"]
println(realpath(pathof(Zstd_jll)))
println(realpath(Libdl.dlpath(Zstd_jll.libzstd_handle)))
println(pkgversion(Zstd_jll))
""")
    reuse = ["--reuse-depot", shared]
    empty = root / "empty"
    empty.mkdir()
    missing = subprocess.run([RGV, "--project", root / "original", "sync", "--locked", *reuse],
                             env=env, capture_output=True, text=True, timeout=30)
    assert missing.returncode == 2 and "--depot" in missing.stderr, missing.stderr

    def loaded(project, depot):
        result = subprocess.check_output([RGV, "--julia", julia, "--project", project,
                                          "--depot", depot, *reuse, "run", "--reuse-depot", empty,
                                          probe, shared, empty, "--reuse-depot", "script-argument"],
                                         env=env, text=True, timeout=120)
        wrapper, library, version = result.splitlines()
        print(project, wrapper, library, version)
        return Path(wrapper), Path(library), version

    first = root / "a", root / "depot-a"
    second = root / "b", root / "depot-b"
    for command, (project, depot) in zip(COMMANDS, (first, second)):
        copy_project(project)
        restore(command, project, depot, env, "--reuse-depot", empty, global_args=reuse)
        assert not (depot / "packages").exists() and not (depot / "artifacts").exists()
        assert not any(p.is_symlink() for p in project.iterdir())
    alias = root / "new" / ".." / "empty"
    for command in COMMANDS:
        error = restore(command, first[0], alias, env, "--reuse-depot", empty, succeeds=False)
        assert "also listed for reuse" in error and not any(empty.iterdir())
    before = inputs(first[0])
    original = loaded(*first)
    assert original == loaded(*second)
    wrapper, library, version = original
    assert shared in wrapper.parents and shared in library.parents and version == "1.5.7+1"
    assert not requests, requests
    new = second_version(root, shared, julia, mirror, second[0])
    restore("instantiate", *second, env, *reuse)
    assert requests == [new], requests
    changed, same_library, version = loaded(*second)
    assert second[1] in changed.parents and changed.parents[1].name != wrapper.parents[1].name
    assert version == "1.5.7+2" and same_library == library
    assert loaded(*first) == original and inputs(first[0]) == before


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("mirror", type=Path)
    args = parser.parse_args()
    julia = julia_binary()
    with TemporaryDirectory() as tmp:
        root = Path(tmp)
        mirror = root / "mirror"
        for obj in OBJECTS:
            path = obj.lstrip("/")
            (mirror / path).parent.mkdir(parents=True, exist_ok=True)
            shutil.copyfile(args.mirror / path, mirror / path)
        with mirror_server(mirror) as (url, requests):
            env = restore_env(root, url, julia)
            shared = check_offline(root, env, julia, requests)
            subprocess.run(["chmod", "-R", "a-w", shared], check=True)
            try:
                before = tree_hashes(julia, [shared])
                check_shared(root, shared, env, julia, mirror, requests)
                assert tree_hashes(julia, [shared]) == before
            finally:
                subprocess.run(["chmod", "-R", "u+w", shared], check=True)
