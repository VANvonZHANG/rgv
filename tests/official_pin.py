"""Select a project-pinned Julia ahead of a different release on PATH."""

import argparse
import json
from pathlib import Path
import subprocess
from tempfile import TemporaryDirectory

from locked import COMMANDS, RGV, inputs, mirror_server
from official_switch import project
from resolve import registry_at
from runtime import juliaup, versioned_manifests


def check_pin(root, cache, julia12, julia13, proxy, requests):
    app = project(root, "1.12.7")
    versioned_manifests(app)
    config = app / "Project.toml"
    pin = '[rgv]\njulia = "1.12.7"\n'
    config.write_text(config.read_text() + pin)
    lock = app / "Manifest-v1.12.toml"
    other = app / "Manifest-v1.13.toml"
    other.write_text(other.read_text().replace("../LocalPkg", "../Missing"))
    depot, trace = root / "depot", root / "trace"
    registry = depot / "registries/Fixture"
    registry.mkdir(parents=True)
    registry_at(registry)
    env = dict(HOME=root, PATH=julia13.parent, RGV_CACHE_DIR=cache, HTTPS_PROXY=proxy,
               JULIA_PKG_SERVER=proxy, JULIA_PKG_OFFLINE="true", TRACE=trace)
    marker = root / "ran"
    probe = root / "probe.jl"
    probe.write_text('touch(only(ARGS))\nprintln(VERSION)\nprintln(realpath(Sys.BINDIR))\n')
    run = ["run", probe, marker]
    install = ["julia", "install", "--cache-dir", root / "empty"]

    def check(*args, error=None, contacts=0, **settings):
        before = inputs(app.parent)
        marker.unlink(missing_ok=True)
        requests.clear()
        result = subprocess.run([RGV, "--project", app, *args], env=env | settings,
                                capture_output=True, text=True, timeout=180)
        assert inputs(app.parent) == before
        assert requests == ["julialang-s3.julialang.org:443"] * contacts, (result, requests)
        if error:
            assert result.returncode == 1 and not result.stdout and error in result.stderr, result
            assert not marker.exists(), result
        else:
            assert result.returncode == 0, result
        return result.stdout.splitlines()

    restores = [[command, "--locked"] for command in COMMANDS]
    for action in restores:
        check("--depot", depot, *action, "--offline")
    expected = ["1.12.7", str(julia12.parent), str(config)]
    check("--depot", depot, "precompile", "--jobs", "1")
    assert trace.read_text().splitlines()[:3] == expected
    stdlib = julia12.parents[1] / "share/julia/stdlib/v1.12/TOML"
    assert check("--depot", depot, "run", app / "main.jl")[:4] == [*expected, str(stdlib)]
    check(*install, error="1.12.7", contacts=1)

    original = lock.read_text()
    launcher = juliaup(root / "launcher", julia12, julia13)
    settings = launcher.parent / "juliaup/juliaup.json"
    data = json.loads(settings.read_text())
    data["Settings"] = {"ManifestVersionDetect": True}
    data["Default"] = "chosen"
    data["InstalledChannels"]["1.12.7"] = {"Version": "1.12.7"}
    settings.write_text(json.dumps(data))
    assert check(*run, PATH=launcher.parent, JULIAUP_DEPOT_PATH=launcher.parent,
                 RGV_CACHE_DIR=root / "empty") == expected[:2]

    lock.write_text(original.replace("project_hash = \"", "project_hash = \"0"))
    for action in (["sync"], ["instantiate"], run, install):
        check(*action, error="invalid project_hash", PATH="")
    lock.write_text(original.replace("1.12.7", "1.12.6"))
    for action in [run, install, *restores]:
        check(*action, error="1.12.6")
    lock.unlink()
    other.unlink()
    config.write_text(pin)
    assert check(*run) == expected[:2] and marker.exists()
    assert check(*run, PATH=julia12.parent, RGV_CACHE_DIR=root / "empty") == expected[:2]
    check(*install, error="1.12.7", contacts=1)

    for flags, settings in [
        (["--julia", julia13], dict(PATH=julia12.parent)),
        (["--channel", "chosen"], dict(PATH=launcher.parent, JULIAUP_DEPOT_PATH=launcher.parent)),
        ([], dict(PATH=julia12.parent, PIXI_ENVIRONMENT_NAME="test", CONDA_PREFIX=julia13.parents[1])),
    ]:
        assert check(*flags, *run, **settings) == ["1.13.2", str(julia13.parent)]

    config.write_text("[rgv]\njulia = 1.12\n")
    check(*run, error="julia")
    assert check("--julia", julia13, *run)[0] == "1.13.2"
    for invalid in ("1.12", "1.12.7-rc1", "1.12.7+0", "latest"):
        config.write_text(pin.replace("1.12.7", invalid))
        for action in (run, install):
            check(*action, error=invalid)
    config.write_text(pin + '[compat]\njulia = "~1.13"\n')
    for action in (run, install):
        check(*action, error="compat")
    config.write_text(pin.replace("1.12.7", "1.12.6"))
    check(*run, error="1.12.6", PATH=julia12.parent)
    check(*install, "1.12.7", error="1.12.7", contacts=1)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("cache", type=Path)
    parser.add_argument("julia12", type=Path)
    parser.add_argument("julia13", type=Path)
    args = parser.parse_args()
    with TemporaryDirectory() as tmp:
        root = Path(tmp).resolve()
        with mirror_server(root) as (proxy, requests):
            check_pin(root, args.cache.resolve(), args.julia12.resolve(),
                      args.julia13.resolve(), proxy, requests)
