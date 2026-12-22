"""Retain one verified Julia archive and backfill an existing installation."""

import argparse
from concurrent.futures import ThreadPoolExecutor
import hashlib
import json
from pathlib import Path
import shutil
import signal
import subprocess
from tempfile import TemporaryDirectory
import time

from locked import RGV, copy_project, inputs
from official_recovery import ARCHIVE, SHA256, SIZE, release_server, verify


def retention(root, archive):
    project, cache = root / "app", root / "cache"
    copy_project(project)
    before = inputs(project)
    key = Path("1.12.7/x86_64-linux-gnu") / SHA256
    dest = cache / "julia-v1" / key
    saved = cache / "julia-archives-v1" / key
    metadata, data = saved / "metadata.json", saved / "archive.tar.gz"
    index_responses = []
    server, cert, cached = release_server(root, index_responses=index_responses)
    index = root / "mirror/bin/versions.json"
    expected = json.loads(index.read_text())
    files = expected["1.12.7"]["files"]
    files.append(dict(files[0], triplet="x86_64-linux-musl"))
    index.write_text(json.dumps(expected))
    files.pop()
    cmd = [RGV, "--project", project, "julia", "install"]
    keep = ["--keep-archive"]
    with server as (url, requests):
        env = dict(HOME=root, PATH="", RGV_CACHE_DIR=cache, HTTPS_PROXY=url, SSL_CERT_FILE=cert)

        def check(result, error=None):
            assert inputs(project) == before
            if error:
                assert result.returncode == 1 and not result.stdout and error in result.stderr, result
            else:
                assert result.returncode == 0 and SHA256 in result.stderr, result
                assert result.stdout == f"{dest / 'bin/julia'}\n", result

        def run(args):
            return subprocess.run([*cmd, *args], env=env, capture_output=True,
                                  text=True, timeout=180)

        def install(args, *, download=False, error=None, index_requests=1):
            requests.clear()
            check(run(args), error)
            expected_paths = ["/bin/versions.json"] * index_requests
            assert requests == expected_paths + ([ARCHIVE] if download else []), requests

        def check_saved():
            assert json.loads(metadata.read_text()) == expected
            assert data.stat().st_size == SIZE
            with data.open("rb") as stream:
                assert hashlib.file_digest(stream, "sha256").hexdigest() == SHA256

        conflict = run([*keep, "--offline"])
        assert conflict.returncode == 2 and not requests, conflict
        for responses, error in [
            ([(200, b""), (200, b"")], "200 OK"),
            ([(302, b""), (204, b"")], "204 No Content"),
            ([(302, index.read_bytes())], "302 Found"),
            ([(200, b"{")], "EOF while parsing an object"),
            ([(503, b"")], "503 Service Unavailable"),
        ]:
            index_responses.extend(responses)
            install(keep, error=error, index_requests=len(responses))
            assert not cache.exists()

        redirected = root / "redirected"
        redirected.mkdir()
        link = cache / "julia-archives-v1"
        cache.mkdir()
        link.symlink_to(redirected)
        install(keep, error="archive directory")
        assert not list(redirected.iterdir())
        link.unlink()

        shutil.copyfile(archive, cached)
        with cached.open("r+b") as stream:
            stream.write(b"X")
        install(keep, download=True, error="SHA-256 mismatch")
        assert not saved.exists() and not dest.exists()
        shutil.copyfile(archive, cached)
        index_responses.append((200, b""))
        install(["1.12.7", *keep], download=True, index_requests=2)
        check_saved()
        verify(dest)
        shutil.rmtree(dest)
        install(keep)
        verify(dest)

        shutil.rmtree(dest)
        with data.open("r+b") as stream:
            stream.truncate(1024)
        install(keep, error="size")
        assert not dest.exists()
        shutil.rmtree(saved)
        install([], download=True)
        assert not saved.exists()
        marker = dest / "marker"
        marker.touch()
        with subprocess.Popen([*cmd, *keep], env=env, stdout=subprocess.PIPE) as proc:
            try:
                deadline = time.monotonic() + 120
                while not any(0 < p.stat().st_size < SIZE for p in saved.parent.glob("*/archive.tar.gz")):
                    assert proc.poll() is None and time.monotonic() < deadline
                    time.sleep(0.01)
            finally:
                proc.kill()
            assert proc.wait() == -signal.SIGKILL and not proc.stdout.read()
        assert not saved.exists() and marker.exists()

        requests.clear()
        with ThreadPoolExecutor(max_workers=2) as pool:
            for result in pool.map(run, [keep, keep]):
                check(result)
        assert requests.count(ARCHIVE) == 1, requests
        assert marker.exists()
        check_saved()
        subprocess.run(["chmod", "-R", "a-w", cache], check=True)
        try:
            install(keep)
        finally:
            subprocess.run(["chmod", "-R", "u+w", cache], check=True)

        metadata.write_text("{}")
        install(keep, error="metadata")
        metadata.write_text(json.dumps(expected))
        with data.open("r+b") as stream:
            stream.write(b"X")
        install(keep, error="SHA-256 mismatch")
        install([])
        assert marker.exists()
        verify(dest)
        print("Verified archive retention, reuse, interrupted backfill, and concurrent retry")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("archive", type=Path)
    args = parser.parse_args()
    with TemporaryDirectory() as tmp:
        retention(Path(tmp).resolve(), args.archive)
