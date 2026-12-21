"""Overlap official Julia installs and interrupt a publisher during extraction."""

import argparse
from contextlib import ExitStack
import hashlib
import os
from pathlib import Path
import shutil
import signal
import subprocess
from tempfile import TemporaryDirectory
import time

from locked import RGV, copy_project, inputs
from official_recovery import ARCHIVE, SHA256, SIZE, release_server


def race(root, env, requests, interrupt):
    cache = root / "cache"
    dest = cache / "julia-v1/1.12.7/x86_64-linux-gnu" / SHA256
    projects = [root / name for name in (["A", "B"] if interrupt else ["A", "B", "incompatible"])]
    for project in projects:
        copy_project(project)
    if not interrupt:
        lock = projects[-1] / "Manifest.toml"
        lock.write_text(lock.read_text().replace('version = "1.0.3"', 'version = "1.0.2"'))
    before = [inputs(project) for project in projects]
    script = root / "check.jl"
    script.write_text("println(VERSION)\nprintln(realpath(Sys.BINDIR))\nprintln(Base.active_project())\n")
    requests.clear()
    processes = []

    def stop(proc):
        if proc.poll() is None:
            os.killpg(proc.pid, signal.SIGKILL)

    def start(project):
        cmd = [RGV, "--project", project, "julia", "install", "--cache-dir", cache]
        proc = stack.enter_context(subprocess.Popen(
            cmd, env=env, start_new_session=True, text=True,
            stdout=subprocess.PIPE, stderr=subprocess.PIPE))
        stack.callback(stop, proc)
        processes.append(proc)
        return proc

    def wait_for(ready):
        deadline = time.monotonic() + 120
        while not ready():
            assert time.monotonic() < deadline, requests
            assert all(p.poll() is None for p in processes), requests
            assert not dest.exists(), dest
            time.sleep(0.01)

    with ExitStack() as stack:
        publisher = start(projects[0])
        wait_for(lambda: any(dest.parent.glob("*/julia-1.12.7/lib/julia")))
        publisher.send_signal(signal.SIGSTOP)
        for project in projects[1:]:
            start(project)
        wait_for(lambda: requests.count("/bin/versions.json") == len(projects))
        assert not dest.exists() and requests.count(ARCHIVE) == 1, requests
        publisher.send_signal(signal.SIGKILL if interrupt else signal.SIGCONT)
        for project, proc in zip(projects, processes, strict=True):
            stdout, stderr = proc.communicate(timeout=180)
            if interrupt and proc is publisher:
                assert proc.returncode == -signal.SIGKILL and not stdout, stderr
            elif project.name == "incompatible":
                assert proc.returncode == 1 and not stdout, stderr
                assert "does not match bundled TOML" in stderr, stderr
            else:
                assert proc.returncode == 0 and SHA256 in stderr, stderr
                julia = Path(stdout.strip())
                assert julia == dest / "bin/julia" == julia.resolve(), stdout
                cmd = [RGV, "--project", project, "--julia", julia, "run", script]
                output = subprocess.check_output(cmd, env=env, text=True, timeout=60)
                assert output.splitlines() == ["1.12.7", str(julia.parent), str(project / "Project.toml")], output
    assert [inputs(project) for project in projects] == before
    assert list(dest.parent.glob("*/bin/julia")) == [dest / "bin/julia"]
    if not interrupt:
        assert requests.count(ARCHIVE) == 1, requests
    print(root.name, "archive requests", requests.count(ARCHIVE), flush=True)


def concurrent(root, archive):
    server, cert, cached = release_server(root)
    shutil.copyfile(archive, cached)
    assert cached.stat().st_size == SIZE, archive
    with cached.open("rb") as source:
        assert hashlib.file_digest(source, "sha256").hexdigest() == SHA256, archive
    with server as (url, requests):
        env = dict(HOME=root, PATH="", HTTPS_PROXY=url, SSL_CERT_FILE=cert)
        race(root / "shared", env, requests, interrupt=False)
        race(root / "interrupted", env, requests, interrupt=True)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("archive", type=Path)
    args = parser.parse_args()
    with TemporaryDirectory() as tmp:
        concurrent(Path(tmp).resolve(), args.archive)
