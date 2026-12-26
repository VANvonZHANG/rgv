# Call NumPy from Julia with Pixi and RGV

Use Linux x86-64 with glibc, [Pixi](https://pixi.sh/) 0.86.0 and Rust 1.92
or later. The first run needs access to conda-forge and the Julia package
server. Start at the repository root.

```sh
cargo build --release --locked
export PATH="$PWD/target/release:$PATH"
cd examples/pixi-pythoncall
pixi install --locked
pixi run --as-is restore
pixi run --as-is dot
```

Pixi installs Julia 1.12.7, Python and NumPy from [pixi.lock](pixi.lock).
The `restore` task runs `rgv sync --locked` to install PythonCall and its
dependencies from the [Julia Manifest](app/Manifest.toml) into `.julia/`.
It also fetches the lazy Pixi and micromamba Artifacts that Julia loads
when it first compiles CondaPkg and MicroMamba.
The `dot` task runs [dot.jl](app/dot.jl) with the same project and depot.

Look for `NumPy dot product = 32`. The script multiplies corresponding
entries of (1, 2, 3) and (4, 5, 6) and adds the products. It checks
`sys.executable`, the path from PythonCall's open library handle and the
imported NumPy file against the active Pixi environment.

To use this setup in another project, copy the `dot` task from
[pixi.toml](pixi.toml) and adjust the project, depot and script paths.
`JULIA_CONDAPKG_BACKEND=Null` disables environment management by CondaPkg.
Pixi expands `JULIA_PYTHONCALL_EXE` to `$CONDA_PREFIX/bin/python` for the
task. Neither lock stores the local installation path.

Keep `PYTHONDONTWRITEBYTECODE=1` in the task. Otherwise Python writes
`__pycache__` into PythonCall's source tree. RGV then rejects the modified
package on the next locked restore.

## Switch Python versions offline

From the repository root, put the release build of RGV and Pixi on
`PATH`. Run the check as an unprivileged user with Python 3.11 or later
and Linux `strace`.

```sh
python3 tests/pixi_pythoncall.py
```

The check copies the app into two temporary workspaces. Pixi installs
Python 3.12 in `default` and Python 3.13 in `py313` without hard links
to its package cache. The first restore fills the RGV cache online.

The check sets aside the online depot and makes both Pixi environments
read-only. With sockets blocked, it restores and runs the two projects
in order, then returns to the first one. All three runs share a Julia
depot that starts empty. Look for zero network attempts in each offline
task and a dot product of 32 under Python 3.12, 3.13 and 3.12.
The check compares both environments, the locks and the app files after
each task.

## Check failures and retry

The same command tests two invalid interpreter selections. The check
installs the `unsupported` environment only for this test. It contains
Python 3.9, which PythonCall 0.9.37 rejects.

In a temporary copy of the task, the check puts Python 3.13 first on
`PATH`. It points `JULIA_PYTHONCALL_EXE` at a missing file and then at
Python 3.9. Look for a missing executable error and a requirement for
Python 3.10 or later. After each failure the check restores the original
selection and runs with Python 3.12 in the same depot.

The check reads the process trace to detect a fallback interpreter or
another installer. It also checks for new Conda environments and changes
to Julia preferences, Pixi configuration and `.condarc`.
