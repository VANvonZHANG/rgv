"""Exercise both import orders for every Zstd and Libiconv provider choice."""

import os
from pathlib import Path
import shutil
import subprocess
import sys
from tempfile import TemporaryDirectory
import tomllib

from codec_zstd import blocked
from locked import COMMANDS, ROOT, inputs, mirror_server
from pixi import inventory, readonly
from pixi_libiconv import ARTIFACT as LIBICONV
from pixi_zstd_compat import ARTIFACT as ZSTD, install, snapshot
from reuse_plan import add_alias
from reuse_prefix import activation, removed
from reuse_run import MAPPINGS, Replay


PROJECT = ROOT / "tests/joint"
SCRIPT = PROJECT / "check.jl"
TREES = {"Zstd": ZSTD, "Libiconv": LIBICONV}
BOTH = tuple(TREES)


def prepare(mirror):
    deps = tomllib.loads((PROJECT / "Manifest.toml").read_text())["deps"]
    packages = [f"/package/{entry['uuid']}/{entry['git-tree-sha1']}"
                for entry, in deps.values() if "git-tree-sha1" in entry]
    assert len(set(packages)) == 7
    for path in [*packages, *(f"/artifact/{tree}" for tree in TREES.values())]:
        subprocess.run(["curl", "-fsSL", "--retry", "3", "--create-dirs", "-o",
                        mirror / path[1:], f"https://storage.julialang.net{path}"], check=True)
    return packages


def project(path):
    path.mkdir(parents=True)
    for name in ("Project.toml", "Manifest.toml"):
        shutil.copyfile(PROJECT / name, path / name)
    return path


def check_locks(app):
    for name in ("Project.toml", "Manifest.toml"):
        assert (app / name).read_bytes() == (PROJECT / name).read_bytes()


def choices(mapped):
    return [arg for name in mapped for arg in ("--reuse", name)]


def probe(case, app, order, mapped):
    output = case.run(app, "run", *choices(mapped), SCRIPT, order, *mapped)
    assert f"{order} first, both codecs and commands matched" in output
    print(output, end="", flush=True)


def exercise(root, env, packages, requests, mapped):
    flags = choices(mapped)
    expected = packages + [f"/artifact/{tree}" for name, tree in TREES.items() if name not in mapped]
    for command, cold, warm in zip(COMMANDS, BOTH, reversed(BOTH), strict=True):
        workspace = root / command
        app = project(workspace / "app")
        cache = workspace / "cache"
        case = Replay(workspace, dict(env, RGV_CACHE_DIR=str(cache), JULIA_PKG_OFFLINE="true"))
        requests.clear()
        subprocess.run(["rgv", "--project", app, "--depot", case.depot, command,
                        "--locked", "--cache-dir", cache, *flags], env=env, check=True, timeout=120)
        assert sorted(requests) == sorted(expected), requests
        requests.clear()
        for name, tree in TREES.items():
            assert (cache / "trees" / tree).is_dir() == (name not in mapped)
        if mapped:
            mapping, = app.glob(MAPPINGS)
            assert tomllib.loads(mapping.read_text()) == {
                TREES[name]: str(case.prefix) for name in mapped}
        else:
            assert not list(app.glob(MAPPINGS))
        probe(case, app, cold, mapped)
        case.run(app, command, "--locked", "--offline", *choices(reversed(mapped)))
        case.run(app, "precompile", "--offline", "--jobs", "2", *flags)
        probe(case, app, warm, mapped)
        assert not requests
        check_locks(app)


def recovery(root, env, requests):
    first = root / "sync/app"
    second = project(root / "other")
    cache = root / "sync/cache"
    case = Replay(root, dict(env, RGV_CACHE_DIR=str(cache), JULIA_PKG_OFFLINE="true"))
    flags = choices(BOTH)
    restore = ("instantiate", "--locked", "--offline", *flags)
    unapproved = project(root / "new/app")
    add_alias(unapproved.parent)
    for name, tree in TREES.items():
        plan = case.run(unapproved, "reuse", "plan", name)
        assert tomllib.loads(plan) == {tree: str(case.prefix)}
    case.run(unapproved, *restore, error="unqualified combination")
    assert not list(unapproved.glob(MAPPINGS))
    before, = first.glob(MAPPINGS)
    original = before.read_bytes()
    preference = second / "LocalPreferences.toml"
    preference.write_text('[Libiconv_jll]\nlibcharset_path = "/other"\n')
    case.run(second, *restore, error="libcharset_path")
    assert not list(second.glob(MAPPINGS))
    preference.unlink()
    product = "lib/libiconv.so.2.7.0"
    with removed(case.prefix / product, root):
        case.run(second, *restore, error=product)
        assert not list(second.glob(MAPPINGS))
        case.run(first, "precompile", *flags, "--offline", error=product)
        case.run(first, "run", *flags, SCRIPT, "Zstd", *BOTH, error=product)
    case.run(second, *restore)
    after, = second.glob(MAPPINGS)
    assert not after.samefile(before) and after.read_bytes() == before.read_bytes() == original
    with removed(after, root):
        case.run(second, "run", *flags, SCRIPT, "Zstd", *BOTH, error="mapping")
        probe(case, first, "Libiconv", BOTH)
    probe(case, second, "Zstd", BOTH)
    assert not requests and not (case.depot / "artifacts/Overrides.toml").exists()
    for app in (first, second):
        check_locks(app)


def check(root):
    mirror = root / "mirror"
    packages = prepare(mirror)
    user = root / "user"
    (user / "artifacts").mkdir(parents=True)
    (user / "artifacts/Overrides.toml").write_text(f'{"1" * 40} = "/unrelated"\n')
    env = dict(os.environ, HOME=str(root), JULIA_DEPOT_PATH=str(user), JULIA_PKG_OFFLINE="false")
    workspace = root / "workspace"
    prefix = install(workspace, env)
    active = activation(workspace, "zstd", env)
    blocked([sys.executable, "-c", "import socket; socket.socket()"], root, active,
            status=1, control=True)
    original = snapshot(workspace), inputs(user)
    with mirror_server(mirror) as (url, requests):
        active["JULIA_PKG_SERVER"] = url
        with readonly(prefix):
            saved = inventory(prefix)
            for mapped in ((), ("Zstd",), ("Libiconv",), BOTH):
                exercise(root / ("-".join(mapped) or "native"), active, packages, requests, mapped)
            assert saved == inventory(prefix)
        recovery(root / "-".join(BOTH), active, requests)
        with readonly(prefix):
            assert saved == inventory(prefix)
    assert original == (snapshot(workspace), inputs(user))


if __name__ == "__main__":
    with TemporaryDirectory() as tmp:
        check(Path(tmp).resolve())
