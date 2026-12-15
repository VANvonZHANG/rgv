"""Interrupt and race native writers at deterministic publication boundaries."""

from contextlib import contextmanager
import fcntl
import os
from pathlib import Path
import select
import subprocess

from locked import inputs, mirror_server, restore, restore_env
from manifest import INSTANTIATE, compare, generate, julia_run, run_writer
from manifest_refresh import RESOLVE, fixtures, project


@contextmanager
def paused(binary, directory, registry, env, point):
    command = [binary, "--ignored", "--exact", "resolver::manifest::tests::generate", "--nocapture"]
    settings = dict(env, RGV_TEST_REGISTRY=str(registry), RGV_TEST_PAUSE=point)
    with subprocess.Popen(command, cwd=directory, env=settings, stdin=subprocess.PIPE,
                          stdout=subprocess.PIPE, stderr=subprocess.STDOUT) as proc:
        try:
            output = bytearray()
            while f"paused {point}\n".encode() not in output:
                assert select.select([proc.stdout], [], [], 90)[0], (point, output)
                chunk = os.read(proc.stdout.fileno(), 4096)
                assert chunk, (point, output)
                output.extend(chunk)
            yield proc
        finally:
            if proc.poll() is None:
                proc.kill()
            proc.wait(timeout=10)
            assert not Path(env["JULIA_LOG"]).exists(), "native writer launched Julia"


def resume(proc, stale=False):
    output, _ = proc.communicate(b"\n", timeout=90)
    if stale:
        assert proc.returncode != 0 and b"changed" in output, output
    else:
        assert proc.returncode == 0, output


def check_publish(root, julia, binary, artifacts):
    mirror, registry = fixtures(root)
    reference, native = root / "pkg", root / "native"
    reference.mkdir()
    native.mkdir()
    config, lock = native / "Project.toml", native / "Manifest.toml"
    versioned = native / "Manifest-v1.13.toml"
    other = native / ".rgv-manifest-unrelated"
    other.write_bytes(b"keep me")
    with mirror_server(mirror) as (url, _):
        env = restore_env(root, url, julia)
        env["JULIA_DEPOT_PATH"] = str(root / "writer-depot")

        def writer(point):
            return paused(binary, native, registry, env, point)

        def failures():
            before = inputs(native)
            for phase in ("write", "replace"):
                result = run_writer(binary, native, registry, dict(env, RGV_TEST_FAIL=phase))
                assert result.returncode != 0 and f"injected {phase}" in result.stdout, result
                assert inputs(native) == before
            with writer("staged") as proc:
                proc.kill()
                assert proc.wait(timeout=10) < 0
            assert all((native / key).read_bytes() == data for key, data in before.items())
            assert lock.exists() == (Path(lock.name) in before)

        config.write_bytes(project())
        (reference / config.name).write_bytes(project())
        julia_run(julia, reference, root / "pkg-depot", INSTANTIATE, url, registry)
        first = (reference / lock.name).read_bytes()
        with writer("staged") as proc:
            assert not lock.exists()
            lock.write_bytes(first)
            observed = lock.stat().st_ino
            resume(proc, stale=True)
        assert lock.stat().st_ino == observed and lock.read_bytes() == first
        lock.unlink()

        failures()
        compare(first, generate(binary, native, registry, env), artifacts / "create")
        assert inputs(native) == {Path(config.name): project(), Path(lock.name): first,
                                  Path(other.name): b"keep me"}

        edit = project(writer=True)
        config.write_bytes(edit)
        (reference / config.name).write_bytes(edit)
        julia_run(julia, reference, root / "pkg-depot", RESOLVE, url, registry)
        final = (reference / lock.name).read_bytes()
        assert first != final
        before = inputs(native)

        with writer("staged") as proc:
            config.write_bytes(project(reader="2"))
            resume(proc, stale=True)
        assert config.read_bytes() == project(reader="2")
        config.write_bytes(edit)
        assert inputs(native) == before

        with writer("staged") as proc:
            versioned.write_bytes(final)
            resume(proc, stale=True)
        assert versioned.read_bytes() == final
        versioned.unlink()
        assert inputs(native) == before

        with writer("staged") as proc:
            alternate = native / "alternate"
            alternate.write_bytes(first)
            alternate.replace(lock)
            replacement = lock.stat().st_ino
            resume(proc, stale=True)
        assert lock.stat().st_ino == replacement and inputs(native) == before

        for point in ("staged", "replace"):
            with writer(point) as proc:
                stage, = native.glob(".rgv-manifest-*.tmp")
                stage.write_bytes(b"incomplete")
                resume(proc, stale=True)
            assert inputs(native) == before

        with writer("staged") as proc:
            stage, = native.glob(".rgv-manifest-*.tmp")
            stage.unlink()
            stage.write_bytes(b"unrelated replacement")
            resume(proc, stale=True)
        assert stage.read_bytes() == b"unrelated replacement"
        stage.unlink()
        assert inputs(native) == before

        lock.chmod(0o600)
        failures()
        with lock.open("rb") as reader, writer("prepared") as loser, writer("staged") as winner:
            directory = os.open(native, os.O_DIRECTORY)
            try:
                fcntl.flock(directory, fcntl.LOCK_EX | fcntl.LOCK_NB)
            except BlockingIOError:
                pass
            else:
                raise AssertionError("writer did not hold the directory lock")
            finally:
                os.close(directory)
            assert lock.read_bytes() == first
            resume(winner)
            assert reader.read() == first
            compare(final, lock.read_bytes(), artifacts / "replace")
            published = lock.stat().st_ino
            resume(loser, stale=True)
        assert lock.stat().st_ino == published
        assert lock.stat().st_mode & 0o777 == 0o600
        assert inputs(native) == {**before, Path(lock.name): final}

        depot = root / "cold-depot"
        restore("sync", native, depot, dict(env, RGV_CACHE_DIR=str(root / "cold-cache")))
        julia_run(julia, native, depot, "using Reader, Writer, Other, Pinned")
        print("publication matched Pkg after failures, interruption and stale writers", flush=True)
