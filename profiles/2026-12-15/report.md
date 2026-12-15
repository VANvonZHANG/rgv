# Julia solver replay, 2026-12-15

All three solvers reproduced the historical StochParticles selection of 304
registered packages. They also agreed on the 50 standard libraries, source
trees and dependency links. Both calls in each of five trials checked the
full graph. No alternative selections were needed.

The resolvo test provider used less time and peak memory on StochParticles
than the existing PubGrub preview in these runs. The slowest first resolvo
solve took 165 ms and the fastest first PubGrub solve took 608 ms. These
results cover one project, one machine and one registry snapshot. The public
CLI still uses PubGrub.

## Reproduce the checks

Use Linux, Python 3.10 or newer, Rust, GNU tar, zstd and the Julia 1.13.2
distribution. Follow [the archive instructions](../README.md#restore-the-baseline)
to get the pinned General snapshot. Run from the repository root.

```bash
python3 tests/benchmark.py --julia /path/to/julia-1.13.2/bin/julia \
  --archive /path/to/General.tar.zst --output /tmp/solver-samples.csv
```

For a correctness check, append `--trials 1`.

The script verifies both archives, extracts them once and builds the Rust test
binary in release mode. Each process gets a fresh project copy and depot.
Native processes have the runtime metadata and a non-executable Julia file.
Pkg runs separately with one Julia thread and one OpenBLAS thread. A crash,
a missing result, a changed project, a source installation or a graph mismatch
fails the replay. The eight-to-seven fixture requires an explicit conflict on
both calls.

## What the samples measure

The [raw CSV](samples.csv) has two rows per process. Each table cell reports
the median and the full range across five processes. Solver order rotates
each trial. Cold means the first call in a fresh process. The host filesystem
cache remains intact. Warm means another search in that same process with
the same registry. Rust reuses the parsed task. Pkg loads a fresh EnvCache
on each call.

- Setup covers the index and project. Rust also reads the Julia runtime
  headers and standard libraries. Its warm call reuses these inputs.
- Solve includes on-demand metadata, search, graph construction and output.
  It includes Julia compilation inside the measured call. The programs
  prepare their inputs differently, so this column cannot isolate solver
  algorithms.
- Peak RSS is the process high-water mark through the end of each call.
  The second call inherits the first peak.
- Registry reads count distinct registered UUIDs whose metadata became
  resident during setup or the call. Rust counts new release lists and Pkg
  counts newly initialized registry entries. One entry can cover several
  files. Neither count represents system calls or disk traffic.
- `process_ms` and `cpu_ms` cover the entire pair including startup and
  shutdown. Both rows repeat these values. Count each pair once.

The shared Linux host used an Intel Xeon Platinum 8488C and Rust 1.97.1.
The one-thread processes ran under variable load. CPU times come from the
parent's child-process counters with 10 ms precision. Short runs can
therefore show slightly more CPU time than elapsed time.

## StochParticles

| Solver | Call | Setup ms | Solve ms | Peak MiB | Registry reads |
| --- | --- | ---: | ---: | ---: | ---: |
| resolvo | cold | 59.2 (49.0 to 132.8) | 152.6 (137.6 to 165.3) | 38.3 (38.2 to 38.4) | 409 |
| resolvo | warm | 0.0 (0.0 to 0.0) | 73.0 (70.8 to 79.1) | 38.3 (38.2 to 38.4) | 0 |
| PubGrub | cold | 54.9 (49.5 to 86.0) | 692.4 (608.4 to 1640.5) | 324.2 (324.1 to 324.4) | 417 |
| PubGrub | warm | 0.0 (0.0 to 0.0) | 586.0 (439.0 to 1427.6) | 337.5 (337.4 to 337.6) | 0 |
| Pkg | cold | 51.6 (44.6 to 153.5) | 6448.8 (4517.6 to 11181.8) | 619.5 (619.3 to 619.7) | 1465 |
| Pkg | warm | 0.8 (0.5 to 1.5) | 4019.1 (2750.7 to 7033.9) | 627.4 (626.1 to 744.9) | 0 |

## Eight jobs competing for seven slots

All three solvers reported conflicts on every call. The native time ranges
overlap here. The StochParticles timing order gives no clear prediction
for this synthetic conflict.

| Solver | Call | Setup ms | Solve ms | Peak MiB | Registry reads |
| --- | --- | ---: | ---: | ---: | ---: |
| resolvo | cold | 3.4 (1.9 to 4.7) | 411.8 (392.3 to 431.0) | 9.5 (9.4 to 9.6) | 36 |
| resolvo | warm | 0.0 (0.0 to 0.0) | 410.0 (401.7 to 447.7) | 9.7 (9.6 to 9.9) | 0 |
| PubGrub | cold | 3.5 (2.8 to 4.0) | 441.2 (308.7 to 1286.0) | 109.4 (109.2 to 109.5) | 36 |
| PubGrub | warm | 0.0 (0.0 to 0.0) | 376.6 (249.8 to 618.6) | 111.7 (111.5 to 111.8) | 0 |
| Pkg | cold | 2.2 (1.3 to 4.9) | 36325.0 (30404.6 to 37635.7) | 366.7 (366.6 to 372.9) | 36 |
| Pkg | warm | 1.0 (0.5 to 3.8) | 36146.8 (27887.1 to 38390.6) | 373.2 (370.8 to 379.0) | 0 |

## Process totals

| Case | Solver | Elapsed ms per pair | CPU ms per pair |
| --- | --- | ---: | ---: |
| stoch | resolvo | 301.4 (272.7 to 388.0) | 300.0 (270.0 to 390.0) |
| stoch | pubgrub | 1366.4 (1174.8 to 3377.7) | 1360.0 (1170.0 to 3370.0) |
| stoch | pkg | 13956.6 (9178.3 to 21838.4) | 13950.0 (8680.0 to 21190.0) |
| hard8 | resolvo | 849.1 (805.5 to 874.3) | 840.0 (800.0 to 870.0) |
| hard8 | pubgrub | 815.2 (572.3 to 1895.0) | 810.0 (580.0 to 1890.0) |
| hard8 | pkg | 75244.7 (59913.6 to 78466.7) | 74820.0 (59900.0 to 78460.0) |

CPU time tracked elapsed time at about one core per process. The two
Rust solvers loaded similar numbers of registry entries on StochParticles,
and both loaded zero new entries on the second call. The warm gap persisted
during search and graph export. These counters do not isolate the cost of
individual solver callbacks.

The measured Rust binary used the solver at `fa18b7e` with the timing code
in this change. During the conflict trials the host also ran verification
work. After the missing-table fix in `8917440`, a separate one-trial replay
checked both workloads again. Those verification samples are outside the CSV.

## Input and output identities

General tree `5468eb9bc237fd36a0b9f767c0c79c0ff7ba87db` supplies the real
registry. The [historical replay](../2026-12-09/replay.tar.gz) supplies both
projects and the synthetic registry. The [historical samples](../2026-12-09/samples.json)
record the registered selection digest. The graph digest covers UUID-sorted
rows of the [comparison format](../../tests/README.md), including selected
weak links and standard libraries.

| Item | SHA-256 |
| --- | --- |
| General archive | `58b525753525f78a25e5867f5f51530c28e81c7b85a2cd5583a721036c416ed8` |
| Replay archive | `233a886bdf414de3917061ab5098c99fc9a9fcda498e31807d9177c7e4f14eef` |
| StochParticles project | `8b7f711e87834a09b14a2142ca9f8da61e52cecc2d1a7303d6565d82c17ae50a` |
| Eight-to-seven project | `7428af1d2aa1cfb33ecb5501b7d7b25449f04b429a15eb1798fe487223cb2e68` |
| Registered UUIDs and versions | `37b352cc64aee476ab9086b5ae6365772150624b32eb169aaec5c156365ff5b6` |
| Full selected graph | `2269416c94f088da30d68e695fd5b9b92986a94bb0c1d93e41154291f3e3983d` |
