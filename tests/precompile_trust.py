"""Check trusted local records without re-running build or selection scripts."""

from pathlib import Path
import sys
from tempfile import TemporaryDirectory

from precompile_cli import Project


def setup(p, code):
    dep = p.package("TrustedPkg", 771, code)
    (p.app / "Project.toml").write_text(
        f'[deps]\n{dep}[sources]\nTrustedPkg = {{path = "../TrustedPkg"}}\n')
    p.env.update(RGV_FLAVOR="sensitive-input", TRACE=str(p.root / "trace"))
    p.run("sync", "--registry", p.registry, "--offline")
    return p.root / "TrustedPkg"


def check_record(p, flag, script):
    def refuses(env):
        message = p.run("precompile", status=1, env=env)
        assert "TrustedPkg" in message and f"rgv sync --locked {flag}" in message, message

    trace = p.root / "trace"
    refuses(p.env)
    assert not trace.exists()
    online = dict(p.env, JULIA_PKG_OFFLINE="false")
    p.run("sync", "--locked", flag, env=online)
    assert trace.read_text() == "sensitive-input\n"
    p.run("precompile")
    assert list(p.depot.glob("compiled/*/TrustedPkg/*.ji"))
    for path in (p.depot / "rgv").rglob("*"):
        if path.is_file():
            assert b"sensitive-input" not in path.read_bytes()
    refuses(dict(p.env, RGV_FLAVOR="changed"))
    original = script.read_bytes()
    script.write_bytes(original + b'error("unexpected script execution")\n')
    refuses(p.env)
    script.write_bytes(original)
    assert trace.read_text() == "sensitive-input\n"


TRACE = 'open(io -> println(io, ENV["RGV_FLAVOR"]), ENV["TRACE"], "a")\n'


def builds(p):
    root = setup(p, 'include("../generated.jl")')
    (root / ".git").mkdir()
    script = root / "deps/build.jl"
    script.parent.mkdir()
    script.write_text(TRACE + 'write("../generated.jl", "value() = 42")\n')
    output = root / "generated.jl"
    output.write_text("value() = 42")
    check_record(p, "--allow-build-scripts", script)
    output.write_text("value() = -1")
    message = p.run("precompile", status=1)
    assert "TrustedPkg" in message and "--allow-build-scripts" in message, message
    assert output.read_text() == "value() = -1"
    p.run("sync", "--locked", "--allow-build-scripts")
    p.run("precompile")
    assert output.read_text() == "value() = 42"


def selectors(p):
    root = setup(p, "value() = 42")
    tree = "2b266d585f78d23fb8805f1d7bf9e71865e46434"
    number = p.depot / "artifacts" / tree / "number"
    number.parent.mkdir(parents=True)
    number.write_text("42\n")
    (root / "Artifacts.toml").write_text(
        f'[Number]\ngit-tree-sha1 = "{tree}"\n[[Number.download]]\n'
        f'url = "https://example.invalid/number"\nsha256 = "{"0" * 64}"\n')
    script = root / ".pkg/select_artifacts.jl"
    script.parent.mkdir()
    script.write_text(TRACE + 'print(read("../Artifacts.toml", String))\n')
    check_record(p, "--allow-artifact-hooks", script)
    number.write_text("0\n")
    message = p.run("precompile", status=1)
    assert all(part in message for part in ("TrustedPkg", "Number", tree)), message
    assert (p.root / "trace").read_text() == "sensitive-input\n"


if __name__ == "__main__":
    for case in (builds, selectors):
        with TemporaryDirectory() as tmp:
            case(Project(Path(tmp), *map(Path, sys.argv[1:])))
