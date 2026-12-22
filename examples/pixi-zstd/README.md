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

## Run offline in an installed environment

Start with a fresh copy of this example. While online, install the named
environment and fill an external RGV cache. Use a separate Julia depot for
this step so the offline tasks start with an empty depot.

```sh
work=$(mktemp -d)
export RGV_CACHE_DIR="$work/cache"
pixi install --locked -e zstd
pixi run --as-is -e zstd rgv --project app --depot "$work/online" sync --locked
```

Disconnect and keep the same shell, cache and installed environment.

```sh
export JULIA_PKG_OFFLINE=true
pixi run --as-is -e zstd restore --offline
pixi run --as-is -e zstd rgv --project app --depot .julia precompile --jobs 2
pixi run --as-is -e zstd roundtrip
```

You can use `instantiate --offline` in place of `restore --offline`.
The restore puts the cached objects in `.julia/`. With
`JULIA_PKG_OFFLINE=true`, RGV skips Pkg's implicit install during
precompilation. Look for Julia 1.12.7 inside the selected Pixi environment
and the same 256-byte result as the online run. This procedure requires
the installed Pixi environment on disk.

## Take the Julia project outside Pixi

Copy the [app directory](app) as a unit. Its Manifest pins Julia 1.12.7,
CodecZstd 0.8.7 and Zstd_jll 1.5.7+2. The script checks the active project,
the package sources and the loaded library. In a named Pixi environment it
also checks that Julia runs from the selected prefix.

From the repository root on Linux x86-64 with glibc, pass an installed
Julia executable to the same check. Use Python 3.11 or later and `strace`.

```sh
RGV="$PWD/target/release/rgv" python3 tests/codec_zstd.py /path/to/1.12.7/bin/julia
```

The check fills a temporary cache online. It then blocks network sockets,
restores into a new depot with each locked command, precompiles and runs
the script without Pixi or Conda.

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
with Python 3.11 or later, Linux `strace` and the same `PATH`. The test copies this example
and installs `zstd` with `pixi install --locked`. It breaks hard links to
Pixi's package cache before it runs the tasks with a writable prefix and
then a read-only prefix. It moves the workspace and repeats the read-only
test with the `shared` environment installed outside the workspace.

Each online pass runs both `restore` and `instantiate` with an empty depot and
a new RGV cache. The latter task runs `rgv instantiate --locked`. For each
read-only environment the test also sets aside the downloaded archives
and replays both tasks with fresh depots. It blocks socket creation with
`strace`, checks for IPv4 and IPv6 attempts, and verifies that precompilation
writes a CodecZstd cache before the script runs. After each restore,
a fresh Julia process runs the byte check from the workspace root. The test
compares the project files, both locks and the contents of the entire prefix,
including `conda-meta/`, after every RGV command. It checks file bytes, modes
and symlink targets. Julia can update the timestamps of existing compiled
files in a writable prefix.

## Rebuild with RGV alone

On Linux x86-64 with glibc, run the following check from the repository
root with Python 3.11 or later and `strace`.

```sh
RGV="$PWD/target/release/rgv" python3 tests/codec_official.py
```

The test starts RGV with an empty home and `PATH`. It runs
`rgv --project app julia install --keep-archive` and `sync --locked` online.
It moves only the app, verified package and Artifact trees, Julia archive
and metadata. The temporary installation and original depot go away.

With sockets blocked, the test first checks that an online install fails.
It then runs `rgv --project app julia install --offline`. Each locked command
restores into a fresh depot before precompilation and the byte check.
The [original Zstd test](../../zstd-smoke/README.md) keeps its own
Zstd_jll 1.5.7+1 lock.
