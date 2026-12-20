"""Select an installed Julia while another minor version is first on PATH."""

import argparse
import os
from pathlib import Path
import subprocess
from tempfile import TemporaryDirectory

from locked import COMMANDS, RGV, inputs, mirror_server, restore, restore_env
from locked_build_sources import prepare
from locked_paths import relocate
from locked_platform import variant
from locked_reuse import tree_hashes
from resolve import registry_at


def check_run(root, default, selected, env, guard):
    project = root / "project"
    project.mkdir()
    (project / "Project.toml").write_text('[compat]\njulia = "~1.12"\n')
    script = project / "show.jl"
    script.write_text("""
println(VERSION, " ", realpath(Sys.BINDIR))
@assert ARGS == ["--flag", "two words"]
exit(23)
""")
    before = inputs(project)
    cli = [RGV, "--project", project, "--depot", root / "depot"]
    run = ["run", script, "--flag", "two words"]
    for flags in ([], ["--julia", default]):
        result = subprocess.run([*cli, *flags, *run], env=env, text=True,
                                capture_output=True, timeout=60)
        assert result.returncode == 23, result.stderr
        assert result.stdout.strip() == f"1.12.7 {default.parent}", result.stdout
    missing = root / "missing"
    for binary, details in [(selected, ("1.13.2", "1.12", "compat")), (missing, (str(missing),))]:
        result = subprocess.run([*cli, "--julia", binary, *run], env=env, text=True,
                                capture_output=True, timeout=60)
        assert result.returncode == 1 and not result.stdout, result
        assert all(detail in result.stderr for detail in (*details, "--julia")), result.stderr
    assert inputs(project) == before

    member = project / "member"
    member.mkdir()
    (member / "Project.toml").write_text("")
    with (project / "Project.toml").open("a") as file:
        file.write('[workspace]\nprojects = ["member"]\n')
    for action in (["sync"], ["precompile"], run):
        result = subprocess.run([RGV, "--project", member, "--julia", guard["JULIA"], *action],
                                env=guard, text=True, capture_output=True, timeout=60)
        assert result.returncode == 1 and "compat" in result.stderr, result.stderr
        assert not Path(guard["JULIA_LOG"]).exists()


def check_commands(root, selected, env, guard):
    registry = root / "shared/registries/Fixture"
    registry.mkdir(parents=True)
    registry_at(registry)
    project = root / "stdlib"
    project.mkdir()
    (project / "Project.toml").write_text(
        '[deps]\nSHA = "ea8e919c-243c-51af-8825-aaa63cd721ce"\n[compat]\njulia = "~1.13"\n')
    depot = root / "depot"
    cli = [RGV, "--project", project, "--depot", depot, "--julia", selected]
    for command in ("resolve", "lock", "update"):
        output = subprocess.check_output([*cli, command, "--registry", registry, "--offline"],
                                         env=env, text=True, timeout=60)
        if command == "resolve":
            assert "Julia 1.13.2" in output, output
    lock = (project / "Manifest.toml").rename(project / "Manifest-v1.13.toml")
    manifest = lock.read_text()
    assert 'julia_version = "1.13.2"' in manifest and 'version = "1.0.0"' in manifest
    other = manifest.replace("1.13.2", "1.12.7").replace('"2.1"', '"2.0"').replace("1.0.0", "0.7.0")
    (project / "Manifest-v1.12.toml").write_text(other)
    for command in COMMANDS:
        restore(command, project, depot, guard, "--offline")
        result = subprocess.run([RGV, "--project", project, "--depot", depot,
                                 command, "--locked", "--offline"], env=guard, text=True,
                                capture_output=True, timeout=60)
        assert result.returncode == 1 and "compat" in result.stderr, result.stderr
        assert not Path(guard["JULIA_LOG"]).exists()

    (project / "selected.toml").write_text(manifest)
    lock.write_text(manifest.replace("1.0.0", "0.7.0"))
    for command in COMMANDS:
        assert "SHA" in restore(command, project, depot, guard, "--offline", succeeds=False)
    config = project / "Project.toml"
    config.write_text('manifest = "selected.toml"\n' + config.read_text())
    for command in COMMANDS:
        restore(command, project, depot, guard, "--offline")
    subprocess.run([*cli, "--reuse-depot", root / "shared", "sync"], check=True, env=env, timeout=180)


def versioned_manifests(app):
    old = (app / "Manifest.toml").rename(app / "Manifest-v1.12.toml")
    (app / "Manifest-v1.13.toml").write_text(
        old.read_text().replace("1.12.7", "1.13.2").replace('"2.0"', '"2.1"'))


def check_platform(root, default, selected, env):
    app, package = relocate(root / "platform")
    versioned_manifests(app)
    artifact = root / "artifact"
    artifact.mkdir()
    (artifact / "version").write_text("1.13")
    tree, = tree_hashes(selected, [artifact])
    depot = root / "platform/depot"
    (depot / "artifacts").mkdir(parents=True)
    artifact.rename(depot / "artifacts" / tree)
    url = "http://127.0.0.1:1"
    (package / "Artifacts.toml").write_text(
        variant(url, "a" * 40, 'julia_version = "1.12.0"') +
        variant(url, tree, 'julia_version = "1.13.0"'))
    before = inputs(app.parent)
    for command in COMMANDS:
        cli = [RGV, "--project", app, "--depot", depot, command, "--locked", "--offline"]
        result = subprocess.run([*cli, "--julia", default], env=env, text=True,
                                capture_output=True, timeout=90)
        assert result.returncode == 1 and "a" * 40 in result.stderr, result.stderr
        subprocess.run([*cli, "--julia", selected], env=env, check=True, timeout=90)
        assert inputs(app.parent) == before


def check_builds(root, default, selected, env):
    app, _ = prepare(root, script=r'''
write("deps.jl", "value() = " * repr(VERSION) * "\n" * raw"""
open(ENV["TRACE"], "w") do io
    println(io, VERSION)
    println(io, realpath(Sys.BINDIR))
    println(io, Base.active_project())
    println.(Ref(io), DEPOT_PATH)
end
""")
''')
    versioned_manifests(app)
    script = app / "main.jl"
    with script.open("a") as file:
        file.write('println(VERSION, "\\n", realpath(Sys.BINDIR), "\\n", Base.active_project())\n'
                   'println.(DEPOT_PATH)\n')
    before = inputs(app)
    depot, shared, trace = root / "depot", root / "shared", root / "trace"
    cli = [RGV, "--project", app, "--depot", depot, "--reuse-depot", shared]
    with mirror_server(root / "mirror") as (url, requests):
        online = dict(env, JULIA_PKG_SERVER=url, JULIA_PKG_OFFLINE="false")
        for binary in (default, selected):
            subprocess.run([*cli, "--julia", binary, "sync", "--locked", "--allow-build-scripts"],
                           check=True, env=online, timeout=90)
        assert len(requests) == 1, requests
    cli.extend(["--julia", selected])
    env = dict(env, TRACE=str(trace))
    subprocess.run([*cli, "precompile", "--jobs", "1"], env=env, check=True, timeout=180)
    compiled = trace.read_text().splitlines()
    assert compiled[:3] == ["1.13.2", str(selected.parent), str(app / "Project.toml")], compiled
    private = Path(compiled[3])
    assert depot in private.parents and compiled[4:6] == [str(depot), str(shared)], compiled
    output = subprocess.check_output([*cli, "run", script], env=env, text=True, timeout=90)
    value, loaded, *runtime = output.splitlines()
    assert value == "1.13.2" and private in Path(loaded).parents, output
    assert runtime == compiled, output
    assert inputs(app) == before


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("julia12", type=Path)
    parser.add_argument("julia13", type=Path)
    args = parser.parse_args()
    default, selected = args.julia12.resolve(), args.julia13.resolve()
    with TemporaryDirectory() as tmp:
        root = Path(tmp)
        env = dict(os.environ, PATH=f"{default.parent}:{os.environ['PATH']}", JULIA_PKG_SERVER="",
                   JULIA_PKG_OFFLINE="true", RGV_CACHE_DIR=str(root / "cache"))
        guard = restore_env(root / "selected", "", selected)
        guard["PATH"] = restore_env(root / "default", "", default)["PATH"]
        check_run(root, default, selected, env, guard)
        check_commands(root, selected, env, guard)
        check_platform(root, default, selected, env)
        check_builds(root, default, selected, env)
