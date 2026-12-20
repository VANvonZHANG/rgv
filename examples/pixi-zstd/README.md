# Run a Julia Zstd project with Pixi

This example was tested on Linux x86-64 with glibc, Pixi 0.86.0, RGV 0.1.0
and Julia 1.12.7. The first run needs access to conda-forge and the Julia
package server.

## Run the example

Install [Pixi](https://pixi.sh/). From the RGV repository root, build the CLI
with Rust 1.92 or later and put that build first on `PATH`.

```sh
cargo build --release --locked
export PATH="$PWD/target/release:$PATH"
command -v rgv
cd examples/pixi-zstd
pixi install --locked -e zstd
pixi run --as-is -e zstd restore
pixi run --as-is -e zstd roundtrip "two words" sample
```

Pixi checks [pixi.lock](pixi.lock) and installs Julia. The `--as-is` flag reuses
that environment without updating it. Both tasks run in the workspace root.
The `restore` task runs `rgv sync --locked` for [app](app) and installs
the packages and Artifact from [Manifest.toml](app/Manifest.toml) into
`.julia/` outside the Pixi environment. The `roundtrip` task runs the
[Julia script](app/roundtrip.jl) with the same project and depot.

Look for CodecZstd 0.8.7 under `.julia/packages/`, Zstd 10507 under
`.julia/artifacts/` and `Round trip matched all 256 bytes`. The script reads
the path and version from the loaded library handle. The conda-forge build of
Julia 1.13.4 bundles `Zstd_jll`, so this example pins Julia 1.12.7 to test
the separate Artifact.

## Check stale locks

From the repository root, run `python3 tests/pixi_locks.py` with the same
`PATH`, Python 3.11 or later and GNU tar. The test restores the example and
runs the byte check, then uses a fresh copy for each failure.

- Pinning Julia to 1.13.4 in `pixi.toml` excludes the locked build. The
  `pixi install --locked` command exits with status 1 before RGV starts.
- Tightening the CodecZstd compatibility range to `0.8.7` in `app/Project.toml`
  keeps Julia and the locked package compatible but changes the project hash.
  Pixi accepts its lock. Both `rgv sync --locked` and `rgv instantiate --locked`
  exit with status 1 and report `stale project_hash` before any package request.

Each failure must leave both locks, both project files and the installed Pixi
environment unchanged. The test also checks that no Julia package appears.

## Check the exit status

Run the following commands in an interactive shell from this example directory.

```sh
pixi run --as-is -e zstd roundtrip --exit 23 "two words"
echo "$?"
```

The script prints `ARGS = ["--exit", "23", "two words"]` and the shell prints
`23`.

## Replay with a read-only environment

Run `python3 tests/pixi.py` from the repository root as an unprivileged user
with Python 3.11 or later and the same `PATH`. The test copies this example
and installs `zstd` with `pixi install --locked`. It breaks hard links to
Pixi's package cache before it runs the tasks with a writable prefix and
then a read-only prefix. It moves the workspace and repeats the read-only
test with the `shared` environment installed outside the workspace.

Each pass runs both `restore` and `instantiate` with an empty depot and a new
RGV cache. The latter task runs `rgv instantiate --locked`. After each restore,
a fresh Julia process runs the byte check from the workspace root. The test
compares the project files, both locks and the contents of the entire prefix,
including `conda-meta/`, after every RGV command. It checks file bytes, modes
and symlink targets. Julia can update the timestamps of existing compiled
files in a writable prefix.
