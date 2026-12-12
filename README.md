# jv

A uv-inspired CLI for previewing Julia dependency changes and restoring projects from their native Manifests.

A Julia developer considering a package upgrade wants to see which other packages would move. The next CI job needs to run the versions the team approved. If StaticArrays is a direct dependency, `jv resolve --update StaticArrays` shows the proposed version changes without editing the project. With a committed Manifest, `jv sync --locked` restores the recorded environment and `jv run script.jl` runs the script in it.

jv takes its cue from uv's project workflow for Python: synchronize an environment, reuse cached packages across jobs, and run code from the project directory. The prototype previews registered Julia dependencies in Rust without starting Julia. Today it calls Pkg.jl to install and precompile. The next milestones use Rust to install from an existing Manifest and then to write one when dependencies change. Julia continues to load, compile and run packages. [uv project workflow](https://docs.astral.sh/uv/guides/projects/) · [jv roadmap](ROADMAP.md)

## How jv fits with Pixi

You can use jv with an existing Julia installation. In a mixed-language workspace, a Pixi task can invoke the same CLI. Pixi owns `pixi.lock` and the environment containing the Julia executable and system libraries. jv uses that executable to restore Julia packages from `Manifest.toml` into a Julia depot. For standalone projects that also need a pinned Conda runtime, the roadmap calls for using Rattler directly. [Pixi environments](https://pixi.prefix.dev/latest/) · [Integration design and tested Pixi task](docs/native-design.md)

## Build and run

Use Rust 1.92 or later, a C and C++ toolchain, CMake, and Julia 1.10 or later. The binary has been tested on Linux x86-64. Use `--channel` to select an installed Juliaup channel or `--julia` to point to a Julia executable.

```bash
cargo build --release --locked
jv="$PWD/target/release/jv"
project=/path/to/julia/project

"$jv" --project "$project" resolve
"$jv" --project "$project" resolve --add 'JSON@0.21'
"$jv" --project "$project" resolve --update StaticArrays
```

`resolve` previews version changes relative to the Manifest. If no solution exists, it prints PubGrub's conflict explanation. By default it reads General from the depot. You can also specify a registry directory, descriptor, gzip archive, or zstd archive.

```bash
"$jv" --project "$project" resolve --registry /path/to/General.tar.zst --profile

general_commit=233a5b993488663ac4ff9917fb3d8d965875fab9
"$jv" --project "$project" resolve --github-general "$general_commit" --add 'JSON@=0.21.4'
"$jv" --project "$project" resolve --github-general "$general_commit" --add 'JSON@=0.21.4' --fetch
```

`--github-general` pins all metadata reads to the same Git commit. `--fetch` downloads the selected source trees, verifies their hashes, and stores them in the Julia depot for Pkg to reuse. See `jv resolve --help` for cache, offline, and profiling options. Set `JV_CACHE_DIR` to override the default cache directory of `$XDG_CACHE_HOME/jv` or `~/.cache/jv`.

```bash
"$jv" --project "$project" --depot /path/to/prepared-depot sync --locked
"$jv" --project "$project" --depot /path/to/prepared-depot precompile --jobs 4
"$jv" --project "$project" --depot /path/to/job-depot \
  --reuse-depot /path/to/prepared-depot run "$project/example.jl"
```

Use `sync --locked` when the project has a matching Manifest. Plain `sync` lets Pkg install the environment and create or update the Manifest as needed. It disables automatic precompilation so you can run and measure `precompile` separately.

## Run the checks

```bash
cargo test --locked
cargo build --release --locked
python3 tests/resolve.py
```

The CLI checks use a temporary registry and depot. Set `JULIA=/path/to/julia` to select the runtime. The checks cover version preservation, weak dependencies, conflicts, native environment loading, concurrent cache creation, archive updates, and recovery from an unreadable cache.

## Contributing and license

For a bug report, include the command, Julia version, operating system, and a small Project or registry that reproduces the problem. For a code change, open a pull request with the checks above and the behavior you verified. Linux CI runs them on Ubuntu 24.04 with Rust 1.92.0 and Julia 1.13.2. [Issue tracker](https://github.com/VANvonZHANG/jv/issues) · [CI workflow](.github/workflows/ci.yml)

The [MIT License](LICENSE) covers jv, including its source at the `profile-2026-12-09` and `v0.1.0` tags. When redistributing one of those older snapshots, include the current LICENSE file with its source.

## Project notes

- The [development roadmap](ROADMAP.md) defines the first native release, acceptance tests and starter issues. A [Simplified Chinese edition](ROADMAP.zh-CN.md) is also available.
- [Architecture and dependencies](docs/architecture.md) describes the responsibilities of Rust and Pkg, registry lookup, caching, and current resolver support.
- [Development lessons](docs/lessons.md) records the decisions behind PubGrub, registry caching, and precompilation, with links to the measurements.
- [Benchmarks and reproduction](profiles/README.md) links to the baseline, raw samples, scripts, and fixtures.
- [Julia package ecosystem](docs/notes/julia-package-ecosystem.md), [initial discussion and product validation](docs/notes/discussion.md), and [naming notes](docs/notes/naming.md) preserve the project background. The [interactive diagram](docs/notes/show-me-pubgrub.html) shows how a version choice can resolve a conflict.
