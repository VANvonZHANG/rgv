"""Measure an empty Pixi cache against a verified local copy of the locked channel."""

from concurrent.futures import ThreadPoolExecutor
import hashlib
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
import re
import shutil
import subprocess
from threading import Thread
from time import perf_counter

FIXTURE = Path(__file__).resolve().parents[2] / "examples/pixi-zstd-reuse"
CHANNEL = "https://conda.anaconda.org/conda-forge/"


def archives():
    packages = (FIXTURE / "pixi.lock").read_text().split("\npackages:\n")[1]
    result = {}
    for record in packages.split("- conda: ")[1:]:
        url, metadata = record.split("\n", 1)
        name = url.removeprefix(CHANNEL)
        assert re.fullmatch(r"(linux-64|noarch)/[A-Za-z0-9._+-]+", name)
        result[name] = re.search(r"^  sha256: ([0-9a-f]{64})$", metadata, re.M)[1]
    assert len(result) == 65
    return result


def prepare(mirror):
    def fetch(item):
        name, digest = item
        path = mirror / name
        if not path.exists():
            subprocess.run(["curl", "-fsSL", "--retry", "3", "--create-dirs", "--remove-on-error",
                            "-o", path, CHANNEL + name], check=True)
        with path.open("rb") as stream:
            assert hashlib.file_digest(stream, "sha256").hexdigest() == digest, name

    with ThreadPoolExecutor(6) as workers:
        list(workers.map(fetch, archives().items()))


def install(workspace, mirror, env):
    workspace = workspace.resolve()
    config = workspace / ".pixi/config.toml"
    if workspace.exists() and any(workspace.iterdir()):
        raise ValueError("Pixi setup needs an empty workspace")
    config.parent.mkdir(parents=True)
    for name in ("pixi.toml", "pixi.lock"):
        shutil.copyfile(FIXTURE / name, workspace / name)
    sizes = {"/" + name: (mirror / name).stat().st_size for name in archives()}
    probes = {f"/{subdir}/{index}" for subdir in ("linux-64", "noarch")
              for index in ("repodata_shards.msgpack.zst", "repodata.json")}
    requests = []

    class Handler(BaseHTTPRequestHandler):
        def do_GET(self):
            requests.append(self.path)
            if self.path not in sizes:
                self.send_response(404)
                self.send_header("Content-Length", "0")
                self.end_headers()
                return
            self.send_response(200)
            self.send_header("Content-Length", str(sizes[self.path]))
            self.end_headers()
            with (mirror / self.path[1:]).open("rb") as source:
                shutil.copyfileobj(source, self.wfile)

        def log_message(self, *args):
            pass

    def disk():
        return int(subprocess.check_output(["du", "-sB1", config.parent]).split()[0])

    class Server(ThreadingHTTPServer):
        request_queue_size = 128

    with Server(("127.0.0.1", 0), Handler) as server:
        url = f"http://127.0.0.1:{server.server_port}/"
        config.write_text(f'detached-environments = false\n[mirrors]\n"{CHANNEL}" = ["{url}"]\n')
        before = disk()
        thread = Thread(target=server.serve_forever, args=(0.05,))
        thread.start()
        try:
            start = perf_counter()
            subprocess.run(["pixi", "install", "--locked", "-e", "zstd"], cwd=workspace,
                           env=dict(env, PIXI_CACHE_DIR=str(config.parent / "cache")), check=True)
            elapsed = perf_counter() - start
        finally:
            server.shutdown()
            thread.join()

    assert sorted(p for p in requests if p not in probes) == sorted(sizes), requests
    for name in ("pixi.toml", "pixi.lock"):
        assert (workspace / name).read_bytes() == (FIXTURE / name).read_bytes()
    return dict(pixi_requests=len(requests), pixi_bytes=sum(sizes.values()),
                pixi_disk=disk() - before, pixi_ms=round(elapsed * 1000, 3))
