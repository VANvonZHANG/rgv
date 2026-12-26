"""Run one locked Zstd task in a verified, workspace-local depot."""

import argparse
import hashlib
import json
import os
from pathlib import Path
import subprocess
from tempfile import NamedTemporaryFile
import tomllib

from verify import ARTIFACT, ROOT, UUID, require, verify


def check_overrides(prefix, private):
    depots = {ROOT / ".julia", prefix / "local/share/julia", prefix / "share/julia"}
    for entry in os.environ.get("JULIA_DEPOT_PATH", "").split(os.pathsep):
        depots.add(Path(entry).expanduser() if entry else Path.home() / ".julia")
    for depot in depots:
        path = depot / "artifacts/Overrides.toml"
        require(path.resolve() != private / "artifacts/Overrides.toml",
                f"private override also visible at {path}")
        if path.exists() or path.is_symlink():
            bindings = tomllib.loads(path.read_text())
            for key, value in bindings.items():
                conflict = key.lower() == ARTIFACT or (
                    key.lower() == UUID and (not isinstance(value, dict) or "Zstd" in value)
                )
                require(not conflict, f"conflicting Zstd override in {path}, use the native tasks")


def mapped_depot(prefix):
    location = hashlib.sha256(os.fsencode(prefix)).hexdigest()
    base = ROOT / ".julia-reuse"
    depot = base / f"zstd-{location}"
    check_overrides(prefix, depot)
    directory = depot / "artifacts"
    for path in (base, depot, directory):
        require(not path.is_symlink(), f"refusing linked depot directory {path}")
        path.mkdir(mode=0o700, exist_ok=True)
    target = directory / "Overrides.toml"
    quoted = json.dumps(str(prefix), ensure_ascii=False)
    contents = f"[{UUID}]\nZstd = {quoted}\n".encode()
    with NamedTemporaryFile(dir=directory) as temp:
        temp.write(contents)
        temp.flush()
        try:
            os.link(temp.name, target)
        except FileExistsError:
            require(not target.is_symlink() and target.is_file() and target.read_bytes() == contents,
                    f"conflicting {target}, use a clean project depot")
    return depot


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("task", choices=["sync", "instantiate", "check"])
    parser.add_argument("--offline", action="store_true")
    args = parser.parse_args()
    if args.offline:
        os.environ["JULIA_PKG_OFFLINE"] = "true"
    depot = mapped_depot(verify())
    command = ["rgv", "--project", str(ROOT / "app"), "--depot", str(depot)]
    if args.task == "check":
        command.extend(["run", str(ROOT / "app/check.jl"), "pixi"])
    else:
        command.extend([args.task, "--locked"])
        if args.offline:
            command.append("--offline")
    os.execvp(command[0], command)


if __name__ == "__main__":
    try:
        main()
    except (OSError, ValueError, KeyError, TypeError, subprocess.CalledProcessError) as error:
        raise SystemExit(f"Cannot reuse Pixi Zstd: {error}") from error
