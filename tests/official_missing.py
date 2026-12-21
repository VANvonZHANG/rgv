"""Replace one missing or corrupt input and retry the relocated project offline."""

import argparse
from pathlib import Path
import shutil
import subprocess
from tempfile import TemporaryDirectory

from locked import RGV, ZSTD_TREE, inputs
from locked_recovery import SOURCE, UUID
from official_manifest import RELEASE, SAVED


def retry(root, relative, product, identity, damage, corrupt):
    project, cache, depot = root / "project", root / "cache", root / "depot"
    before = inputs(project)
    target = cache / relative
    saved = target.rename(root / "good")
    if corrupt:
        if saved.is_dir():
            target.mkdir()
            (target / "incomplete").write_bytes(b"damaged")
        else:
            target.write_bytes(b"{")

    strace = shutil.which("strace")
    assert strace, "Install strace to check offline network access"
    trace = root / "sockets"

    def run(*args, failure=None):
        result = subprocess.run([
            strace, "-f", "-qq", "--seccomp-bpf", "-e", "trace=socket", "-e",
            "inject=socket:error=ENETUNREACH", "-o", trace, RGV, "--project", project, *args,
        ], cwd=root, env=dict(HOME=root, PATH="", RGV_CACHE_DIR=cache),
            text=True, capture_output=True, timeout=240)
        assert "socket(AF_INET" not in trace.read_text(), trace.read_text()
        assert inputs(project) == before
        if failure:
            assert result.returncode == 1 and not result.stdout, result
            assert all(item in result.stderr for item in failure), result.stderr
            assert not (root / product).exists(), product
            print(result.stderr.strip(), flush=True)
        else:
            assert result.returncode == 0, result.stderr
        return result.stdout.strip()

    install = ["julia", "install", "--offline"]
    restore = ["--depot", depot, "sync", "--locked", "--offline"]
    runtime = relative.parent == SAVED
    julia = cache / "julia-v1" / RELEASE / "bin/julia"
    if not runtime:
        installed = run(*install)
        assert installed == str(julia)
    detail = damage if corrupt else str(target)
    run(*(install if runtime else restore), failure=[*identity, detail])
    if corrupt:
        target.rename(root / "bad")
    saved.rename(target)
    if runtime:
        installed = run(*install)
        assert installed == str(julia)
    run(*restore)
    output = run("--depot", depot, "run", project / "smoke.jl")
    assert f"Zstd tree: {ZSTD_TREE}" in output.splitlines(), output
    assert "Zstd version 10507; round trip matched all 256 bytes" in output, output
    print("Recovered", relative, "offline after", "damage" if corrupt else "removal", flush=True)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("portable", type=Path)
    args = parser.parse_args()
    source = Path(SOURCE).name
    runtime = Path("cache/julia-v1") / RELEASE
    for case in [
        (Path("trees") / source, "depot/packages/Zstd_jll/YX1LN",
         ["Zstd_jll", UUID, source], "tree mismatch"),
        (Path("trees") / ZSTD_TREE, Path("depot/artifacts") / ZSTD_TREE,
         ["Artifact Zstd", ZSTD_TREE], "tree mismatch"),
        (SAVED / "archive.tar.gz", runtime, ["1.12.7", RELEASE.name], "archive size mismatch"),
        (SAVED / "metadata.json", runtime, ["1.12.7", RELEASE.name], "invalid retained release metadata"),
    ]:
        for corrupt in (False, True):
            with TemporaryDirectory() as tmp:
                root = Path(tmp).resolve() / "moved"
                shutil.copytree(args.portable, root, symlinks=True)
                retry(root, *case, corrupt)
