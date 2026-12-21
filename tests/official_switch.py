"""Switch between two installed official Julia releases with no Julia on PATH."""

import argparse
from pathlib import Path
import shutil
import subprocess
from tempfile import TemporaryDirectory

from locked import COMMANDS, RGV, inputs, mirror_server
from locked_paths import relocate
from resolve import registry_at
from runtime import juliaup


def project(root, version):
    app, package = relocate(root)
    lock = app / "Manifest.toml"
    if version == "1.13.2":
        text = lock.read_text().replace("1.12.7", version).replace('"2.0"', '"2.1"')
        lock.write_text(text)
        lock.rename(app / "Manifest-v1.13.toml")
    (package / "src/LocalPkg.jl").write_text("""module LocalPkg
open(ENV["TRACE"], "w") do io
    println(io, VERSION)
    println(io, realpath(Sys.BINDIR))
    println(io, Base.active_project())
    println.(Ref(io), DEPOT_PATH)
end
end
""")
    (app / "main.jl").write_text("""using LocalPkg, TOML
println(VERSION)
println(realpath(Sys.BINDIR))
println(Base.active_project())
println(realpath(pkgdir(TOML)))
println.(DEPOT_PATH)
""")
    return app


def switch(root, cache, julia12, julia13, proxy):
    depot, shared = root / "depot", root / "shared"
    registry = shared / "registries/Fixture"
    registry.mkdir(parents=True)
    registry_at(registry)
    env = dict(HOME=root, PATH="", RGV_CACHE_DIR=cache, HTTPS_PROXY=proxy,
               JULIA_PKG_OFFLINE="true", JULIA_PKG_SERVER="")
    a = project(root / "A", "1.12.7")
    c = project(root / "C", "1.13.2")
    before = inputs(a.parent), inputs(c.parent)
    first = (a, "1.12.7", julia12)
    for app, version, binary in [first, (c, "1.13.2", julia13), first]:
        trace = root / version
        env["TRACE"] = trace
        cli = [RGV, "--project", app, "--depot", depot, "--reuse-depot", shared]
        for command in COMMANDS:
            subprocess.run([*cli, command, "--locked"], env=env, check=True, timeout=60)
        expected = [version, str(binary.parent), str(app / "Project.toml")]
        if not trace.exists():
            subprocess.run([*cli, "precompile", "--jobs", "1"], env=env, check=True, timeout=180)
            compiled = trace.read_text().splitlines()
            assert compiled[:5] == [*expected, str(depot), str(shared)], compiled
        output = subprocess.check_output([*cli, "run", app / "main.jl"], env=env, text=True, timeout=90)
        stdlib = binary.parents[1] / "share/julia/stdlib" / f"v{version.rsplit('.', 1)[0]}" / "TOML"
        assert output.splitlines()[:6] == [*expected, str(stdlib), str(depot), str(shared)], output
        assert before == (inputs(a.parent), inputs(c.parent))
        print(app, version, binary)

    probe = root / "probe.jl"
    probe.write_text("println(VERSION)")
    run = [RGV, "--project", a, "run", probe]
    output = subprocess.check_output(run, env=dict(env, PATH=julia13.parent), text=True, timeout=60)
    assert output.strip() == "1.13.2", output

    def reject(detail, *flags, **overrides):
        result = subprocess.run([*run[:3], *flags, *run[3:]], env=env | overrides,
                                text=True, capture_output=True, timeout=30)
        assert result.returncode == 1 and not result.stdout and detail in result.stderr, result

    reject("cannot locate Julia", "--julia", root / "missing")
    reject("Pixi", PIXI_ENVIRONMENT_NAME="absent", CONDA_PREFIX=root)
    launcher = juliaup(root / "launcher", julia12, julia13)
    reject("not installed", "--channel", "absent", PATH=launcher.parent,
           JULIAUP_DEPOT_PATH=launcher.parent)
    reject("not installed", PATH=launcher.parent, JULIAUP_DEPOT_PATH=launcher.parent,
           JULIAUP_CHANNEL="absent")
    reject("1.12.7", RGV_CACHE_DIR=root / "empty")
    check_cached_metadata(root, a, cache, julia12, env, reject)
    lock = a / "Manifest.toml"
    original = lock.read_text()
    lock.write_text(original.replace("1.12.7", "1.12.6"))
    reject("1.12.6")
    lock.write_text(original)
    (a / "Manifest-v1.13.toml").write_bytes((c / "Manifest-v1.13.toml").read_bytes())
    reject("ambiguous")


def check_cached_metadata(root, app, cache, binary, env, reject):
    isolated = root / "isolated"
    release = binary.parents[1]
    copy = isolated / release.relative_to(cache)
    copy.parent.mkdir(parents=True)
    copy.symlink_to(release)
    reject("invalid Julia executable", RGV_CACHE_DIR=isolated)
    copy.unlink()
    header = Path("include/julia/julia_version.h")
    toml = Path("share/julia/stdlib/v1.12/TOML/Project.toml")
    for path in (header, toml):
        (copy / path).parent.mkdir(parents=True)
        shutil.copyfile(release / path, copy / path)
    trap = copy / "bin/julia"
    trap.parent.mkdir()
    trap.write_text('#!/bin/sh\necho launched > "$HOME/launch"\nexit 42\n')
    trap.chmod(0o755)
    for command in COMMANDS:
        subprocess.run([RGV, "--project", app, command, "--locked"],
                       env=dict(env, RGV_CACHE_DIR=isolated), check=True, timeout=60)
    assert not (root / "launch").exists()
    (copy / header).write_text((copy / header).read_text().replace("1.12.7", "1.12.6"))
    reject("1.12.6", RGV_CACHE_DIR=isolated)
    assert not (root / "launch").exists()
    (copy.parent / ("b" * 64)).mkdir()
    reject("ambiguous", RGV_CACHE_DIR=isolated)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("cache", type=Path)
    parser.add_argument("julia12", type=Path)
    parser.add_argument("julia13", type=Path)
    args = parser.parse_args()
    with TemporaryDirectory() as tmp:
        root = Path(tmp).resolve()
        with mirror_server(root) as (proxy, requests):
            switch(root, args.cache.resolve(), args.julia12.resolve(), args.julia13.resolve(), proxy)
            assert not requests, requests
