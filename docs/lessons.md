# Development lessons

These measurements were made with the original `jv` binary. These historical examples use the retired PubGrub provider and registry caches. See the [current command guide](../README.md#review-a-dependency-change) for resolvo and the native writer.

## Compare inputs and outputs before interpreting timings

Run both solvers on the same project, Julia version, and registry. For successful solves, compare package UUIDs and exact versions. For unsatisfiable cases, check the exit status and explanation. A timer starting after graph pruning and one starting with precomputed constraints measure different work. Measure user-visible time from process launch through result output. The jv `--profile` search timer excludes the time spent fetching and converting dependency data. [First profile](../profiles/2026-12-09/report.md)

- **StochParticles.** With the local registry cache warm, jv took 422 ms. A fresh Pkg.jl process took 3.706 s. Both selected the same 304 non-stdlib package versions. In a separate run, reusing an existing Julia process and registry brought repeated Pkg.jl solves to about 2.0 s. [Registry cache results](../profiles/2026-12-10/report.md) · [Warm process samples](../profiles/2026-12-09/warm.json)
- **The synthetic eight-to-seven case.** Eight jobs compete for seven exclusive slots. In the first profile, one Pkg.jl MaxSum call took 20.16 s, and jv search excluding dependency queries took 181 ms. The median Pkg.jl solve in a reused process stayed near 20 s. The second profile reproduced the gap on this conflict-heavy input. [First profile](../profiles/2026-12-09/report.md) · [Second profile samples](../profiles/2026-12-10/samples.json)

## PubGrub can load constraints during the search

In the Pkg.jl version tested, the resolver reads dependencies, constructs and simplifies a graph, then tries a greedy solve and calls MaxSum when needed. jv supplies PubGrub with available versions and their dependencies as the search proceeds. PubGrub propagates constraints, learns incompatible combinations from conflicts, and jumps back to the relevant decision level. The derivation can also explain an unsatisfiable result. jv controls package priority, version priority, and preservation of locked versions. [Julia Pkg resolver](https://github.com/JuliaLang/Pkg.jl/blob/v1.13.0/src/Resolve/Resolve.jl) · [PubGrub design](https://github.com/dart-lang/pub/blob/master/doc/solver.md)

`uv` can query indexes and distribution metadata on demand, with asynchronous prefetch. General already stores static rules by package, which allows jv to use a similar query pattern. jv still needs Julia-specific handling of UUIDs, version ranges, weak dependencies, standard libraries, and Manifests. [uv resolver](https://docs.astral.sh/uv/reference/internals/resolver/) · [Julia registry format](https://pkgdocs.julialang.org/v1/registries/#Registry-format)

## Registry preparation and search can improve independently

In earlier builds, jv used Julia subprocesses to read runtime, project, and registry data. Moving the final environment-reading subprocess to Rust saved about 2.25 s and 2.21 s across the two cases. Package TOML rules are interpreted as the solver needs them. The registry cache removes repeated archive extraction and index preparation. On StochParticles, a SQLite cache hit cut registry preparation from 169.0 ms to 12.5 ms and saved 145 ms end to end. The first write adds overhead. Across the measured medians, using the same snapshot three times costs less in total than unpacking it on every run. [Subprocess comparison](../profiles/2026-12-09/report.md#before-and-after-removing-the-final-julia-subprocess) · [Cache comparison](../profiles/2026-12-10/report.md#local-snapshot)

GitHub provides versions, constraints, and source tree hashes from a pinned General commit. Julia's package server provides source trees by UUID and hash. jv can use those two services together. The first GitHub lookup still reads the full `Registry.toml`, and network costs then depend on how many packages the solve visits and how long requests take. For JSON, the cold run took 2.05 s across 25 requests, and offline resolution with cached metadata took 36.9 ms. A local snapshot avoids network round trips when resolving large sets of packages repeatedly. [Remote lookup results](../profiles/2026-12-10/report.md#github-metadata-and-the-julia-package-server)

## Time downloads, precompilation, and first execution separately

Julia can precompile machine code triggered by a known workload and reuse the resulting package image in a compatible runtime. Generic code and multiple dispatch allow new type combinations during execution, so the first use of a new call pattern may still trigger compilation. Julia checks cache compatibility against inputs such as the Julia build, CPU target, compiler settings, source code, and compile-time preferences. [Julia package images](https://docs.julialang.org/en/v1/devdocs/pkgimg/) · [PrecompileTools](https://julialang.github.io/PrecompileTools.jl/stable/)

For StaticArrays, reusing a prepared depot on the same machine reduced precompilation from 8.05 s to 0.60 s and time to the first correct script result from 7.22 s to 0.65 s. In MEGAN, a stale Manifest caused a precompilation failure. `sync --locked` detected the stale Manifest before instantiation. Cross-machine reuse still depends on compatibility and the cost of transfer, extraction, and execution. [Precompilation results](../profiles/precompile/README.md)

`resolve --fetch` starts Julia to let Pkg download and verify source. For JSON, starting Julia and checking the depot took about 704 ms even with all four source trees cached. A native installation path would need to verify source tree hashes, platform artifact selection, build behavior, and execution results. [Source download samples](../profiles/2026-12-10/report.md#github-metadata-and-the-julia-package-server)
