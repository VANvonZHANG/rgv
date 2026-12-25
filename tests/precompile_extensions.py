"""Exercise extensions, compile-time preferences, initialization and lazy Artifacts offline."""

import argparse
from hashlib import sha256
from pathlib import Path
import shutil
import subprocess
from tempfile import TemporaryDirectory
from uuid import UUID

from manifest_twins import archive
from precompile_cli import Project


def add(project, name, *flags):
    project.run("add", "--path", project.root / name, "--registry", project.registry,
                "--offline", *flags)


def warm(project, name, fail=()):
    inputs = [project.app / f"{stem}.toml" for stem in ("Project", "Manifest")]
    before = [path.read_bytes() for path in inputs]
    output = project.run("precompile", name, "--offline", status=1 if fail else 0)
    assert [path.read_bytes() for path in inputs] == before
    for message in fail:
        assert message in output, (message, output)
    return output


def strict(project, script):
    subprocess.run([project.julia, "--startup-file=no", f"--project={project.app}",
                    "--compiled-modules=strict", "-e", script],
                   check=True, env=project.env, timeout=180)


def cached(project, name):
    return any(project.depot.glob(f"compiled/v*/{name}/*.ji"))


def extensions(project):
    root = project.root
    project.package("Startup", 1901, """
function __init__()
    logfile = ENV["INIT_LOG"]
    open(logfile, "a") do io
        println(io, "Startup initialized")
    end
    isfile(logfile * ".block") && error("Startup deliberately blocked")
end
""")
    project.package("Partner", 1906)
    project.package("Trigger", 1902, '@assert ENV["JULIA_PKG_OFFLINE"] == "true"\nvalue() = 1')
    project.package("Host", 1903, """
using Startup
@assert ENV["JULIA_PKG_OFFLINE"] == "true"
const id = Base.PkgId(@__MODULE__).uuid
Base.record_compiletime_preference(id, "answer")
const answer = get(Base.get_preferences(id), "answer", 41)
""", f"""[deps]
Startup = "{UUID(int=1901)}"
[sources]
Startup = {{path = "../Startup"}}
[weakdeps]
Trigger = "{UUID(int=1902)}"
Partner = "{UUID(int=1906)}"
[extensions]
HostTriggerExt = ["Trigger", "Partner"]
""")
    extension = root / "Host/ext/HostTriggerExt.jl"
    extension.parent.mkdir()
    source = """module HostTriggerExt
using Host, Trigger, Partner
value() = Host.answer + Trigger.value()
end
"""
    extension.write_text(source)
    add(project, "Partner")
    add(project, "Host")
    log = root / "init.log"
    block = root / "init.log.block"
    block.touch()
    warm(project, "Host", fail=("Host", "Startup deliberately blocked"))
    assert "Startup initialized" in log.read_text() and not cached(project, "Host")
    block.unlink()
    build = root / "Host/deps/build.jl"
    build.parent.mkdir()
    build.write_text('touch(ENV["INIT_LOG"] * ".built")\n')
    warm(project, "Host", fail=("Host", "--allow-build-scripts"))
    assert not (root / "init.log.built").exists()
    build.unlink()
    warm(project, "Host")
    assert not cached(project, "HostTriggerExt") and not cached(project, "Partner")
    before = log.read_bytes()
    warm(project, "Host")
    assert log.read_bytes() == before, "cache hit ran initialization"
    strict(project, """
using Host
@assert Host.answer == 41
@assert isnothing(Base.get_extension(Host, :HostTriggerExt))
""")

    add(project, "Trigger", "--precompile")
    assert cached(project, "HostTriggerExt")
    check = "using Host, Trigger, Partner; @assert Base.get_extension(Host, :HostTriggerExt).value() == "
    strict(project, check + "42")
    extension.write_text(source.replace("using Host, Trigger, Partner", 'error("broken extension")'))
    warm(project, "Host", fail=("HostTriggerExt", "broken extension"))
    extension.write_text(source.replace("Host.answer +", "Host.answer + 2 +"))
    warm(project, "Host")
    strict(project, check + "44")
    (project.app / "LocalPreferences.toml").write_text("[Host]\nanswer = 53\n")
    warm(project, "Host")
    strict(project, check + "56")
    print("Verified extension activation, initialization, recovery and compile-time preferences")


def disabled(project):
    project.package("NeverCached", 1904, "__precompile__(false)\nvalue() = 42")
    add(project, "NeverCached")
    output = warm(project, "NeverCached")
    assert "NeverCached" in output and "__precompile__(false)" in output, output
    assert not cached(project, "NeverCached")
    script = project.root / "run.jl"
    script.write_text("using NeverCached\n@assert NeverCached.value() == 42\n")
    project.run("run", script)
    assert not cached(project, "NeverCached")
    print("Verified opt-out and on-demand loading")


def lazy(project):
    project.env["JULIA_PKG_SERVER"] = ""
    root = project.root
    weights = root / "weights"
    weights.mkdir()
    (weights / "number").write_text("42")
    tree = archive(weights, root / "archives")
    project.package("WeightsReader", 1905, """
using LazyArtifacts
@assert ENV["JULIA_PKG_OFFLINE"] == "true"
const value = parse(Int, read(artifact"Weights/number", String))
""", '[deps]\nLazyArtifacts = "4af54fe1-eca0-43a8-85a7-787d91b784e3"\n')
    artifacts = root / "WeightsReader/Artifacts.toml"
    binding = f'[Weights]\nlazy = true\ngit-tree-sha1 = "{tree}"\n'
    artifacts.write_text(binding)
    add(project, "WeightsReader")
    missing = ("WeightsReader", "Weights", "LazyArtifacts", "Pkg.", "--prefetch-artifact")
    warm(project, "WeightsReader", fail=missing)
    assert not cached(project, "WeightsReader")
    installed = project.depot / "artifacts" / tree
    assert not installed.exists()

    digest = sha256((root / "archives" / tree).read_bytes()).hexdigest()
    artifacts.write_text(binding + f"""[[Weights.download]]
url = "https://example.invalid/weights.tar.gz"
sha256 = "{digest}"
""")
    shutil.copytree(weights, root / "cache/trees" / tree, ignore=shutil.ignore_patterns(".git"))
    project.run("sync", "--offline", "--locked",
                "--prefetch-artifact", "WeightsReader:Weights")
    assert (installed / "number").read_text() == "42"
    warm(project, "WeightsReader")
    strict(project, """
@assert !any(id -> id.name == "Pkg", keys(Base.loaded_modules))
using WeightsReader
@assert WeightsReader.value == 42
provider = parentmodule(WeightsReader.LazyArtifacts.ensure_artifact_installed)
@assert first(Base.fullname(provider)) == :Pkg
""")
    print("Verified offline prefetch and load path WeightsReader -> LazyArtifacts -> Pkg")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("rgv", type=Path)
    parser.add_argument("julia", type=Path)
    args = parser.parse_args()
    with TemporaryDirectory() as directory:
        project = Project(Path(directory), args.rgv.resolve(), args.julia.resolve())
        (project.app / "Project.toml").write_text("[deps]\n")
        project.env.update(JULIA_PKG_SERVER="https://example.invalid", JULIA_NUM_PRECOMPILE_TASKS="2",
                           OPENBLAS_NUM_THREADS="1", INIT_LOG=str(project.root / "init.log"))
        project.env.pop("JULIA_PKG_OFFLINE", None)
        extensions(project)
        disabled(project)
        lazy(project)
