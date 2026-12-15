# Check read-only dependency previews

Run `python3 tests/resolve.py --solver resolvo` with Rust and Python 3.10 or
newer. This builds the Rust test binary and uses a local registry and a
synthetic Julia installation. The internal preview marks retained packages
with `=` and reports each package by UUID. The checks compare all project
and Manifest bytes before and after each run, including conflicts and
metadata errors. They fail if the solver starts Julia or populates the
depot or registry cache.

To check the public PubGrub command too, run `cargo build --release --locked`
and `python3 tests/resolve.py` with Julia on your path. Only the public
command exercises the archive cache and Juliaup launcher.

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

Add `--include-pubgrub` to `solvers.py`, `solver_cases.py` or `benchmark.py`
to repeat the three-way comparison in the [historical report](../profiles/2026-12-15/report.md).
The benchmark measures the solvers directly and skips preview formatting.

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
The internal resolvo writer runs twice with a Julia executable that fails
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

The publication test uses two writer processes and pipe barriers to pause
at specific points. It checks partial writes, failed replacements, SIGKILL,
stale snapshots and changes to versioned lock selection. A reader holding
the old file must still see its complete contents after a successful rename.
The new file must match Pkg byte for byte and pass a cold restore.

The internal writer needs Linux directory locking, `/proc/self/fd` and a
destination filesystem that supports `O_TMPFILE` and hard links. Writers
cooperate by locking the destination directory, then recheck paths, file
identities and contents before publication. An external editor can bypass
that advisory lock. A failure to sync the directory after publication is
reported separately because the replacement is already visible.
