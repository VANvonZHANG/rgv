"""Reuse a read-only official Julia installation without contacting the release server."""

import argparse
import hashlib
from pathlib import Path
import shutil
import subprocess
from tempfile import TemporaryDirectory

from locked import RGV, copy_project, inputs, mirror_server
from official_recovery import ARCHIVE, HOST, SHA256, release_server, verify


def offline(root, archive):
    project, empty, cache = root / "project", root / "empty", root / "cache"
    copy_project(project)
    empty.mkdir()
    env = dict(HOME=root, PATH="", RGV_CACHE_DIR=cache)

    def install(directory, *args, **settings):
        before = inputs(directory)
        result = subprocess.run([RGV.resolve(), "julia", "install", *args], cwd=directory,
                                env=env | settings, text=True, capture_output=True, timeout=120)
        assert inputs(directory) == before
        return result

    server, cert, cached = release_server(root)
    shutil.copyfile(archive, cached)
    with cached.open("rb") as source:
        assert hashlib.file_digest(source, "sha256").hexdigest() == SHA256, archive
    with server as (url, requests):
        result = install(project, HTTPS_PROXY=url, SSL_CERT_FILE=cert)
        assert result.returncode == 0, result
        assert requests == ["/bin/versions.json", ARCHIVE], requests
        julia = Path(result.stdout.strip())
        assert julia.is_file() and julia == julia.resolve() and julia.is_relative_to(cache), result

    with mirror_server(empty) as (proxy, requests):
        control = install(empty, "1.12.6", HTTPS_PROXY=proxy)
        assert control.returncode == 1 and requests == [f"{HOST}:443"], (control, requests)
        requests.clear()

        def check(directory, *args, error=None, **settings):
            result = install(directory, "--offline", *args, HTTPS_PROXY=proxy, **settings)
            assert not requests, (result, requests)
            if error:
                assert result.returncode == 1 and not result.stdout and error in result.stderr, result
            else:
                assert result.returncode == 0 and result.stdout.splitlines() == [str(julia)], result
                assert SHA256 in result.stderr, result

        subprocess.run(["chmod", "-R", "a-w", cache], check=True)
        try:
            check(project)
            check(empty, "1.12.7", "--cache-dir", cache, RGV_CACHE_DIR=root / "other")
            verify(julia.parents[1])
            check(empty, "1.12.6", error="1.12.6")
        finally:
            subprocess.run(["chmod", "-R", "u+w", cache], check=True)

        lock = project / "Manifest.toml"
        original = lock.read_text()
        lock.write_text(original.replace('version = "1.0.3"', 'version = "1.0.2"'))
        check(project, error="TOML")
        lock.write_text(original)

        saved = julia.rename(julia.with_suffix(".saved"))
        julia.write_text("#!/bin/sh\nexit 0\n")
        julia.chmod(0o755)
        check(project, error="1.12.7")
        saved.replace(julia)

        header = julia.parents[1] / "include/julia/julia_version.h"
        original = header.read_text()
        header.write_text(original.replace("1.12.7", "1.12.6"))
        check(project, error="1.12.6")
        header.write_text(original)

        (julia.parents[2] / ("b" * 64)).mkdir()
        check(project, error="ambiguous")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("archive", type=Path)
    args = parser.parse_args()
    with TemporaryDirectory() as tmp:
        offline(Path(tmp).resolve(), args.archive)
