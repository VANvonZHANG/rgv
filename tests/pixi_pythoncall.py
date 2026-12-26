"""Switch two Julia projects between read-only Pixi runtimes with one offline depot."""

from contextlib import ExitStack
from dataclasses import dataclass
import os
from pathlib import Path
import re
import shutil
import sys
from tempfile import TemporaryDirectory

from codec_zstd import blocked
from locked import ROOT, inputs
from pixi import inventory, pixi, readonly


EXAMPLE = ROOT / "examples/pixi-pythoncall"


@dataclass(frozen=True)
class Project:
    workspace: Path
    name: str
    python: str

    @property
    def prefix(self):
        return self.workspace / ".pixi/envs" / self.name

    def install(self, env):
        shutil.copytree(EXAMPLE, self.workspace, ignore=shutil.ignore_patterns(".pixi", ".julia"))
        config = self.workspace / ".pixi/config.toml"
        config.parent.mkdir()
        config.write_text("detached-environments = false\n")
        pixi(self.workspace, "install", "--locked", "--no-hard-links", "-e", self.name, env=env)
        assert self.prefix.resolve(strict=True) == self.prefix
        assert any((self.prefix / "conda-meta").glob("*.json"))

    def snapshot(self):
        files = ("pixi.toml", "pixi.lock", ".pixi/config.toml")
        return inputs(self.workspace / "app"), [(self.workspace / name).read_bytes() for name in files]

    def check_output(self, output, depot):
        print(output, end="", flush=True)
        lines = output.splitlines()
        assert f"Julia 1.12.7 at {self.prefix}/bin" in lines
        assert f"Project {self.workspace}/app/Project.toml" in lines
        assert f"Depot {depot}" in lines
        assert f"sys.executable {self.prefix}/bin/python{self.python}" in lines
        assert f"libpython {self.prefix}/lib/libpython{self.python}.so.1.0" in lines
        assert f"NumPy {self.prefix}/lib/python{self.python}/site-packages/numpy/__init__.py" in lines
        assert "NumPy dot product = 32" in lines


def check_launches(workspace, expected):
    calls = (workspace / "trace").read_text()
    assert "execveat(" not in calls
    programs = [Path(path) for path in re.findall(r'execve\("([^"]+)"', calls)]
    installers = [p.name for p in programs if p.name in {"conda", "mamba", "micromamba", "pixi"}]
    assert installers == ["pixi"], installers
    interpreters = {p for p in programs if p.name.startswith("python")}
    assert interpreters == expected, interpreters


def check_failures(project, competitor, unsupported, run, depot):
    task = project.workspace / "pixi.toml"
    original = task.read_text()
    competing = original.replace('cmd = "rgv ', 'cmd = "which python && rgv ')
    competing = competing.replace("[tasks.dot.env]", '[tasks.dot.env]\nPATH = "$OTHER_BIN:$PATH"')
    missing = project.prefix / "bin/missing"
    for selected, error in [(missing, "does not exist"), (unsupported, "Only Python 3.10+")]:
        task.write_text(competing.replace("$CONDA_PREFIX/bin/python", "$SELECTED_PYTHON"))
        failure = run(project, "dot", status=1, OTHER_BIN=str(competitor.parent),
                      SELECTED_PYTHON=str(selected))
        assert str(competitor) in failure.stdout.splitlines(), failure.stdout
        assert str(selected) in failure.stderr and error in failure.stderr, failure.stderr
        print("Rejected", selected, error, flush=True)
        assert "NumPy dot product" not in failure.stdout
        check_launches(project.workspace, set() if selected == missing else {selected})

        task.write_text(competing)
        retry = run(project, "dot", OTHER_BIN=str(competitor.parent))
        assert str(competitor) in retry.stdout.splitlines(), retry.stdout
        check_launches(project.workspace, {project.prefix / "bin/python"})
        project.check_output(retry.stdout, depot)
    task.write_text(original)


def check(root):
    a = Project(root / "a", "default", "3.12")
    b = Project(root / "b", "py313", "3.13")
    depot = root / "depot"
    env = dict(os.environ, HOME=str(root), JULIA_LOAD_PATH="@:@stdlib",
               JULIA_DEPOT_PATH=f"{root / 'empty'}:", JULIA_PKG_OFFLINE="false",
               RGV_CACHE_DIR=str(root / "cache"))
    for project in (a, b):
        project.install(env)
    unsupported = a.prefix.parent / "unsupported"
    pixi(a.workspace, "install", "--locked", "--no-hard-links", "-e", "unsupported", env=env)
    assert unsupported.resolve(strict=True) == unsupported
    pixi(a.workspace, "run", "--as-is", "-e", a.name, "restore", env=env)
    (a.workspace / ".julia").rename(root / "online")
    assert not depot.exists()
    depot.mkdir()
    env["JULIA_PKG_OFFLINE"] = "true"
    blocked([sys.executable, "-c", "import socket; socket.socket()"],
            root, env, status=1, control=True)

    for project in (a, b):
        for name in ("pixi.toml", "pixi.lock"):
            assert (project.workspace / name).read_bytes() == (EXAMPLE / name).read_bytes()
        assert inputs(project.workspace / "app") == inputs(EXAMPLE / "app")
        (project.workspace / ".julia").symlink_to(depot)
    condarc = root / ".condarc"
    condarc.write_text("auto_activate_base: false\n")
    with ExitStack() as stack:
        prefixes = {}
        for prefix in (a.prefix, b.prefix, unsupported):
            stack.enter_context(readonly(prefix))
            prefixes[prefix] = inventory(prefix)

        def run(project, *args, status=0, **settings):
            before = a.snapshot(), b.snapshot(), condarc.read_bytes()
            result = blocked(["pixi", "run", "--as-is", "-e", project.name, *args],
                             project.workspace, env | settings, status=status)
            assert (a.snapshot(), b.snapshot(), condarc.read_bytes()) == before
            for prefix, files in prefixes.items():
                assert inventory(prefix) == files, prefix
            assert set(root.rglob("conda-meta")) == {p / "conda-meta" for p in prefixes}
            return result

        for project in (a, b, a):
            run(project, "restore", "--offline")
            project.check_output(run(project, "dot").stdout, depot)
            assert list(depot.glob("compiled/v1.12/PythonCall/*.ji"))
        (a.workspace / "app/LocalPreferences.toml").write_text('[PythonCall]\npickle = "pickle"\n')
        check_failures(a, b.prefix / "bin/python", unsupported / "bin/python", run, depot)


if __name__ == "__main__":
    with TemporaryDirectory() as tmp:
        check(Path(tmp).resolve())
