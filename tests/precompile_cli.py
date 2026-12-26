"""Exercise the installed-only precompile path in a private Julia environment."""

import os
from pathlib import Path
import subprocess
import sys
from tempfile import TemporaryDirectory
from uuid import UUID


class Project:
    def __init__(self, root, rgv, julia):
        self.root = root
        self.rgv, self.julia = rgv, julia
        self.app, self.depot = root / "App", root / "depot"
        self.registry = root / "registry"
        self.app.mkdir()
        self.registry.mkdir()
        (self.registry / "Registry.toml").write_text(
            f'name = "Empty"\nuuid = "{UUID(int=700)}"\n[packages]\n')
        self.env = dict(os.environ, HOME=str(root), JULIA_DEPOT_PATH=str(self.depot) + ":",
                        JULIA_PKG_OFFLINE="true", JULIA_LOAD_PATH="@:@stdlib",
                        RGV_CACHE_DIR=str(root / "cache"))
        self.env.pop("PIXI_ENVIRONMENT_NAME", None)

    def run(self, *args, app=None, depot=None, status=0, env=None, julia=None):
        result = subprocess.run([self.rgv, "--julia", julia or self.julia,
                                 "--project", app or self.app, "--depot", depot or self.depot, *args],
                                env=env or self.env, capture_output=True, text=True, timeout=180)
        assert result.returncode == status, result
        return result.stderr + result.stdout

    def package(self, name, n, code="value() = 42", deps=""):
        directory = self.root / name
        (directory / "src").mkdir(parents=True)
        (directory / "Project.toml").write_text(
            f'name = "{name}"\nuuid = "{UUID(int=n)}"\nversion = "1.0.0"\n{deps}')
        (directory / "src" / f"{name}.jl").write_text(f"module {name}\n{code}\nend\n")
        return f'{name} = "{UUID(int=n)}"\n'


def readiness(p):
    project = p.app / "Project.toml"
    lock = p.app / "Manifest.toml"
    dep = p.package("ExamplePkg", 721)
    project.write_text(f'[deps]\n{dep}[sources]\nExamplePkg = {{path = "../ExamplePkg"}}\n')
    assert "rgv sync" in p.run("precompile", status=1)
    assert not lock.exists()
    p.run("sync", "--registry", p.registry, "--offline")
    before = lock.read_bytes()
    with project.open("a") as f:
        f.write('[compat]\nExamplePkg = "1"\n')
    assert "rgv sync" in p.run("precompile", status=1)
    assert lock.read_bytes() == before and not (p.depot / "compiled").exists()
    p.run("sync", "--registry", p.registry, "--offline")
    source = p.root / "ExamplePkg/src/ExamplePkg.jl"
    hidden = source.rename(source.with_suffix(".bak"))
    assert "ExamplePkg" in p.run("precompile", status=1)
    hidden.rename(source)
    before = (project.read_bytes(), lock.read_bytes())
    p.run("precompile", "--jobs", "2")
    assert list(p.depot.glob("compiled/*/ExamplePkg/*.ji"))
    assert before == (project.read_bytes(), lock.read_bytes())


if __name__ == "__main__":
    with TemporaryDirectory() as tmp:
        readiness(Project(Path(tmp), *map(Path, sys.argv[1:])))
