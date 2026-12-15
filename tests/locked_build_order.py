"""Build a shared dependency before both consumers, even across a scriptless package."""

import argparse
import os
from pathlib import Path
import subprocess
from tempfile import TemporaryDirectory

from locked import COMMANDS, RGV, inputs, julia_binary, mirror_server
from locked_paths import MANIFEST, PACKAGE, relocate, run_local
from locked_platform import ZSTD, variant


def setup(root, url):
    app, package = relocate(root)
    (package / "Artifacts.toml").write_text(variant(url, ZSTD))
    ids = {name: f"80000000-0000-4000-8000-{i:012}" for i, name in
           enumerate(["Left", "Right", "Bridge", "Leaf"])}
    manifest = MANIFEST
    for name, deps in [
        ("LocalPkg", ["Left", "Right"]), ("Left", ["Bridge"]),
        ("Right", ["Leaf"]), ("Bridge", ["Leaf"]), ("Leaf", []),
    ]:
        pkg = package.parent / name
        metadata = PACKAGE
        if name != "LocalPkg":
            (pkg / "src").mkdir(parents=True)
            metadata = f'name = "{name}"\nuuid = "{ids[name]}"\nversion = "0.1.0"\n'
            manifest += f'\n[[deps.{name}]]\npath = "../{name}"\nuuid = "{ids[name]}"\nversion = "0.1.0"\n'
        links = ", ".join(f'{dep} = "{ids[dep]}"' for dep in deps)
        manifest += f'deps = {{ {links} }}\n'
        (pkg / "Project.toml").write_text(metadata + "[deps]\n" + links.replace(", ", "\n"))
        source = 'include("../deps/value.jl")'
        if name == "Bridge":
            source = "using Leaf\nvalue() = Leaf.value()"
        else:
            (pkg / "deps").mkdir()
            script = f'open(io -> println(io, "{name}"), ENV["TRACE"], "a")\n'
            if deps:
                script += f'using {", ".join(deps)}\n'
                value = " + ".join(f"{dep}.value()" for dep in deps)
            else:
                script += '@assert isfile(ENV["TOOL"])\n'
                value = "21"
            script += f'write("value.jl", "value() = $({value})")\n'
            (pkg / "deps/build.jl").write_text(script)
        (pkg / f"src/{name}.jl").write_text(f"module {name}\n{source}\nend\n")
    (app / "Manifest.toml").write_text(manifest)
    return app, package


def check(root, command, julia, url):
    app, package = setup(root, url)
    before = inputs(app)
    depot, trace = root / "depot", root / "trace"
    env = dict(os.environ, JULIA_PKG_SERVER=url, RGV_CACHE_DIR=str(root / "cache"),
               TRACE=str(trace), TOOL=str(depot / "artifacts" / ZSTD / "bin/zstd"))
    cli = [RGV, "--project", app, "--julia", julia, "--depot", depot,
           command, "--locked", "--allow-build-scripts"]
    leaf = package.parent / "Leaf/deps/build.jl"
    success = leaf.read_text()
    leaf.write_text(success + 'error("broken leaf")\n')
    failure = subprocess.run(cli, env=env, capture_output=True, text=True, timeout=90)
    assert failure.returncode != 0 and "Leaf" in failure.stderr, failure.stderr
    assert trace.read_text().splitlines() == ["Leaf"]
    trace.unlink()
    leaf.write_text(success)
    subprocess.run(cli, env=env, check=True, timeout=120)
    order = trace.read_text().splitlines()
    assert order[0] == "Leaf" and order[-1] == "LocalPkg", order
    assert sorted(order[1:-1]) == ["Left", "Right"], order
    assert run_local(app, package / "src/LocalPkg.jl", depot, julia, env) == "42"
    assert inputs(app) == before


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("mirror", type=Path)
    args = parser.parse_args()
    julia = julia_binary()
    with TemporaryDirectory() as tmp, mirror_server(args.mirror) as (url, requests):
        for command in COMMANDS:
            check(Path(tmp) / command, command, julia, url)
