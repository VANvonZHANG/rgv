# Compare JSON 0.21.4 across three solvers

Use the Julia 1.13.2 distribution's `bin/julia` and the [pinned General archive](../profiles/README.md#restore-the-baseline).
Run from the repository root with Rust, Python 3, `tar` and `zstd` installed.

```bash
python3 tests/solvers.py --julia /path/to/julia-1.13.2/bin/julia --archive /path/to/General.tar.zst
```

The script checks the archive SHA-256 for General tree
`5468eb9bc237fd36a0b9f767c0c79c0ff7ba87db` and unpacks it once. It gives Pkg,
PubGrub and resolvo separate temporary depots and fresh copies of
`profiles/2026-12-10/JSON.Project.toml` without a Manifest. The Rust tests read
Julia's headers and standard libraries through symlinks. Their Julia executable
is an empty file without execute permission.

All three solvers must match the Pkg reference in `tests/json-1.13.2.tsv`.
Each row lists a UUID, name, version, sorted dependency UUIDs and either a
source tree SHA-1 or `stdlib`. Pkg includes a weak link if its target is present.
Expect four registered packages and eight standard libraries per solver.
A difference prints the solver, UUID and both package records and exits nonzero.
