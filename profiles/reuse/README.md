# Does Pixi reuse pay for a Julia project?

Reuse reduced cold transfers and allocated space when the approved build was already present. There was no consistent startup win. Installing the whole Pixi environment just for these savings would cost far more than the skipped downloads. These measurements approve no new provider.

## What ran

- [YAML.jl 0.4.17](yaml/Manifest.toml) parses a UTF-16 document containing Chinese text, an emoji and a sequence. The [check](yaml/check.jl) compares the parsed values and both loaded handles. The lock selects StringEncodings 0.3.7 and Libiconv_jll 1.18.0+0 without a direct JLL pin.
- [StaticArrays 1.9.24](static/Manifest.toml) runs the repository's [matrix multiplication](../precompile/StaticArrays/smoke.jl) with its original arguments. This zero-overlap control has no second provider to time. A fresh Manifest for Julia 1.12.7 leaves the original Julia 1.13 profile alone.
- The [combined control](../../tests/joint/Manifest.toml) runs the [joint workload](../../tests/joint/check.jl) with Zstd imported first. It checks three library handles, the commands, their dependencies and codec results. It represents the qualified pair. It adds no independent estimate of downstream demand.

The first two locks use the [historical General snapshot](../README.md#restore-the-baseline). These are reproducible workloads using registered releases on sample data. They do not establish how common those locks are. Two further resolutions against General tree `b3733b80b2961eda4ab56f16582d3bf8a0473c70` put a limit on extrapolation. [YAML 0.4.18](current/yaml/Manifest.toml) selected Libiconv_jll 1.18.2 and LazyJLLWrappers. [SquashFS 0.1.8](current/squashfs/Manifest.toml) selected Zstd_jll 1.6.0+1. Empty-cache inspection found zero approved trees in both, with unknown product sizes. Neither was timed as a mapped project. Changing their JLLs or the Pixi zstd pin would change the experiment.

## Results

Every cold run with an existing prefix saved the same payload. The pairs below show native and mapped results in that order. Disk is median allocated growth after the first correct execution. The control ran once per trial.

| Workload | Requests and unique trees | Payload in bytes | Disk growth in bytes | Avoided bytes |
| --- | ---: | ---: | ---: | ---: |
| YAML | 6 / 5 | 2,090,274 / 88,348 | 14,848,000 / 4,063,232 | 2,001,926 |
| Joint | 9 / 7 | 2,882,702 / 200,322 | 19,398,656 / 4,399,104 | 2,682,380 |
| StaticArrays | 4 | 260,731 | 14,102,528 | 0 |

Every warm row had zero transfers and zero disk growth. Across ten cold setups, Pixi itself fetched 65 archives totaling 269,142,179 bytes and grew by 1,767,489,536 bytes per setup. Median setup was 8.93 seconds (7.92–9.71). Paying that cost solely for the joint control would add 266,459,799 bytes even before counting any installer download. Both timed sides used Pixi Julia, so the subtraction estimates incremental transfer cost only.

Each cell below is a median in seconds with the observed range over five trials. Elapsed time includes restore and the first correct script exit. Empty includes Pixi setup. Existing starts with an installed Pixi environment. Warm repeats the Julia operations.

| Workload | Empty | Existing | Warm |
| --- | ---: | ---: | ---: |
| YAML native | 25.28 (23.87–26.01) | 16.87 (14.18–17.23) | 8.68 (7.46–9.35) |
| YAML mapped | 26.36 (24.40–27.85) | 17.80 (16.48–18.23) | 9.16 (7.46–9.31) |
| Joint native | 20.79 (20.58–20.84) | 11.63 (11.15–12.83) | 5.22 (4.20–5.73) |
| Joint mapped | 21.22 (19.42–22.39) | 12.32 (11.49–12.76) | 5.72 (5.59–5.84) |
| StaticArrays | 24.50 (23.48–25.60) | 15.76 (14.53–16.51) | 1.32 (1.01–1.59) |

Mapped medians were slower end to end. All differences were smaller than the larger run-to-run range, our cutoff for a timing claim. Warm restore alone had a clear cost. YAML took 73 ms (68–82) with reuse and 31 ms (30–53) natively. Joint restore took 123 ms (100–130) and 50 ms (35–54). Separate inspection after cold mapped execution took 66 ms (53–78) for YAML and 97 ms (89–158) for the pair.

An independent CPU profile of the mapped first runs recorded 14.83 user and 1.05 system seconds in 15.87 elapsed for YAML, and 11.93 user and 1.28 system seconds in 12.06 elapsed for the pair. Julia precompilation and execution dominated. Julia reported additional compilation when the second codec imported dependencies already loaded in the joint process. Both load paths and conversions still passed. Even removing the entire restore phase would save less than 2% of the median cold total here. A separate strace summary of joint inspection recorded 862 reads and 212 opens. The verifier parses the installed package records and hashes files again. The measurements do not predict WAN latency.

The strongest observed downstream opportunity is Libiconv for the older YAML lock. The incremental Zstd archive in the combined control was 680,454 bytes. Neither newer resolution matched. StaticArrays had no useful overlap. A larger archive alone does not justify pinning a different provider.

## Measurement

The five-pair series used the optimized G3 build at `2272367` with Rust 1.92.0 on Debian 12, kernel 6.1.0-48-amd64, Intel Xeon Platinum 8488C. The host exposed 192 logical CPUs and had a one-minute load of 161 at launch, including unrelated simulation jobs. Julia and OpenBLAS each used one thread, with two precompilation tasks. Other tests ran concurrently. We kept every sample, including slower runs. The results describe this shared machine.

The [independent confirmation](confirmation.csv) ran one further pair on the optimized build at `c704c8a` after tightening checks for Pixi metadata, preference aliases and inherited compilation caches. All ten workload rows reproduced the request counts, payloads and expected providers. Its timings are excluded from the five-pair series.


Use the [raw samples](samples.csv) and [summary script](summarize.py) together. Five paired trials on Linux x86-64 alternated which side ran first. Each side installed the same [E4 lock](../../examples/pixi-zstd-reuse/pixi.lock) into a fresh attached prefix with an empty Pixi cache. One setup measurement per pair and side is repeated on its project rows. Count it once. Each workload used a separate empty RGV object cache and Julia depot, followed by the same commands on the warm state.

- For an empty machine, add the measured Pixi setup to the `existing` row. This is a sum of phases for one project. It excludes downloading the Pixi and RGV executables, preparing mirrors, shell activation and benchmark bookkeeping.
- For existing Pixi, count locked restore and the first correct script exit. Julia startup and automatic precompilation are included. A separate `reuse inspect` after execution measures read-only inspection with sources present. It is outside the end-to-end total. Inline verification is already in restore and run.
- For warm replay the processes restart with object and compiled caches in place. Julia can still compile methods. Every restore and script had to succeed before its row was recorded.

Both servers ran on loopback with files in tmpfs. Requests count completed archive requests observed by the servers. Payloads use those archives' actual file sizes, excluding headers, TLS and retransmissions. The harness rejects a missing or duplicate request. RGV verifies Julia trees and the setup helper verifies each Conda archive's SHA-256. The Pixi server also received four empty HTTP 404 responses per installation for optional index probes. No archive failed. These local transfers cannot estimate internet latency.

Disk growth is the difference in allocated bytes from GNU `du -sB1` over each entire working directory, including caches, private mappings and compiled files. One invocation counts shared inodes once. The Pixi package cache and prefix share hard links. Julia's bundled depots already exist in the prefix. Tests use separate writable depots, with no existing user packages. With a shared Julia store the two workloads need the same Libiconv tree. Across them, count that download at most once. A prepared native tree costs zero download bytes.

## Reproduce

Use Linux x86-64 with glibc, Rust 1.92.0, Pixi 0.86.0, Python 3.11, GNU coreutils, curl and the locked Conda Julia 1.12.7. From the repository root run the following commands as a regular user. Use a private temporary directory on a single filesystem with enough room for the prefix, cache and both mirrors. Leave Python assertions enabled.

```sh
cargo +1.92.0 build --release --locked
export PATH="${CARGO_TARGET_DIR:-$PWD/target}/release:$PATH"
work=$(mktemp -d)
TMPDIR="$work" python3 -B profiles/reuse/replay.py "$work/mirror" "$work/samples.csv"
python3 -B profiles/reuse/summarize.py "$work/samples.csv"
```

The [installer](setup_pixi.py) writes a mirror configuration only inside each temporary workspace. The [harness](replay.py) never edits the input locks. Mirror seeding is outside the timer. No resolving, post-link opt-in or global configuration change is required.
