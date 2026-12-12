# Initial discussion and product validation

These notes summarize the five questions that led to the original `jv` prototype (now RGV). They retain the technical checks and the proposed customer pilot. For Warehouse, General, PkgServer, Julia Packages, and artifacts, see [Julia package ecosystem](julia-package-ecosystem.md).

## Nix and uv

uv is a Rust tool for managing Python packages and projects. Nix can provide the Python interpreter, system libraries, and build environment while uv manages Python dependencies and virtual environments. A flake or `shell.nix` development shell can combine both. `uv2nix` goes further by reading `uv.lock` and uv workspaces to build reproducible Python environments or applications with Nix. [uv2nix](https://pyproject-nix.github.io/uv2nix/)

Editor tooling such as Pyright still needs the correct interpreter and environment paths when both tools are used. Some teams move part of their setup from Nix to uv and mise to simplify their CI. Any build-time benefit depends on the workflow, caches, and dependencies.

## Why uv can be fast

The speed difference comes from several stages of dependency resolution and installation.

1. **Read only the metadata needed for a decision.** uv prefers metadata exposed by the index, including PEP 658 metadata. When needed, it can use HTTP Range requests and the wheel's ZIP directory to read selected bytes. It can fall back to downloading the entire wheel. The final installation still needs the complete distribution or a reusable cache entry. uv overlaps metadata fetches and concurrent download or extraction work where possible. [Astral's wheel metadata implementation](https://github.com/astral-sh/uv/blob/main/crates/uv-client/src/registry_client.rs)
2. **Learn from version conflicts.** PubGrub records conflicts and uses them to prune search. Static metadata can reduce the need to run Python build code during resolution. The discussion also identified compact version encoding and zero-copy deserialization as possible contributors. Their individual effects require separate measurements. [uv resolver](https://docs.astral.sh/uv/reference/internals/resolver/)
3. **Reuse downloaded and extracted files.** uv shares its cache across projects. Hard links or copy-on-write copies can reduce file copying when installing into `.venv`, depending on the platform, filesystem, and configuration. [uv cache](https://docs.astral.sh/uv/concepts/cache/)
4. **Start a native CLI.** uv can begin without loading the Python interpreter or its modules. It puts some responsibilities of pyenv, virtualenv, pip, and pip-tools behind one entry point.
5. **Limit legacy behavior and defer optional work.** uv makes different compatibility choices for formats such as `.egg` and settings such as `pip.conf`. Bulk bytecode compilation is optional via `--compile-bytecode`.

Treat the quoted 10–100× comparison with pip as a result for specific package sets, commands, and cache conditions. [uv benchmarks](https://docs.astral.sh/uv/reference/benchmarks/)

## Which ideas apply to Julia?

Julia projects already share package sources and artifacts through the depot. `Project.toml` and `Manifest.toml` record dependency requirements, selected versions, and source hashes. General keeps package version, dependency, and compatibility data in static TOML. Artifacts, JLL packages, and Yggdrasil already distribute native dependencies such as C, C++, and Fortran libraries.

A standalone CLI can handle metadata and some downloads before launching Julia, reducing startup cost for short commands, CI, and container builds. PubGrub's conflict learning and derivations are worth testing on complex scientific dependencies. Measure source downloads, artifact downloads, and precompilation separately before deciding where parallel work or cache reuse helps. Julia can compile code on first use, so a faster download path addresses only part of time to first execution. [Julia environments](https://pkgdocs.julialang.org/v1/environments/) · [Julia package images](https://docs.julialang.org/en/v1/devdocs/pkgimg/)

## How PubGrub works

Natalie Weizenbaum proposed PubGrub for Dart package resolution. The solver searches for an installable set of versions that satisfies the constraints. Conflict learning avoids revisiting known incompatible combinations and can explain why no selection works. Dependency satisfiability is NP-complete in general. [PubGrub design](https://github.com/dart-lang/pub/blob/master/doc/solver.md)

1. A **term** includes or excludes a version range for a package. An **incompatibility** is a set of terms that cannot all hold. If `foo 1.0.0` needs `bar ^2.0.0`, then `{foo 1.0.0, not bar ^2.0.0}` is an incompatibility.
2. **Unit propagation** excludes the last undecided term when every other term in an incompatibility holds.
3. When propagation cannot decide more, the solver selects a package and candidate version. If the choice creates a conflict, the solver follows the derivation and learns an incompatibility that summarizes its cause.
4. The solver jumps to the relevant decision level and propagates the learned constraint, skipping decisions unrelated to the conflict.

In the discussion example, the project requires `App 1.0` and `DB 2.0`. `App` needs `Auth 2.0` through `Net 1.x`. `DB` needs `Auth 1.0` and allows many versions of `Log`. Backtracking through many `Log` versions cannot solve the Auth conflict. PubGrub can derive incompatibility between `App 1.0` and `DB 2.0` from the conflicting Auth constraints. If both root requirements are fixed, it can report that the project has no solution.

Package and version priorities depend on the implementation. uv can prefer lockfile or installed versions. Pkg.jl already has a greedy path, MaxSum, and conflict logging. Compare solve time, selected versions, and conflict messages on the same Julia inputs. Cover UUIDs, weak dependencies, compatibility ranges, and version preservation. [uv resolver](https://docs.astral.sh/uv/reference/internals/resolver/) · [Pkg.jl resolver](https://github.com/JuliaLang/Pkg.jl/blob/master/src/Resolve/Resolve.jl)

## What Pkg.jl and Juliaup manage

| | Juliaup | Pkg.jl |
| --- | --- | --- |
| Responsibility | Julia installations and version channels | Julia project environments and package dependencies |
| Interface | Rust CLI and Julia launcher | Julia standard library available with `using Pkg` and the REPL's `]` mode |
| Examples | `juliaup add 1.11`, `julia +lts`, and per-directory channels | `activate .`, `add DataFrames`, `instantiate`, precompilation, and testing |
| Configuration | Juliaup version and channel settings | `Project.toml` for requirements and `Manifest.toml` for the resolved graph |

Juliaup starts a selected Julia version. Pkg manages project environments inside that runtime. This is similar to the division between rustup and Cargo. uv handles Python versions, project environments, and packages through one CLI. [Juliaup](https://github.com/JuliaLang/juliaup) · [Pkg environments](https://pkgdocs.julialang.org/v1/environments/)

Pkg already supports concurrent downloads and shared depots. Use `JULIA_PKG_PRECOMPILE_AUTO=0` with `Pkg.instantiate()` to measure installation separately from an explicit `Pkg.precompile()`. Cache reuse depends on the Julia build, CPU target, compiler settings, and runtime validation. A Manifest can also refer to local paths. Validate dependency paths, runtimes, system libraries, and application data before claiming that an environment runs on another machine. [Pkg package management](https://pkgdocs.julialang.org/v1/managing-packages/) · [Julia environment variables](https://docs.julialang.org/en/v1/manual/environment-variables/) · [Pkg TOML format](https://pkgdocs.julialang.org/v1/toml-files/)

## Product hypothesis and pilot

The first product hypothesis was a verified offline Julia environment for scientific teams in atmospheric modeling, climate, or engineering. The user submits Slurm jobs. The buyer may be a lab lead, research software engineering team, or simulation manager. Start with teams planning a cluster migration, collaborating across institutions, or repeatedly deploying the same model. Ask separately who controls the budget and procurement.

Scope the first paid pilot to one project, one Linux x86-64 target, and one acceptance example. Deliver an environment archive, a dependency inventory, and a run report. On a target node with no internet and an empty personal depot, the customer should restore the environment, submit a job as a regular user, and get the agreed result. Base the pilot price on the hours spent on the last deployment and how often that work recurs. If customers update monthly, annual support could cover packaging, validation, and target adaptations.

| Use case | Existing tools | What the pilot should establish |
| --- | --- | --- |
| Faster Julia CLI and CI workflows | [Juliaup](https://github.com/JuliaLang/juliaup), Pkg, and [Julia CI cache](https://github.com/julia-actions/cache) | Measure the recurring cost of startup and cache misses. A workflow template may be enough if existing tools meet the target. |
| Offline project delivery | [JuliaHub packaging](https://help.juliahub.com/juliahub/stable/internal/), [offline bundles](https://help.juliahub.com/juliahub/stable/installation/offline_package_bundles.html), [private registries](https://help.juliahub.com/juliahub/stable/tutorials/registry_management/), [PkgServer](https://github.com/JuliaPackaging/PkgServer.jl), and [Apptainer](https://apptainer.org/docs/user/latest/introduction.html) | Compare the customer's current scripts and RGV using the same project on the customer's Slurm nodes. Check whether each setup finds missing dependencies and passes acceptance. |
| Application packaging or conflict diagnosis | [AppBundler](https://github.com/PeaceFounder/AppBundler.jl) and the [Pkg resolver](https://github.com/JuliaLang/Pkg.jl/blob/master/src/Resolve/Resolve.jl) | If interviews point to desktop distribution or resolver failures, test improvements with existing tools first. |

Build with the project's Julia version and an isolated depot. Collect package sources, target-platform artifacts, and the necessary example data. Report missing and absolute-path dependencies, and identify a distributable source for each. Record versions, hashes, platform, and the example command. Say which pieces, such as Julia or MPI, come from the cluster and which are bundled. The initial pilot can use a tar archive, scripts, and a report. Reuse Apptainer if the customer already uses it. Include precompile caches by default only after checking target compatibility and measuring transfer, extraction, and net time saved.

### Project fixtures

- **MEGAN.jl.** Use a small emission calculation or synthetic input. Validate the output array or an agreed numeric tolerance. The project provides `MEGAN.jl/Project.toml` and `MEGAN.jl/test/runtests.jl`.
- **ManifoldRegrid.jl.** Use the project to test dependencies that span repositories. Its Manifest used local absolute paths for `ManifoldFields.jl` and `ManifoldMeshes.jl`. Identify those paths and substitute explicit sources in a test copy. Run a small remapping example offline and compare results. See `ManifoldRegrid.jl/Manifest.toml` and `ManifoldRegrid.jl/test/test_remap.jl`.

Fix the code, Julia version, node, and workload in both approaches. Measure preparation, transfer, extraction, instantiation, precompilation, and time to the first correct result. Identify cold and warm caches. Use actual network isolation and an empty user environment. Record repeat install success, payload size, extra build time, and operator effort per deployment.

### Four-week validation plan

1. **Week 1.** Run MEGAN.jl in a clean environment. Interview about eight teams about the last migration, what failed, who repaired it, and who can approve a purchase. Try to obtain two example projects or anonymized deployment logs.
2. **Week 2.** Test whether ManifoldRegrid.jl can move across repositories and machines. Compare a shared depot, a plain archive, and the customer's existing container workflow against the same acceptance test.
3. **Weeks 3 and 4.** Reproduce results in two external target environments, with at least one operator following the instructions independently. Offer a fixed-scope paid pilot with an explicit repeat deployment or update.

Continue product development if two independent teams pass offline acceptance, at least one is willing to pay, and updates recur. If a script plus delivery service sells, productize the most reusable diagnostics and build steps. If every customer needs a different environment, first account for the work as engineering services. If shared depots, containers, or JuliaHub already meet the customer's needs, retain the prototype. Fund work on PubGrub, Rust CLI paths, remote precompile caching, or a Nix backend when customer measurements identify the corresponding bottleneck.
