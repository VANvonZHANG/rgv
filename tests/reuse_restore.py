"""Exercise cold locked restores and interrupted Pixi override publication."""

from concurrent.futures import ThreadPoolExecutor, wait
from functools import partial
import os
from pathlib import Path
import shutil
import signal
import subprocess
from tempfile import TemporaryDirectory
import tomllib

from locked import inputs, mirror_server
from pixi import inventory, readonly
from pixi_zstd_compat import ARTIFACT, install, objects, prepare, snapshot
from reuse_prefix import activation, removed


REUSE = ("--locked", "--reuse", "Zstd")
SOURCES = sorted(path for path in objects() if path.startswith("/package/"))


def restore(project, depot, cache, env, action, *flags, error=None, interrupt=False):
    command = [shutil.which("rgv"), "--project", project, "--depot", depot,
               action, "--cache-dir", cache, *flags]
    trace = cache.parent / f"{action}.trace"
    injection = ["-e", "inject=link,linkat:error=EINTR:signal=SIGKILL:when=1"] if interrupt else []
    result = subprocess.run([
        "strace", "-f", "-qq", "-s", "4096", "-e", "trace=execve,execveat,link,linkat",
        *injection, "-o", trace, *command,
    ], cwd=project, env=env, text=True, capture_output=True, timeout=120)
    calls = trace.read_text().splitlines()
    launches = [line for line in calls if "execve(" in line or "execveat(" in line]
    assert len(launches) == 1 and f'execve("{command[0]}",' in launches[0], launches
    if interrupt:
        assert result.returncode == -signal.SIGKILL, result
        assert any("Overrides.toml" in line and ("linkat(" in line or "link(" in line)
                   for line in calls), calls
    elif error:
        assert result.returncode and error.lower() in result.stderr.lower(), (error, result)
    else:
        assert result.returncode == 0, result


def publication(run, mapping, root):
    complete = mapping.read_bytes()
    with removed(mapping, root):
        conflict = b"# existing private overrides\n"
        mapping.write_bytes(conflict)
        run("sync", *REUSE, error="Overrides.toml")
        assert mapping.read_bytes() == conflict
    run("sync", *REUSE, "--offline")
    assert mapping.read_bytes() == complete

    mapping.unlink()
    run("sync", *REUSE, "--offline", interrupt=True)
    assert not mapping.exists()
    with ThreadPoolExecutor(2) as pool:
        writers = [pool.submit(run, action, *REUSE, "--offline")
                   for action in ("sync", "instantiate")]
        while wait(writers, timeout=0.002).not_done:
            try:
                assert mapping.read_bytes() == complete
            except FileNotFoundError:
                pass
        for writer in writers:
            writer.result()
    assert mapping.read_bytes() == complete


def check(root):
    user = root / "user"
    settings = user / "artifacts/Overrides.toml"
    settings.parent.mkdir(parents=True)
    settings.write_text(f'{"1" * 40} = "/unrelated"\n')
    env = dict(os.environ, HOME=str(root / "home"), JULIA_DEPOT_PATH=str(user),
               JULIA_PKG_OFFLINE="false")
    workspace = root / "workspace"
    prefix = install(workspace, env)
    active = activation(workspace, "zstd", env)
    app, pixi = snapshot(workspace)
    saved = inputs(user)
    mirror = root / "mirror"
    prepare(mirror)
    assert len(SOURCES) == 5
    with mirror_server(mirror) as (url, requests):
        active["JULIA_PKG_SERVER"] = url

        def run(action, *flags, mapped=True, **kwargs):
            name = f"{action}-{'mapped' if mapped else 'native'}"
            project = workspace / name
            depot, cache = root / name, root / f"{name}-cache"
            if not project.exists():
                shutil.copytree(workspace / "app", project)
                depot.mkdir(mode=0o555 if mapped else 0o755)
            restore(project, depot, cache, active, action, *flags, **kwargs)
            assert snapshot(workspace) == (app, pixi)
            assert inputs(user) == saved
            assert {Path(p.name): p.read_bytes() for p in project.iterdir() if p.is_file()} == app
            return project, depot, cache

        with removed(prefix / "bin/zstdmt", root):
            for action in ("sync", "instantiate"):
                project, _, _ = run(action, *REUSE, error="bin/zstdmt")
                assert not requests and not list(project.rglob("Overrides.toml")), requests

        with readonly(prefix):
            original = inventory(prefix)
            for action in ("sync", "instantiate"):
                run(action, "--reuse", "Zstd", error="--locked")
                run(action, "--locked", "--reuse", "MissingArtifact", error="MissingArtifact")
                run(action, *REUSE, "--reuse", "Zstd", error="duplicate")
                assert not requests, requests

                project, depot, _ = run(action, "--locked", mapped=False)
                assert sorted(requests) == sorted(objects()), requests
                assert (depot / "artifacts" / ARTIFACT / "lib/libzstd.so").is_file()
                assert not list(project.rglob("Overrides.toml"))
                requests.clear()

                project, depot, cache = run(action, *REUSE)
                assert sorted(requests) == SOURCES, requests
                requests.clear()
                mapping, = project.glob(".rgv/reuse/*/artifacts/Overrides.toml")
                assert tomllib.loads(mapping.read_text()) == {ARTIFACT: str(prefix)}
                installed = mapping.parents[1]
                wrapper, = installed.glob("packages/Zstd_jll/*/Artifacts.toml")
                assert ARTIFACT in wrapper.read_text()
                assert not any(depot.iterdir())
                assert not (installed / "artifacts" / ARTIFACT).exists()
                assert not (cache / "trees" / ARTIFACT).exists()
                if action == "sync":
                    publication(partial(restore, project, depot, cache, active), mapping, root)
                    assert not requests, requests
                print(f"{action}: five sources each, one native Artifact, zero mapped", flush=True)
            assert original == inventory(prefix)

        complete = mapping.read_bytes()
        with removed(prefix / "bin/zstdmt", root):
            run("instantiate", *REUSE, error="bin/zstdmt")
            assert mapping.read_bytes() == complete
        run("instantiate", *REUSE, "--offline")
        assert not requests and mapping.read_bytes() == complete, requests


if __name__ == "__main__":
    with TemporaryDirectory() as tmp:
        check(Path(tmp).resolve())
