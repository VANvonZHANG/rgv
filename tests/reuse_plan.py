"""Check that a Pixi reuse plan rejects changes to other Julia consumers."""

import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess
from tempfile import TemporaryDirectory
import tomllib

from locked import mirror_server
from pixi import inventory, readonly
from pixi_zstd_compat import ARTIFACT, UUID, install, objects, prepare, snapshot
from reuse_prefix import activation, removed, traced


ALIAS = "b061a4c2-46ee-4a54-b9fe-5e9a521376a4"
OTHER = "1" * 40
CHAIN = "2" * 40


def rewrite_project(project, deps):
    manifest = project.with_name("Manifest.toml")
    project.write_text("[deps]\n" + "".join(f'{name} = "{deps[name]}"\n' for name in sorted(deps)))
    identity = "".join(f"{name}={deps[name]}\n" for name in sorted(deps))
    identity += "\n\n" + "".join(f"{name}=*\n" for name in sorted(deps))
    new_hash = hashlib.sha1(identity.encode()).hexdigest()
    original = manifest.read_text()
    manifest.write_text(original.replace(tomllib.loads(original)["project_hash"], new_hash))


def add_alias(workspace):
    package = workspace / "Alias_jll"
    (package / "src").mkdir(parents=True)
    (package / "src/Alias_jll.jl").write_text('error("do not load Alias_jll")\n')
    (package / "Project.toml").write_text(f'name = "Alias_jll"\nuuid = "{ALIAS}"\nversion = "1.0.0"\n')
    project = workspace / "app/Project.toml"
    deps = tomllib.loads(project.read_text())["deps"]
    deps["Alias_jll"] = ALIAS
    rewrite_project(project, deps)
    manifest = project.with_name("Manifest.toml")
    manifest.write_text(manifest.read_text() + f"""
[[deps.Alias_jll]]
uuid = "{ALIAS}"
path = "../Alias_jll"
version = "1.0.0"
""")
    return package / "Artifacts.toml"


def check(root):
    env = dict(os.environ, HOME=str(root), JULIA_DEPOT_PATH=str(root / "user"),
               RGV_CACHE_DIR=str(root / "cache"), JULIA_PKG_OFFLINE="true")
    workspace = root / "workspace"
    prefix = install(workspace, env)
    active = activation(workspace, "zstd", env)
    project = workspace / "app"
    depot, shared = root / "depot", root / "shared"
    high, low = [directory / "artifacts/Overrides.toml" for directory in (depot, shared)]
    low.parent.mkdir(parents=True)
    command = [shutil.which("rgv"), "--project", project, "--depot", depot, "--reuse-depot", shared]
    mirror = root / "mirror"
    prepare(mirror)
    with mirror_server(mirror) as (url, requests):
        subprocess.run([*command, "sync", "--locked"], check=True, timeout=120,
                       env=dict(active, JULIA_PKG_SERVER=url, JULIA_PKG_OFFLINE="false"))
        assert sorted(requests) == sorted(objects()), requests

    def plan(*extra, error=None, **loader):
        before = snapshot(workspace), inventory(depot), inventory(shared)
        result = traced([*command, "reuse", "plan", "Zstd", *extra], root, dict(active, **loader))
        assert before == (snapshot(workspace), inventory(depot), inventory(shared))
        if error:
            assert result.returncode and not result.stdout, result
            assert error.lower() in result.stderr.lower(), (error, result)
            print(result.stderr.strip(), flush=True)
        else:
            assert result.returncode == 0, result
            assert ARTIFACT in result.stdout and str(prefix) in result.stdout, result
            return result.stdout

    with removed(prefix / "bin/zstdmt", root):
        plan(error="bin/zstdmt")
    with readonly(prefix):
        original = inventory(prefix)
        expected = plan()
        assert plan() == expected
        plan("MissingArtifact", error="MissingArtifact")
        plan(error="LD_LIBRARY_PATH", LD_LIBRARY_PATH=str(root / "loader"))

        native = high.parent / ARTIFACT
        target = json.dumps(str(native))
        low.write_text(f'{OTHER} = {target}\n')
        assert plan() == expected
        low.write_text(f'{ARTIFACT} = {target}\n[{UUID}]\nZstd = {target}\n')
        plan(error="override")
        high.write_text(f'{ARTIFACT} = ""\n[{UUID}]\nZstd = ""\n')
        assert plan() == expected
        high.unlink()
        low.write_text(f'{OTHER} = "{CHAIN}"\n{CHAIN} = "{ARTIFACT}"\n')
        plan(error="override")
        low.write_text(f'{ARTIFACT} = "{OTHER}"\n{OTHER} = "{ARTIFACT}"\n')
        plan(error="cycle")
        low.unlink()

        conflict = f'libzstd_path = {json.dumps(str(native / "lib/libzstd.so"))}\n'
        for filename in ("LocalPreferences.toml", "JuliaLocalPreferences.toml"):
            preference = project / filename
            preference.write_text("[Zstd_jll]\n" + conflict)
            plan(error="libzstd_path")
            preference.unlink()
        config = project / "Project.toml"
        with removed(config, root) as saved:
            config.write_text(saved.read_text() + "\n[preferences.Zstd_jll]\n" + conflict)
            plan(error="libzstd_path")
        wrapper, = depot.glob("packages/Zstd_jll/*/Artifacts.toml")
        override = wrapper.parent / "override"
        override.mkdir()
        plan(error="override")
        override.rmdir()
        assert plan() == expected

        manifest = project / "Manifest.toml"
        project_files = config.read_bytes(), manifest.read_bytes()
        deps = tomllib.loads(config.read_text())["deps"]
        wrapper = deps.pop("Zstd_jll")
        rewrite_project(config, deps)
        with config.open("a") as out:
            out.write(f'\n[extras]\nOtherZstd = "{wrapper}"\n')
        plan()
        preference = project / "LocalPreferences.toml"
        preference.write_text("[OtherZstd]\n" + conflict)
        plan(error="OtherZstd libzstd_path")
        preference.unlink()
        with config.open("a") as out:
            out.write("\n[preferences.OtherZstd]\n" + conflict)
        plan(error="OtherZstd libzstd_path")
        config.write_bytes(project_files[0])
        manifest.write_bytes(project_files[1])

        declaration = add_alias(workspace)
        plan()
        declaration.write_text(f"""[Alias]
git-tree-sha1 = "{ARTIFACT}"
[[Alias.download]]
url = "https://example.invalid/shared.tar.gz"
sha256 = "{'0' * 64}"
""")
        plan(error="Alias_jll")
        assert original == inventory(prefix)
        assert not (root / "user").exists()


if __name__ == "__main__":
    with TemporaryDirectory() as tmp:
        check(Path(tmp).resolve())
