"""Audit Julia imports and child arguments in a separate, instrumented release run."""

import argparse
from hashlib import sha256
import os
from pathlib import Path
import re
import shlex
import shutil
import subprocess
from tempfile import TemporaryDirectory
import tomllib

from locked import RGV, ROOT
from locked_paths import relocate
from precompile_release import FIXTURE, GENERAL, TREE


PKG = "44cfe95a-1eb2-52ea-b672-e2afdf69b78f"
IMPORT = re.compile(r"\b(?:(?:using|import)\s+Pkg\b|Pkg\.)")


def production():
    src = ROOT / "src"
    for path in src.rglob("*"):
        if path.suffix not in (".jl", ".rs") or "tests" in path.relative_to(src).parts or path.name == "tests.rs":
            continue
        for line in path.read_text().splitlines():
            if not line.lstrip().startswith(("//", "#")):
                assert not IMPORT.search(line), (path, line)


def launcher(root, julia):
    runtime = root / "runtime"
    binary = runtime / "bin/julia"
    binary.parent.mkdir(parents=True)
    for name in ("include", "lib", "libexec", "share", "local"):
        (runtime / name).symlink_to(julia.parents[1] / name)
    probe = Path(__file__).with_suffix(".jl").resolve()
    binary.write_text(f'#!/bin/sh\nexec {shlex.join([str(julia), "-L", str(probe)])} "$@"\n')
    binary.chmod(0o755)
    return binary


def check(root, julia, seed):
    wrapper = launcher(root, julia)
    app, package = relocate(root)
    (app / "Manifest.toml").unlink()
    config = app / "Project.toml"
    with config.open("a") as stream:
        stream.write('[sources]\nLocalPkg = {path = "../LocalPkg"}\n')
    cache, depot = root / "cache", root / "depot"
    registry = seed / "cache/registries-v1" / GENERAL / TREE
    cli = [RGV, "--julia", wrapper, "--project", app, "--depot", depot]

    def audit(case, *args, fail=None, caller=None):
        logs = root / case
        logs.mkdir()
        env = dict(os.environ, HOME=str(root), JULIA_LOAD_PATH="@:@stdlib", JULIA_PKG_OFFLINE="true",
                   JULIA_DEPOT_PATH=f"{depot}:", RGV_CACHE_DIR=str(cache),
                   RGV_AUDIT_LOG=str(logs), RGV_AUDIT_BIN=str(wrapper.parent))
        trace = root / "trace"
        result = subprocess.run([
            "strace", "-f", "-qq", "--seccomp-bpf", "-s", "131072",
            "-e", "trace=execve,execveat,socket", "-e", "inject=socket:error=ENETUNREACH",
            "-o", trace, *cli, *args,
        ], env=env, cwd=root, text=True, capture_output=True, timeout=240)
        calls = trace.read_text()
        assert "socket(AF_INET" not in calls and "execveat(" not in calls, calls
        assert result.returncode == (1 if fail else 0), result.stderr
        if fail:
            assert fail.lower() in result.stderr.lower(), result.stderr
        assert not IMPORT.search(calls), calls
        processes = {}
        for pid, path, command in re.findall(r'^(\d+)\s+execve\("([^"]+)", (.*)', calls, re.M):
            if path == str(julia):
                assert "--startup-file=no" in command, command
                processes[pid] = command
        assert processes.keys() == {log.name for log in logs.iterdir()}, calls
        events = []
        for log in logs.iterdir():
            start, *loads, end = log.read_text().splitlines()
            assert start.startswith("start ") and end.startswith("exit "), log
            assert PKG not in start
            if PKG in end or any(PKG in item for item in loads):
                paths = re.findall(r'"(/[^"]+)"', processes[log.name])
                assert caller in [Path(path).resolve() for path in paths], (case, caller, paths)
                assert any(PKG in item for item in loads), log.read_text()
                print("Pkg imported by", caller, "pid", log.name)
            events.extend(loads)
        if caller:
            assert any(PKG in item for item in events), events
        print(case, len(processes), "Julia processes,", len(events), "load events")
        return calls, events

    options = ["--offline", "--registry", registry]
    audit("solve", "sync", *options)
    calls, _ = audit("compile", "precompile", "--offline")
    assert "--output-ji" in calls, calls
    _, events = audit("run", "run", app / "main.jl", package / "src/LocalPkg.jl")
    assert any("LocalPkg" in item for item in events)
    before = config.read_bytes()
    config.write_bytes(before + b'[compat]\nLocalPkg = "99"\n')
    audit("conflict", "sync", *options, "--precompile", fail="LocalPkg")
    config.write_bytes(before)

    hook = package / ".pkg/platform_augmentation.jl"
    hook.parent.mkdir()
    hook.write_text('error("must not run")\n')
    audit("unsupported", "sync", "--locked", "--offline", "--precompile", fail="unsupported hook")
    hook.unlink()

    data = tomllib.loads((FIXTURE / "Manifest-v1.12.toml").read_text())
    tree = data["deps"]["Preferences"][0]["git-tree-sha1"]
    (package / "Artifacts.toml").write_text(f"""[Weights]
lazy = true
git-tree-sha1 = "{tree}"
[[Weights.download]]
url = "https://example.invalid/weights"
sha256 = "{sha256(b'').hexdigest()}"
""")
    source = cache / "trees" / tree
    source.mkdir(parents=True)
    (source / "bad").write_bytes(b"corrupt")
    prefetch = ["sync", "--locked", "--offline", "--prefetch-artifact", "LocalPkg:Weights"]
    audit("corrupt", *prefetch, "--precompile", fail="Weights")
    if source.exists():
        source.rename(root / "bad")
    shutil.copytree(seed / "cache/trees" / tree, source)
    audit("prefetched", *prefetch)
    lazy = package / "lazy.jl"
    lazy.write_text('using LazyArtifacts\n@assert occursin("Preferences", readline(artifact"Weights/Project.toml"))\n')
    _, events = audit("lazy", "run", lazy, caller=lazy)
    assert any("LazyArtifacts" in item for item in events)
    script = app / "import.jl"
    script.write_text("import Pkg\n")
    audit("user", "run", script, caller=script)
    selector = hook.with_name("select_artifacts.jl")
    selector.write_text('import Pkg\nprint(read("../Artifacts.toml", String))\n')
    audit("hook", *prefetch, "--allow-artifact-hooks", caller=selector)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("julia", type=Path)
    parser.add_argument("--seed", type=Path, required=True)
    args = parser.parse_args()
    production()
    with TemporaryDirectory() as tmp:
        check(Path(tmp).resolve(), args.julia.resolve(strict=True), args.seed.resolve(strict=True))
