"""Create, edit and rebuild a Julia workspace. Supply a read-only prefix for Pixi."""

import os
import shutil
import tomllib

from codec_plain import assert_native
from codec_zstd import blocked
from git_sources import SUBDIR, commit, project
from local_sources import SMOKE
from locked import RGV, inputs
from manifest import julia_run
from manifest_refresh import deps
from mixed_sources import INSTANTIATE, WAVE, online, provider_test, source_packages
from pixi import inventory


WORKSPACE = '[workspace]\nprojects = ["App"]\n'
DIRECT = """
using Reader, CoreLib, Writer
@assert Reader.CoreLib === CoreLib
@assert pkgversion(Writer) == v"{major}.0.0"
"""
INDIRECT = """
using Reader
@assert Base.find_package("CoreLib") === nothing
@assert pkgversion(Reader.CoreLib) == v"1.0.0"
"""
MIXED = INDIRECT + SMOKE + """
using Wave
@assert Wave.Reader === Reader
@assert Wave.value() + OceanTools.value() == 50
@assert Base.find_package("Writer") === nothing
"""
MEMBER = 'using Writer\n@assert pkgversion(Writer) == v"2.0.0"\n'


def manifest(directory):
    return tomllib.loads((directory / "Manifest.toml").read_text())


def reference(root, julia, url, registry, repo):
    depot = root / "pkg-depot"
    app = root / "registered"
    app.mkdir()
    (app / "Project.toml").write_text("[deps]\n")
    julia_run(julia, app, depot, """
using Pkg
Pkg.UPDATED_REGISTRY_THIS_SESSION[] = true
Pkg.add(Pkg.PackageSpec(name="Reader", version=v"1.0.0"))
Pkg.compat("Reader", "1")
Pkg.add(["CoreLib", "Writer"])
""" + DIRECT.format(major=2) + """
Pkg.rm("CoreLib")
@assert Pkg.Operations.is_manifest_current(Pkg.Types.EnvCache())
""", url, registry)
    julia_run(julia, app, depot, INDIRECT)
    mixed = root / "mixed"
    member = mixed / "App"
    member.mkdir(parents=True)
    (member / "Project.toml").write_text("[deps]\n" + deps(["Writer"]))
    git_source = project(repo.as_uri(), "my-fix")
    extra = f'Wave = "{WAVE}"\n' + deps(["Reader"])
    (mixed / "Project.toml").write_text(
        git_source.replace("[sources]", extra + "[sources]")
        + 'Wave = {path = "../Wave"}\n[compat]\nReader = "1"\n' + WORKSPACE
    )
    julia_run(julia, mixed, depot, INSTANTIATE + MIXED, url, registry)
    julia_run(julia, member, depot, MEMBER)
    return manifest(app), manifest(mixed)


def check(root, cli, env, julia, registry, requests, version):
    if cli[0] == "pixi":
        prefix = julia.parent.parent
        for path in (prefix, julia, prefix / "conda-meta"):
            assert not os.access(path, os.W_OK), f"expected a read-only Pixi prefix at {path}"

    source_packages(root)
    repo, wave = root / "models", root / "Wave"
    registered, mixed = reference(root, julia, env["JULIA_PKG_SERVER"], registry, repo)
    app = root / "MyProject"
    member = app / "App"
    config = app / "Project.toml"
    cache, depot = root / "cache", root / "depot"
    offline = dict(env, JULIA_PKG_OFFLINE="true")

    def init(directory):
        blocked([RGV, "init", directory], root, offline)
        assert_native(root / "trace")
        assert tomllib.loads((directory / "Project.toml").read_text()).get("deps", {}) == {}

    def command(*args, active=app, target=depot, fetch=False, fails=False):
        before = inputs(app)
        cmd = [*cli, "--project", active, "--depot", target, *args,
               "--registry", registry, "--cache-dir", cache]
        if fetch:
            online(cmd, root, env)
        else:
            blocked([*cmd, "--offline"], root, offline, status=1 if fails else 0)
            assert_native(root / "trace")
        if fails:
            assert inputs(app) == before, args

    def run(active, target, code, *names):
        script = root / "load.jl"
        paths = [julia.parent, active / "Project.toml"]
        code += "\nprintln(realpath(Sys.BINDIR))\nprintln(realpath(Base.active_project()))\n"
        graph = manifest(active.parent if active == member else active)["deps"]
        for name in names:
            code += f"println(realpath(pathof({name})))\n"
            if name == "Wave":
                paths.append(wave / "src/Wave.jl")
            else:
                expected = graph[name][0]["version"]
                path, = (path for path in target.glob(f"packages/{name}/*/src/{name}.jl")
                         if tomllib.loads((path.parents[1] / "Project.toml").read_text())["version"] == expected)
                paths.append(path)
        script.write_text(code)
        result = blocked([*cli, "--project", active, "--depot", target, "run", script],
                         root, offline, julia=julia)
        assert result.stdout.splitlines() == list(map(str, paths)), result

    requests.clear()
    init(app)
    if cli == [RGV]:
        with config.open("a") as stream:
            stream.write(f'\n[rgv]\njulia = "{version}"\n')
    command("add", "Reader@1", fails=True)
    command("add", "Reader@1", fetch=True)
    assert requests
    versions = registry / "Writer/Versions.toml"
    available = versions.read_text()
    versions.write_text(available.split('["2.0.0"]')[0])
    command("add", "CoreLib", "Writer", fetch=True)
    assert manifest(app)["deps"]["Writer"][0]["version"] == "1.0.0"
    run(app, depot, DIRECT.format(major=1), "Reader", "CoreLib", "Writer")
    before = inputs(app)
    command("add", "Reader@1")
    command("add", "CoreLib", "Writer")
    command("add", "Shared", "Unknown", fails=True)
    assert inputs(app) == before
    versions.write_text(available)
    installed = inputs(depot / "packages")
    command("update", "Writer", fails=True)
    command("update", "Writer", fetch=True)
    assert manifest(app)["deps"]["Writer"][0]["version"] == "2.0.0"
    assert inputs(depot / "packages") == installed
    command("sync")
    before = inputs(app)
    command("sync")
    assert inputs(app) == before
    run(app, depot, DIRECT.format(major=2), "Reader", "CoreLib", "Writer")
    command("remove", "CoreLib")
    command("remove", "CoreLib", fails=True)
    assert manifest(app) == registered
    run(app, depot, INDIRECT, "Reader")

    local = inputs(wave)
    command("add", "--path", wave)
    command("add", "--git", repo.as_uri(), "--rev", "my-fix", "--subdir", SUBDIR, fetch=True)
    init(member)
    with config.open("a") as stream:
        stream.write("\n" + WORKSPACE)
    parent = config.read_bytes()
    command("add", "Writer", active=member)
    assert config.read_bytes() == parent and not (member / "Manifest.toml").exists()
    command("add", "Reader@2", active=member, fails=True)
    child = inputs(member)
    command("remove", "Writer")
    assert inputs(member) == child and manifest(app) == mixed
    run(app, depot, MIXED, "Wave", "OceanTools", "Reader")
    run(member, depot, MEMBER, "Writer")
    copy = shutil.copytree(app, root / "pkg-check")
    original = inputs(app)
    julia_run(julia, copy, root / "check-depot", INSTANTIATE + MIXED, env["JULIA_PKG_SERVER"], registry)
    assert inputs(copy) == original

    commit(repo, 99)
    repo.rename(root / "hidden")
    requests.clear()
    fresh = root / "rebuilt"
    trees = inventory(cache / "trees")
    command("instantiate", "--locked", active=member, target=fresh)
    assert inputs(app) == original
    run(app, fresh, MIXED, "Wave", "OceanTools", "Reader")
    run(member, fresh, MEMBER, "Writer")
    command("remove", "OceanTools")
    command("remove", "Wave")
    command("remove", "Writer", active=member)
    assert set(manifest(app)["deps"]) == {"Reader", "CoreLib", "Shared"}
    assert not tomllib.loads(config.read_text()).get("sources")
    assert inputs(wave) == local and trees.items() <= inventory(cache / "trees").items()
    shared = root / "shared-cache-replay"
    command("sync", "--locked", active=copy, target=shared)
    run(copy, shared, MIXED, "Wave", "OceanTools", "Reader")
    assert inputs(copy) == original and not requests
    print(f"Julia {version} matched both Pkg locks and loaded the rebuilt workspace", flush=True)


if __name__ == "__main__":
    provider_test(__doc__, check)
