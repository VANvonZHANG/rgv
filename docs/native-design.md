# Native package management in RGV for Julia

This is the design for the Rust implementation. The [current architecture](architecture.md) describes the commands that work today. An installation has three independent inputs: the Julia project and its selected Manifest, the Julia executable and target platform, and an ordered list of depots. Resolve those inputs once and pass the same values to installation, precompilation and execution. This matters in a Pixi workspace where the Julia project can be in a subdirectory and the prefix can live outside the checkout.

## Commands and locks

| Target command | Reads and writes | Result |
| --- | --- | --- |
| `resolve` | Read Project, the applicable Manifest and candidate metadata. | Print proposed changes or a conflict. No project, lock or installation writes. |
| `lock` | Reuse compatible locked versions. Write the selected native Manifest if needed. | Preserve the bytes of a current Manifest. Leave Pixi workspace files untouched. |
| `update [name]` | Prefer newer compatible versions within pin and source constraints. For a named update, follow required edges by UUID in the current Manifest. Allow the target and its indirect dependencies to move. Keep all other direct dependencies and pins fixed. | Write the lock for review. Installation is a separate operation. |
| `instantiate`, `sync` | Share one restore implementation. When the Julia Manifest is missing or stale, call the same logic as `lock`. | Install the selected trees. |
| Either restore command with `--locked` | Validate the selected Manifest, project inputs and Julia target before installing packages. | A missing or stale Manifest fails without solving or rewriting. Pixi validates its own lock. |
| `precompile`, `run` | Use the selected executable, project and ordered depots. | Julia warms caches on request and executes the user's script. |

## Runtime ownership

The [roadmap](../ROADMAP.md#d-manage-julia-runtimes) separates the choice of Julia from management of Conda packages. RGV owns Julia package resolution, the selected native Manifest and installation into a Julia depot in both modes. Neither mode requires an RGV-specific lock.

| Mode | Runtime and environment | What developers declare |
| --- | --- | --- |
| Standalone | Use an existing Julia, an installed Juliaup channel or a verified official release. Share managed releases across projects. | Julia requirements in `Project.toml`. Keep the native Manifest for locked restoration. |
| Pixi task | Pixi selects, installs and activates the named environment. RGV uses the Julia inside it. | Julia packages in Project. Julia's Conda build, system libraries and tools in the Pixi workspace. Commit `pixi.lock` alongside the Julia project's Manifest. |

**Decision.** Follow [Pixi's Cargo workflow](https://pixi.prefix.dev/latest/tutorials/rust/). Pixi can run the language package manager as a task. Its [embedded uv integration](https://pixi.prefix.dev/latest/concepts/conda_pypi/) solves PyPI requirements inside Pixi. Julia already consumes its own Manifest directly. Keeping it native preserves Pkg interoperability and avoids a second copy of the dependency graph. RGV leaves Conda solving, channel selection, locking, updating and prefix repair to Pixi. This supersedes the standalone Conda lock and package-level Conda declarations proposed in [#94](https://github.com/VANvonZHANG/rgv/pull/94).

**Transition.** The existing [`provision` command](../src/resolver/provision.rs) still installs a Conda Julia with Rattler on Linux x86-64. Keep this explicit path and its [tests](../tests/provision.rs) during migration. Never invoke it as an implicit fallback. Revisit retirement after the official distribution passes D5. Rattler networking, digest and cache components can still support the Julia installer.

## Selecting Julia

D1 starts with the [runtime reader](../src/resolver/runtime.rs) and [CLI launch paths](../src/main.rs). Resolve the actual executable, version, platform and standard libraries consistently. Use the same result for Manifest selection, resolution, installation, precompilation and execution. Preserve project and depot order. Test two installed Julia versions with distinct version-specific Manifests. D1 covers existing executables only. E1 adds Pixi detection and D2–D4 add managed downloads and pinning. Check `Sys.BINDIR`, `VERSION` and the active project in a fresh Julia process.

- Honor explicit `--julia` and Juliaup `--channel` selections, including a launcher with a channel. Fail if the requested target is unavailable or incompatible. An explicit Pixi task must resolve inside the selected environment. Reject conflicting selections.
- In standalone mode without an explicit executable, honor a project release pin and validate it against Julia compatibility and the selected Manifest. Reuse a matching installation when possible. An already installed [Juliaup](https://github.com/JuliaLang/juliaup) channel or system Julia remains usable without RGV downloading another copy.
- On a clean host, start with a pin or an unambiguous [Manifest](https://pkgdocs.julialang.org/v1/toml-files/#Manifest.toml) release. Respect an explicit Manifest path and the version-specific selection rules. If the target is ambiguous, ask for a version before downloading. `julia_version` records the generating Julia release. It carries no archive identity.

## Installing official releases

D2–D5 start with Julia 1.12.7 on Linux x86-64 with glibc and the [Zstd fixture](../zstd-smoke/README.md). This path consumes Manifest 2.0 independently of the Julia 1.13 writer.

1. Select the exact version and target archive from [Julia's release metadata](https://julialang-s3.julialang.org/bin/versions.json). Verify its SHA-256 before extraction. Reject a mismatched version or platform. Keep the verified archive identity separate from the mutable Julia package depot.
2. Stage the runtime on the destination filesystem. Verify the executable and stdlibs before atomic publication. Serialize concurrent installs of the same version, platform and archive digest. Preserve other versions on failure and retry safely after interruption.
3. Test two projects sharing a release and a third selecting another. Record the chosen version and digest for diagnostics. A pin selects the release. Reproducing identical archive bytes across machines also requires the same trusted digest. Standalone projects can [pin Julia in Project.toml](../README.md#pin-julia-for-a-standalone-project).
4. Offline, verify cached inputs without querying the release index. Exercise both an existing installation and an empty destination with a prepared archive and digest. Test missing archives, corrupted inputs and unavailable Julia package or Artifact trees separately. Block networking externally and count attempts during the complete D5 run.

## Pixi tasks and lock checks

Start E1 once D1 selects installed Julia consistently. E2 packages the workflow as a template and E3 checks both locks. Start with the [recorded task](#observations-used-to-design-acceptance-tests). Supply RGV on the task's `PATH` and keep the Julia project root independent of the task directory. Require Julia inside the requested prefix even if another executable is on `PATH`.

For the ownership test, run [`pixi install --locked`](https://pixi.prefix.dev/latest/reference/cli/pixi/install/) for the named environment first. Snapshot its prefix and lock. Then run the task with [`pixi run --as-is`](https://pixi.prefix.dev/latest/reference/cli/pixi/run/) for that same environment, invoking `rgv sync --locked` and `rgv run`. The second step assumes an installed environment and skips Pixi lock freshness checks. Repeat with a read-only prefix, an empty Julia depot and a relocated workspace.

Change a Pixi constraint to exclude a locked build and verify that `pixi install --locked` stops before the RGV task. Separately change Julia compat without refreshing the Manifest and require RGV to reject the restore. Neither tool repairs the other's files. Check both lock digests, the prefix inventory and `conda-meta/` after each RGV invocation.

## Native libraries and JLLs

A project using [CodecZstd](https://github.com/JuliaIO/CodecZstd.jl/blob/master/Project.toml) declares that Julia package alone. The pinned `Zstd_jll` wrapper selects the appropriate [Artifact](https://pkgdocs.julialang.org/v1/artifacts/) for the target. A Pixi environment may independently include a second copy of a library. Determine which one was loaded from the actual handle, as the [smoke test](../zstd-smoke/smoke.jl) does.

E4 is an opt-in experiment. Keep the Julia wrapper and check all required products against the already locked Pixi environment. The [Linux Zstd wrapper](https://github.com/JuliaBinaryWrappers/Zstd_jll.jl/blob/Zstd-v1.5.7%2B1/src/wrappers/x86_64-linux-gnu.jl) expects `lib/libzstd.so`, `bin/zstd` and `bin/zstdmt`. Matching filenames only identify candidates. Check ABI, symbols, build variants, executable behavior and loaded paths. No project author has to maintain a package mapping table.

Test the exact wrapper UUID and tree, Artifact name, target, Pixi environment and locked build. Generate [overrides](https://pkgdocs.julialang.org/v1/artifacts/#Overriding-artifact-locations) only in a project-specific first depot. Keep absolute paths local. If a requested override fails verification, report the missing product or incompatibility. Default restores keep native Artifacts. Consider a dedicated plugin in E5 only if tasks leave a demonstrated gap.

## Installing and running

1. Select the Manifest for the target Julia version, including the applicable versioned filename. Validate the Julia-compatible project hash and the dependency graph by UUID. Keep relative development paths relative to their owning project or Manifest when moving a checkout.
2. For a registered source, request `/package/<uuid>/<tree>` when needed. Verify the unpacked Git tree, including executable bits and symbolic links. Compute Julia's slug from UUID and tree. Publish into `packages/<name>/<slug>/` in the first writable depot. Projects sharing a matching tree can use the same source location.
3. Read each package's `Artifacts.toml`. Match OS, architecture, libc and applicable ABI or additional tags against the target Julia platform. For an eager native Artifact, try the package server's `/artifact/<tree>` or a declared mirror. Verify the download SHA-256 when using that download record and the Git tree after extraction. Publish into `artifacts/<tree>/`. Offline workflows must first materialize the lazy objects their workloads use. Identify unsupported platform hooks and builds by package.
4. Search ordered depots, then verified objects, then the network. Store raw registry snapshots under `registries-v1/<registry-uuid>/<tree>/` and verified trees under `trees-v1/<tree>/` in rgv's cache. Serialize publishers for a given object, verify in a temporary directory on the destination filesystem, and publish atomically. Reflink or copy to the depot so removing the download cache leaves installed projects runnable. A trusted shared depot can instead be a read-only search path.
5. Start Julia with the chosen project and load path. Julia validates its own compiled caches and can rebuild them in the writable depot. For a verified binary mapping, generate `artifacts/Overrides.toml` in a project-specific first depot. Check library symbols, the resolved library path and companion executables before accepting the mapped product.

**Solver and runtime interfaces.** Julia candidate identity is a UUID. A provider for generic resolvo supplies Julia versions (including JLL build numbers), stdlibs from the target runtime, compat predicates, weak dependencies and a preserve/update policy. The Julia provider consumes General or private Julia registry snapshots. Both runtime modes feed the same native Julia restorer. In Pixi mode only Pixi may install into the prefix.

## Observations used to design acceptance tests

These historical Linux probes supplied expected values. Their complete project inputs and harnesses still need to be added for repeatable native-installer tests. The [registry trials](../profiles/README.md) and [StaticArrays replay](../profiles/precompile/README.md) already have in-repository materials.

| Probe | Observation | What to reproduce |
| --- | --- | --- |
| Native Zstd, Linux x86-64/glibc, Julia 1.12.7, `Zstd_jll 1.5.7+1` | The wrapper loaded `artifacts/4db1e58d71ac6bbb35ecc832033264c630d5d3b3/lib/libzstd.so.1.5.7`. `ZSTD_versionNumber()` returned `10507`. | Restore the locked wrapper and Artifact into a fresh depot, check the actual library handle in Julia, then compress and decompress known bytes. |
| Manual Conda override, same Julia and wrapper | With a prepared prefix and a project-local override, Julia loaded `<prefix>/lib/libzstd.so.1.6.0` and returned `10600`. The packaged tools round-tripped 900 bytes with Pkg offline. | Start with an empty depot, verify the pinned build and required products, and record zero requests for the mapped native Artifact. |
| Shared source and relocation, Julia 1.12.7 | Two projects using the same local Git package returned the same `pathof(DepotDemo)` in a shared depot. In a separate relocation trial, two different depots restored the same registered source slug, returned 42 and retained identical Manifest bytes. | Run A and B in distinct processes. Check both the shared-tree case and independent restoration after moving the project and cache. |
| Pixi task, Linux, Conda Julia 1.13.4 | With an existing Conda cache and warmed Julia depot, the task used the environment's Julia, passed a CodecZstd round trip and preserved Project, Manifest and `pixi.lock` digests. The missing-Manifest control failed. | Add cold-cache, named-environment and relocated-prefix tests. Assert the prefix is read-only to rgv. |
