"""Exercise project-local Zstd reuse in an installed, read-only Pixi environment."""

import os
from pathlib import Path
import subprocess
from tempfile import TemporaryDirectory
import tomllib

from locked import inputs, mirror_server
from pixi import inventory, readonly
from pixi_zstd_compat import ARTIFACT, UUID, install, objects, prepare, snapshot


def check(root):
    mirror = root / "mirror"
    prepare(mirror)
    workspace = root / "workspace A"
    user = root / "user"
    settings = user / "artifacts/Overrides.toml"
    settings.parent.mkdir(parents=True)
    unrelated = f'{"1" * 40} = "/unused"\n'
    settings.write_text(unrelated)
    env = dict(os.environ, HOME=str(root), JULIA_DEPOT_PATH=str(user), JULIA_PKG_OFFLINE="false")
    prefix = install(workspace, env)
    with readonly(prefix), mirror_server(mirror) as (url, requests):
        env["JULIA_PKG_SERVER"] = url
        before = inventory(prefix)

        def run(task, error=None):
            requests.clear()
            user_files = inputs(user)
            files = snapshot(workspace)
            result = subprocess.run(["pixi", "run", "--as-is", "-e", "zstd", task], cwd=workspace,
                                    env=env, text=True, capture_output=True, timeout=240)
            print(task, requests, result.stdout, flush=True)
            assert user_files == inputs(user)
            assert files == snapshot(workspace)
            assert before == inventory(prefix)
            if error:
                assert result.returncode and error in result.stderr, result
                assert not requests, requests
            else:
                assert result.returncode == 0, result.stderr
            return result.stdout

        env["RGV_CACHE_DIR"] = str(root / "mapped-cache")
        settings.write_text(f'[{UUID}]\nZstd = "/other"\n')
        run("reuse-sync", "conflicting Zstd override")
        private = workspace / ".julia-reuse"
        assert not private.exists()
        settings.write_text(unrelated)
        manifest = workspace / "app/Manifest.toml"
        missing = manifest.rename(root / "saved.toml")
        run("reuse-sync", "Manifest.toml")
        assert not private.exists()
        missing.rename(manifest)
        run("reuse-sync")
        assert sorted(requests) == sorted(p for p in objects() if p.startswith("/package/"))
        mapping, = private.glob("*/artifacts/Overrides.toml")
        assert tomllib.loads(mapping.read_text()) == {UUID: {"Zstd": str(prefix)}}
        assert not (mapping.parent / ARTIFACT).exists()
        saved = mapping.rename(root / "mapping")
        alias = workspace / ".julia"
        alias.mkdir()
        (alias / "artifacts").symlink_to(mapping.parent)
        run("reuse-sync", "private override also visible")
        assert not mapping.exists()
        (alias / "artifacts").unlink()
        alias.rmdir()
        saved.rename(mapping)
        assert str(prefix / "lib/libzstd.so.1.5.7") in run("reuse-check")
        assert not requests

        env["RGV_CACHE_DIR"] = str(root / "native-cache")
        run("restore")
        assert sorted(requests) == sorted(objects())
        native = workspace / ".julia/artifacts" / ARTIFACT
        assert str(native / "lib/libzstd.so.1.5.7") in run("check")
        assert not requests
        assert not (native.parent / "Overrides.toml").exists()


if __name__ == "__main__":
    with TemporaryDirectory() as tmp:
        check(Path(tmp).resolve())
