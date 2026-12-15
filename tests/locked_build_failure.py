"""Diagnose a failed Julia build and retry it without changing the script."""

import os
from pathlib import Path
import subprocess
from tempfile import TemporaryDirectory

from locked import COMMANDS, RGV, inputs, julia_binary
from locked_paths import UUID, relocate, run_local


SCRIPT = """if !isfile(ENV["RGV_TEST_TOOL"])
    write("value.jl", "value() = -1")
    println("first line of build output")
    println(repeat("x", 16384))
    flush(stdout)
    println(stderr, "required tool missing")
    exit(17)
end
write("value.jl", "value() = 42")
"""


def check(root, julia, command):
    app, package = relocate(root)
    source = package / "src/LocalPkg.jl"
    source.write_text('module LocalPkg\ninclude("../deps/value.jl")\nend\n')
    script = package / "deps/build.jl"
    script.parent.mkdir()
    script.write_text(SCRIPT)
    before = inputs(app)
    tool = root / "tool"
    depot = root / "depot"
    env = dict(os.environ, RGV_TEST_TOOL=str(tool), RGV_CACHE_DIR=str(root / "cache"))
    cli = [RGV, "--project", app, "--julia", julia, "--depot", depot,
           command, "--locked", "--allow-build-scripts", "--offline"]
    result = subprocess.run(cli, env=env, text=True, capture_output=True, timeout=90)
    assert result.returncode == 17, result
    for detail in ("LocalPkg", UUID, "build.jl", "exit status: 17", "required tool missing"):
        assert detail in result.stderr, result.stderr
    assert "first line of build output" not in result.stderr
    log, = [path for path in depot.rglob("*.log") if str(path) in result.stderr]
    output = log.read_text()
    assert "first line of build output" in output and "required tool missing" in output
    assert inputs(app) == before

    tool.touch()
    subprocess.run(cli, env=env, check=True, timeout=90)
    assert run_local(app, source, depot, julia, env) == "42"
    assert log.read_text() == output
    assert inputs(app) == before


if __name__ == "__main__":
    julia = julia_binary()
    with TemporaryDirectory() as tmp:
        for command in COMMANDS:
            check(Path(tmp) / command, julia, command)
