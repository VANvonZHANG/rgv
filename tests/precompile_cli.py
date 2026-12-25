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
    assert not lock.exists() and not p.depot.exists()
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



def options(p):
    (p.app / "Project.toml").write_text("[deps]\n")
    for args in (["precompile", "A", "--workspace"], ["add", "A", "--workspace"],
                 ["sync", "--workspace"], ["sync", "--jobs", "1"],
                 ["instantiate", "--jobs", "0", "--precompile"], ["add", "A", "--jobs", "1"],
                 ["precompile", "--jobs", "0"]):
        p.run(*args, status=2)
    assert not p.depot.exists()
    trap = p.root / "trap/bin/julia"
    trap.parent.mkdir(parents=True)
    for name in ("include", "share"):
        (trap.parents[1] / name).symlink_to(p.julia.resolve().parents[1] / name)
    trap.write_text("#!/bin/sh\nexit 42\n")
    trap.chmod(0o755)
    p.run("sync", "--precompile", "--registry", p.registry, julia=trap, status=42)
    assert not p.depot.exists() and not (p.app / "Manifest.toml").exists()
    p.run("sync", "--registry", p.registry)
    trap.write_text("#!/bin/sh\nexit 0\n")
    assert "did not confirm" in p.run("precompile", julia=trap, status=1)


def depot_alias(p):
    (p.app / "Project.toml").write_text("[deps]\n")
    shared = p.root / "real/shared"
    shared.mkdir(parents=True)
    nested = p.root / "real/nested"
    nested.mkdir()
    (p.root / "link").symlink_to(nested, target_is_directory=True)
    alias = p.root / "missing/../link/../shared"
    for command in ("precompile", "sync", "instantiate"):
        args = [] if command == "precompile" else ["--precompile", "--registry", p.registry]
        error = p.run(command, *args, "--reuse-depot", shared, depot=alias, status=1)
        assert "also listed for reuse" in error, error
        assert not (p.root / "missing").exists() and not any(shared.iterdir())
        assert not (p.app / "Manifest.toml").exists()
    (p.root / "file").symlink_to(p.app / "Project.toml")
    error = p.run("sync", "--registry", p.registry, depot=p.root / "file/../depot", status=1)
    assert "open writable depot" in error and not (p.app / "depot").exists()
    p.run("sync", "--registry", p.registry, "--reuse-depot", shared, depot=alias.with_name("fresh"))
    assert (p.root / "real/fresh").is_dir() and not (p.root / "missing").exists()
    assert not any(shared.iterdir())


def named(p):
    from manifest_refresh import fixtures
    import shutil
    import tomllib

    _, registry = fixtures(p.root)
    for file in registry.glob("*/Versions.toml"):
        for version, fields in tomllib.loads(file.read_text()).items():
            path = p.root / "cache/trees" / fields["git-tree-sha1"]
            shutil.copytree(p.root / "sources" / file.parent.name / version, path,
                            ignore=shutil.ignore_patterns(".git"))
    (p.app / "Project.toml").write_text("[deps]\n")
    p.run("add", "Reader", "Other", "--registry", registry)
    assert not (p.depot / "compiled").exists()
    before = (p.app / "Manifest.toml").read_bytes()
    p.run("add", "Reader", "--registry", registry, "--precompile")
    assert (p.app / "Manifest.toml").read_bytes() == before
    assert list(p.depot.glob("compiled/*/Reader/*.ji"))
    assert not list(p.depot.glob("compiled/*/Other/*.ji"))
    (p.depot / "packages/Other").rename(p.root / "hidden")
    assert "direct dependency" in p.run("precompile", "CoreLib", status=1)
    p.run("precompile", "--offline", "Reader")
    assert "Other" in p.run("precompile", status=1)
    assert not (p.depot / "packages/Other").exists()
    assert (p.app / "Manifest.toml").read_bytes() == before


def edits(p):
    from git_sources import git

    (p.app / "Project.toml").write_text("[deps]\n")
    p.package("BrokenPkg", 722, 'error("intended failure")')
    msg = p.run("add", "--path", p.root / "BrokenPkg", "--precompile",
                "--registry", p.registry, status=1)
    assert all(s in msg for s in ("BrokenPkg", "installation completed", "rgv precompile")), msg
    before = (p.app / "Manifest.toml").read_bytes()
    assert "BrokenPkg" in (p.app / "Project.toml").read_text()
    (p.root / "BrokenPkg/src/BrokenPkg.jl").write_text("module BrokenPkg\nend\n")
    p.run("instantiate", "--locked", "--precompile", "--offline", "--jobs", "1")
    assert (p.app / "Manifest.toml").read_bytes() == before
    p.package("GitPkg", 723)
    repo = p.root / "GitPkg"
    git(repo, "init", "-q", "--object-format=sha1")
    git(repo, "add", ".")
    git(repo, "commit", "-qm", "initial")
    p.run("add", "--git", repo, "--registry", p.registry, "--precompile",
          env=dict(p.env, JULIA_PKG_OFFLINE="false", JULIA_PKG_SERVER="http://127.0.0.1:1"))
    assert list(p.depot.glob("compiled/*/GitPkg/*.ji"))


def shared_trigger(p):
    host = p.package("Host", 731, "value() = 40",
                     f'[weakdeps]\nTrigger = "{UUID(int=732)}"\n[extensions]\nHostExt = "Trigger"\n')
    trigger = p.package("Trigger", 732, "value() = 2")
    ext = p.root / "Host/ext"
    ext.mkdir()
    (ext / "HostExt.jl").write_text(
        "module HostExt\nusing Host, Trigger\nvalue() = Host.value() + Trigger.value()\nend\n")
    sibling = p.app / "Sibling"
    sibling.mkdir()
    (sibling / "Project.toml").write_text(
        f'[deps]\n{trigger}[sources]\nTrigger = {{path = "../../Trigger"}}\n')
    (p.app / "Project.toml").write_text(
        f'[workspace]\nprojects = ["Sibling"]\n[deps]\n{host}[sources]\nHost = {{path = "../Host"}}\n')
    p.run("sync", "--registry", p.registry)
    p.run("precompile", "Host")
    assert not list(p.depot.glob("compiled/*/HostExt/*.ji"))
    p.run("add", "--path", p.root / "Trigger", "--registry", p.registry, "--precompile")
    subprocess.run([p.julia, "--startup-file=no", "--compiled-modules=strict",
                    f"--project={p.app}", "-e",
                    "using Host, Trigger; @assert Base.get_extension(Host, :HostExt).value() == 42"],
                   check=True, env=p.env, timeout=120)


def workspace(p):
    invalid = p.package("InvalidPkg", 724, 'error("indirect failure")')
    p.package("Consumer", 725, "using InvalidPkg", f"[deps]\n{invalid}")
    p.package("Independent", 726)
    (p.root / "Project.toml").write_text(
        '[workspace]\nprojects = ["App", "Consumer", "InvalidPkg"]\n')
    (p.app / "Project.toml").write_text('[workspace]\nprojects = ["Independent"]\n')
    member = (p.root / "Independent").rename(p.app / "Independent")
    p.run("sync", "--registry", p.registry, app=member)
    msg = p.run("precompile", app=p.root / "Consumer", status=1)
    assert "InvalidPkg" in msg and "indirect failure" in msg, msg
    assert not list(p.depot.glob("compiled/*/Independent/*.ji"))
    msg = p.run("precompile", "--workspace", app=member, status=1)
    assert "Blocked" in msg and "Consumer" in msg and "InvalidPkg" in msg, msg
    assert list(p.depot.glob("compiled/*/Independent/*.ji"))
    (p.root / "InvalidPkg/src/InvalidPkg.jl").write_text("module InvalidPkg\nend\n")
    p.run("sync", "--precompile", "--locked", "--workspace", app=member)
    assert list(p.depot.glob("compiled/*/Consumer/*.ji"))


if __name__ == "__main__":
    for case in (readiness, options, depot_alias, named, edits, shared_trigger, workspace):
        with TemporaryDirectory() as tmp:
            case(Project(Path(tmp), *map(Path, sys.argv[1:])))
