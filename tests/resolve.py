"""Exercise the public preview command against a local registry without package downloads."""

from concurrent.futures import ThreadPoolExecutor
import os
import json
from pathlib import Path
import subprocess
import tarfile
from tempfile import TemporaryDirectory
from uuid import UUID


ROOT = Path(__file__).resolve().parents[1]
RGV = ROOT / "target/release/rgv"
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


def run_checks(base):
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

    def preview(*args, succeeds=True, snapshot=registry, julia=JULIA, env=None, flags=()):
        files = (project_file, manifest)
        before = [f.read_bytes() if f.exists() else None for f in files]
        result = subprocess.run(
            [RGV, "--julia", julia, *flags, "--project", project, "--depot", base / "depot",
             "resolve", "--registry", snapshot, *args],
            capture_output=True, text=True, timeout=90, env=env,
        )
        after = [f.read_bytes() if f.exists() else None for f in files]
        assert before == after, "preview changed a project file"
        assert result.returncode == (0 if succeeds else 1), result.stderr or result.stdout
        return result.stdout if succeeds else result.stderr

    project_with("Reader")
    assert f'+ CoreLib [{IDS["CoreLib"]}] 1.1.0' in preview()
    error = preview("--add", "Writer", succeeds=False)
    for detail in ("Reader", "Writer", "CoreLib", "no compatible dependency resolution"):
        assert detail in error, error

    project_with("WeakClient")
    assert "+ CoreLib" not in preview()
    assert "+ CoreLib" in preview("--add", "CoreLib@2")
    error = preview("--add", "CoreLib@1", succeeds=False)
    assert "WeakClient" in error and "CoreLib" in error, error

    project_with("CoreLib")
    manifest.write_text(f'manifest_format = "2.0"\n[[deps.CoreLib]]\nuuid = "{IDS["CoreLib"]}"\nversion = "1.0.0"\n')
    assert "0 package changes; 1 kept" in preview()
    addition = preview("--add", "Adapter")
    assert f'+ Adapter [{IDS["Adapter"]}] 1.0.0' in addition and "1 package changes; 1 kept" in addition, addition
    update = preview("--update", "CoreLib")
    assert f'~ CoreLib [{IDS["CoreLib"]}] 1.0.0 -> 2.0.0' in update, update

    original = manifest.read_text()
    manifest.write_text(original + 'path = "../CoreLib"\n')
    assert "unsupported path" in preview(succeeds=False)
    manifest.write_text(original + 'repo-url = "https://example.invalid/CoreLib.git"\n')
    assert "unsupported Git" in preview(succeeds=False)
    manifest.write_text(original)

    project_with("Writer")
    changed = preview()
    assert f'~ CoreLib [{IDS["CoreLib"]}] 1.0.0 -> 2.0.0' in changed, changed

    project_with("CoreLib", compat='[compat]\njulia = "999"\n')
    assert "requires Julia 999" in preview(succeeds=False)

    # A JLL build number participates in Julia's release ordering.
    versions_file = registry / "CoreLib" / "Versions.toml"
    with versions_file.open("a") as f:
        for build in (2, 10):
            f.write(f'["1.1.0+{build}"]\ngit-tree-sha1 = "{"0" * 40}"\n')
    manifest.unlink()
    project_with("Reader")
    expected = preview()
    assert f'+ CoreLib [{IDS["CoreLib"]}] 1.1.0+10' in expected

    archive = base / "registry.tar.gz"
    with tarfile.open(archive, "w:gz") as f:
        f.add(registry, arcname=".")
    descriptor = base / "registry.toml"
    descriptor.write_text(f'uuid = "{UUID(int=10)}"\npath = "{archive.name}"\ngit-tree-sha1 = "{"0" * 40}"\n')
    cache = base / "cache"
    cache_env = dict(os.environ, RGV_CACHE_DIR=str(cache))
    # Two processes can prepare the same immutable snapshot simultaneously.
    with ThreadPoolExecutor(max_workers=2) as pool:
        jobs = [pool.submit(preview, snapshot=descriptor, env=cache_env) for _ in range(2)]
        assert all(job.result() == expected for job in jobs)
    entries = list(cache.glob("registry-snapshot-v1/*.sqlite3"))
    assert len(entries) == 1
    assert preview(snapshot=descriptor, env=cache_env) == expected

    cache_home = base / "xdg-cache"
    legacy = cache_home / "jv"
    legacy.mkdir(parents=True)
    default_env = dict(os.environ, XDG_CACHE_HOME=str(cache_home))
    for key in ("RGV_CACHE_DIR", "JV_CACHE_DIR"):
        default_env.pop(key, None)
    assert preview(snapshot=descriptor, env=default_env) == expected
    assert list(legacy.glob("registry-snapshot-v1/*.sqlite3"))
    assert not (cache_home / "rgv").exists()

    legacy_override = base / "legacy-override"
    both = dict(cache_env, JV_CACHE_DIR=str(legacy_override))
    assert preview(snapshot=descriptor, env=both) == expected
    assert not legacy_override.exists()
    assert preview(snapshot=descriptor, env=dict(default_env, JV_CACHE_DIR=str(legacy_override))) == expected
    assert list(legacy_override.glob("registry-snapshot-v1/*.sqlite3"))

    # A stale descriptor hash cannot make changed archive bytes reuse old metadata.
    with versions_file.open("a") as f:
        f.write(f'["1.1.1"]\ngit-tree-sha1 = "{"0" * 40}"\n')
    with tarfile.open(archive, "w:gz") as f:
        f.add(registry, arcname=".")
    changed = preview(snapshot=descriptor, env=cache_env)
    assert f'+ CoreLib [{IDS["CoreLib"]}] 1.1.1' in changed
    current, = set(cache.glob("registry-snapshot-v1/*.sqlite3")) - set(entries)

    # An unreadable cache is rebuilt from the original archive.
    current.write_bytes(b"invalid cache")
    assert preview(snapshot=descriptor, env=cache_env) == changed
    assert current.read_bytes().startswith(b"SQLite format 3")
    assert preview("--no-registry-cache", snapshot=archive, env=cache_env) == changed

    # Model an installed distribution whose executable cannot be run.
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

    def native(*args, **kwargs):
        return preview(*args, julia=executable, **kwargs)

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
    assert "pin" in native(succeeds=False)

    with alternate_project.open("r+") as f:
        content = f.read()
        f.seek(0)
        f.write('manifest = "custom.toml"\n' + content)
    (project / "custom.toml").write_text(f'[[CoreLib]]\nuuid = "{IDS["CoreLib"]}"\nversion = "2.0.0"\n')
    assert "0 package changes; 1 kept" in native()
    assert "no compatible dependency resolution" in native("--add","CoreLib@~1.1",succeeds=False)

    launcher = base / "julialauncher"
    launcher.touch()
    config = base / "tools/juliaup/juliaup.json"
    config.parent.mkdir(parents=True)
    config.write_text(json.dumps({"Default":"unavailable","InstalledVersions":{},
        "InstalledChannels":{"test":{"Command":str(executable),"Args":[]}}}))
    environ = dict(os.environ, JULIAUP_DEPOT_PATH=str(config.parent.parent), JULIAUP_CHANNEL="unavailable")
    assert "0 package changes; 1 kept" in preview(julia=launcher, env=environ, flags=("--channel","test"))


if __name__ == "__main__":
    with TemporaryDirectory(prefix="rgv-resolver-") as work:
        run_checks(Path(work))
    print("PubGrub preview checks passed")
