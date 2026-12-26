# Reusing Julia Base caches with RGV

The Base command reused every warm and shared cache. All 80 timed commands
in those two states left cache contents unchanged. With Julia 1.13.2 and
StaticArrays 1.9.24, median precompile time was 0.778 s with a warm first
depot and 0.781 s with a shared cache. Both cases launched Julia once.

Cold precompilation took a median 11.361 s. The cold ranges overlap across
all four commands. StaticArrays alone accounted for 10.6 s of a separate
14.356 s diagnostic run with syscall tracing. The first correct run also
showed overlapping ranges. These observations apply to this fixture and
host. Performance has no pass threshold.

Each cell shows the median and full range over five trials. See the
[wall time, memory and cache samples](base-samples.csv) and the
[separate launch counts](base-execs.csv).

## Precompilation

| Cache | Command | Wall, s | Peak RSS, MiB | New cache, bytes | Julia launches |
| --- | --- | ---: | ---: | ---: | ---: |
| cold | Pkg | 10.910 (10.382–12.084) | 837.9 (834.3–843.0) | 9775419 (9775171–9775627) | 5 (5–5) |
| cold | main | 11.229 (10.623–11.625) | 846.2 (842.6–851.9) | 9775403 (9775267–9775819) | 5 (5–5) |
| cold | F1 | 11.732 (11.491–15.504) | 849.2 (844.3–850.9) | 9775339 (9771083–9775435) | 6 (6–6) |
| cold | rgv | 11.361 (10.980–11.518) | 771.5 (764.5–775.1) | 9775539 (9772755–9775755) | 5 (5–5) |
| warm | Pkg | 0.861 (0.859–1.042) | 340.6 (340.0–345.6) | 0 (0–0) | 1 (1–1) |
| warm | main | 0.969 (0.885–1.526) | 350.1 (349.6–353.7) | 0 (0–0) | 1 (1–1) |
| warm | F1 | 1.575 (1.463–2.330) | 351.0 (350.9–351.8) | 0 (0–0) | 2 (2–2) |
| warm | rgv | 0.778 (0.738–0.791) | 254.2 (253.9–257.5) | 0 (0–0) | 1 (1–1) |
| shared | Pkg | 0.870 (0.857–0.913) | 340.7 (340.2–342.7) | 0 (0–0) | 1 (1–1) |
| shared | main | 0.896 (0.826–1.056) | 350.4 (349.8–350.6) | 0 (0–0) | 1 (1–1) |
| shared | F1 | 1.605 (1.560–1.667) | 351.5 (351.1–352.0) | 0 (0–0) | 2 (2–2) |
| shared | rgv | 0.781 (0.725–0.844) | 254.3 (254.1–254.5) | 0 (0–0) | 1 (1–1) |

## First correct run

| Cache | Command | Wall, s | Peak RSS, MiB | New cache, bytes | Julia launches |
| --- | --- | ---: | ---: | ---: | ---: |
| cold | Pkg | 11.318 (11.219–12.143) | 736.3 (734.6–743.1) | 9775331 (9774995–9775667) | 5 (5–5) |
| cold | main | 11.702 (11.386–11.946) | 753.4 (741.8–755.6) | 9775451 (9775083–9776603) | 5 (5–5) |
| cold | F1 | 12.116 (11.401–12.626) | 751.8 (748.8–757.0) | 9775387 (9775267–9775531) | 5 (5–5) |
| cold | rgv | 11.765 (11.190–12.266) | 748.5 (746.5–764.2) | 9775299 (9771043–9775507) | 5 (5–5) |
| warm | Pkg | 0.982 (0.922–1.076) | 293.2 (293.0–293.3) | 0 (0–0) | 1 (1–1) |
| warm | main | 1.004 (0.911–1.012) | 302.8 (302.6–305.8) | 0 (0–0) | 1 (1–1) |
| warm | F1 | 1.024 (0.985–1.288) | 302.8 (302.6–304.8) | 0 (0–0) | 1 (1–1) |
| warm | rgv | 0.949 (0.936–1.125) | 303.0 (302.8–303.1) | 0 (0–0) | 1 (1–1) |
| shared | Pkg | 0.982 (0.923–1.091) | 293.2 (293.1–293.4) | 0 (0–0) | 1 (1–1) |
| shared | main | 1.019 (0.922–1.165) | 302.9 (302.7–302.9) | 0 (0–0) | 1 (1–1) |
| shared | F1 | 0.986 (0.923–1.018) | 302.9 (302.6–303.0) | 0 (0–0) | 1 (1–1) |
| shared | rgv | 0.968 (0.956–1.012) | 303.0 (302.7–303.3) | 0 (0–0) | 1 (1–1) |

## Conditions

The host ran Linux 6.1 on Intel Xeon Platinum 8488C processors. Other jobs
shared the machine. Every command used the same Julia 1.13.2 executable,
the generic CPU target, four precompile tasks, one Julia thread, one
OpenBLAS thread and offline mode. The [project and versioned locks](../../tests/fixtures/precompile/StaticArrays/)
use StaticArrays 1.9.24, StaticArraysCore 1.4.4, PrecompileTools 1.3.4 and
Preferences 1.6.1. Each trial rotated which command went first.

| Label | Executable used for precompilation |
| --- | --- |
| Pkg | Julia with its bundled Pkg, strict errors, timing and an already instantiated environment |
| main | RGV at `b98db7e1178622a5ac7d811893f2a3e48ce71bbe`, the original Pkg command |
| F1 | RGV at `46c5b5b0e2cbbc647434cb7ca8ac5de6a2f6f951`, the last build before switching to Base. It starts Julia for a compatibility check and again for Pkg |
| rgv | RGV at `58796010820b651e7a5691fbf99acfc4bf9d0753`, which checks and calls Base in the same Julia process |

The measured snapshots precede follow-up changes to local builds, newly
enabled extensions and depot creation during validation. The release tests
exercise those changes separately.

Each command started with a fresh writable depot. Cold trials had only
package sources available. Warm trials copied a cache prepared by Pkg
into the writable depot. Shared trials placed that cache after the empty
writable depot. The driver checks hashes after every reuse, ignoring
timestamps. New bytes count the lengths of newly created files under
`compiled/`. The [cache suite](../../tests/precompile_cache.py) also uses a
read-only shared depot, checks top-level execution and tests reuse in
both directions with Pkg.

Wall time includes process startup. The run rows measure a fresh Julia
process executing the [matrix-vector assertion](StaticArrays/smoke.jl)
through its first correct result. The Pkg row uses Julia directly for this
step. Each RGV binary uses its own `run` command. The run trials have their
own depots and never inherit a preceding timed precompilation.

Peak RSS sums resident pages across the process tree sampled about every
10 ms. Shared pages may count more than once and short peaks may be missed.
The timed CSV also records sampled Julia PIDs. A fork can briefly inherit
Julia's executable. The tables therefore count Julia launches from five
separate untimed strace replays, including the initial Julia process and
compile workers. The last four replays used concurrent isolated copies.
We discarded an incomplete third timing rotation after a worker exited
during a read of its process information. The sampler now handles that race.
We restarted at rotation three and retained every complete rotation.

## Reproduce

Use a clone containing the commits above, Linux x86-64, Rust 1.92.0,
Python 3.11 or newer, strace and Julia 1.13.2 on PATH. Run from the repo
root. The setup fetches a fixed General snapshot and the package trees.
The [driver](paired.py) stages independent copies for each batch.

```bash
set -eu
work=$(mktemp -d)
export TMPDIR="$work"
julia=$(command -v julia)
for rev in b98db7e 46c5b5b 5879601; do
  mkdir "$work/$rev"
  git archive "$rev" | tar -x -C "$work/$rev"
  cargo +1.92.0 build --locked --release --manifest-path "$work/$rev/Cargo.toml" \
    --target-dir "$work/target"
  cp "$work/target/release/rgv" "$work/$rev/rgv"
done
export RGV="$work/5879601/rgv"
python3 tests/precompile_release.py --seed "$work/seed" --prepare "$julia"
set -- "$julia" tests/fixtures/precompile/StaticArrays "$work/seed/depot" \
  "$work/b98db7e/rgv" "$work/46c5b5b/rgv" "$RGV"
python3 profiles/precompile/paired.py "$@" > "$work/samples.csv"
python3 profiles/precompile/paired.py "$@" --trace > "$work/execs.csv"
```

For a single diagnostic run, add `strace -f -c` to the release command.
Keep these timings separate from the paired samples.

```bash
JULIA_CPU_TARGET=generic JULIA_NUM_THREADS=1 OPENBLAS_NUM_THREADS=1 JULIA_PKG_OFFLINE=true \
  strace -f -c "$RGV" --julia "$julia" --project tests/fixtures/precompile/StaticArrays \
  --depot "$work/diagnostic" --reuse-depot "$work/seed/depot" precompile --jobs 4
```
