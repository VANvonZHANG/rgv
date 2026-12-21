"""Share one official Julia installation across two locked projects."""

import argparse
import hashlib
from pathlib import Path
import shutil
import subprocess
from tempfile import TemporaryDirectory

from locked import RGV, copy_project, inputs
from official_recovery import ARCHIVE, SHA256, SIZE, release_server


def reuse(root, archive):
    server, cert, cached = release_server(root)
    shutil.copyfile(archive, cached)
    assert cached.stat().st_size == SIZE, archive
    with cached.open("rb") as source:
        assert hashlib.file_digest(source, "sha256").hexdigest() == SHA256, archive

    first, second = root / "A", root / "B"
    copy_project(first)
    copy_project(second)
    script = root / "check.jl"
    script.write_text("""println(VERSION)
println(realpath(Sys.BINDIR))
println(Base.active_project())
""")
    cache = root / "cache"
    with server as (url, requests):
        env = dict(HOME=root, PATH="", HTTPS_PROXY=url, SSL_CERT_FILE=cert, RGV_CACHE_DIR=cache)

        def install(project, *args, error=None):
            before = inputs(project)
            result = subprocess.run([RGV, "--project", project, "julia", "install", *args],
                                    env=env, text=True, capture_output=True, timeout=120)
            assert inputs(project) == before
            assert requests.count(ARCHIVE) == 1, requests
            if error:
                assert result.returncode == 1 and not result.stdout and error in result.stderr, result
                return
            assert result.returncode == 0, result.stderr
            for detail in ("1.12.7", "x86_64-linux-gnu", SHA256):
                assert detail in result.stderr, result
            binary = Path(result.stdout.strip())
            assert binary.is_file() and binary == binary.resolve(), result
            assert binary.is_relative_to(cache), result
            return binary

        julia = install(first)
        subprocess.run(["chmod", "-R", "a-w", cache], check=True)
        try:
            assert install(second) == julia
        finally:
            subprocess.run(["chmod", "-R", "u+w", cache], check=True)
        empty = root / "empty"
        empty.mkdir()
        assert install(empty, "1.12.7") == julia

        manifest = second / "Manifest.toml"
        original = manifest.read_text()
        manifest.write_text(original.replace('version = "1.0.3"', 'version = "1.0.2"'))
        install(second, error="does not match bundled TOML")
        manifest.write_text(original)

        for project in (first, second):
            before = inputs(project)
            command = [RGV, "--project", project, "--julia", julia, "run", script]
            output = subprocess.check_output(command, env=env, text=True, timeout=60)
            expected = ["1.12.7", str(julia.parent), str(project / "Project.toml")]
            assert output.splitlines() == expected, output
            assert inputs(project) == before

        header = julia.parents[1] / "include/julia/julia_version.h"
        header.write_text(header.read_text().replace("1.12.7", "1.12.6"))
        install(first, error="1.12.6")
        print("Two projects ran Julia 1.12.7 with one archive download")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("archive", type=Path)
    args = parser.parse_args()
    with TemporaryDirectory() as tmp:
        reuse(Path(tmp).resolve(), args.archive)
