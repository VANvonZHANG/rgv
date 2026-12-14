"""Replay the reference install using an already prepared local mirror."""

import argparse
from collections import Counter
from functools import partial
import hashlib
from http.server import SimpleHTTPRequestHandler, ThreadingHTTPServer
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
from threading import Thread

FIXTURE = Path(__file__).resolve().parent


def replay(mirror, julia):
    inventories = [FIXTURE / "objects.sha256", FIXTURE / f"{os.uname().machine}-linux-gnu.sha256"]
    objects = [line.split()[1] for file in inventories for line in file.read_text().splitlines()]
    requests = Counter()

    class Handler(SimpleHTTPRequestHandler):
        def log_request(self, code="-", size="-"):
            if self.command == "GET" and code == 200:
                requests[self.path] += 1
            super().log_request(code, size)

    handler = partial(Handler, directory=mirror)
    with tempfile.TemporaryDirectory() as tmp, ThreadingHTTPServer(("127.0.0.1", 0), handler) as server:
        project = Path(tmp) / "project"
        project.mkdir()
        inputs = ["Project.toml", "Manifest.toml"]
        for name in [*inputs, "smoke.jl"]:
            shutil.copyfile(FIXTURE / name, project / name)
        depot = Path(tmp) / "depot"
        depot.mkdir()
        env = dict(os.environ, JULIA_DEPOT_PATH=str(depot), JULIA_LOAD_PATH="@:@stdlib",
                   JULIA_PKG_SERVER=f"http://127.0.0.1:{server.server_port}",
                   JULIA_PKG_PRECOMPILE_AUTO="0")
        command = [julia, "--startup-file=no", f"--project={project}"]
        thread = Thread(target=server.serve_forever)
        thread.start()
        try:
            subprocess.run([*command, "--compiled-modules=existing", "-e",
                            'using Pkg; @assert VERSION == v"1.12.7"; Pkg.instantiate(; manifest=true)'],
                           check=True, env=env)
            subprocess.run([*command, str(project / "smoke.jl")], check=True, env=env)
        finally:
            server.shutdown()
            thread.join()
        for name in inputs:
            data = (project / name).read_bytes()
            if data != (FIXTURE / name).read_bytes():
                raise RuntimeError(f"{name} changed during the restore")
            print(f"{name} SHA-256 {hashlib.sha256(data).hexdigest()}")
        for obj in objects:
            count = requests[f"/{obj}"]
            print(f"{count} GET /{obj}")
            if not count:
                raise RuntimeError(f"Pkg did not retrieve {obj} from the local mirror")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("mirror", type=Path)
    parser.add_argument("--julia", default="julia", help="path to the Julia 1.12.7 executable")
    args = parser.parse_args()
    replay(args.mirror.resolve(), args.julia)
