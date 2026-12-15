"""Run a trusted local build in the selected Julia and load its generated file."""

import os
from pathlib import Path
import subprocess
from tempfile import TemporaryDirectory

from locked import COMMANDS, RGV, inputs, julia_binary
from locked_paths import UUID, relocate, run_local


def check(root, command, julia):
    app, package = relocate(root)
    depot = root / "depot"
    startup = depot / "config/startup.jl"
    startup.parent.mkdir(parents=True)
    startup.write_text('error("unexpected startup")')
    source = package / "src/LocalPkg.jl"
    source.write_text('module LocalPkg\ninclude("../deps/value.jl")\nend\n')
    script = package / "deps/build.jl"
    script.parent.mkdir()
    script.write_text("""
@assert VERSION == v"1.12.7"
@assert isempty(ARGS)
@assert pwd() == @__DIR__
@assert first(DEPOT_PATH) == ENV["EXPECTED_DEPOT"]
@assert ENV["JULIA_PKG_OFFLINE"] == "true"
write("value.jl", "value() = 42")
""")
    env = dict(os.environ, EXPECTED_DEPOT=str(depot), RGV_CACHE_DIR=str(root / "cache"))
    cli = [RGV, "--project", app, "--julia", julia, "--depot", depot, command]
    before = inputs(app)
    allow = "--allow-build-scripts"
    for flags in [[], ["--allow-artifact-hooks"]]:
        result = subprocess.run([*cli, "--locked", *flags], env=env, capture_output=True, text=True)
        assert result.returncode and all(s in result.stderr for s in (UUID, "LocalPkg", allow))
        assert not script.with_name("value.jl").exists()
    separate = script.with_name("Project.toml")
    separate.write_text("[deps]\n")
    cmd = [*cli, "--locked", "--offline", allow]
    result = subprocess.run(cmd, env=env, capture_output=True, text=True)
    assert result.returncode and "dependency resolution" in result.stderr, result.stderr
    separate.unlink()
    subprocess.run(cmd, check=True, env=env, timeout=90)
    assert run_local(app, source, depot, julia, env) == "42"
    assert inputs(app) == before


if __name__ == "__main__":
    julia = julia_binary()
    with TemporaryDirectory() as tmp:
        for command in COMMANDS:
            check(Path(tmp) / command, command, julia)
