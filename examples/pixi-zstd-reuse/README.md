# Verify a Pixi Zstd build

This experiment covers the attached `zstd` environment on Linux x86-64 with
glibc. Julia 1.12.7 loads CodecZstd 0.8.7 and Zstd_jll 1.5.7+2. The
[original workspace](../pixi-zstd/) keeps its own lock. Pinning Zstd here
also changes curl and libcurl from 8.24.0 to 8.23.0.

For explicit reuse in the Rust CLI, follow the [mapped tasks and offline switch](../../docs/reuse-records.md#precompile-run-and-switch-back). The Python tasks below remain the reference for this experiment.

## Reproduce the comparison

Use Pixi 0.86.0, Python 3.11 or later, curl, a C compiler, strace, glibc tools and
GNU binutils. Run as an ordinary user at the repository root.

```sh
cargo +1.92.0 build --locked
PATH="$PWD/target/debug:$PATH" python3 tests/pixi_zstd_compat.py
```

The test installs both locks in temporary workspaces. It downloads five
package archives and the native Artifact from Julia storage for a local
mirror. RGV checks the unpacked trees. The test makes both prefixes
read-only and uses separate Julia depots. Only the test assigns the
negative control to an override.

| Source | Library version | Native symbols found | Result |
| --- | --- | --- | --- |
| Native Zstd_jll 1.5.7+2 | 10507 | 189 of 189 | Reference |
| conda-forge linux-64 1.5.7 hb78ec9c_7 | 10507 | 189 of 189 | Accepted for this workload |
| conda-forge linux-64 1.6.0 h5c3369b_0 | 10600 | 187 of 189 | Rejected |

All three sources round-trip bytes 0 through 255 through CodecZstd,
`zstd` and `zstdmt`. The test checks the actual Julia handle and both
command paths and versions. It lists the native exports with `nm` and
looks up each on the loaded handle. The 1.6.0 build lacks
`ZSTD_copyCCtx` and `ZSTD_copyDCtx`.

The candidate and reference have identical public headers, SONAME and
library dependencies. One C program compiled with the native headers
calls both libraries in separate processes. It checks a by-value bounds
result and streams data through the input and output buffer structures.
The Pixi commands also use the pinned libzlib. These checks cover the
tested ABI and workload. They do not establish compatibility for every
API, build option, platform or JLL.

## Check an installed candidate

From this directory, prepare the environment once and check it without
writing a Julia override.

```sh
pixi install --locked -e zstd
pixi run --as-is -e zstd python3 verify.py
```

The verifier pins the exact Project, Manifest and Pixi lock bytes. The
Manifest binds UUID `3161d3a3-bdf6-5164-811a-617609db77b4` to wrapper tree
`576e03404e47aaeb64557d3054d5daef9de85dc2`. On this target the wrapper
selects Zstd tree `46f066e0d9925de14f970beba5788ffad21e4adc`.
The verifier checks installed package records, file ownership, link
targets, file digests, dependent libraries and versions against the
comparison. It needs no native download. Repeat the comparison before
accepting changed pins. Use a trusted workspace and prefix that stay
unchanged during each command.

## Opt in for one project

Put the built `rgv` on PATH. Run these tasks from this directory after
the locked Pixi install above. Keep the environment attached to the
workspace. Use `--as-is` so Pixi never repairs the environment as part of
the task.

```sh
pixi run --as-is -e zstd reuse-sync
pixi run --as-is -e zstd reuse-check
```

Use `reuse-instantiate` in place of `reuse-sync` for the other locked
restore command. Both keep the Julia wrapper. On a cold restore RGV
downloads the five package sources and skips the native Zstd Artifact.

Each reuse task rechecks the installed build before it starts RGV.
It publishes the UUID and Artifact name in a private first depot under
`.julia-reuse/`. A digest of the attached prefix separates locations.
The task creates the complete mapping in one step and never replaces an
existing file. Keep this directory local. Do not add it to another
project's depot path.

The task checks the configured Julia depots, the bundled depots and
`.julia/` for conflicting Zstd overrides. It stops on a conflict, missing
input or unverified product. Resolve the reported conflict or restore the
verified inputs before you retry. After moving a project, install the
locked Pixi environment at the new location before you restore.
RGV leaves user depots, Pixi files and both locks alone.

## Return to the native Artifact

Use the ordinary tasks. They use `.julia/` and ignore the private
mapping. You can switch without deleting either depot.

```sh
pixi run --as-is -e zstd restore
pixi run --as-is -e zstd check
```

Run `PATH="$PWD/target/debug:$PATH" python3 tests/pixi_zstd_reuse.py`
from the repository root to compare cold requests and loaded paths.

## Replay offline and recover from a failure

After a successful online restore, keep the same Pixi environment and
RGV cache. Run either locked command offline.

```sh
pixi run --as-is -e zstd reuse-sync --offline
pixi run --as-is -e zstd reuse-instantiate --offline
pixi run --as-is -e zstd reuse-check --offline
```

A mapped restore does not populate the native Artifact cache. Run
`restore` online once before switching back offline. If the prefix is
missing or stale, use Pixi to prepare a clean attached environment from
the same lock. Repeat the failed task. Never copy an old Overrides file
to a new prefix.

The [replay test](../../tests/pixi_zstd_reuse.py) requires `strace` and
permission to trace child processes. It runs four cold restores with
separate caches and records all mirror requests. Each native restore
requests the original Artifact once. Each mapped restore requests only
the five package sources.

The test sets aside the download archives and starts with empty depots.
It injects a socket error in Pixi and its children, checks that a control
socket fails, and requires zero IPv4 or IPv6 socket attempts during
offline tasks. It switches between two projects with one RGV tree cache,
then checks missing files, changed binary contents, a link outside the
prefix, conflicting settings, retries and relocation. All changes to test
inputs happen in temporary copies. The test compares the active prefix,
project inputs, locks and user settings after each task.
