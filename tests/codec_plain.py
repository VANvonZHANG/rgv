"""Compare ordinary native restores against the CodecZstd example lock."""

import shutil
import subprocess
import tomllib

from codec_zstd import EXAMPLE, blocked, check_roundtrip
from locked import COMMANDS, RGV, inputs


GENERAL = "23338594-aafe-5451-b93e-139f81909106"
TREE = "1a4bec4b094f97020ea15fff7907613c946de9c1"
SNAPSHOT = ["--registry-uuid", GENERAL, "--registry-tree", TREE]
APP = EXAMPLE / "app"


def assert_native(trace):
    calls = trace.read_text()
    _, start, children = calls.partition(f'execve("{RGV}",')
    assert start, calls
    assert "execve(" not in children and "execveat(" not in children, children


def project(root):
    app = root / "app"
    app.mkdir(parents=True)
    shutil.copyfile(APP / "Project.toml", app / "Project.toml")
    return app


def prepare(root, cli, env, cache):
    app = project(root / "online")
    trace = root / "online/trace"
    command = [*cli, "--project", app, "--depot", root / "online/depot",
               "sync", "--cache-dir", cache, *SNAPSHOT]
    server = "https://storage.julialang.net"
    subprocess.run([
        "strace", "-f", "-qq", "--seccomp-bpf", "-e", "trace=execve,execveat", "-o", trace,
        *command,
    ], cwd=root, env=dict(env, JULIA_PKG_SERVER=server, JULIA_PKG_OFFLINE="false"),
        check=True, timeout=600)
    assert_native(trace)
    for name in ("Project.toml", "Manifest.toml"):
        assert (app / name).read_bytes() == (APP / name).read_bytes()
    assert (cache / "registries-v1" / GENERAL / TREE / "Registry.toml").is_file()
    (cache / "downloads").rename(root / "online/downloads")


def replay(root, cli, env, julia, cache, artifact):
    expected = (APP / "Manifest.toml").read_bytes()
    original = (APP / "Project.toml").read_bytes()
    offline = dict(env, JULIA_PKG_OFFLINE="true")
    without_manifest = [*cli, "--julia", julia] if cli == [RGV] else cli
    for command in COMMANDS:
        work = root / f"ordinary-{command}"
        app = project(work)
        config = app / "Project.toml"
        lock = app / "Manifest.toml"
        depot = work / "depot"
        control = dict(env, JULIA_PKG_SERVER="http://127.0.0.1:9", JULIA_PKG_OFFLINE="false")
        blocked([*without_manifest, "--project", app, "--depot", depot, command,
                 "--cache-dir", work / "empty", *SNAPSHOT],
                root, control, status=1, control=True)
        assert_native(root / "trace")
        assert config.read_bytes() == original and not lock.exists()

        def restore(prefix, target, *options, status=0):
            result = blocked([*prefix, "--project", app, "--depot", target, command,
                              "--offline", "--cache-dir", cache, *options],
                             root, offline, status=status)
            assert_native(root / "trace")
            assert not (target / "compiled").exists()
            return result

        restore(without_manifest, depot, *SNAPSHOT)
        assert config.read_bytes() == original and lock.read_bytes() == expected
        stamp = lock.stat().st_ctime_ns
        restore(cli, depot, "--registry", work / "absent")
        assert lock.stat().st_ctime_ns == stamp and lock.read_bytes() == expected

        script = shutil.copyfile(APP / "roundtrip.jl", app / "roundtrip.jl")

        def run(target):
            before = inputs(app)
            output = blocked([*cli, "--project", app, "--depot", target, "run", script, command],
                             root, offline, julia=julia).stdout
            print(output, end="", flush=True)
            check_roundtrip(output.splitlines(), julia, app, target, root, [command])
            assert inputs(app) == before

        run(depot)
        changed = original.replace(b'CodecZstd = "0.8"', b'CodecZstd = "=0.8.7"')
        assert changed != original
        config.write_bytes(changed)
        retry = work / "retry"
        saved = artifact.rename(work / "missing-artifact")
        try:
            result = restore(cli, retry, *SNAPSHOT, status=1)
            assert artifact.name in result.stderr, result
            assert config.read_bytes() == changed and lock.read_bytes() == expected
            assert lock.stat().st_ctime_ns == stamp
        finally:
            saved.rename(artifact)
        restore(cli, retry, *SNAPSHOT)
        refreshed = tomllib.loads(lock.read_text())
        baseline = tomllib.loads(expected.decode())
        assert refreshed.pop("project_hash") != baseline.pop("project_hash")
        assert refreshed == baseline and config.read_bytes() == changed
        restore(cli, retry, "--locked")
        config.write_bytes(original)
        restore(cli, retry, *SNAPSHOT)
        assert lock.read_bytes() == expected

        run(retry)
