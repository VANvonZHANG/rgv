"""Rebuild Julia offline from a relocated archive, then run it in a fresh process."""

import argparse
from contextlib import ExitStack
import json
from pathlib import Path
import shutil
import signal
import subprocess
from tempfile import TemporaryDirectory
import time

from locked import RGV, copy_project, inputs, mirror_server
from official_recovery import ARCHIVE, HOST, SHA256, release_server


def rebuild(root, archive):
    project, initial, cache = root / "project", root / "first", root / "relocated"
    copy_project(project)
    before = inputs(project)
    cli = [RGV, "--project", project]
    install = [*cli, "julia", "install"]
    server, cert, cached = release_server(root)
    shutil.copyfile(archive, cached)
    with server as (url, requests):
        env = dict(HOME=root, PATH="", HTTPS_PROXY=url, SSL_CERT_FILE=cert, RGV_CACHE_DIR=initial)
        subprocess.run([*install, "--keep-archive"], env=env, check=True, timeout=180)
        assert requests == ["/bin/versions.json", ARCHIVE], requests

    key = Path("1.12.7/x86_64-linux-gnu") / SHA256
    cache.mkdir()
    (initial / "julia-archives-v1").rename(cache / "julia-archives-v1")
    shutil.rmtree(initial)
    saved = cache / "julia-archives-v1" / key
    dest = cache / "julia-v1" / key
    data, metadata = saved / "archive.tar.gz", saved / "metadata.json"
    binary = dest / "bin/julia"
    command = [*install, "--offline"]
    with mirror_server(root) as (proxy, requests):
        env = dict(HOME=root, PATH="", HTTPS_PROXY=proxy, RGV_CACHE_DIR=cache)
        result = subprocess.run(install, env=env, capture_output=True, timeout=30)
        assert result.returncode == 1 and requests == [f"{HOST}:443"], (result, requests)
        requests.clear()

        def reject(detail):
            result = subprocess.run(command, env=env, text=True, capture_output=True, timeout=60)
            assert result.returncode == 1 and not result.stdout and detail in result.stderr, result
            assert not requests and not dest.exists() and inputs(project) == before

        redirected = root / "redirected"
        redirected.mkdir()
        installs = cache / "julia-v1"
        installs.symlink_to(redirected)
        reject("installation directory")
        assert not list(redirected.iterdir())
        installs.unlink()

        for item in (data, metadata):
            moved = item.rename(root / item.name)
            reject(item.name)
            item.symlink_to(moved)
            reject(item.name)
            item.unlink()
            moved.rename(item)

        original = metadata.read_bytes()
        for field, value, error in [
            ("version", "1.12.6", "metadata"),
            ("triplet", "x86_64-linux-musl", "metadata"),
            ("size", 1024, "size"),
            ("sha256", "a" * 64, "SHA-256"),
        ]:
            record = json.loads(original)
            record["1.12.7"]["files"][0][field] = value
            metadata.write_text(json.dumps(record))
            reject(error)
        metadata.write_bytes(original)
        with data.open("r+b") as stream:
            first = stream.read(1)
            stream.seek(0)
            stream.write(b"X")
        reject("SHA-256")
        with data.open("r+b") as stream:
            stream.write(first)
        other = saved.with_name("b" * 64)
        other.mkdir()
        reject("ambiguous")
        other.rmdir()

        sibling = installs / "1.13.2/x86_64-linux-gnu" / ("a" * 64) / "bin/julia"
        sibling.parent.mkdir(parents=True)
        sibling.write_text("keep")

        def start(stack, args):
            proc = stack.enter_context(subprocess.Popen(
                args, env=env, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True))
            stack.callback(proc.kill)
            return proc

        with ExitStack() as stack:
            first = start(stack, command)
            deadline = time.monotonic() + 120
            while not any(dest.parent.glob("*/julia-1.12.7/lib/julia")):
                assert first.poll() is None and time.monotonic() < deadline
                assert not dest.exists()
                time.sleep(0.01)
            first.send_signal(signal.SIGSTOP)
            waiters = [start(stack, command), start(stack, [*command, "1.12.7"])]
            first.kill()
            assert first.wait() == -signal.SIGKILL and not first.stdout.read()
            for proc in waiters:
                stdout, stderr = proc.communicate(timeout=180)
                assert proc.returncode == 0 and stdout == f"{binary}\n" and SHA256 in stderr, stderr
        assert list(dest.parent.glob("*/bin/julia")) == [binary]
        script = root / "probe.jl"
        script.write_text("println(VERSION)\nprintln(realpath(Sys.BINDIR))\nprintln(sum(1:1000))")
        output = subprocess.check_output([*cli, "run", script], env=env, text=True, timeout=60)
        assert output.splitlines() == ["1.12.7", str(binary.parent), "500500"], output

        header = dest / "include/julia/julia_version.h"
        header.write_text(header.read_text().replace("1.12.7", "1.12.6"))
        result = subprocess.run(command, env=env, capture_output=True, text=True, timeout=60)
        assert result.returncode == 1 and "1.12.6" in result.stderr and "1.12.6" in header.read_text()
        assert sibling.read_text() == "keep"
        assert not requests and inputs(project) == before
        print("Rebuilt Julia 1.12.7 after interruption with two callers and zero offline requests")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("archive", type=Path)
    args = parser.parse_args()
    with TemporaryDirectory() as tmp:
        rebuild(Path(tmp).resolve(), args.archive)
