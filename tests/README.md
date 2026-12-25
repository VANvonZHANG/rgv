# Check the native Julia commands

Build the release binary and run the public workflow on Linux with Python 3.11 or newer, Git and Julia 1.13.5.

```bash
cargo build --release --locked
python3 tests/resolve.py
JULIA=/path/to/julia-1.13.5/bin/julia RGV="$PWD/target/release/rgv" python3 tests/workflow.py
```

The workflow serves a small registry and package archives locally. It checks the requests on a cold solve, an offline miss, a damaged snapshot and a retry. A missing package archive must leave the original lock usable. Two copies of the project share one depot. After a named update, separate Julia processes must load Reader 1 in the original project and Reader 2 in the updated copy. Only the full update may also move Other.

The preview checks cover UUIDs, weak dependencies, retained versions and conflicts. They compare project files before and after each call and check that the depot stays empty. The workflow also verifies migration tips and rejects retired flags before any network request, installation or lock change.

## Create and refresh native Manifests

Run the two restore commands against a local package server with Julia 1.12.7 and 1.13.2.

```bash
RGV="$PWD/target/release/rgv" python3 tests/plain_restore.py /path/to/1.12.7/bin/julia /path/to/1.13.2/bin/julia
```

The test checks Manifest 2.0 and 2.1, explicit and versioned paths, unchanged locks on a repeat, pins, conflicts and offline retry after an installation failure. A launch trap rejects Julia during restore. In separate copies, the matching Julia and Pkg verify the project hash, restore into a clean depot and load a real dependency.

## Create and edit workspaces with Pixi, Juliaup and RGV

Use Linux x86-64 with glibc, Git, Python 3.11 or newer and `strace` with
permission to trace child processes. The focused checks accept one or more
Julia executables. Each runs against its own temporary package server.

```bash
export RGV="$PWD/target/release/rgv"
for test in local_sources git_sources workspace_sources source_refresh add remove edit_sources; do
    python3 "tests/$test.py" "$JULIA_112" "$JULIA_113"
done
```

[The mixed test](mixed_sources.py) creates a workspace where an app imports
Coupler. Coupler combines a sibling checkout of Wave with OceanTools from a
Git subdirectory. Both use the same registered CoreLib. The test compares
the complete parsed Manifests with a separate Pkg copy before and after
adding Writer to the app. It runs both ordinary commands, checks strict
refusals, blocks network access during a failed refresh and retries online.
After moving the workspace and hiding the repository, it restores into
a fresh depot offline. Julia checks the active project and package paths.
Editing Wave in place changes the result from 50 to 51 without a lock write.

[The project command test](project_commands.py) starts with `rgv init MyProject`.
It adds registered packages by name, constrains Reader, upgrades Writer and
removes CoreLib. A fresh Julia process must still load CoreLib through Reader
while direct import is unavailable. The test adds Wave by path and OceanTools
from Git, then moves Writer to a workspace member. Independent Pkg projects
provide the expected registry and workspace Manifests. Failed edits must leave
both files unchanged. After removing all three sources, another copy must
still restore offline from the shared cache.

Run `cargo test --locked` for concurrent initialization, interrupted project
and Manifest writes, competing writers and recovery on retry.

For Pixi 0.86.0, start from a temporary copy of the example. The first run
uses its existing lock. The second prepares a separate environment for Julia
1.13.2. Install without hard links so that making these temporary prefixes
read-only cannot change shared cache permissions. Both tests check prefix
contents, modes and symlinks and compare both Pixi files after the commands.

```bash
work=$(mktemp -d)
mkdir "$work/12" "$work/13"
cp examples/pixi-zstd/pixi.toml examples/pixi-zstd/pixi.lock "$work/12/"
sed 's/==1.12.7/==1.13.2/' examples/pixi-zstd/pixi.toml > "$work/13/pixi.toml"
pixi install --manifest-path "$work/12/pixi.toml" --no-hard-links --locked -e zstd
pixi install --manifest-path "$work/13/pixi.toml" --no-hard-links -e zstd
for workspace in "$work/12" "$work/13"; do
    (
        set -e
        prefix="$workspace/.pixi/envs/zstd"
        trap 'chmod -R u+w "$prefix"' EXIT
        chmod -R a-w "$prefix"
        python3 tests/mixed_sources.py --pixi "$workspace"
        python3 tests/project_commands.py --pixi "$workspace"
    )
done
```

For Juliaup 1.24.0, set `launcher` to the Juliaup launcher and choose two
installed channels. Use the channel name that supplies each release on your
machine. The test checks that the Juliaup configuration stays unchanged.

```bash
for channel in 1.12.7 1.13.2; do
    python3 tests/mixed_sources.py --juliaup "$launcher" "$channel"
    python3 tests/project_commands.py --juliaup "$launcher" "$channel"
done
```

For standalone RGV, prepare both releases in the same private runtime cache.
The test gives RGV a PATH containing only Git tools. Each project pins its
Julia release and uses a separate package cache.

```bash
export RGV_CACHE_DIR="$work/runtime"
for version in 1.12.7 1.13.2; do
    julia=$("$RGV" julia install "$version" --cache-dir "$RGV_CACHE_DIR")
    python3 tests/mixed_sources.py --official "$julia"
    python3 tests/project_commands.py --official "$julia"
done
```

CI reuses Julia 1.12.7 with all three providers and Julia 1.13.2 with RGV.
The full local matrix also exercises Pixi and Juliaup on 1.13.2. The trace
allows Git during the initial fetch. Disconnected restores must launch no
child process and make no internet socket attempts. A separate control must
reach the injected network failure.

## Select an installed Julia

Pass the executables for Julia 1.12.7 and 1.13.2 in that order.

```bash
RGV="$PWD/target/release/rgv" python3 tests/runtime.py /path/to/1.12.7/bin/julia /path/to/1.13.2/bin/julia
```

The test selects Julia 1.13 by executable path and by installed Juliaup channel.
It uses an isolated Juliaup configuration with Julia 1.12 as the default and
environment override. It checks both locked commands, then compares the
installation, project and depot order during precompilation and script execution.
Launch logs catch unexpected calls to Juliaup or either Julia executable.

## Check reuse and recovery of official Julia installations

Run this check on Linux x86-64 with glibc, Python 3.11 or newer, OpenSSL and
access to `/proc`. Download the Julia 1.12.7 archive once.

```bash
cargo build --release --locked
archive=target/julia-1.12.7-linux-x86_64.tar.gz
curl -fSL https://julialang-s3.julialang.org/bin/linux/x64/1.12/julia-1.12.7-linux-x86_64.tar.gz -o "$archive"
export RGV="$PWD/target/release/rgv"
python3 tests/official_reuse.py "$archive"
python3 tests/official_concurrent.py "$archive"
python3 tests/official_recovery.py "$archive"
```

The tests check the archive size and SHA-256. A local HTTPS server caches a
copy and serves an index for this release. RGV does not keep the archive
for retries. Only the installer subprocess trusts the temporary certificate.
It starts with an empty `PATH`.

The reuse test installs Julia for two projects and requests the exact version
again. It checks that both projects run with the same executable and counts
one archive request. It also checks that RGV rejects an incompatible Manifest
and a damaged installation.

The concurrency test pauses an installer during extraction and starts two
more projects. It checks that two compatible projects share one download
and the third fails its own Manifest check. A second run kills the first
installer and checks that the waiting project can finish without cleanup.

After a successful install, the recovery test truncates the server's copy, changes one byte
without changing the size, and kills the installer during extraction and
again during the Julia probe. Each failure must leave the destination absent.
The test restores the source and repeats the same command in the same cache
without cleanup. Fresh Julia processes check the executable directory,
version and sum of 1 through 1000 for the original and recovered installations.

## Compare JSON 0.21.4 with Julia Pkg

Use the Julia 1.13.2 distribution's `bin/julia` and the [pinned General archive](../profiles/README.md#restore-the-baseline).
Run from the repository root with Rust, Python 3, `tar` and `zstd` installed.

```bash
python3 tests/solvers.py --julia /path/to/julia-1.13.2/bin/julia --archive /path/to/General.tar.zst
```

The script checks the archive SHA-256 for General tree
`5468eb9bc237fd36a0b9f767c0c79c0ff7ba87db` and unpacks it once. It gives Pkg
and resolvo separate temporary depots and fresh copies of
`profiles/2026-12-10/JSON.Project.toml` without a Manifest. The Rust tests read
Julia's headers and standard libraries through symlinks. Their Julia executable
records any invocation and exits with an error.

Both solvers must match the Pkg reference in `tests/json-1.13.2.tsv`.
Each row lists a UUID, name, version, sorted dependency UUIDs and either a
source tree SHA-1 or `stdlib`. Pkg includes a weak link if its target is present.
Expect four registered packages and eight standard libraries per solver.
A difference prints the solver, UUID and both package records and exits nonzero.

The [historical report](../profiles/2026-12-15/report.md) includes PubGrub. Use the [archived scripts](../profiles/README.md) to reproduce the three-way comparison.

## Check Julia package identity and version rules

Run `python3 tests/solver_cases.py --julia /path/to/julia-1.13.2/bin/julia`.
The script creates a local registry with two packages named Twin. It checks
their distinct UUIDs and source trees, numeric JLL build order, pre-1.0
compatibility, unions of ranges, yanked releases and runtime requirements.
The resolvo preview keeps one Twin and upgrades the other. An incompatible
requirement must identify the parent and the affected Twin by UUID.

The fixture exposes one intentional difference. Julia Pkg 1.13.2 selects
Target 2.0.0 even though it asks for Dates 999. The native preview enforces
the bundled Dates version and selects Target 1.0.0. The script checks the
specific version and tree for each solver.

The same command checks WeakClient alone, with a compatible CoreLib, and
with an incompatible CoreLib. A solver must report a dependency conflict
in the third case. A failed process or unreadable registry fails the check.

## Compare Manifest 2.1 with Julia 1.13.5 Pkg

Run these commands from the repository root on Linux. Use an empty directory
for the [Zstd mirror](../zstd-smoke/README.md#replay). The local registry
fixture also needs Git to create package archives.

```bash
mirror=$(mktemp -d)
bash zstd-smoke/prepare.sh "$mirror"
cargo build --locked
python3 tests/manifest.py "$mirror" --julia /path/to/julia-1.13.5/bin/julia
```

The test starts with three copies of each project without a Manifest.
The public `lock` command runs twice with a Julia executable that fails
if invoked. Pkg generates the reference in the third copy. The test compares
the raw bytes and saves both files and a unified diff under
`target/manifest-diffs/` on any mismatch. CI uploads that directory.

Each run checks bundled Zstd, Zstd with JLLWrappers and Preferences, and two
parents that import different packages named Twin. One Twin uses a custom
entry file. The writer reads project metadata from verified package trees
and bundled standard libraries. In fresh depots,
`rgv sync --locked` restores both locks and Pkg restores the native lock.
Julia must round-trip all 256 byte values through Zstd or load the correct
Twin through each parent.

The extension cases use a small local registry. Palette has one extension
that needs Ink and another that needs both Ink and Paper. The test checks
that the writer only fetches selected packages. In fresh Julia processes
it loads the triggers one at a time, calls the new methods and checks their
defining modules. A separate project exercises the bundled Pkg extension.
A weak compatibility conflict must leave the original lock untouched.

The refresh test starts both writers from identical locks and project edits.
It checks that reuse skips resolution, downloads and writes, even with custom
comments and spacing. For compatible edits, the reference runs `Pkg.resolve`.
When the project requires a new major version of Reader, Julia 1.13.5's
`resolve` would hold the old version fixed. The reference then runs a targeted
`Pkg.update("Reader"; preserve=Pkg.PRESERVE_DIRECT)`. Only Reader and its
required dependency should move. A separate pinned package keeps its build
suffix, tree hash and pin through every edit.

Only the fault and pause tests use the internal test writer. The publication test uses two writer processes and pipe barriers to pause
at specific points. It checks partial writes, failed replacements, SIGKILL,
stale snapshots and changes to versioned lock selection. A reader holding
the old file must still see its complete contents after a successful rename.
The new file must match Pkg byte for byte and pass a cold restore.

The writer needs Linux directory locking, `/proc/self/fd` and a
destination filesystem that supports `O_TMPFILE` and hard links. Writers
cooperate by locking the destination directory, then recheck paths, file
identities and contents before publication. An external editor can bypass
that advisory lock. A failure to sync the directory after publication is
reported separately because the replacement is already visible.

## Replay CodecZstd with Juliaup

On Linux x86-64 with glibc, use Python 3.11 or later, strace and an installed
Juliaup 1.12.7 channel. Pass the Juliaup launcher next to the juliaup binary
and the executable of a separate Julia 1.13.2 installation.

```bash
RGV="$PWD/target/release/rgv" python3 tests/codec_juliaup.py \
    "$HOME/.juliaup/bin/julia" /path/to/1.13.2/bin/julia
```

The test asks Juliaup for the channel path and puts Julia 1.13.2 first on
`PATH`. RGV fills a package cache online with `--julia` and `--channel 1.12.7`.
Both locked commands then restore into fresh depots with sockets blocked.
The test traces which Julia precompiles and runs the app. A missing channel
must fail without a download, a fallback or a change to Juliaup's configuration.

## Compare three offline restores of the same project

Use the Juliaup prerequisites above, Pixi 0.86.0 and a non-root account.
The online step needs access to conda-forge, the Julia package server
and the official Julia releases.

```bash
RGV="$PWD/target/release/rgv" python3 tests/codec_providers.py \
    "$HOME/.juliaup/bin/julia" /path/to/1.13.2/bin/julia
```

The check installs the locked Pixi environment and prepares separate RGV
object caches for ordinary and strict restores. After the original installation
and depot are gone, it runs the same [app](../examples/pixi-zstd/app) with
three sources of Julia 1.12.7.

- Pixi runs RGV in the existing read-only named environment.
- Juliaup provides the installed channel despite a competing Julia on `PATH`.
- RGV rebuilds the official release offline from the retained archive.

Each provider gets a fresh depot for `sync --locked` and another for
`instantiate --locked`. The check traces precompilation and execution,
compares the loaded package and library paths, and requires the same
256-byte result with Zstd 10507. It checks the project, locks, Pixi prefix
and shared object trees for changes. A deliberate online install must hit
the socket block. Every offline command must make zero network attempts.

### Ordinary restore from Project.toml

The same command also tests plain `sync` and `instantiate`. Pixi runs RGV
to prepare the ordinary cache online from `Project.toml` and General tree
`1a4bec4b094f97020ea15fff7907613c946de9c1`. The test moves the downloads
aside and keeps the verified snapshot, five sources and one Artifact.

Each provider starts both commands in fresh copies with only `Project.toml`.
For standalone RGV, the first command selects the rebuilt executable with
`--julia`. Later commands use the release in the new Manifest with an empty
`PATH`. The test compares each new Manifest byte for byte with the example
and checks that a repeat works with an unavailable registry.

The test then changes CodecZstd compatibility and withholds the Zstd Artifact.
Refresh must fail without replacing the old lock. After the Artifact returns,
the same command must succeed offline. Restoring the original constraints
must reproduce the original lock. Julia runs the round trip after creation
and after recovery. Both runs must load CodecZstd 0.8.7, `Zstd_jll 1.5.7+2`
and the library from the selected depot. The D5 fixture uses `1.5.7+1`.

For every provider and command, a cold online request must trigger the
external socket block. The offline runs must never attempt a network
connection. The execution trace must show RGV starting and no subsequent
program launch during ordinary restore. Explicit precompilation and the
Julia script run in separate processes.

## Julia Base precompilation

Use Linux, Python 3.11 or newer, Git, strace and a release build. Supply a Julia
1.12 or 1.13 executable. The setup command downloads a fixed General snapshot
and four package trees. The remaining commands use disposable depots.

```bash
cargo +1.92.0 build --release --locked
export RGV="$PWD/target/release/rgv"
julia=$(command -v julia)
work=$(mktemp -d)
seed="$work/seed"
python3 tests/precompile_release.py --seed "$seed" --prepare "$julia"
for suite in cli cache extensions trust; do
  python3 "tests/precompile_$suite.py" "$RGV" "$julia"
done
python3 tests/precompile_release.py --seed "$seed" --official "$julia"
python3 tests/precompile_audit.py --seed "$seed" "$julia"
```

To check Pixi and Juliaup, install the Juliaup channel 1.12.7 first. Use its
launcher path below. The Pixi workspace needs Linux x86-64.

```bash
cp examples/pixi-zstd/{pixi.toml,pixi.lock} "$work"
pixi install --manifest-path "$work/pixi.toml" --locked --no-hard-links -e zstd
prefix="$work/.pixi/envs/zstd"
trap 'chmod -R u+w "$prefix"' EXIT
chmod -R a-w "$prefix"
python3 tests/precompile_release.py --seed "$seed" --pixi "$work"
python3 tests/precompile_release.py --seed "$seed" --juliaup /path/to/juliaup/bin/julia 1.12.7
```

[The release test](precompile_release.py) regenerates the lock with the
selected Julia's Pkg in a separate copy. Julia 1.12.7 and 1.13.2 must reproduce
the [committed locks](fixtures/precompile/StaticArrays/) byte for byte. Other
patch releases use their own temporary locks. An injected socket error must
block a control connection. Every offline command must make zero Internet
socket attempts. Fresh processes check that strict loading fails before
precompilation and runs the [calculation](../profiles/precompile/StaticArrays/smoke.jl)
afterwards. The test compares cache contents and ignores timestamp changes.

[The import audit](precompile_audit.py) runs separately. A test launcher
passes [a module logger](precompile_audit.jl) to Julia and its compile workers.
The audit checks every process ID against strace. It checks for Pkg at startup,
on package loads and at exit, including failed commands. Positive controls
attribute Pkg imports to LazyArtifacts, a user script and a trusted selector.
The advisory RC and nightly jobs probe Julia Base directly. They do not
expand the CLI's supported versions.
