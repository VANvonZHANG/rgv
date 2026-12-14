"""Retry locked restores after corruption, interruption and competing writers."""

import argparse
from contextlib import contextmanager
import gzip
from hashlib import sha256
from http.server import SimpleHTTPRequestHandler
from io import BytesIO
import os
from pathlib import Path
import shutil
import subprocess
import tarfile
from tempfile import TemporaryDirectory
from threading import Event
import time

from locked import OBJECTS, RGV, copy_project, inputs, julia_binary, mirror_server, restore, restore_env


UUID = "3161d3a3-bdf6-5164-811a-617609db77b4"
SOURCE = next(path for path in OBJECTS if UUID in path)
ARTIFACT = next(path for path in OBJECTS if path.startswith("/artifact/"))
TREE = Path(ARTIFACT).name


def tamper(original, destination, entry):
    with tarfile.open(original) as source, tarfile.open(destination, "w:gz") as output:
        for member in source:
            if member.name == entry:
                if member.issym():
                    member.linkname = "./" + member.linkname
                else:
                    member.mode ^= 0o100
            output.addfile(member, source.extractfile(member) if member.isfile() else None)


def check_corruption(root, mirror, julia):
    project, depot, local = root / "project", root / "depot", root / "mirror"
    copy_project(project)
    for path in OBJECTS:
        target = local / path[1:]
        target.parent.mkdir(parents=True, exist_ok=True)
        shutil.copyfile(mirror / path[1:], target)

    with mirror_server(local) as (url, requests):
        env = restore_env(root, url, julia)
        wrapper = depot / "packages/Zstd_jll/YX1LN"
        for command, path, entry, destination in [
            ("instantiate", SOURCE, None, wrapper),
            ("sync", SOURCE, "src/Zstd_jll.jl", wrapper),
            ("instantiate", ARTIFACT, "bin/unzstd", depot / "artifacts" / TREE),
        ]:
            original, altered = mirror / path[1:], local / path[1:]
            if entry is None:
                altered.write_bytes(original.read_bytes()[:-8])
                cause = "unexpected end of file"
            else:
                tamper(original, altered, entry)
                cause = "tree mismatch"
            error = restore(command, project, depot, env, succeeds=False)
            for detail in ("Zstd_jll", UUID, Path(path).name, cause):
                assert detail in error, error
            if path == ARTIFACT:
                assert "Artifact Zstd" in error, error
            assert not destination.exists()
            assert not (root / "cache/trees" / Path(path).name).exists()
            shutil.copyfile(original, altered)

        restore("sync", project, depot, env)
        assert sorted(requests) == sorted([*OBJECTS, SOURCE, SOURCE, ARTIFACT]), requests
        check_direct_download(root / "direct", local, julia, url, requests)


def check_direct_download(root, local, julia, url, requests):
    project, depot = root / "project", root / "depot"
    copy_project(project)
    env = restore_env(root, url, julia)
    archive = (local / ARTIFACT[1:]).rename(local / "direct.tar.gz")
    data = archive.read_bytes()
    binding = (f'[Zstd]\ngit-tree-sha1 = "{TREE}"\n[[Zstd.download]]\n'
               f'url = "{url}/direct.tar.gz"\nsha256 = "{sha256(data).hexdigest()}"\n').encode()
    payload = BytesIO()
    with tarfile.open(fileobj=payload, mode="w") as package:
        info = tarfile.TarInfo("Artifacts.toml")
        info.size = len(binding)
        package.addfile(info, BytesIO(binding))
    tree = subprocess.check_output(
        [julia, "--startup-file=no", "-e", "using Tar; print(Tar.tree_hash(stdin))"],
        input=payload.getvalue(), timeout=90,
    ).decode()
    (local / "package" / UUID / tree).write_bytes(gzip.compress(payload.getvalue()))
    manifest = project / "Manifest.toml"
    manifest.write_text(manifest.read_text().replace(Path(SOURCE).name, tree))

    requests.clear()
    archive.write_bytes(gzip.compress(gzip.decompress(data), mtime=1))
    error = restore("sync", project, depot, env, succeeds=False)
    for detail in ("Zstd_jll", UUID, "Artifact Zstd", TREE, "SHA-256 mismatch"):
        assert detail in error, error
    assert not (depot / "artifacts" / TREE).exists()
    assert not (root / "cache/trees" / TREE).exists()
    archive.write_bytes(data)
    restore("instantiate", project, depot, env)
    sources = [path for path in OBJECTS if path not in (SOURCE, ARTIFACT)]
    assert sorted(requests) == sorted([
        *sources, f"/package/{UUID}/{tree}", ARTIFACT, ARTIFACT, "/direct.tar.gz", "/direct.tar.gz"
    ]), requests
    assert (depot / "artifacts" / TREE / "bin/zstd").is_file()


def wait_for_lock(peer, path):
    stat = path.stat()
    key = f"{os.major(stat.st_dev):02x}:{os.minor(stat.st_dev):02x}:{stat.st_ino}"
    waiter = ["->", "FLOCK", "ADVISORY", "WRITE", str(peer.pid), key]
    deadline = time.monotonic() + 30
    while peer.poll() is None and time.monotonic() < deadline:
        with open("/proc/locks") as locks:
            if any(line.split()[1:7] == waiter for line in locks):
                print(f"PID {peer.pid} blocked on {path}")
                return
        time.sleep(0.01)
    raise AssertionError(f"PID {peer.pid} did not block on {path}, exit={peer.returncode}")


def check_interruption(root, mirror, cache, julia):
    project, depot = root / "project", root / "depot"
    copy_project(project)
    before = inputs(project)
    started, retrying, release = Event(), Event(), Event()

    class PauseArtifact(SimpleHTTPRequestHandler):
        def copyfile(self, source, output):
            if self.path == ARTIFACT:
                output.write(source.read(8192))
                first = not started.is_set()
                (started if first else retrying).set()
                if not release.wait(60) or first:
                    return
            super().copyfile(source, output)

    @contextmanager
    def launch(command):
        with subprocess.Popen([*cli, command, "--locked"], env=env) as process:
            try:
                yield process
            finally:
                process.kill()

    with mirror_server(mirror, PauseArtifact) as (url, requests):
        env = restore_env(root, url, julia)
        env["RGV_CACHE_DIR"] = str(cache)
        cli = [RGV, "--julia", env["JULIA"], "--project", project, "--depot", depot]
        with launch("sync") as interrupted:
            assert started.wait(30), requests
            assert interrupted.poll() is None
        assert not (depot / "artifacts" / TREE).exists()
        assert not (cache / "trees" / TREE).exists()
        try:
            with launch("instantiate") as retry:
                assert retrying.wait(30), requests
                with launch("sync") as peer:
                    wait_for_lock(peer, depot / "artifacts" / f"{TREE}.lock")
                    release.set()
                    assert peer.wait(timeout=60) == 0
                    assert retry.wait(timeout=60) == 0
        finally:
            release.set()
        assert inputs(project) == before and not Path(env["JULIA_LOG"]).exists()
        restore("instantiate", project, depot, env, "--offline")
        assert sorted(requests) == sorted([*OBJECTS, ARTIFACT]), requests
        output = subprocess.check_output([RGV, "--julia", julia, "--project", project, "--depot", depot,
                                          "run", project / "smoke.jl"], text=True, timeout=120)
        assert "Zstd version 10507; round trip matched all 256 bytes" in output, output
        print(output, end="")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("mirror", type=Path)
    args = parser.parse_args()
    julia = julia_binary()
    with TemporaryDirectory() as tmp:
        root = Path(tmp)
        check_corruption(root / "integrity", args.mirror, julia)
        shm = "/dev/shm" if os.access("/dev/shm", os.W_OK | os.X_OK) else None
        with TemporaryDirectory(dir=shm) as cache:
            print("Separate cache filesystem:", Path(cache).stat().st_dev != root.stat().st_dev)
            check_interruption(root / "interrupted", args.mirror, Path(cache), julia)
