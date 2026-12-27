"""Check reuse reports with no installs, hooks or network access during inspection."""

import hashlib
import os
import re
from pathlib import Path
import shutil
import sys
from tempfile import TemporaryDirectory

from codec_zstd import EXAMPLE
from locked import inputs
from manifest_twins import archive
from pixi import pixi, readonly
from pixi_zstd_compat import ARTIFACT, install
from reuse_prefix import activation, removed, traced


def inspect(project, env, *, trees=0, error=None):
    root = Path(env["HOME"])
    command = [shutil.which("rgv"), "--project", project, "--depot", root / "depot", "reuse", "inspect"]
    before = inputs(project)
    result = traced(command, root, env)
    assert inputs(project) == before
    assert not (root / "depot").exists()
    if error:
        assert result.returncode and error.lower() in result.stderr.lower(), result
        return
    assert result.returncode == 0, result
    print(result.stdout, flush=True)
    summary, = [line for line in result.stdout.splitlines() if line.startswith("Potential downloads avoided:")]
    assert re.match(rf"Potential downloads avoided: {trees} unique trees?\b", summary), summary
    if trees:
        assert "bytes unknown" in summary, summary
    return result.stdout


def synthetic(root, env):
    project = root / "other project"
    project.mkdir()
    expat = "2e619515-83b5-522b-bb60-26c02a35a201"
    zlib = "83775a58-1f1d-513f-b197-d71354ab007a"
    (project / "Project.toml").write_text(f'[deps]\nExpat_jll = "{expat}"\nZlib_jll = "{zlib}"\n')
    identity = f"Expat_jll={expat}\nZlib_jll={zlib}\n\n\nExpat_jll=*\nZlib_jll=*\n"
    project_hash = hashlib.sha1(identity.encode()).hexdigest()
    source = root / "wrapper"
    wrappers = source / "src/wrappers"
    wrappers.mkdir(parents=True)
    (source / "Project.toml").write_text(f'name = "Expat_jll"\nuuid = "{expat}"\nversion = "1.0.0+0"\n')
    (source / "src/Expat_jll.jl").write_text('error("do not load this wrapper")\n')
    (source / "Artifacts.toml").write_text(f"""[[Expat]]
arch = "x86_64"
os = "linux"
libc = "glibc"
git-tree-sha1 = "{'1' * 40}"
[[Expat.download]]
url = "https://example.invalid/expat.tar.gz"
sha256 = "{'2' * 64}"

[Unused]
lazy = true
git-tree-sha1 = "{'3' * 40}"
""")
    wrapper = wrappers / "x86_64-linux-gnu.jl"
    wrapper.write_text("""JLLWrappers.@generate_wrapper_header("Expat")
JLLWrappers.@declare_library_product(libexpat, "libexpat.so.1")
JLLWrappers.@declare_executable_product(xmlwf)
function __init__()
    JLLWrappers.@init_library_product(libexpat, "lib/libexpat.so", RTLD_LAZY)
    JLLWrappers.@init_executable_product(xmlwf, "bin/xmlwf")
end
""")

    def select():
        tree = archive(source, root / "archives")
        (project / "Manifest.toml").write_text(f"""julia_version = "1.12.7"
manifest_format = "2.0"
project_hash = "{project_hash}"

[[deps.Expat_jll]]
git-tree-sha1 = "{tree}"
uuid = "{expat}"
version = "1.0.0+0"

[[deps.Zlib_jll]]
uuid = "{zlib}"
version = "1.3.1+2"
""")
        return Path(env["RGV_CACHE_DIR"]) / "trees" / tree

    cached = select()
    output = inspect(project, env)
    assert "Expat_jll" in output and "unknown" in output.lower(), output
    assert "Zlib_jll" in output and "bundled" in output.lower(), output
    assert "Zstd_jll" not in output
    prefix = Path(env["CONDA_PREFIX"])
    assert (prefix / "lib/libexpat.so.1").is_file()
    assert not (prefix / "lib/libexpat.so").exists() and not (prefix / "bin/xmlwf").exists()
    shutil.copytree(source, cached, ignore=shutil.ignore_patterns(".git"))
    output = inspect(project, env)
    assert "missing" in output.lower() and "lib/libexpat.so" in output and "bin/xmlwf" in output, output
    assert "Unused" not in output
    (cached / "Artifacts.toml").write_text("")
    assert "unknown" in inspect(project, env).lower()
    wrapper.write_text("""JLLWrappers.@generate_wrapper_header("Expat")
JLLWrappers.@declare_library_product(libexpat, "libexpat.so.1")
function __init__()
    JLLWrappers.@init_library_product(libexpat, "lib/libexpat.so.1", RTLD_LAZY)
end
""")
    shutil.copytree(source, select(), ignore=shutil.ignore_patterns(".git"))
    output = inspect(project, env)
    assert "unreviewed" in output.lower() and "lib/libexpat.so.1" in output, output
    for hook in [".pkg/select_artifacts.jl", "deps/build.jl"]:
        (source / hook).parent.mkdir()
        (source / hook).write_text('error("unexpected hook")\n')
    shutil.copytree(source, select(), ignore=shutil.ignore_patterns(".git"))
    output = inspect(project, env)
    assert "unknown" in output.lower() and "Expat_jll" in output, output


def check(root):
    env = dict(os.environ, HOME=str(root), JULIA_DEPOT_PATH=str(root / "empty"),
               RGV_CACHE_DIR=str(root / "cache"), JULIA_PKG_OFFLINE="true")
    traced([sys.executable, "-B", "-c", "import socket; open('probe', 'w').close(); socket.socket()"],
           root, env, control=True)
    workspace = root / "candidate"
    prefix = install(workspace, env)
    pixi(workspace, "install", "--locked", "--no-hard-links", "-e", "shared", env=env)
    active = activation(workspace, "zstd", env)
    other = activation(workspace, "shared", env)
    project = workspace / "app"
    manifest = project / "Manifest.toml"
    with readonly(prefix), readonly(Path(other["CONDA_PREFIX"])):
        output = inspect(project, active, trees=1)
        for token in ("verified", "Zstd_jll", ARTIFACT, "hb78ec9c_7", "lib/libzstd.so", "bin/zstdmt",
                      "tests/pixi_zstd_compat.py"):
            assert token.lower() in output.lower(), output
        assert inspect(project, active, trees=1) == output
        assert "shared" in inspect(project, other, trees=1)
        assert not (root / "cache").exists()
        with removed(manifest, root) as saved:
            inspect(project, active, error="Manifest")
            manifest.write_text(saved.read_text().replace("2ac24dd169f20b670019f7aa7f76c6e412fbb4ab", "0" * 40))
            inspect(project, active, error="Manifest")
            versioned = project / "Manifest-v1.12.toml"
            shutil.copyfile(saved, versioned)
            assert versioned.name in inspect(project, active, trees=1)
            versioned.unlink()
        with removed(workspace / "pixi.lock", root):
            inspect(project, active, error="pixi.lock")
        synthetic(root, active)
        assert inspect(project, active, trees=1) == output
    rejected = root / "rejected"
    negative = install(rejected, env, EXAMPLE)
    with readonly(negative):
        output = inspect(rejected / "app", activation(rejected, "zstd", env))
        assert "conflict" in output.lower() and "1.6.0" in output, output


if __name__ == "__main__":
    with TemporaryDirectory() as tmp:
        check(Path(tmp).resolve())
