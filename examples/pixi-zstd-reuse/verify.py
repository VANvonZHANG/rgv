"""Check the installed linux-64 environment against the tested Zstd build."""

import ctypes
import hashlib
import json
import os
from pathlib import Path
import platform
import subprocess
import tomllib


ROOT = Path(__file__).resolve().parent
UUID = "3161d3a3-bdf6-5164-811a-617609db77b4"
WRAPPER = "576e03404e47aaeb64557d3054d5daef9de85dc2"
ARTIFACT = "46f066e0d9925de14f970beba5788ffad21e4adc"
INPUTS = {
    "pixi.lock": "53d07809d70e6eb74bb9bed17ca740504e4f80b2950196348dec36b404ee73ec",
    "app/Manifest.toml": "a57a75989985286ea1ecc69c9bed36f719282b21bf8c742b410d4effb713dbf2",
    "app/Project.toml": "260d7649f94760dacbb4e58b2b09fce1ab53d1853f326537136fa87870de3860",
}
PACKAGES = {
    "zstd-1.5.7-hb78ec9c_7": "47d682b9f6d6ec9eb1a6e6c3e75ea6273e899e78fb7fc59f81d39745009fbc60",
    "libzlib-1.3.2-hc0fcb76_4": "0b0ff174da9faea7d76cbb844cc6bc566a1bb2ab7a03d1d4d2959ea984d247c3",
    "julia-1.12.7-h192eb0c_0": "dc4b6ae4b0d2145447af968c802e59e826069e11a8dc4346504636228b4b8397",
}
FILES = {
    "bin/julia": ("julia", "1a43ce71f26d1ffb131fdebb0d123705ae0970945d37cb65c893b8e558800c97"),
    "bin/zstd": ("zstd", "9b86e78264ca7c2e3ccb86047ff0b89017bd1d5e89531efcc89fabca4f6d8b2c"),
    "lib/libzstd.so.1.5.7": ("zstd", "b0e2bad8c117a3ad7d344d7924272d12b8e363956efb91b5074e43d4e201a08d"),
    "lib/libz.so.1.3.2": ("libzlib", "46f68fad1dce0f9b962acab3c40124d3d5c70693b2b0a520efe2bbad97d30f2e"),
}
LINKS = {
    "bin/zstdmt": "zstd",
    "lib/libzstd.so": "libzstd.so.1",
    "lib/libzstd.so.1": "libzstd.so.1.5.7",
    "lib/libz.so.1": "libz.so.1.3.2",
}


def require(condition, message):
    if not condition:
        raise ValueError(message)


def check_file(path, digest):
    require(path.resolve(strict=True) == path and path.is_file(), f"expected regular file {path}")
    require(hashlib.sha256(path.read_bytes()).hexdigest() == digest, f"unverified SHA-256 for {path}")


def check_packages(prefix):
    records = {}
    for package, digest in PACKAGES.items():
        name, version, build = package.split("-")
        record = json.loads((prefix / "conda-meta" / f"{package}.json").read_bytes())
        expected = dict(name=name, version=version, build=build, subdir="linux-64", sha256=digest,
                        url=f"https://conda.anaconda.org/conda-forge/linux-64/{package}.conda")
        for key, value in expected.items():
            require(record.get(key) == value, f"{package} requires {key} = {value}")
        require(list((prefix / "conda-meta").glob(f"{name}-[0-9]*.json")) == [
            prefix / "conda-meta" / f"{package}.json"
        ], f"ambiguous installed {name} build")
        records[name] = record
    require(records["zstd"]["depends"] == ["__glibc >=2.17,<3.0.a0", "libzlib >=1.3.2,<2.0a0"],
            "unexpected Zstd dependencies")
    for path, target in LINKS.items():
        link = prefix / path
        require(link.is_symlink() and str(link.readlink()) == target, f"expected {link} -> {target}")
    for path, (_, digest) in FILES.items():
        check_file(prefix / path, digest)
        if path.startswith("bin/"):
            require(os.access(prefix / path, os.X_OK), f"cannot execute {path}")
    for path in [*FILES, *LINKS]:
        target = (prefix / path).resolve(strict=True).relative_to(prefix)
        owner, digest = FILES[str(target)]
        record = records[owner]
        entries = [p for p in record["paths_data"]["paths"] if p["_path"] == path]
        require(path in record["files"] and len(entries) == 1 and entries[0]["sha256"] == digest,
                f"{owner} does not own the verified {path}")


def verify():
    require(platform.system() == "Linux" and platform.machine() == "x86_64"
            and os.confstr("CS_GNU_LIBC_VERSION").startswith("glibc "), "need Linux x86-64 glibc")
    require(os.environ.get("PIXI_ENVIRONMENT_NAME") == "zstd"
            and os.environ.get("PIXI_PROJECT_ROOT") == str(ROOT), "run in this project's zstd environment")
    prefix = ROOT / ".pixi/envs/zstd"
    require(os.environ.get("CONDA_PREFIX") == str(prefix) and prefix.resolve() == prefix,
            f"expected attached Pixi prefix {prefix}")
    meta = prefix / "conda-meta"
    info = json.loads((meta / "pixi").read_bytes())
    require(info["manifest_path"] == str(ROOT / "pixi.toml") and info["environment_name"] == "zstd"
            and info["resolved_platform"]["subdir"] == "linux-64"
            and (meta / "pixi_env_prefix").read_text() == str(meta),
            "wrong or moved Pixi environment, install from the lock at this location")
    for name, digest in INPUTS.items():
        check_file(ROOT / name, digest)
    require(info["environment_lock_file_hash"] == "a4babbde6b28858f", "unexpected zstd environment lock")
    for name in ("JuliaProject.toml", "JuliaManifest.toml", "JuliaManifest-v1.12.toml",
                 "Manifest-v1.12.toml"):
        require(not (ROOT / "app" / name).exists(), f"unexpected Julia input {name}")
    for parent in ROOT.joinpath("app").parents:
        for name in ("JuliaProject.toml", "Project.toml"):
            project = parent / name
            if project.is_file():
                members = tomllib.loads(project.read_text()).get("workspace", {}).get("projects", [])
                require(all((parent / member).resolve() != ROOT / "app" for member in members),
                        f"unexpected parent Julia workspace {project}")
    workspace = tomllib.loads((ROOT / "pixi.toml").read_text())
    require(workspace["feature"]["julia"]["dependencies"] == {"julia": "==1.12.7", "zstd": "==1.5.7"}
            and workspace["environments"]["zstd"] == ["julia"], "unverified Pixi specifications")
    check_packages(prefix)
    require(not any(os.environ.get(key) for key in ("LD_PRELOAD", "LD_AUDIT", "LD_LIBRARY_PATH")),
            "use an environment without dynamic loader overrides")
    library = ctypes.CDLL(str(prefix / "lib/libzstd.so"))
    require(library.ZSTD_versionNumber() == 10507, "expected Zstd 1.5.7")
    deps = subprocess.check_output(["ldd", prefix / "bin/zstd"], text=True)
    for name in ("libzstd.so.1", "libz.so.1"):
        paths = [line.split(" => ", 1)[1].rsplit(" (", 1)[0] for line in deps.splitlines()
                 if line.strip().startswith(name + " => ")]
        require(len(paths) == 1 and Path(paths[0]).resolve() == (prefix / "lib" / name).resolve(),
                f"zstd must load {name} from {prefix}")
    for name in ("zstd", "zstdmt"):
        exe = prefix / "bin" / name
        version = subprocess.check_output([exe, "--version"], text=True)
        require("v1.5.7," in version, f"wrong {exe} version {version}")
    return prefix


if __name__ == "__main__":
    try:
        print("Verified Zstd in", verify())
    except (OSError, ValueError, KeyError, TypeError, subprocess.CalledProcessError) as error:
        raise SystemExit(f"Cannot verify Pixi Zstd: {error}") from error
