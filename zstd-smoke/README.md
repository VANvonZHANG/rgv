# Zstd locked-install reference

This fixture records how Julia 1.12.7 Pkg restores Zstd_jll 1.5.7+1 on
x86-64 Linux with glibc. A native installer can use the same Project,
Manifest and smoke script to compare the wrapper, loaded library and output.

## Replay

From the repository root on x86-64 Linux with glibc, use Python 3, Bash,
curl, GNU sha256sum and the official Julia 1.12.7 binary. The preparation
step downloads the pinned General registry, three package archives and the
Zstd Artifact. Pass an empty directory for the mirror.

```sh
mirror=$(mktemp -d)
bash zstd-smoke/prepare.sh "$mirror"
python3 zstd-smoke/replay.py "$mirror" --julia /path/to/julia-1.12.7/bin/julia
```

The replay serves the mirror on loopback, copies the fixture to a temporary
project, and runs Pkg with an empty depot. It starts a fresh Julia process for
the smoke test and checks the original bytes of both TOML files. The log
includes the successful request count for each expected object. Keep the
mirror to repeat the test with a new empty depot.

## Check the Rust installer

Use the same mirror on Linux x86-64 with glibc. Run both strict CLI commands
and check the installation with `rgv run`.

```sh
cargo build --locked
JULIA=/path/to/julia-1.12.7/bin/julia python3 tests/locked.py "$mirror"
```

The CLI checks use a fresh depot and cache per command. They check the
requested objects, selected Manifest, input bytes and Julia invocations.
To check offline rebuilds and sharing, run the next check. It creates a
second wrapper tree locally and checks that changing one project's lock
leaves the other project's load path intact.

```sh
JULIA=/path/to/julia-1.12.7/bin/julia python3 tests/locked_reuse.py "$mirror"
```

To test the Rust installer directly, run the following check.

```sh
RGV_ZSTD_MIRROR="$mirror" RGV_JULIA=/path/to/julia-1.12.7/bin/julia \
  cargo +1.92.0 test --locked --bin rgv restore_zstd_project -- --ignored --nocapture
```

The mirror must receive one request for each of the three package sources
and one for the glibc Artifact. The test reuses a read-only depot, removes
the raw archives and restores a second project offline from verified trees.
Neither step may send a request.

After the test clears the cache, a fresh Julia process runs `smoke.jl` in
each project. It checks the loaded paths, version and executable, then
compares platform choices with Julia and checks the Git trees with Pkg.
Only the glibc binary runs. The musl and unmatched cases test selection.

The regular Rust tests use local HTTP servers for declared downloads. A
404 response lets the installer try the next URL. The installer verifies
each direct archive against its own SHA-256. The package server may
recompress the same tree, so only the extracted Git tree hash applies
there. A failed integrity check stops the restore.

## Check recovery after a failed restore

Run the CLI checks against the prepared mirror. The test truncates a source
archive, changes an executable bit and an Artifact symlink, and recompresses
a direct download in a temporary copy. It then interrupts a transfer and
starts both commands against the same depot. Before the mirror finishes
the retry, the test reads Linux `/proc/locks` to confirm that the second
process is waiting for the Artifact lock. Only one retry should fetch it.

```sh
JULIA=/path/to/julia-1.12.7/bin/julia python3 tests/locked_recovery.py "$mirror"
```

The test uses a cache on `/dev/shm` when available and reports whether the
cache and depot use separate filesystems. Julia must load the restored
library and pass the same byte comparison as the reference run.

## Reference inputs and observations

- Julia 1.12.7, build commit `6d172b025e4befc4d274d9fbc9339917a8a86b65`.
- General registry tree `bb9b0b8800af554b5120a967a38e0f1afe32f7ca`.
- Manifest SHA-256 `0c22dae844e8390aa34a9676d9b253fe1d08a92c37a4e5b2be990d3f882f7335`.
- Wrapper path relative to the depot: `packages/Zstd_jll/YX1LN/src/Zstd_jll.jl`.
- Loaded library relative to the depot: `artifacts/4db1e58d71ac6bbb35ecc832033264c630d5d3b3/lib/libzstd.so.1.5.7`.
- The library returns `10507`. The packaged executable restores all 256 input byte values.

[Manifest.toml](Manifest.toml) records package names, versions, UUIDs and source
trees. [objects.sha256](objects.sha256) records the package-server paths and
SHA-256 of each served archive. Standard libraries come with the Julia build.

## Regenerate the Manifest

Use the same prepared mirror so Pkg sees the recorded registry snapshot.
In the terminal where you prepared the mirror, start the server.

```sh
python3 -m http.server 8000 --bind 127.0.0.1 --directory "$mirror"
```

In a second terminal, generate the lock from the repository root.

```sh
work=$(mktemp -d)
cp zstd-smoke/Project.toml "$work/"
JULIA_DEPOT_PATH="$work/depot" JULIA_LOAD_PATH='@:@stdlib' \
JULIA_PKG_SERVER=http://127.0.0.1:8000 JULIA_PKG_PRECOMPILE_AUTO=0 \
  /path/to/julia-1.12.7/bin/julia --startup-file=no --compiled-modules=existing \
  --project="$work" -e 'using Pkg; Pkg.add(PackageSpec(name="Zstd_jll", version=v"1.5.7+1"))'
cmp zstd-smoke/Manifest.toml "$work/Manifest.toml"
```
