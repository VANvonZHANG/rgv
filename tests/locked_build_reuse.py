"""Reuse complete builds and retry interrupted ones from a prepared cache."""

import os
from pathlib import Path
import signal
import subprocess
from tempfile import TemporaryDirectory
import time

from locked import COMMANDS, RGV, inputs, julia_binary, mirror_server
from locked_build_sources import prepare
from locked_paths import UUID, relocate, run_local


COUNT = 'open(io -> println(io, ENV["JULIA_PKG_OFFLINE"]), ENV["TRACE"], "a")\n'
BUILD = COUNT + """if isfile(ENV["PAUSE"])
    write("deps.jl", "value() = -1")
    rm(ENV["PAUSE"])
    sleep(180)
end
write("deps.jl", "value() = 42")
"""


def check_local(root, julia, command):
    app, package = relocate(root)
    trace, depot = root / "trace", root / "depot"
    env = dict(os.environ, TRACE=str(trace), RGV_CACHE_DIR=str(root / "cache"))
    source = package / "src/LocalPkg.jl"
    source.write_text('module LocalPkg\ninclude("../deps/deps.jl")\nend\n')
    script = package / "deps/build.jl"
    script.parent.mkdir()
    cli = [RGV, "--project", app, "--julia", julia, "--depot", depot,
           command, "--locked", "--allow-build-scripts", "--offline"]
    for count, value in enumerate([21, 42, 42], 1):
        if count == 3:
            script.with_name("deps.jl").unlink()
        else:
            script.write_text(COUNT + f'write("deps.jl", "value() = {value}")\n')
        for _ in range(2):
            subprocess.run(cli, env=env, check=True, timeout=90)
        assert trace.read_text().splitlines() == ["true"] * count
        assert run_local(app, source, depot, julia, env) == str(value)


def check_offline(root, julia, command):
    app, tree = prepare(root, script=BUILD)
    before = inputs(app)
    trace, pause = root / "trace", root / "pause"
    with mirror_server(root / "mirror") as (url, requests):
        env = dict(os.environ, TRACE=str(trace), PAUSE=str(pause), JULIA_PKG_SERVER=url,
                   JULIA_PKG_OFFLINE="false", RGV_CACHE_DIR=str(root / "cache"))
        cli = [RGV, "--project", app, "--julia", julia, "--depot"]
        flags = [command, "--locked", "--allow-build-scripts"]
        subprocess.run([*cli, root / "warm", *flags], env=env, check=True, timeout=90)
        assert requests == [f"/package/{UUID}/{tree}"], requests
        requests.clear()
        depot = root / "offline"
        restore = [*cli, depot, *flags, "--offline"]
        pause.touch()
        with subprocess.Popen(restore, env=env, start_new_session=True) as process:
            try:
                deadline = time.monotonic() + 90
                while pause.exists():
                    assert process.poll() is None and time.monotonic() < deadline
                    time.sleep(0.05)
            finally:
                if process.poll() is None:
                    os.killpg(process.pid, signal.SIGKILL)
        assert process.returncode == -signal.SIGKILL
        for _ in range(2):
            subprocess.run(restore, env=env, check=True, timeout=90)
        assert trace.read_text().splitlines() == ["false", "true", "true"]
        output = subprocess.check_output([*cli, depot, "run", app / "main.jl"],
                                         env=env, text=True, timeout=120)
        value, loaded = output.splitlines()
        assert value == "42" and depot in Path(loaded).parents, output
        generated = Path(loaded).parents[1] / "deps/deps.jl"
        generated.unlink()
        subprocess.run(restore, env=env, check=True, timeout=90)
        assert trace.read_text().splitlines() == ["false", "true", "true", "true"]
        recovered = subprocess.check_output([*cli, depot, "run", app / "main.jl"],
                                            env=env, text=True, timeout=120)
        assert recovered.splitlines()[0] == "42", recovered
        assert not requests and inputs(app) == before, requests


if __name__ == "__main__":
    julia = julia_binary()
    with TemporaryDirectory() as tmp:
        for command in COMMANDS:
            check_local(Path(tmp) / command / "local", julia, command)
            check_offline(Path(tmp) / command / "registered", julia, command)
