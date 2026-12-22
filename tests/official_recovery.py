"""Retry a damaged or interrupted official Julia installation on Linux x86-64."""

import argparse
import hashlib
from http.server import SimpleHTTPRequestHandler
import json
import os
from pathlib import Path
import shutil
import signal
import ssl
import subprocess
from tempfile import TemporaryDirectory
import time

from locked import RGV, copy_project, inputs, mirror_server


HOST = "julialang-s3.julialang.org"
ARCHIVE = "/bin/linux/x64/1.12/julia-1.12.7-linux-x86_64.tar.gz"
SHA256 = "4e7e9e776634d24835250de67cde39b0d4af15bc432eb20697e6be6c28ea69e8"
SIZE = 289971949


def release_server(root, *, index_responses=None):
    mirror = root / "mirror"
    archive = mirror / ARCHIVE.lstrip("/")
    archive.parent.mkdir(parents=True)
    entry = {
        "version": "1.12.7", "kind": "archive", "extension": "tar.gz",
        "arch": "x86_64", "os": "linux", "triplet": "x86_64-linux-gnu",
        "url": f"https://{HOST}{ARCHIVE}", "sha256": SHA256, "size": SIZE,
    }
    index = {"1.12.7": {"stable": True, "files": [entry]}}
    (mirror / "bin/versions.json").write_text(json.dumps(index))

    cert, key = root / "test.pem", root / "test.key"
    subprocess.run([
        "openssl", "req", "-new", "-x509", "-newkey", "ec", "-pkeyopt",
        "ec_paramgen_curve:P-256", "-nodes", "-days", "1", "-subj", f"/CN={HOST}",
        "-addext", f"subjectAltName=DNS:{HOST}", "-addext", "basicConstraints=critical,CA:FALSE",
        "-keyout", key, "-out", cert,
    ], check=True)
    tls = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    tls.load_cert_chain(cert, key)

    class Proxy(SimpleHTTPRequestHandler):
        def do_GET(self):
            if self.path != "/bin/versions.json" or not index_responses:
                return super().do_GET()
            status, body = index_responses.pop(0)
            self.send_response(status)
            if status == 302:
                self.send_header("Location", "/unexpected")
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)

        def do_CONNECT(self):
            if self.path != f"{HOST}:443":
                self.send_error(403)
                return
            self.send_response_only(200)
            self.end_headers()
            with tls.wrap_socket(self.request, server_side=True) as stream:
                try:
                    type(self)(stream, self.client_address, self.server, directory=self.directory)
                except (BrokenPipeError, ConnectionResetError, ssl.SSLEOFError):
                    pass

    return mirror_server(mirror, Proxy), cert, archive


def interrupt(process, dest, phase):
    proc = Path(f"/proc/{process.pid}")
    deadline = time.monotonic() + 120
    while process.poll() is None and time.monotonic() < deadline:
        assert not dest.exists(), f"published before {phase}"
        if phase == "extract":
            if any(fd.resolve().match("julia-1.12.7/lib/julia/*") for fd in (proc / "fd").iterdir()):
                break
        else:
            children = (proc / f"task/{process.pid}/children").read_text().split()
            if any(Path(f"/proc/{pid}/exe").resolve().match("julia-1.12.7/bin/julia")
                   for pid in children):
                break
        time.sleep(0.01)
    else:
        raise AssertionError(f"installer did not reach {phase}")
    os.killpg(process.pid, signal.SIGKILL)


def verify(root):
    julia = root / "bin/julia"
    assert julia.resolve() == julia
    result = subprocess.check_output([
        julia, "--startup-file=no", "-e", "println(VERSION, ' ', realpath(Sys.BINDIR), ' ', sum(1:1000))",
    ], env={"PATH": "", "JULIA_DEPOT_PATH": ""}, text=True, timeout=60)
    assert result.strip() == f"1.12.7 {julia.parent} 500500", result


def recovery(root, archive):
    assert archive.stat().st_size == SIZE, archive
    with archive.open("rb") as source:
        assert hashlib.file_digest(source, "sha256").hexdigest() == SHA256, archive
    project = root / "project"
    copy_project(project)
    manifest = project / "Manifest.toml"
    manifest.write_text(manifest.read_text().replace("1.12.7", "1.12.6"))
    before = inputs(project)
    cache = root / "cache"
    dest = cache / "julia-v1/1.12.7/x86_64-linux-gnu" / SHA256
    command = [RGV.resolve(), "julia", "install", "1.12.7", "--cache-dir", cache]
    server, cert, cached = release_server(root)
    with server as (url, requests):
        env = dict(HOME=str(root), PATH="", HTTPS_PROXY=url, SSL_CERT_FILE=str(cert))

        def run(interrupt_at=None):
            requests.clear()
            with subprocess.Popen(command, cwd=project, env=env, start_new_session=True,
                                  text=True, stdout=subprocess.PIPE, stderr=subprocess.PIPE) as proc:
                try:
                    if interrupt_at:
                        interrupt(proc, dest, interrupt_at)
                    stdout, stderr = proc.communicate(timeout=120)
                finally:
                    if proc.poll() is None:
                        os.killpg(proc.pid, signal.SIGKILL)
            assert requests == ["/bin/versions.json", ARCHIVE], (requests, stderr)
            assert inputs(project) == before
            return proc.returncode, stdout, stderr

        def install():
            status, stdout, stderr = run()
            assert status == 0 and SHA256 in stderr, stderr
            assert stdout.strip() == str(dest / "bin/julia"), stdout
            verify(dest)

        shutil.copyfile(archive, cached)
        install()
        control = dest.rename(dest.with_name("control"))
        for fault, diagnostic in [
            ("truncate", "downloaded 1024"), ("corrupt", "SHA-256 mismatch"),
            ("extract", None), ("probe", None),
        ]:
            if fault == "truncate":
                with cached.open("r+b") as file:
                    file.truncate(1024)
            elif fault == "corrupt":
                with cached.open("r+b") as file:
                    file.write(b"X")
            status, stdout, stderr = run(None if diagnostic else fault)
            assert not dest.exists() and not stdout, (fault, stdout)
            if diagnostic:
                assert status == 1 and diagnostic in stderr, stderr
                shutil.copyfile(archive, cached)
            else:
                assert status == -signal.SIGKILL, stderr
            verify(control)
            install()
            verify(control)
            print(f"{fault}: retry succeeded with Julia 1.12.7", flush=True)
            shutil.rmtree(dest)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("archive", type=Path)
    args = parser.parse_args()
    with TemporaryDirectory() as tmp:
        recovery(Path(tmp).resolve(), args.archive)
