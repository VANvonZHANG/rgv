# Reusing a Julia depot for precompilation

The tests ran on Linux x86-64 with an Intel Xeon Platinum 8488C, Julia 1.13.2, and StaticArrays 1.9.24. Both configurations used `JULIA_CPU_TARGET=generic`, four precompile workers, the same source cache, and Pkg offline mode. Each run used a fresh writable depot. Warm runs also reused a prepared depot. Each pair alternated run order across five trials. Wall time includes Julia startup.

| Command | Cold median (range), s | Warm median (range), s |
| --- | ---: | ---: |
| `jv precompile` | 8.05 (7.53–9.94) | 0.60 (0.54–1.24) |
| `jv run` through the first correct matrix-vector product | 7.22 (7.10–9.94) | 0.65 (0.60–1.07) |

Each cold precompile produced `.ji` and `.so` files for four packages. Warm runs created no `compiled/` directory in their writable depot. The script verified the matrix-vector product on every run. A diagnostic trial put StaticArrays compilation at about 5 s. The two rows used separate processes and depots. The `run` row measures execution with no prior `precompile` on that run's writable depot. After moving the source, project, and prepared depot to new paths on the same machine, the assertion still passed and no new compiled cache appeared. The cold measurements include compilation. Cross-machine transfer and extraction were not measured.

In a single MEGAN.jl trial with Julia 1.10.10, the original project copy had a stale Manifest. Pkg subsequently reported that it could not find `SurfaceFluxes` during precompilation. `sync --locked` rejected the copy before instantiation. After `Pkg.resolve()` updated the temporary copy, cold precompilation of 169 dependencies took **73.81 s**. With the prepared depot and a new writable depot, the precompile check took **5.26 s**. The warm integration example passed all **26 assertions** in **5.18 s** from launch and created no new compilation cache in the writable depot. The original project files were untouched. The example was `test/test_integration.jl`.

## Replay StaticArrays

[samples.csv](samples.csv) contains the five original trials. The fixture pins the dependency versions. `smoke.jl` checks the matrix-vector result and command-line arguments. Build rgv and use Julia 1.13.2. First prepare a source depot online, then copy it and precompile the copy for warm runs.

```bash
rgv="$PWD/target/release/rgv"
project="$PWD/profiles/precompile/StaticArrays"
work=$(mktemp -d)
export JULIA_CPU_TARGET=generic
"$rgv" --project "$project" --depot "$work/sources" sync --locked
cp -a "$work/sources" "$work/prepared"
export JULIA_PKG_OFFLINE=true
"$rgv" --project "$project" --depot "$work/prepared" precompile --jobs 4

"$rgv" --project "$project" --depot "$work/cold-compile" --reuse-depot "$work/sources" precompile --jobs 4
"$rgv" --project "$project" --depot "$work/warm-compile" --reuse-depot "$work/prepared" precompile --jobs 4
"$rgv" --project "$project" --depot "$work/cold-run" --reuse-depot "$work/sources" run "$project/smoke.jl" 'hello world' --flag
"$rgv" --project "$project" --depot "$work/warm-run" --reuse-depot "$work/prepared" run "$project/smoke.jl" 'hello world' --flag
```

For multiple trials, use a fresh writable depot for every command and alternate whether the cold or warm run goes first. Check for `verified` in the script output and confirm that warm runs leave no new `compiled/` directory in the writable depot.

See the [Julia Base comparison](base.md) for the release measurements against Pkg and the two earlier RGV builds.
