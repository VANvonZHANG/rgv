"""Exercise both native restore commands against the pinned Zstd mirror."""

import argparse
from contextlib import contextmanager
from functools import partial
from http.server import SimpleHTTPRequestHandler, ThreadingHTTPServer
import os
from pathlib import Path
import shutil
import subprocess
from tempfile import TemporaryDirectory
from threading import Thread


ROOT = Path(__file__).resolve().parents[1]
RGV = Path(os.environ.get("RGV", ROOT / "target/debug/rgv"))
FIXTURE = ROOT / "zstd-smoke"
COMMANDS = ("sync", "instantiate")
OBJECTS = [
    "/" + path for _, path in map(str.split, (FIXTURE / "objects.sha256").read_text().splitlines())
    if path.startswith("package/")
]
_, artifact = (FIXTURE / f"{os.uname().machine}-linux-gnu.sha256").read_text().split()
ZSTD_TREE = Path(artifact).name
OBJECTS.append("/" + artifact)


@contextmanager
def mirror_server(mirror, handler=SimpleHTTPRequestHandler):
    requests = []

    class Recorder(handler):
        def log_request(self, code="-", size="-"):
            requests.append(self.path)
            super().log_request(code, size)

    with ThreadingHTTPServer(("127.0.0.1", 0), partial(Recorder, directory=mirror)) as server:
        thread = Thread(target=server.serve_forever)
        thread.start()
        try:
            yield f"http://127.0.0.1:{server.server_port}", requests
        finally:
            server.shutdown()
            thread.join()


def julia_binary():
    path = subprocess.check_output([
        os.environ.get("JULIA", "julia"), "--startup-file=no", "-e",
        '@assert VERSION == v"1.12.7"; print(joinpath(Sys.BINDIR, Base.julia_exename()))',
    ], text=True)
    return Path(path)


def copy_project(project):
    project.mkdir(parents=True)
    for name in ("Project.toml", "Manifest.toml", "smoke.jl"):
        shutil.copyfile(FIXTURE / name, project / name)


def restore_env(root, url, julia):
    trap = root / "runtime/bin/julia"
    trap.parent.mkdir(parents=True)
    for name in ("include", "share"):
        (trap.parent.parent / name).symlink_to(julia.parent.parent / name)
    trap.write_text('#!/bin/sh\necho "$@" >> "$JULIA_LOG"\nexit 42\n')
    trap.chmod(0o755)
    return dict(os.environ, JULIA=str(trap), JULIA_LOG=str(root / "launches"),
                PATH=f"{trap.parent}:{os.environ['PATH']}", RGV_CACHE_DIR=str(root / "cache"),
                JULIA_PKG_SERVER=url, JULIA_PKG_OFFLINE="false")


def inputs(project):
    return {path.relative_to(project): path.read_bytes()
            for path in project.rglob("*") if path.is_file()}


def restore(command, project, depot, env, *extra, succeeds=True, global_args=(), locked=True):
    before = inputs(project)
    flags = ["--locked"] if locked else []
    result = subprocess.run(
        [RGV, "--project", project, "--julia", env["JULIA"], "--depot", depot, *global_args,
         command, *flags, *extra], env=env, text=True, capture_output=True, timeout=90,
    )
    assert not Path(env["JULIA_LOG"]).exists(), "restore launched Julia"
    assert before == inputs(project), "restore changed the project"
    assert result.returncode == (0 if succeeds else 1), result.stderr
    assert "native" in result.stderr.lower(), result.stderr
    print(command, *flags, result.stderr.strip(), "Julia launches=0, project unchanged", flush=True)
    return result.stderr


def check_dispatch(root, env):
    project = root / "project"
    copy_project(project)
    cli = [RGV, "--project", project, "--depot", root / "depot", "--julia", env["JULIA"]]
    log = Path(env["JULIA_LOG"])
    for command in COMMANDS:
        for args in (["--allow-build-scripts"], ["--allow-artifact-hooks"],
                     ["--prefetch-artifact", "Zstd_jll:Zstd"]):
            result = subprocess.run([*cli, command, *args], env=env, text=True, capture_output=True)
            assert result.returncode == 2 and "--locked" in result.stderr, result.stderr
            assert not log.exists()
    before = inputs(project)
    for command in ("lock", "update"):
        result = subprocess.run([*cli, command, "--offline"], env=env, text=True, capture_output=True)
        assert result.returncode == 1 and "offline resolution requires" in result.stderr, result.stderr
        assert inputs(project) == before and not log.exists()
        assert not (root / "depot").exists() and not Path(env["RGV_CACHE_DIR"]).exists()
    warm = subprocess.run([*cli, "precompile"], env=env, text=True, capture_output=True)
    assert warm.returncode == 1 and not log.exists(), warm.stderr
    assert inputs(project) == before


def check_cold(root, command, env, julia, requests, versioned):
    project, depot = root / "project", root / "depot"
    copy_project(project)
    if versioned:
        plain = project / "Manifest.toml"
        shutil.copyfile(plain, project / "Manifest-v1.12.toml")
        plain.write_text(plain.read_text().replace("1.5.7+1", "1.5.7+0").replace(
            "446b23e73536f84e8037f5dce465e92275f6a308", "622cf78670d067c738667aaa96c553430b65e269"))
    requests.clear()
    restore(command, project, depot, env)
    assert sorted(requests) == sorted(OBJECTS), requests
    assert not (depot / "compiled").exists()
    assert not (depot / "registries").exists()
    requests.clear()
    smoke(project, depot, env, julia)
    fresh = root / "plain"
    settings = dict(env, RGV_CACHE_DIR=str(root / "unused"))
    lock = project / ("Manifest-v1.12.toml" if versioned else "Manifest.toml")
    unchanged = lock.stat().st_ctime_ns
    restore(command, project, fresh, settings, "--offline", "--cache-dir", env["RGV_CACHE_DIR"],
            "--registry", root / "missing-registry", locked=False)
    assert lock.stat().st_ctime_ns == unchanged, "restore rewrote a current lock"
    assert not (fresh / "compiled").exists() and not (fresh / "registries").exists()
    smoke(project, fresh, settings, julia)
    assert not requests, requests


def smoke(project, depot, env, julia):
    before = inputs(project)
    output = subprocess.check_output([RGV, "--project", project, "--depot", depot, "--julia", julia,
                                      "run", project / "smoke.jl"], env=env, text=True, timeout=120)
    assert before == inputs(project), "rgv run changed the project"
    assert f"Zstd tree: {ZSTD_TREE}" in output.splitlines(), output
    assert "Zstd version 10507; round trip matched all 256 bytes" in output, output
    print(output, end="", flush=True)


def check_invalid(root, command, env, requests):
    original = (FIXTURE / "Manifest.toml").read_text()
    cases = {
        "missing": None,
        "stale": original,
        "manifest_format": original.replace('"2.0"', '"1.0"'),
        "julia_version": original.replace('"1.12.7"', '"1.13.0"'),
        "NoSuchPackage": original.replace('"JLLWrappers"', '"NoSuchPackage"'),
        "path": original + '\npath = "../Zstd"\n',
    }
    requests.clear()
    for index, (reason, content) in enumerate(cases.items()):
        project, depot = root / str(index), root / "depot"
        copy_project(project)
        if content is None:
            (project / "Manifest.toml").unlink()
        else:
            (project / "Manifest-v1.12.toml").write_text(content)
        if reason == "stale":
            with (project / "Project.toml").open("a") as file:
                file.write('\n[compat]\nZstd_jll = "1.5"\n')
        error = restore(command, project, depot, env, succeeds=False)
        assert reason in error, error
        if reason == "path":
            assert "Zstd_jll" in error and "3161d3a3-bdf6-5164-811a-617609db77b4" in error, error
        assert not requests, requests
        assert not depot.exists() and not Path(env["RGV_CACHE_DIR"]).exists()


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("mirror", type=Path)
    args = parser.parse_args()
    julia = julia_binary()
    with mirror_server(args.mirror) as (url, requests), TemporaryDirectory() as tmp:
        root = Path(tmp)
        check_dispatch(root, restore_env(root, url, julia))
        for command in COMMANDS:
            work = root / command
            check_invalid(work, command, restore_env(work, url, julia), requests)
            for name in ("ordinary", "versioned"):
                case = work / name
                check_cold(case, command, restore_env(case, url, julia), julia, requests,
                           versioned=name == "versioned")
