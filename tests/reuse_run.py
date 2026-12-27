"""Replay verified restores, precompilation and scripts with sockets blocked."""

from contextlib import contextmanager
import os
from pathlib import Path
import shutil
import subprocess
import sys
from tempfile import TemporaryDirectory
import tomllib

from codec_zstd import blocked
from locked import inputs, mirror_server
from pixi import inventory, pixi, readonly
from pixi_zstd_compat import ARTIFACT, install, objects, prepare
from reuse_prefix import activation, removed


REUSE = ("--reuse", "Zstd")
MAPPINGS = ".rgv/reuse/*/artifacts/Overrides.toml"
CHECK = r'''
include("check.jl")
@assert ARGS == ["pixi", "--reuse", "two words"]
for command in (Zstd_jll.zstd(), Zstd_jll.zstdmt())
    trace = read(addenv(command, "LD_TRACE_LOADED_OBJECTS" => "1"), String)
    for name in ("libzstd.so.1", "libz.so.1")
        line = only(filter(s -> startswith(strip(s), name * " => "), split(trace, '\n')))
        path = first(split(last(split(line, " => ")), " ("))
        @assert realpath(path) == realpath(joinpath(root, "lib", name))
    end
end
exit(23)
'''


@contextmanager
def unchanged(workspace, user):
    prefix = workspace / ".pixi/envs/zstd"
    with readonly(prefix):
        before = inventory(prefix), inputs(user)
        yield
        assert before == (inventory(prefix), inputs(user))


def seed(workspace, env, cache, mirror, mapped):
    project = workspace / ("seed-mapped" if mapped else "seed-native")
    shutil.copytree(workspace / "app", project, ignore=shutil.ignore_patterns(".rgv"))
    with mirror_server(mirror) as (url, requests):
        command = [shutil.which("rgv"), "--project", project, "--depot", project / "depot",
                   "sync", "--locked", "--cache-dir", cache]
        if mapped:
            command.extend(REUSE)
        subprocess.run(command, cwd=workspace, check=True, timeout=120,
                       env=dict(env, JULIA_PKG_SERVER=url, JULIA_PKG_OFFLINE="false"))
        expected = [p for p in objects() if not mapped or p.startswith("/package/")]
        assert sorted(requests) == sorted(expected), requests
    (cache / "downloads").rename(project / "downloads")


class Replay:
    def __init__(self, workspace, env):
        self.workspace = workspace
        self.env = env
        self.prefix = Path(env["CONDA_PREFIX"])
        self.depot = workspace / "ordinary"

    def run(self, project, *args, error=None, status=0):
        command = [shutil.which("rgv"), "--project", project, "--depot", self.depot, *args]
        julia = self.prefix / "bin/julia"
        launch = args[0] in ("run", "precompile") or "--precompile" in args
        result = blocked(command, self.workspace, self.env, status=1 if error else status,
                         julia=julia if launch and not error else None)
        if error:
            calls = (self.workspace / "trace").read_text()
            assert f'execve("{julia}",' not in calls, calls
            assert error in result.stderr, (error, result.stderr)
        return result.stdout

    def reject(self, project, error):
        self.run(project, "run", *REUSE, project / "check.jl", "pixi", error=error)
        self.run(project, "precompile", *REUSE, "--offline", error=error)

    def check(self, project, mapped=True):
        if mapped:
            root = self.prefix
            output = self.run(project, "run", *REUSE, project / "dependencies.jl",
                              "pixi", "--reuse", "two words", status=23)
        else:
            root = self.depot / "artifacts" / ARTIFACT
            output = self.run(project, "run", project / "check.jl", "native")
        assert f"Zstd 10507 at {root}/lib/libzstd.so.1.5.7" in output
        for name in ("zstd", "zstdmt"):
            assert f"{root}/bin/{name} 1.5.7" in output
        assert "matched all 256 bytes" in output
        print(output, end="", flush=True)


def stale_compiled(case, source):
    app = shutil.copytree(source, case.workspace / "stale", ignore=shutil.ignore_patterns(".rgv"))
    old = case.depot
    wrapper, = old.glob("packages/Zstd_jll/*/Artifacts.toml")
    link = wrapper.parent / "override"
    link.symlink_to(old / "artifacts" / ARTIFACT)
    capture = app / "capture.jl"
    capture.write_text('using Zstd_jll\n@assert occursin("/override/", first(zstd()))\n')
    shutil.rmtree(old / "compiled")
    case.run(app, "run", capture)
    case.depot = shutil.copytree(old, case.workspace / "copied", symlinks=True,
                                 ignore=shutil.ignore_patterns("override"))
    original = inventory(case.depot)
    case.run(app, "sync", "--locked", "--offline", *REUSE)
    case.run(app, "precompile", "--offline", *REUSE)
    case.check(app)
    assert inventory(case.depot) == original
    case.depot = old
    link.unlink()


def replay(case, a, b, native):
    case.reject(a, "mapping")
    case.run(a, "sync", "--locked", "--offline", *REUSE, "--precompile", "--jobs", "2")
    case.run(b, "instantiate", "--locked", "--offline", *REUSE)
    case.run(b, "precompile", *REUSE, "--offline", "--jobs", "2")
    for project in (a, b):
        mapping, = project.glob(MAPPINGS)
        assert tomllib.loads(mapping.read_text()) == {ARTIFACT: str(case.prefix)}
        assert list(mapping.parents[1].glob("compiled/v1.12/CodecZstd/*.ji"))
        assert not (mapping.parent / ARTIFACT).exists()
        case.check(project)

    mapping, = b.glob(MAPPINGS)
    wrapper, = mapping.parents[1].glob("packages/Zstd_jll/*/src/Zstd_jll.jl")
    with removed(wrapper, case.workspace) as saved:
        wrapper.write_bytes(saved.read_bytes() + b"\n")
        case.reject(b, "tree mismatch")
    with removed(mapping, case.workspace):
        case.reject(b, "mapping")
        mapping.write_text(f'{ARTIFACT} = "/wrong"\n')
        case.reject(b, "mapping")
        case.check(a)
    preferences = b / "LocalPreferences.toml"
    preferences.write_text('[Zstd_jll]\nlibzstd_path = "/other"\n')
    case.reject(b, "libzstd_path")
    preferences.unlink()
    case.check(b)

    case.run(a, "sync", "--locked", "--offline", error=ARTIFACT)
    case.run(a, "sync", "--locked", "--offline", "--cache-dir", native)
    case.check(a, mapped=False)
    case.check(a)
    assert not (case.depot / "artifacts/Overrides.toml").exists()
    stale_compiled(case, a)


def check(root):
    mirror = root / "mirror"
    prepare(mirror)
    cache, native = root / "shared", root / "native"
    user = root / "user"
    (user / "artifacts").mkdir(parents=True)
    (user / "artifacts/Overrides.toml").write_text(f'{"1" * 40} = "/unrelated"\n')
    env = dict(os.environ, HOME=str(root), JULIA_DEPOT_PATH=str(user), RGV_CACHE_DIR=str(cache),
               JULIA_PKG_OFFLINE="true")
    workspace = root / "workspace"
    prefix = install(workspace, env)
    a = workspace / "app"
    (a / "dependencies.jl").write_text(CHECK)
    b = shutil.copytree(a, workspace / "other")
    original = inputs(a)
    locks = {p: (workspace / p).read_bytes() for p in ("pixi.toml", "pixi.lock", ".pixi/config.toml")}
    case = Replay(workspace, activation(workspace, "zstd", env))
    blocked([sys.executable, "-c", "import socket; socket.socket()"],
            root, case.env, status=1, control=True)
    with unchanged(workspace, user):
        seed(workspace, case.env, cache, mirror, True)
        seed(workspace, case.env, native, mirror, False)
        replay(case, a, b, native)
    for relative in ("lib/libzstd.so.1.5.7", "lib/libz.so.1.3.2", "bin/julia"):
        path = prefix / relative
        with removed(path, root) as saved:
            data = bytearray(saved.read_bytes())
            data[-1] ^= 1
            path.write_bytes(data)
            shutil.copystat(saved, path)
            with unchanged(workspace, user):
                case.reject(a, relative)
    with unchanged(workspace, user):
        case.check(a)
    assert not (cache / "trees" / ARTIFACT).exists()
    mapping, = a.glob(MAPPINGS)
    previous = mapping.read_bytes()
    moved = workspace.rename(root / "moved project")
    a = moved / "app"
    prefix = moved / ".pixi/envs/zstd"
    active = dict(case.env, CONDA_PREFIX=str(prefix), PIXI_PROJECT_ROOT=str(moved),
                  PIXI_WORKSPACE_ROOT=str(moved), PIXI_WORKSPACE_MANIFEST=str(moved / "pixi.toml"),
                  PIXI_PROJECT_MANIFEST=str(moved / "pixi.toml"))
    with unchanged(moved, user):
        Replay(moved, active).reject(a, "moved")
    prefix.rename(root / "previous-prefix")
    pixi(moved, "install", "--locked", "--no-hard-links", "-e", "zstd", env=env)
    case = Replay(moved, activation(moved, "zstd", env))
    with unchanged(moved, user):
        case.reject(a, "mapping")
        case.run(a, "sync", "--locked", "--offline", *REUSE)
        case.check(a)
    mappings = [p.read_bytes() for p in a.glob(MAPPINGS)]
    assert len(mappings) == 2 and previous in mappings
    for project in (a, moved / "other"):
        assert {p.name: p.read_bytes() for p in project.iterdir() if p.is_file()} == {
            p.name: data for p, data in original.items()}
    assert locks == {p: (moved / p).read_bytes() for p in locks}


if __name__ == "__main__":
    with TemporaryDirectory() as tmp:
        check(Path(tmp).resolve())
