"""Compare native static Artifact selection with Julia on the same machine."""

import argparse
import os
from pathlib import Path
import platform
import subprocess
from tempfile import TemporaryDirectory

from locked import COMMANDS, OBJECTS, RGV, inputs, julia_binary, mirror_server
from locked_paths import UUID, relocate


ZSTD, = [Path(obj).name for obj in OBJECTS if obj.startswith("/artifact/")]
ARCH = platform.machine()


def variant(url, tree, tags=""):
    return f"""[[Tool]]
arch = "{ARCH}"
os = "linux"
{tags}
git-tree-sha1 = "{tree}"
[[Tool.download]]
url = "{url}/artifact/{tree}"
sha256 = "{'0' * 64}"
"""


def check(root, command, julia, url, requests, rows, expected):
    app, package = relocate(root)
    declaration = package / "Artifacts.toml"
    declaration.write_text(rows)
    probe = app / "probe.jl"
    probe.write_text("""using Artifacts
tree = artifact_hash("Tool", ARGS[1])
println(tree)
if tree !== nothing
    zstd = joinpath(artifact_path(tree), "bin", "zstd")
    @assert occursin("1.5.7", read(`$zstd --version`, String))
end
""")
    cli = [RGV, "--project", app, "--julia", julia, "--depot", root / "depot"]
    env = dict(os.environ, JULIA_PKG_SERVER=url, JULIA_PKG_OFFLINE="false",
               RGV_CACHE_DIR=str(root / "cache"))
    before = inputs(app.parent)
    requests.clear()
    result = subprocess.run([*cli, command, "--locked"], env=env, text=True,
                            capture_output=True, timeout=90)
    if expected is None:
        assert result.returncode == 1, result.stderr
        for detail in ("LocalPkg", UUID, "Tool", ARCH, "cxxstring_abi", "cxx11"):
            assert detail in result.stderr, result.stderr
    else:
        assert result.returncode == 0, result.stderr
    assert requests == ([f"/artifact/{expected}"] if expected else []), requests
    trees = [p.name for p in (root / "depot/artifacts").glob("*") if p.is_dir()]
    assert trees == ([expected] if expected else []), trees
    oracle = subprocess.check_output([*cli, "run", probe, declaration], env=env,
                                     text=True, timeout=120).strip()
    assert oracle == (expected or "nothing"), oracle
    assert inputs(app.parent) == before
    print(command, root.name, "Julia selected", oracle, flush=True)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("mirror", type=Path)
    args = parser.parse_args()
    julia = julia_binary()
    with mirror_server(args.mirror) as (url, requests), TemporaryDirectory() as tmp:
        incompatible = variant(url, "1" * 40, 'cxxstring_abi = "cxx03"')
        incompatible += variant(url, "2" * 40, 'julia_version = "1.13.0"')
        preferred = variant(url, ZSTD, 'cxxstring_abi = "cxx11"\njulia_version = "1.12.0"')
        custom = variant(url, "4" * 40, 'flavor = "experimental"')
        for command in COMMANDS:
            for case, rows, expected in [
                ("preferred", incompatible + variant(url, "3" * 40) + preferred, ZSTD),
                ("fallback", incompatible + custom + variant(url, ZSTD), ZSTD),
                ("unmatched", incompatible, None),
            ]:
                check(Path(tmp) / command / case, command, julia, url, requests, rows, expected)
