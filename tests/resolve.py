"""Exercise the public resolvo preview against a local registry."""

import json
import os
from pathlib import Path
import subprocess
from tempfile import TemporaryDirectory
from uuid import UUID


ROOT = Path(__file__).resolve().parents[1]
RELEASE = ROOT / "target/release/rgv"
RGV = Path(os.environ.get("RGV", RELEASE if RELEASE.exists() else ROOT / "target/debug/rgv"))
JULIA = os.environ.get("JULIA", "julia")
NAMES = ("CoreLib", "Reader", "Writer", "WeakClient", "Adapter")
IDS = {name: str(UUID(int=index)) for index, name in enumerate(NAMES, 1)}


def registry_at(registry):
    header = f'name = "ResolverFixture"\nuuid = "{UUID(int=10)}"\n[packages]\n'
    (registry / "Registry.toml").write_text(
        header + "".join(f'{uuid} = {{name = "{name}", path = "{name}"}}\n' for name, uuid in IDS.items())
    )
    tree = f'git-tree-sha1 = "{"0" * 40}"\n'
    for name, uuid in IDS.items():
        package = registry / name
        package.mkdir()
        (package / "Package.toml").write_text(f'name = "{name}"\nuuid = "{uuid}"\nrepo = "file:///unused"\n')
        versions = f'["1.0.0"]\n{tree}'
        if name == "CoreLib":
            versions += f'["1.1.0"]\n{tree}["2.0.0"]\n{tree}["3.0.0"]\n{tree}["9.0.0"]\n{tree}yanked = true\n'
            (package / "Compat.toml").write_text('["3"]\njulia = "999"\n')
        else:
            weak = "Weak" if name == "WeakClient" else ""
            deps = f'["1"]\nCoreLib = "{IDS["CoreLib"]}"\n'
            if name == "Adapter":
                versions += f'["2.0.0"]\n{tree}'
                deps = deps.replace('["1"]', '["1 - 2"]')
            (package / f"{weak}Deps.toml").write_text(deps)
            compat = '1' if name in ("Reader", "Adapter") else '2'
            ranges = f'["1"]\nCoreLib = "{compat}"\n'
            if name == "Adapter":
                ranges += '["2"]\nCoreLib = "2"\n'
            (package / f"{weak}Compat.toml").write_text(ranges)
            if weak:
                (package / "Deps.toml").write_text(deps)
                (package / "Compat.toml").write_text('["1"]\nCoreLib = "1"\n')
        (package / "Versions.toml").write_text(versions)


def inputs(project):
    return {path.name: path.read_bytes() for path in project.iterdir()}


def preview(project, registry, julia, expected="preview", *, env=None, flags=()):
    before = inputs(project)
    depot = project.parent / "preview-depot"
    result = subprocess.run(
        [RGV, "--julia", julia, *flags, "--project", project, "--depot", depot,
         "resolve", "--registry", registry],
        capture_output=True, text=True, timeout=90, env=env,
    )
    assert result.returncode == (0 if expected == "preview" else 1), result.stderr or result.stdout
    assert before == inputs(project), "preview changed a project file"
    assert not depot.exists(), "preview created a depot"
    return result.stdout if expected == "preview" else result.stderr


def run_checks(base):
    distribution = base / "distribution"
    executable = distribution / "bin/julia"
    executable.parent.mkdir(parents=True)
    executable.write_bytes(b"execution must never be attempted")
    header = distribution / "include/julia/julia_version.h"
    header.parent.mkdir(parents=True)
    header.write_text('#define JULIA_VERSION_STRING "1.13.2"\n')
    builtin = distribution / "share/julia/stdlib/v1.13/ExampleStdlib"
    builtin.mkdir(parents=True)
    builtin_id = UUID(int=77)
    (builtin / "Project.toml").write_text(f'name = "ExampleStdlib"\nuuid = "{builtin_id}"\nversion = "2.3.0"\n')
    registry = base / "registry"
    project = base / "project"
    registry.mkdir()
    project.mkdir()
    registry_at(registry)
    project_file = project / "Project.toml"
    manifest = project / "Manifest.toml"

    def project_with(*names, compat=""):
        deps = "".join(f'{name} = "{IDS[name]}"\n' for name in names)
        project_file.write_text(f"[deps]\n{deps}{compat}")

    def check(expected="preview", *, julia=JULIA, **kwargs):
        return preview(project, registry, julia, expected, **kwargs)

    project_with("Reader")
    assert f'+ CoreLib [{IDS["CoreLib"]}] 1.1.0' in check()
    project_with("Reader", "Writer")
    error = check(expected="conflict")
    for detail in ("Reader", "Writer", "CoreLib", "no compatible dependency resolution"):
        assert detail in error, error

    project_with("WeakClient")
    assert "+ CoreLib" not in check()
    project_with("WeakClient", "CoreLib", compat='[compat]\nCoreLib = "2"\n')
    assert "+ CoreLib" in check()
    project_with("WeakClient", "CoreLib", compat='[compat]\nCoreLib = "1"\n')
    error = check(expected="conflict")
    assert "WeakClient" in error and "CoreLib" in error, error

    project_with("CoreLib")
    manifest.write_text(f'manifest_format = "2.0"\n[[deps.CoreLib]]\nuuid = "{IDS["CoreLib"]}"\nversion = "1.0.0"\n')
    assert "0 package changes; 1 kept" in check()
    project_with("CoreLib", "Adapter")
    addition = check()
    assert f'+ Adapter [{IDS["Adapter"]}] 1.0.0' in addition and "1 package changes; 1 kept" in addition, addition
    assert f'= CoreLib [{IDS["CoreLib"]}] 1.0.0' in addition, addition

    original = manifest.read_text()
    manifest.write_text(original + 'path = "../CoreLib"\n')
    assert "missing path" in check(expected="metadata")
    manifest.write_text(original + 'repo-url = "https://example.invalid/CoreLib.git"\n')
    assert "missing git-tree-sha1" in check(expected="metadata")
    manifest.write_text(original)

    project_with("Writer")
    changed = check()
    assert f'~ CoreLib [{IDS["CoreLib"]}] 1.0.0 -> 2.0.0' in changed, changed

    project_with("Reader")
    manifest.write_text(
        f'[[CoreLib]]\nuuid = "{IDS["CoreLib"]}"\nversion = "2.0.0"\n'
        f'[[Writer]]\nuuid = "{IDS["Writer"]}"\nversion = "1.0.0"\n'
    )
    report = check().splitlines()
    assert report[1:] == [
        f'~ CoreLib [{IDS["CoreLib"]}] 2.0.0 -> 1.1.0',
        f'+ Reader [{IDS["Reader"]}] 1.0.0',
        f'- Writer [{IDS["Writer"]}] 1.0.0',
        "3 package changes; 0 kept at their Manifest versions",
    ], report
    compat = registry / "Reader/Compat.toml"
    original = compat.read_bytes()
    compat.write_text("invalid = [")
    error = check(expected="metadata")
    for detail in ("Reader 1.0.0", "Reader/Compat.toml", "TOML parse error"):
        assert detail in error, error
    assert "no compatible dependency resolution" not in error
    compat.write_bytes(original)

    project_with("CoreLib", compat='[compat]\njulia = "999"\n')
    error = check(expected="conflict")
    assert "Julia 999" in error, error

    # A JLL build number participates in Julia's release ordering.
    versions_file = registry / "CoreLib" / "Versions.toml"
    with versions_file.open("a") as f:
        for build in (2, 10):
            f.write(f'["1.1.0+{build}"]\ngit-tree-sha1 = "{"0" * 40}"\n')
    manifest.unlink()
    project_with("Reader")
    expected = check()
    assert f'+ CoreLib [{IDS["CoreLib"]}] 1.1.0+10' in expected

    def native(**kwargs):
        return check(julia=executable, **kwargs)

    project_with("CoreLib")
    alternate_project = project / "JuliaProject.toml"
    alternate_project.write_text(f'[deps]\nCoreLib = "{IDS["CoreLib"]}"\nExampleStdlib = "{builtin_id}"\n'
                                 '[compat]\nCoreLib = "~1.0, =2.0.0"\nExampleStdlib = "^2.2"\njulia = "1.13"\n')
    manifest.write_text("invalid = [")
    versioned = project / "Manifest-v1.13.toml"
    # v1 Manifest layout, preference for a matching versioned file.
    versioned.write_text(f'[[CoreLib]]\nuuid = "{IDS["CoreLib"]}"\nversion = "1.0.0"\n')
    assert "0 package changes; 1 kept" in native()
    prefixed = project / "JuliaManifest-v1.13.toml"
    prefixed.write_text(f'[[CoreLib]]\nuuid = "{IDS["CoreLib"]}"\nversion = "1.0.0"\npinned = true\n')
    assert f'= CoreLib [{IDS["CoreLib"]}] 1.0.0' in native()
    original = alternate_project.read_text()
    alternate_project.write_text(original.replace("[deps]", f'[deps]\nWriter = "{IDS["Writer"]}"'))
    error = native(expected="conflict")
    for detail in ("Writer", "CoreLib", IDS["CoreLib"], "pinned to 1.0.0"):
        assert detail in error, error
    alternate_project.write_text('manifest = "custom.toml"\n' + original)
    (project / "custom.toml").write_text(f'[[CoreLib]]\nuuid = "{IDS["CoreLib"]}"\nversion = "2.0.0"\n')
    assert "0 package changes; 1 kept" in native()
    original = alternate_project.read_text()
    alternate_project.write_text(original.replace("~1.0, =2.0.0", "~1.2"))
    assert "no compatible dependency resolution" in native(expected="conflict")
    alternate_project.write_text(original)

    launcher = base / "julialauncher"
    launcher.touch()
    config = base / "tools/juliaup/juliaup.json"
    config.parent.mkdir(parents=True)
    config.write_text(json.dumps({"Default":"unavailable","InstalledVersions":{},
        "InstalledChannels":{"test":{"Command":str(executable),"Args":[]}}}))
    environ = dict(os.environ, JULIAUP_DEPOT_PATH=str(config.parent.parent), JULIAUP_CHANNEL="unavailable")
    assert "0 package changes; 1 kept" in check(julia=launcher, env=environ, flags=("--channel","test"))


if __name__ == "__main__":
    with TemporaryDirectory(prefix="rgv-resolver-") as work:
        run_checks(Path(work).resolve())
    print("resolvo preview checks passed")
