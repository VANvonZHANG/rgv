# RGV for Julia development roadmap

[简体中文](ROADMAP.zh-CN.md)

Start with Pixi. With Julia selected and registry inputs available, `rgv sync` or `rgv instantiate` can restore registered packages and stdlibs from `Project.toml` alone. Rust creates a missing Manifest, refreshes a stale one or installs a current one unchanged. [Ordinary restores](https://github.com/VANvonZHANG/rgv/pull/160) · [Strict restores](https://github.com/VANvonZHANG/rgv/pull/147)

**Runtime ownership.** Pixi manages the named environment and `pixi.lock`. Juliaup users select an installed channel. RGV can also install official Julia itself. All three paths use the same Rust installer for locked Julia dependencies and use native JLL Artifacts by default.

See the [current architecture](docs/architecture.md) for the CLI. Section 2 records the original baseline. Section 3 separates completed milestones from future work.

## 1. Current baseline

| Status | What a developer can rely on | Evidence |
| --- | --- | --- |
| Implemented | Both restore commands use Rust. Only explicit `precompile` calls Pkg for warm-up. `run` forwards script arguments and the exit status. | [CLI and depot setup](src/main.rs) |
| Implemented | `resolve` previews the solution. `lock` writes Manifest 2.0 for Julia 1.12 and 2.1 for 1.13. `update [NAME]` upgrades eligible packages from a current lock. These commands leave installation to a separate step. | [Writer](src/resolver/manifest.rs) · [CLI checks](tests/workflow.py) |
| Implemented | RGV verifies registry snapshots by UUID and Git tree, rechecks cached contents offline and can refill damaged snapshots online. | [Snapshots](src/resolver/registry/snapshot.rs) · [Usage](README.md#reuse-a-verified-registry-snapshot) |
| Implemented | On Linux x86-64, `rgv provision` installs the Julia 1.12 release recorded in the selected Manifest and checks it against the installed standard libraries. | [Rattler integration](src/resolver/provision.rs) · [CLI checks](tests/provision.rs) |
| Experiment only | On Linux x86-64 with Julia 1.13.2, the fixed StochParticles snapshot produced the same 304 non-stdlib UUID/version pairs as Pkg. A JSON trial reused four source trees offline. StaticArrays has five paired cold/warm trials with an assertion on the computed result. | [Registry report](profiles/2026-12-10/report.md) · [Replay materials](profiles/README.md) · [Precompile trials](profiles/precompile/README.md) |
| Experiment only | A Linux Zstd probe identified the library actually loaded from an Artifact and from a manually mapped Conda prefix. A separate Pixi task ran CodecZstd using a warm depot. The observations and test conditions are recorded here. The [Zstd fixture](zstd-smoke/README.md) now supplies the locked inputs for native installation. | [Reference probes](docs/native-design.md#observations-used-to-design-acceptance-tests) |
| Implemented | `sync --locked` and `instantiate --locked` restore the Zstd project in Rust on Linux x86-64 and ARM64 with glibc. The installer reads the verified wrapper, selects eager Artifacts and reuses verified trees offline. | [Installer](src/resolver/install.rs) · [Julia smoke test](zstd-smoke/README.md#check-the-rust-installer) |
| Implemented | On Linux x86-64 with glibc, `rgv julia install` selects, verifies and caches official Julia. A retained archive can rebuild a missing installation offline. Project commands can also select an external executable or an installed Juliaup channel. | [Selection](src/resolver/runtime.rs) · [Installation](src/resolver/runtime/official.rs) · [Offline replay](tests/official_relocated.py) |
| Implemented | Pixi 0.86.0 on Linux x86-64 provides Julia 1.12.7. RGV restores, precompiles and runs CodecZstd offline from prepared objects with the existing environment read-only. | [Example](examples/pixi-zstd/README.md) · [Replay](tests/pixi.py) · [Lock checks](tests/pixi_locks.py) |
| Verified locally | Pixi 0.86.0 uses an existing read-only environment, Juliaup 1.24.0 supplies an installed channel and RGV rebuilds official Julia offline. Both locked commands share one prepared object cache across six clean depots. Julia 1.12.7 precompiles and runs CodecZstd 0.8.7. Zstd 10507 round-trips all 256 bytes with no offline network attempts or changes to project or lock bytes. | [Comparison](https://github.com/VANvonZHANG/rgv/pull/147) |
| Implemented | RGV solves local paths, Git sources and workspace members together. It refreshes the shared Manifest when declarations change. | [Mixed sources](tests/mixed_sources.py) · [Refresh](tests/source_refresh.py) |
| Implemented | `rgv init` creates a project. `rgv add` and `rgv remove` edit direct dependencies by name and update the selected Manifest. | [Project commands](tests/project_commands.py) · [Source edits](tests/edit_sources.py) |

**First checkout.** Follow the README to build the release binary and run the Rust and Python checks. The Python registry uses placeholder tree hashes. Use it to test selection policy. Use the [Zstd fixture](zstd-smoke/README.md#check-the-rust-installer) to check both locked commands. Ordinary development does not require the historical General archive used for the extraction benchmark. [Build and checks](README.md) · [Preview fixture](tests/resolve.py) · [Benchmark inputs](profiles/README.md)

## 2. First release baseline for restoring and running Zstd

This section preserves the original acceptance scope. See the [README](README.md#allow-a-package-to-select-artifacts) for subsequent additions and section 5 for the original tasks.

**Supported case.** External Julia 1.12.7 on Linux x86-64/glibc. Start with `Zstd_jll 1.5.7+1`, its locked registered dependencies and that Julia distribution's stdlibs. Accept an existing Pkg-generated v2 Manifest under its ordinary or applicable `Manifest-v1.12.toml` name. Fetch registered package trees by UUID/hash and statically declared eager Artifacts by platform. Report package identity and cause for unsupported sources, workspace, development paths, Git, build or platform scripts, lazy Artifacts and overrides. During migration a caller can explicitly choose a Pkg-backed path. Failure of native restore must return a native error.

**Reference fixture.** [zstd-smoke](zstd-smoke/README.md) pins the Julia build, registry snapshot, Manifest and archive digests. Its replay script uses Pkg as the reference installer. Use the same [object inventory](zstd-smoke/objects.sha256) and [load assertions](zstd-smoke/smoke.jl) to check the Rust installer.

**Native restore.** The [mirror test](src/resolver/install/tests/mirror.rs) fetches three package sources and the selected Zstd Artifact once each. It reuses a read-only depot and rebuilds an empty depot offline after deleting the archives. With the cache removed, Julia 1.12.7 loads the expected library in both depots, reports version 10507 and round-trips all 256 byte values. The test compares musl selection with Julia but runs the binary only on glibc.

| Step | Implementation for the first release |
| --- | --- |
| Fetch | Use `rattler_networking` with `OfflineMiddleware` for offline runs and `rattler_digest` for declared SHA-256 checks. Use `rattler_build_source_cache` for raw downloads from extensionless package-server URLs (tested with 0.1.18 on Rust 1.92). Keep its URL cache separate from verified trees keyed by Git tree hash. |
| Extract and verify | Request the raw archive with an explicit `UrlSource.file_name`. Automatic extraction stripped a sole top-level directory in a test archive. Preserve that directory with `flate2` and `tar` for gzip inputs. Walk the tree using Julia's file modes and symlink rules and use `gix-object` for Git encoding and hashing. On a tree mismatch, discard the bad cached archive so an online retry can fetch fresh bytes. |
| Publish | `rattler_package_streaming::fs::extract` rejected the extensionless archive and `rattler_cache` validation required Conda metadata. Use `rattler::install::link_file` with per-file entries under a temporary prefix on the destination filesystem. Verify and atomically rename only its payload into the depot. The probe copied 97 files and recreated eight symlinks per depot, keeping `conda-meta` outside the Julia tree. |

**Reproduce the baseline.** From the fixture directory, set `JULIA_BIN` to the reference executable and put the candidate rgv binary on PATH.

```sh
work=$(mktemp -d)
export RGV_CACHE_DIR="$work/cache"
sha256sum Project.toml Manifest.toml > "$work/inputs.sha256"
rgv --project . --julia "$JULIA_BIN" --depot "$work/depot" sync --locked
rgv --project . --julia "$JULIA_BIN" --depot "$work/depot" run smoke.jl
sha256sum -c "$work/inputs.sha256"
```

- Rust validates the selected Manifest, dependency closure, identities and Pkg-compatible project hash before installing. The trace shows no registry query, solve, lock write or Pkg subprocess.
- On disk, registered sources are under `packages/<name>/<slug>/`. Derive the slug from UUID and Git tree using Julia's rules. Verify the unpacked tree from `/package/<uuid>/<tree>`. Read the installed `Artifacts.toml`, select the target entry and verify the tree from `/artifact/<tree>` or a declared mirror. When using a declared download, also verify that archive's SHA-256.
- In a fresh Julia process, assert that `pathof(Zstd_jll)` points inside the locked source directory and that `realpath(Libdl.dlpath(Zstd_jll.libzstd_handle))` is inside the depot's `artifacts/4db1e58d71ac6bbb35ecc832033264c630d5d3b3/`. Assert `ccall((:ZSTD_versionNumber, Zstd_jll.libzstd), Cuint, ()) == 10507`. Round-trip known bytes through the packaged zstd executable and compare the result byte for byte.
- Repeat using `instantiate --locked`. Both entry points leave the input bytes intact and require no `rgv.lock`. Julia can populate `compiled/v1.12/` on first load. Gate the release on the cold, offline, sharing, integrity and strict-lock checks in section 4.

## 3. Milestones and dependencies

B1 through B15, C7, D1 through D5 and E1 through E3 are complete. Next are [F1 through F5](#f-warm-with-julia-and-remove-pkg-from-production), starting with Julia version compatibility. E4 and E5 remain optional.

D1 enabled both the Pixi tasks and the official Julia installer. The Pixi offline check and D5 cover different locks. The shared project uses `Zstd_jll 1.5.7+2`. The [D5 fixture](zstd-smoke/Manifest.toml) keeps `1.5.7+1`.

### A. Restore more Julia sources and Artifacts

Users can move a checkout with relative dependencies, restore fixed Git trees and prepare a workload with platform hooks or lazy Artifacts for offline use. The [environment reader](src/resolver/environment.rs) and [native installer](src/resolver/install.rs) handle workspace roots, ABI and platform tags, verified overrides and trusted builds.

**Done when** the relocation and two-platform checks pass, Git restores the pinned tree, a disconnected workload finds all explicitly prepared lazy objects, and a failing build or unsupported hook names its package. Retrying a failed build must leave the source cache usable by another project.

### B. Solve Julia dependencies and write native Manifests

#### Completed restores for registered packages and stdlibs

| Step | Behavior | Evidence |
| --- | --- | --- |
| B1 | Share the native installer and reject missing or stale locks under `--locked`. | [#155](https://github.com/VANvonZHANG/rgv/pull/155) |
| B2 | Create a missing Julia 1.13 lock and install. | [#156](https://github.com/VANvonZHANG/rgv/pull/156) |
| B3 | Refresh stale locks, preserve compatible choices and pins, and replace the old lock only after a successful restore. | [#158](https://github.com/VANvonZHANG/rgv/pull/158) |
| B4 | Write Julia 1.12 locks and check both formats against Pkg. | [#159](https://github.com/VANvonZHANG/rgv/pull/159) |
| B5 | Compare both ordinary commands with Pixi, an installed Juliaup channel and RGV alone. | [#160](https://github.com/VANvonZHANG/rgv/pull/160) |

[Plain restore tests](tests/plain_restore.py) cover both formats. The [provider comparison](tests/codec_providers.py) keeps the [CodecZstd example](examples/pixi-zstd/app) intact. It checks CodecZstd 0.8.7, `Zstd_jll 1.5.7+2`, library version 10507 and all 256 round-trip bytes on Julia 1.12.7.

#### Local packages, Git and workspaces

Run `rgv sync` or `rgv instantiate` on a new project with a [local dependency](https://github.com/VANvonZHANG/rgv/pull/167). A supported current Manifest also works with `--locked`.

```toml
[deps]
OceanTools = "4e79f4d0-96c0-4bde-82f3-84268f4b9369"

[sources]
OceanTools = { path = "../OceanTools" }
```

You can replace the path entry with a [Git source](https://github.com/VANvonZHANG/rgv/pull/168), such as `OceanTools = { url = "https://example.org/OceanTools.jl.git", rev = "my-fix" }`. A [workspace root](https://github.com/VANvonZHANG/rgv/pull/170) lists its members in the project file.

```toml
[workspace]
projects = ["Ocean", "Atmosphere", "Coupler"]
```

With Julia, sources and registry inputs available, either restore command solves and installs. A valid lock skips the solve. `--locked` requires a valid lock and never rewrites it. Failures return native errors. `rgv resolve` previews, `rgv lock` writes without installing, and `rgv update [NAME]` upgrades a current lock for review. Only `init`, `add` and `remove` create or edit project declarations.

[Source refresh](https://github.com/VANvonZHANG/rgv/pull/171) covers both Git and workspace changes. The [mixed project tests](https://github.com/VANvonZHANG/rgv/pull/172) exercise all three Julia providers.

| Completed task | Direct prerequisites | Acceptance criteria |
| --- | --- | --- |
| B6. Local packages | B5 | Solve a package root and relative path sources with registry packages and stdlibs. Read each package's dependencies and compatibility bounds. Resolve paths from the declaring project and write them relative to the selected Manifest. Move the checkout, edit code and load in place. Reject missing paths and mismatched names, UUIDs or sources. |
| B7. Git sources | B6 | Read metadata at a branch or commit and optional subdirectory. Lock and verify the selected tree. Reuse it offline and keep it when a branch advances until an eligible update or declaration change. Support local repositories, `file://` and public HTTPS without user credentials or trust changes. |
| B8. Workspaces | B6 | From the root or any member, solve all dependencies, local member references and compatibility bounds into the same selected Manifest. Identify the member and package on conflict. |
| B9. Refresh and update | B7, B8 | Detect edits to local dependencies, sources, revisions and members. Keep compatible choices, source constraints and valid pins. Respect named and full update scopes. Reject drift in strict mode. Distinguish stale locks from corruption, wrong targets and conflicts. Preserve the old lock and verified cache on failure. Retry and repeat without extra changes. |
| B10. Mixed project | B9 | Combine a path, Git subdirectory, workspace and registry package. Compare both commands against matching Pkg in separate copies on Julia 1.12 and 1.13. Exercise real Pixi first, installed Juliaup and RGV alone. Check creation, refresh, locked restore, relocation, blocked network, retry, loaded paths and results. Trace restores for Pkg calls. Protect the Pixi prefix, `pixi.lock`, example locks and B1 through B5 checks. |

#### Project commands

With Julia in an active Pixi environment and a registry available, [create a project](https://github.com/VANvonZHANG/rgv/pull/179), [add packages by name](https://github.com/VANvonZHANG/rgv/pull/180) and [remove a direct dependency](https://github.com/VANvonZHANG/rgv/pull/181).

```sh
rgv init MyProject
cd MyProject
rgv add CSV DataFrames
rgv add CSV@0.10
printf '%s\n' 'using CSV, DataFrames' > check.jl
rgv run check.jl
rgv remove CSV
```

[Source and member edits](https://github.com/VANvonZHANG/rgv/pull/182) reuse B9. The [end-to-end tests](https://github.com/VANvonZHANG/rgv/pull/183) extend B10. The project commands run in Rust without a Pkg fallback.

| Completed task | Direct prerequisites | Acceptance criteria |
| --- | --- | --- |
| B11. Create a project | None | `rgv init` uses the current directory. `rgv init MyProject` accepts a new or empty directory. Create a Julia environment without Julia or network access. Run a script and repeat safely without replacing user files. |
| B12. Add registered packages | B5 | Resolve each name to one UUID. Accept `rgv add CSV`, batches and version bounds. Edit `[deps]` and applicable `[compat]`, solve and install with the selected Julia and registry, including offline inputs. Preserve valid pins, existing bounds, comments and unrelated settings. Reject missing or ambiguous names and conflicts as a batch. Run immediately after success. |
| B13. Remove a direct dependency | B12 | `rgv remove CSV` removes only the selected direct dependency and its unused bounds and sources. Protect weak dependencies, extras, targets and extensions. Keep reachable packages in the Manifest. Report missing or indirect names without changes. Keep source files, other projects and shared caches intact. |
| B14. Edit sources and members | B13, B9 | Read package identity for `rgv add --path ../OceanTools` and `rgv add --git URL --rev main` with optional `--subdir DIR`. Write relative paths or Git sources in `[sources]` and lock the exact tree. Apply the existing trust rules. Use `--project` to add or remove in one member and solve the shared lock for all members. |
| B15. Check the full workflow | B11, B14, B10 | Run the example, update, sync, rebuild and retry offline across all sources. Check loaded paths and lock contents with Julia 1.12 and 1.13. Compare with Pkg in isolated copies. Test Pixi first with a read-only prefix and unchanged `pixi.lock`, then installed Juliaup and RGV alone. Trace child processes. |

For every edit, check the project and the selected Manifest together. Compare bytes after failures, race two writers and interrupt publication between files. Retry without losing concurrent edits or leaving a mismatched pair.

### C. Update selected packages and retire the prototype solver

[The public commands now use resolvo](https://github.com/VANvonZHANG/rgv/pull/91). [C7](https://github.com/VANvonZHANG/rgv/pull/93) determines the scope of a named update by UUID and required edges in the current Manifest. `update NAME` can upgrade the target and its indirect dependencies while preserving other direct dependencies and pins. `update` considers all eligible packages. Users can review changes before installing.

Keep the [preview](tests/resolve.py) and [public workflow](tests/workflow.py) regressions. Check renames, shared indirect dependencies, pins and conflicts. Failed updates leave the previous lock usable. Test recovery from an offline miss, migration diagnostics for retired flags and absence of legacy caches.

### D. Manage Julia runtimes

The official installer supports Linux x86-64 with glibc. D5 uses Manifest 2.0 and Julia 1.12.7. Since B4, Rust writes Manifest 2.0 for Julia 1.12 and 2.1 for 1.13.

| Path | Who provides Julia | What RGV does |
| --- | --- | --- |
| Pixi + RGV | Pixi installs the named environment from `pixi.lock`. | Use its Julia and keep packages and compiled files outside the prefix. |
| Juliaup + RGV | Juliaup owns the installed channel. | Resolve `--channel` through the launcher configuration. Fail if the channel is missing. |
| RGV alone | `rgv julia install` obtains the official release. | Use the project pin or Manifest. Retain a verified archive with `--keep-archive` for an offline rebuild. |

All paths read `Project.toml` and the selected Manifest. None requires `rgv.lock`. An external Julia can still be selected with `--julia`. [Selection rules](README.md#how-rgv-fits-with-pixi)

| Completed milestone | Prerequisite | Verified behavior | Evidence |
| --- | --- | --- | --- |
| D1. Select Julia consistently | None | Put Julia A on `PATH`. Select Julia B via `--julia` or `--channel`. Check the actual executable, version, stdlibs and Manifest across strict restore, warm-up and execution. Fail on a missing or incompatible explicit target without switching or downloading. | [#98](https://github.com/VANvonZHANG/rgv/pull/98) · [#99](https://github.com/VANvonZHANG/rgv/pull/99) · [runtime](tests/runtime.py) |
| D2. Install official Julia | D1 | Without a local Julia, fetch the official archive for the selected release and platform. Verify SHA-256, extract and check the runtime. Tampering, target mismatch or interruption leaves no partial install visible. Retry successfully. | [#111](https://github.com/VANvonZHANG/rgv/pull/111) · [#112](https://github.com/VANvonZHANG/rgv/pull/112) · [#113](https://github.com/VANvonZHANG/rgv/pull/113) · [official_recovery](tests/official_recovery.py) |
| D3. Share multiple versions | D2 | Two projects reuse one release without a second download. Install a second version alongside it and switch projects correctly. Concurrent requests publish one complete installation. | [#117](https://github.com/VANvonZHANG/rgv/pull/117) · [#118](https://github.com/VANvonZHANG/rgv/pull/118) · [#119](https://github.com/VANvonZHANG/rgv/pull/119) · [official_switch](tests/official_switch.py) · [official_concurrent](tests/official_concurrent.py) |
| D4. Pin releases and reuse offline | D3 | Pin an exact release. Disconnect and reuse a verified installation or rebuild it from a cached archive. Report missing or damaged inputs and incompatible constraints without substituting versions. | [#125](https://github.com/VANvonZHANG/rgv/pull/125) · [#126](https://github.com/VANvonZHANG/rgv/pull/126) · [#127](https://github.com/VANvonZHANG/rgv/pull/127) · [#129](https://github.com/VANvonZHANG/rgv/pull/129) · [official_pin](tests/official_pin.py) · [official_rebuild](tests/official_rebuild.py) |
| D5. Run from a clean machine | D4 | Start with empty caches, obtain Julia online and restore the locked project. Move the project, clear the installation and depot, and keep only the prepared archive, verification metadata and Julia object cache. Rebuild offline with each strict command and run the same script. | [#135](https://github.com/VANvonZHANG/rgv/pull/135) · [#136](https://github.com/VANvonZHANG/rgv/pull/136) · [#138](https://github.com/VANvonZHANG/rgv/pull/138) · [official_manifest](tests/official_manifest.py) · [official_relocated](tests/official_relocated.py) · [official_missing](tests/official_missing.py) |

**D5 replay.** The [Linux workflow](.github/workflows/ci.yml) prepares the project with an empty PATH and transfers the verified archive, metadata and package trees. Both locked commands rebuild clean depots offline. The test checks the loaded library, executable, Zstd 10507, all 256 bytes, unchanged project files and zero network attempts.

**Existing command.** [`rgv provision`](src/resolver/provision.rs) still installs Conda Julia in `.rgv/env/` with Rattler. Keep its [regressions](tests/provision.rs). Standalone Conda solving, lock generation and refresh remain out of scope.

### E. Integrate directly with Pixi

| Milestone | Prerequisite | Verified behavior or planned test | Status and evidence |
| --- | --- | --- | --- |
| E1. Identify Pixi's runtime | D1 | Locate Julia in the activated named environment with a competing system Julia available. Verify the path belongs to the environment and fail when a matching Julia is missing. | Complete · [#104](https://github.com/VANvonZHANG/rgv/pull/104) · [runtime](tests/runtime.py) |
| E2. Ship a task template | E1 | Provide a reproducible Pixi workspace and specify how it obtains RGV. Restore and run Zstd in a Julia subproject. Forward arguments and exit status. | Complete · [#105](https://github.com/VANvonZHANG/rgv/pull/105) · [pixi](tests/pixi.py) |
| E3. Test both locks together | E2 | Pixi installs from its lock and RGV restores from the Manifest. Pass section 4's read-only prefix checks. Make each lock stale separately and observe the owning tool's error. | Complete · [#106](https://github.com/VANvonZHANG/rgv/pull/106) · [#107](https://github.com/VANvonZHANG/rgv/pull/107) · [#134](https://github.com/VANvonZHANG/rgv/pull/134) · [pixi_locks](tests/pixi_locks.py) · [pixi](tests/pixi.py) |
| E4. Reuse binaries optionally | E3 | Keep the JLL wrapper. Try overrides only for verified Pixi builds. Test native and mapped Zstd separately, checking the library, `zstd`, `zstdmt`, versions and round trips. A cold mapped restore makes no request for the original Artifact. | Optional, planned |
| E5. Evaluate deeper integration | E3 | Document gaps in the task template before deciding on `pixi-rgv` or a plugin. Demonstrate any benefit on the same project and retain the task entry point. | Optional, planned |

**Ownership.** Declare Conda requirements only in the Pixi workspace. RGV neither installs into the Pixi prefix nor collects a second set of Conda constraints from Julia dependencies. Existing JLLs use native Artifacts by default. Matching names, files or versions alone cannot establish compatibility. [Binary reuse criteria](docs/native-design.md#native-libraries-and-jlls)

### F. Warm with Julia and remove Pkg from production

**Today.** [`rgv precompile --jobs N`](src/main.rs) starts Julia and calls [`Pkg.precompile`](https://pkgdocs.julialang.org/v1/api/#Pkg.precompile). Pkg can install dependencies first. RGV skips that step when `JULIA_PKG_OFFLINE=true`. On Julia 1.12.7 and 1.13.2, Pkg then delegates to `Base.Precompilation.precompilepkgs`. With a dependency declared but no Manifest, the offline command can exit successfully without warming that package.

**Planned design.** Rust checks the environment and starts the [selected Julia](src/resolver/runtime.rs) as a subprocess. The adapter calls `Base.Precompilation.precompilepkgs` directly. Julia Base schedules packages and extensions, locks cache files and calls `Base.compilecache`. The commands and checks below describe the plan. `rgv run` stays independent. It forwards arguments and exit status and lets Julia compile on demand.

#### Planned work

| Task | Direct prerequisites | Acceptance criteria |
| --- | --- | --- |
| F1. Check readiness and Julia compatibility | B15 | Confirm that Rust and Julia agree on the project, Manifest and depot order. Check the lock, installed sources, required Artifacts, trusted build outputs and Julia interface before precompilation. |
| F2. Switch the CLI to Julia Base | F1 | Implement the commands below and delete the production `Pkg.precompile` call in this change. Use strict error reporting and per-package timings. Preserve Julia's exit status and identify failed indirect dependencies. |
| F3. Limit concurrency and reuse caches | F2 | Verify cold and warm runs, reuse between projects and in both directions with Pkg, a read-only shared depot, concurrent writers, interruption and retry. Verify reuse across providers with compatible Julia installations and separate caches for 1.12 and 1.13. Test invalidation after a source edit. Add the benchmark. |
| F4. Test extensions and recovery | F2 | Exercise present and missing triggers, changes to compile-time preferences, `__init__` side effects and lazy Artifacts. Report the failing package. Retry after repair without granting new permissions. |
| F5. Verify releases and audit Pkg use | F3, F4 | Run the required CI and offline checks below with a release build. Audit production calls and module loads. Publish the performance results. |

#### Planned commands

| Command | Scope |
| --- | --- |
| `rgv precompile` | Warm the selected project. RGV does not resolve, install, download or write a lock. If the lock is missing or stale, stop and suggest `rgv sync`. |
| `rgv --project App precompile CSV DataFrames` | Accept unambiguous direct dependencies of the selected project. Require a valid shared lock. Check installation only for the requested packages, their dependencies and applicable extensions. |
| `rgv precompile --workspace` | From any member, find the outermost declared workspace. Warm the root and each member, including nested and unreferenced members, in its own project environment. Reject package names with this flag. |
| `rgv sync --precompile`, `rgv instantiate --precompile` | Restore as usual, then warm the selected project. Add `--workspace` to warm all members. Preserve `--locked` checks. |
| `rgv add CSV --precompile` | Warm requested and changed packages, affected dependents, required dependencies and newly enabled extensions in the selected project. Cover registry, path and Git sources. Recheck requested packages even when the lock stays unchanged. Reject `--workspace`. |

Restore and add commands skip precompilation by default. Reject `--jobs` or `--workspace` on these commands without `--precompile`. A positive `--jobs N` sets `JULIA_NUM_PRECOMPILE_TASKS` for the Julia subprocess. Otherwise honor the environment, then Julia's default. Apply one limit across the workspace.

Check arguments and runtime support before edits. If installation fails, skip precompilation. If precompilation fails after installation, return a nonzero status and retain the installed project and lock. Tell the user which step succeeded and how to retry with `rgv precompile`. A workspace-wide validation error stops the run. After a member fails, continue with independent members, list failures and blocked members, and exit nonzero.

#### Compatibility and permissions

- **Julia interface.** Check capabilities on Julia 1.12.x and 1.13.x in one adapter. The batch entry point is outside [Julia's public API](https://docs.julialang.org/en/v1/manual/faq/#Public-API). The same successful call returned `nothing` on 1.12.7 and a `Vector{String}` on 1.13.2. Verify behavior independently of the return value. On incompatibility, report the detected version and supported alternatives. Never switch Julia or fall back to Pkg. Reassess when a public batch API exists.
- **Trusted outputs.** Only an authorized locked restore may run build scripts or Artifact selectors. Record the package, platform and selected trees locally. Verify digests of the selector and relevant environment inputs. Store no raw environment values. Keep machine paths out of portable locks. Stop and name the package if a record is missing or stale, or if outputs cannot be verified, even after a Pkg build. Suggest `rgv sync --locked --allow-build-scripts` for a trusted build or `rgv sync --locked --allow-artifact-hooks` for a trusted selector.
- **Offline use.** Support `rgv precompile --offline` and propagate offline mode from combined commands. RGV disables its own downloads and sets `JULIA_PKG_OFFLINE=true`. Package code can still access the network. Prepare only the lazy resources the workload needs with `--prefetch-artifact PACKAGE:NAME` during a locked restore. Network isolation in production is separate future work.
- **Cache ownership.** Keep Julia's depot order, `--depot` and `--reuse-depot`. Julia decides cache validity. Leave cache distribution, cleanup and quotas out of scope. Honor `__precompile__(false)` and report known skips accurately. Packages can run initialization code during precompilation. Reserve extra load checks for tests.

#### F5 acceptance

| Required check | Coverage |
| --- | --- |
| Stable Julia | On Linux x86-64, require 1.12.7, 1.13.2 and the latest patches of 1.12.x and 1.13.x before merge. Run each distinct release once. Test new minor series before claiming support. |
| Offline providers | Test Pixi first, then an installed Juliaup channel, both on 1.12.7. Test RGV alone on 1.12.7 and 1.13.2. Cover both inputs below and cache reuse on each path. |
| Linux ARM64 | Test core precompilation and cache reuse with an existing Julia installation. Keep the official installer scoped to Linux x86-64. |

Track the next available release candidate and Nightly separately. Their warnings do not block merges.

- **Inputs.** Use Pkg on Julia 1.12.7 and 1.13.2 to generate `Manifest-v1.12.toml` and `Manifest-v1.13.toml` respectively. Commit both in `tests/fixtures/precompile/StaticArrays/`. Preserve the [historical project](profiles/precompile/StaticArrays/). Pin StaticArrays 1.9.24, StaticArraysCore 1.4.4, PrecompileTools 1.3.4 and Preferences 1.6.1. Match bundled libraries to Julia. Test a fresh solve from `Project.toml` with a fixed registry snapshot and a restore from a valid lock in separate copies. Compare with independent Pkg runs. Prepare matching temporary inputs for other patches.
- **Cache proof.** Use a precompilable package outside the system image. A fresh process with [`--compiled-modules=strict`](https://docs.julialang.org/en/v1/manual/command-line-interface/) must fail with an empty cache and compute the expected result after warm-up. Repeat in fresh processes. Check unchanged cache contents and no repeat evaluation of top-level code. Timestamps can change on a hit.
- **Offline proof.** Prepare objects, block the network externally and prove a deliberate connection fails. Require zero connection attempts during restore, precompilation and the [StaticArrays assertions](profiles/precompile/StaticArrays/smoke.jl). Start each case with an empty writable depot. Record the executable, version, Manifest digest and backend. Keep the Pixi prefix read-only and `pixi.lock` unchanged. Compare project and lock bytes before and after precompilation.
- **Pkg audit.** For projects without Pkg dependencies, check every managed Julia process at startup and exit. Trace child arguments and module loads. Require no Pkg import or call even on conflicts, corrupt objects or unsupported hooks. In a separate `LazyArtifacts` project, verify offline behavior with prepared resources. Attribute imports by packages, user scripts and trusted hooks to their callers.
- **Performance.** Compare native Pkg, RGV before F2 and the new CLI under the same conditions. Follow the [paired measurements](profiles/precompile/README.md) for at least five runs per configuration. Report medians and ranges for cold, warm and shared-cache precompilation, time to first correct result, peak memory, added cache bytes and Julia child counts. Publish the procedure and samples. Require correctness and cache reuse for merge. Report performance metrics without setting merge thresholds.

## 4. Filesystem and lock acceptance tests

Use isolated projects and a fresh first writable depot. RGV checks ordered depots and verified trees before the network. For locked restores choose the cache with `--cache-dir` or `RGV_CACHE_DIR`. The [Pixi example](examples/pixi-zstd/README.md) uses the same variable. Keep local installation paths and compiled images out of portable locks. [Path and lock contracts](docs/native-design.md)

| Test | Passing observation | Reuse or add |
| --- | --- | --- |
| Empty depot and offline recovery | A restores online with empty cache/depot. Move Project and Manifest to B, give B only the object cache and a fresh depot, block network. Check zero requests, same trees and successful execution. Remove the download cache and rerun both installed projects. With a required object missing and an empty depot, report its UUID or Artifact tree. | Repeat the [native mirror test](src/resolver/install/tests/mirror.rs) through the strict commands. The [JSON report](profiles/2026-12-10/report.md) covers source prefetch. |
| Shared sources | A and B use separate first depots and a read-only shared depot. The same locked UUID/tree gives the same `pathof` in two processes. Put a different tree in B's lock and check a different slug while A retains its path and lock. | Add two real trees and projects. Use pre-generated locks for the first release and a directed update after C. [Earlier sharing probe](docs/native-design.md#observations-used-to-design-acceptance-tests) |
| Relative path dependency | Move the project together with sibling `../LocalPkg`. Start from another directory, check `pathof` and observe a source edit in a fresh process. Missing paths name the dependency. Changing its declared dependencies makes strict restore fail until the lock is refreshed. | Reuse the locked [path](tests/locked_paths.py), [pinned Git](tests/locked_git.py) and [workspace](tests/locked_workspace.py) cases. See the [mixed project tests](tests/mixed_sources.py) for fresh resolution. |
| Artifact platform and integrity | Check the Linux/glibc tree and actual handle first. Add another target for the same Artifact name, compare selections against Julia and load on each claimed runner. Missing matches identify target tags. Corrupt an archive, executable bit or link target. Concurrent and interrupted installs publish only complete verified trees and permit retry. | Run on each additional target before claiming support. Keep [integrity and retry checks](src/resolver/install/tests/artifacts.rs) and exercise concurrent installs across filesystems. [Linux reference](docs/native-design.md#observations-used-to-design-acceptance-tests) |
| Strict lock preservation | Provide ordinary and versioned Manifests selecting different trees, then try the ordinary one alone. Compare selection with target Julia. Save Project and every applicable lock and compare bytes with `cmp` after both strict commands. Missing required locks, changed compat or an incompatible runtime fail before solving, writing locks or placing packages. | Extend [selection tests](tests/resolve.py) and [real Manifest](profiles/precompile/StaticArrays/Manifest.toml) with two distinct trees and drift cases. |
| Pixi prefix ownership | Run `pixi install --locked`. Snapshot `pixi.lock`, prefix file list and digests including `conda-meta/`. Use `pixi run --as-is` for the rgv task. Check `Sys.BINDIR`, active project, actual library and exit status. Repeat with read-only, named and relocated prefixes and a different task directory. Only Pixi installs into its prefix. | [Cold, read-only and relocated tasks](tests/pixi.py) · [Stale locks](tests/pixi_locks.py) |
| Precompile reuse | Time sync, warm-up and first correct result separately. Alternate cold and warm ordering with fresh writable depots. Record Julia build, CPU target, preferences, compiler options, workers and cache writes. For cross-machine transfer, measure transport, extraction and recompilation. | Use the [StaticArrays steps](profiles/precompile/README.md) and [five paired samples](profiles/precompile/samples.csv). The recorded run used Julia 1.13.2, generic CPU target and four workers on one Linux host. |

## 5. First installation tasks

Items 1 through 4 have a [fixture](zstd-smoke/README.md), [Manifest reader](src/resolver/environment/locked.rs), [tree installer](src/resolver/install.rs) and [Artifact selector](src/resolver/install/artifacts.rs). Item 5 covers [both CLI commands](https://github.com/VANvonZHANG/rgv/issues/12), [offline rebuilds and shared depots](https://github.com/VANvonZHANG/rgv/issues/13) and [recovery](https://github.com/VANvonZHANG/rgv/issues/14).

| Issue | Inputs and deliverable | Depends on | Definition of done |
| --- | --- | --- | --- |
| 1. Build the Julia reference fixture | Use section 2's runtime and exact JLL. Deliver Project, full Manifest, smoke script, real object inventory and reproducible preparation steps for a local test service. | External Julia and an online preparation run | Reference Pkg restores into an isolated depot. Record lock digest, source and Artifact trees and loaded library path. Version is 10507 and round-trip bytes match. |
| 2. Select and validate the Manifest in Rust | Extract the reader from [environment lookup](src/resolver/environment.rs) and [runtime detection](src/resolver/runtime.rs). Return the selected path, target and complete install entries without a registry or solver. | Start with hand-written selection cases, then use issue 1 | Match Pkg selection and freshness checks on copies. Reject missing or stale lock, duplicate UUID and unsupported sources with zero writes. Keep original bytes when both filenames exist. |
| 3. Fetch, verify and publish source trees | Apply the Rattler steps in section 2 to the locked UUID, name and tree. Implement Julia's slug and share verification and publication with item 4. | Items 1 and 2 | Match Julia's slug, observe zero downloads on a shared hit, reject tampering, preserve a sole top-level directory and recover from a corrupt cached archive, interruption or concurrent publication. Clearing the download cache leaves installed sources readable. |
| 4. Select and install the Zstd Artifact | Given the wrapper's installed `Artifacts.toml`, target tags and download record, select the entry and publish its verified tree. | Selection can start from unpacked source. Installation uses 3 and compares with 1. | Match section 2's tree. Reject a bad archive digest, bad tree, unmatched target and unsupported hook with identifiable package/Artifact errors. |
| 5. Connect the strict CLI entry points | Use issues 1–4 and the [existing run command](src/main.rs) to wire both strict commands to one native installer. | 1–4 | Pass section 2 and all first-release cases in section 4. Capture requests, file differences and child processes. Both commands skip Pkg and the solver and Julia runs the expected library. |

## 6. Maintaining the public prototype

rgv uses the [MIT license](LICENSE). The [contribution instructions](README.md#contributing-and-license) and [Linux CI workflow](.github/workflows/ci.yml) use the same locked build and CLI checks. The [fixture notes](profiles/README.md#fixture-sources) identify third-party inputs. The replay instructions fetch the exact compressed General snapshot and verify its digest.

Keep the original source history for benchmark comparisons. The `profile-2026-12-09` tag identifies the pre-cache implementation, and `v0.1.0` identifies the original prototype snapshot. A future native release should get its own tag after the acceptance tests in section 2 pass. Keep behavior changes with their regression tests, and submit benchmark samples with their inputs and measurement conditions.
