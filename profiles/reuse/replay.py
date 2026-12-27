"""Compare verified workloads against local HTTP mirrors with empty and warm object stores."""

import argparse
import csv
from pathlib import Path
import os
import shutil
import subprocess
import sys
from tempfile import TemporaryDirectory
from time import perf_counter
import tomllib

import setup_pixi

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]
sys.path.insert(0, str(ROOT / "tests"))
from locked import mirror_server
from reuse_prefix import activation
from reuse_joint import TREES, choices

CASES = {
    "yaml": (HERE / "yaml", HERE / "yaml/check.jl", [], ["Libiconv"], "verified UTF-16 YAML"),
    "joint": (ROOT / "tests/joint", ROOT / "tests/joint/check.jl", ["Zstd"],
              ["Zstd", "Libiconv"], "both codecs and commands matched"),
    "static": (HERE / "static", ROOT / "profiles/precompile/StaticArrays/smoke.jl",
               ["hello world", "--flag"], [], "verified"),
}


def objects(project, trees):
    deps = tomllib.loads((project / "Manifest.toml").read_text())["deps"]
    paths = {f"/package/{pkg['uuid']}/{pkg['git-tree-sha1']}"
             for pkg, in deps.values() if "git-tree-sha1" in pkg}
    return paths | {"/artifact/" + TREES[name] for name in trees}


def prepare(mirror):
    for project, _, _, trees, _ in CASES.values():
        for path in sorted(objects(project, trees)):
            target = mirror / path[1:]
            if not target.exists():
                subprocess.run(["curl", "-fsSL", "--create-dirs", "--remove-on-error", "--retry", "3",
                                "-o", target, "https://storage.julialang.net" + path], check=True)


def disk(path):
    return int(subprocess.check_output(["du", "-sB1", path]).split()[0])


def sample(root, env, mirror, requests, name, mapped):
    project, script, arguments, trees, success = CASES[name]
    app = root / "app"
    app.mkdir(parents=True)
    files = ["Project.toml", "Manifest.toml"]
    for file in files:
        shutil.copyfile(project / file, app / file)
    flags = choices(mapped)
    command = ["rgv", "--project", app, "--depot", root / "depot"]
    env = dict(env, RGV_CACHE_DIR=str(root / "cache"))

    def timed(*args):
        start = perf_counter()
        output = subprocess.check_output([*command, *args], cwd=root, env=env, text=True)
        return round((perf_counter() - start) * 1000, 3), output

    for state in ("existing", "warm"):
        requests.clear()
        before = disk(root)
        restore, _ = timed("sync", "--locked", *flags)
        run, result = timed("run", *flags, script, *arguments, *mapped)
        assert success in result, result
        growth = disk(root) - before
        expected = objects(project, set(trees) - set(mapped)) if state == "existing" else set()
        assert sorted(requests) == sorted(expected), requests
        for file in files:
            assert (app / file).read_bytes() == (project / file).read_bytes()
        inspect, report = timed("reuse", "inspect")
        assert "Pixi zstd" in report and sorted(requests) == sorted(expected)
        artifact = [p for p in expected if p.startswith("/artifact/")]
        def size(paths):
            return sum((mirror / path[1:]).stat().st_size for path in paths)

        yield dict(project=name, provider="+".join(mapped) or "native", state=state,
                   requests=len(requests), trees=len(expected), bytes=size(expected),
                   artifacts=len(artifact), artifact_bytes=size(artifact), disk=growth,
                   restore_ms=restore, run_ms=run, inspect_ms=inspect)


def replay(args):
    mirror = args.mirror.resolve()
    setup_pixi.prepare(mirror)
    prepare(mirror)
    writer = None
    with args.output.open("x") as output, mirror_server(mirror) as (url, requests):
        for trial in range(1, args.pairs + 1):
            for mapped in (False, True) if trial % 2 else (True, False):
                with TemporaryDirectory() as tmp:
                    root = Path(tmp).resolve()
                    workspace = root / "pixi"
                    env = dict(os.environ, HOME=str(root), JULIA_PKG_SERVER=url, JULIA_PKG_OFFLINE="false",
                               JULIA_NUM_THREADS="1", OPENBLAS_NUM_THREADS="1", JULIA_NUM_PRECOMPILE_TASKS="2",
                               PIXI_CACHE_DIR=str(workspace / ".pixi/cache"))
                    setup = setup_pixi.install(workspace, mirror, env)
                    active = activation(workspace, "zstd", env)
                    for name, (_, _, _, trees, _) in CASES.items():
                        if mapped and not trees:
                            continue
                        selected = trees if mapped else []
                        for sample_row in sample(root / name, active, mirror, requests, name, selected):
                            row = dict(pair=trial, side="mapped" if mapped else "native", **setup, **sample_row)
                            if writer is None:
                                writer = csv.DictWriter(output, fieldnames=row, lineterminator="\n")
                                writer.writeheader()
                            writer.writerow(row)
                            output.flush()
                            print(row, flush=True)
                    for file in ("pixi.lock", "pixi.toml"):
                        assert (workspace / file).read_bytes() == (setup_pixi.FIXTURE / file).read_bytes()


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("mirror", type=Path)
    parser.add_argument("output", type=Path)
    parser.add_argument("--pairs", default=5, type=int)
    replay(parser.parse_args())
