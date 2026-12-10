# jv and Pkg.jl dependency resolution profile, 2026-12-09

Both tools use the same local project and registry snapshot to produce a version selection or a conflict explanation. Wall-clock time runs from process launch to exit and includes writing the output to local files. Package downloads, installation, and precompilation are separate operations.

## Fresh-process end-to-end timings

| Case | Tool | Median (s) | Range over 5 runs (s) | Median CPU time (s) | Median peak RSS (MiB) |
| --- | --- | --- | --- | --- | --- |
| StochParticles | jv | 0.561 | 0.546–0.563 | 0.561 | 363.6 |
| StochParticles | Pkg.jl | 3.691 | 3.667–4.057 | 3.782 | 577.1 |
| 8-to-7 | jv | 0.239 | 0.228–0.248 | 0.238 | 107.6 |
| 8-to-7 | Pkg.jl | 20.632 | 20.487–20.814 | 20.623 | 356.9 |

The ratios of median times for Pkg.jl and jv are 6.58× for StochParticles and 86.48× for the synthetic unsatisfiable eight-to-seven case.

## Stage timings

Each column uses the run with the median end-to-end time among three instrumented runs. Times are in seconds. Stages do not overlap. Totals are subject to rounding. A dash indicates that the implementation has no separate measurement for that stage.

| Stage | StochParticles, jv | StochParticles, Pkg | 8-to-7, jv | 8-to-7, Pkg |
| --- | --- | --- | --- | --- |
| Startup and exit outside the timed stages | 0.016 | 0.130 | 0.006 | 0.128 |
| Entry point, runtime, and project preparation | 0.004 | 1.253 | 0.003 | 1.028 |
| Registry and index preparation (jv), or collecting inputs and building the graph (Pkg) | 0.170 | 0.730 | 0.000 | 0.052 |
| On-demand dependency lookup and conversion (jv callback) | 0.064 | — | 0.005 | — |
| Graph simplification | — | 0.734 | — | 0.002 |
| Search, including selection policy and internal conflict handling | 0.287 | 1.444 | 0.181 | 20.168 |
| Result preparation, output, and cleanup | 0.016 | 0.051 | 0.045 | 0.036 |
| Julia probe setup | — | 0.141 | — | 0.142 |
| Instrumented process total | 0.556 | 4.483 | 0.240 | 21.556 |

The Pkg search timer starts after initial graph simplification and includes internal conflict analysis. The jv search timer excludes time spent in PubGrub's dependency provider. These stages cover different work. The Pkg probe redefines two internal methods to add timers, so stages after setup can also incur extra Julia compilation. The end-to-end ratios come from separate, uninstrumented runs.

In StochParticles, jv opened and read the archive in 140.2 ms and prepared its main index in 29.5 ms. The dependency callback ran 1,307 times, including the root and the synthetic absent version. Pkg collected graph inputs in 0.227 s and built the graph in 0.503 s. Two timed MaxSum calls accounted for 0.824 s of its search time.

In the eight-to-seven case, jv opened the registry in 0.0 ms at the reported precision and prepared the index in 0.1 ms. Its dependency callback ran 210 times. Pkg collected graph inputs in 0.004 s and built the graph in 0.048 s. Its one timed MaxSum call accounted for 20.160 s of search time.

## Package and version selection in jv

A diagnostic Rust build timed three non-overlapping PubGrub callbacks. The table uses the run with the median search time among three measured runs after warmup. The rest of search includes PubGrub's internal work and timer overhead.

| Case | Package priority (ms) | Version selection (ms) | Dependency metadata (ms) | Rest of search (ms) |
| --- | --- | --- | --- | --- |
| StochParticles | 6.50 (7,403 calls) | 2.95 (5,275 calls) | 65.27 (1,307 calls) | 280.04 |
| 8-to-7 | 1.77 (6,467 calls) | 0.21 (1,440 calls) | 3.95 (210 calls) | 181.27 |

## Reusing a Julia process

For each project, one Julia process opens a `RegistryInstance`, warms up once, and then runs three measured trials. Each trial reloads the project, resolves dependencies, and writes the full result. Timing starts at the preview function call. The first call includes its initial compilation overhead. Compilation outside that call can fall outside the measurement.

| Case | First call (s) | Median of next 3 calls (s) | Range of next 3 calls (s) |
| --- | --- | --- | --- |
| StochParticles | 3.171 | 2.005 | 1.983–2.015 |
| 8-to-7 | 19.967 | 19.865 | 19.840–20.004 |

## Before and after removing the final Julia subprocess

After the main runs, the retained previous jv binary and the current uninstrumented binary were compared in pairs. Each case had one warmup and three measured runs with alternating order. Both builds used the same inputs, output destination, and correctness checks. The differences include all changes between the builds.

| Case | Previous jv (s) | Current jv (s) | Time saved (s) |
| --- | --- | --- | --- |
| StochParticles | 2.807 | 0.561 | 2.246 |
| 8-to-7 | 2.445 | 0.238 | 2.207 |

## Inputs and reproduction

- Linux x86-64, Intel Xeon Platinum 8488C, Julia 1.13.2, and a Cargo release build using `Cargo.lock`. Both tools used the same Julia installation, one Julia thread, one OpenBLAS thread, and local read-only resolution inputs.
- Each baseline or instrumented configuration includes one warmup. Subsequent trials launch fresh processes, alternate tool order, and use the existing OS file cache. The parent uses a monotonic clock for wall time and `wait4` for CPU time and peak RSS. Pkg uses `targeted_resolve` with `PRESERVE_ALL`. jv uses `resolve`. Both cases lack a Manifest.
- StochParticles uses the General archive with `git-tree-sha1` `5468eb9bc237fd36a0b9f767c0c79c0ff7ba87db`. Every trial compares 304 exact non-stdlib package versions by UUID. The eight-to-seven test uses a registry directory with 36 synthetic packages and 1,232 published versions. Every trial checks the unsatisfiable exit status and conflict message. The persistent-process test catches the expected error so the next trial can run.
- Every trial checks project TOML hashes. Each full test checks the registry fingerprint before and after. The raw samples include warmups, output byte counts, and digests of selected versions.
- [samples.json](samples.json), [warm.json](warm.json), and [policy.json](policy.json) store process, persistent-process, and callback data. [before_after.json](before_after.json) stores the paired runs and executable hashes. [replay.tar.gz](replay.tar.gz) contains scripts, probes, and inputs. Pass the previous jv executable as a fifth argument to replay the paired comparison. The General archive must match the recorded SHA-256.

```sh
bash replay/run.sh /path/to/jv-source /path/to/julia /path/to/General.tar.zst ./retest
```
