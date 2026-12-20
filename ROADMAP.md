# RGV for Julia development roadmap

[简体中文](ROADMAP.zh-CN.md)

**Start with [D1](#d-manage-julia-runtimes).** On a machine with several Julia installations, prove that restore, warm-up and execution use the same Julia. Prioritize the Pixi task next. Download and verification of official Julia releases can proceed in parallel.

**Design goal.** A standalone Julia project maintains `Project.toml`. RGV manages Julia and its packages. The selected Manifest locks Julia dependencies. Projects that need Conda let Pixi manage the environment and its `pixi.lock`. Both modes keep native JLLs by default. Users need no JLL-to-Conda lookup table.

See the [current architecture](docs/architecture.md) for today's CLI. Commands after the baseline describe **target behavior**.

## 1. Current baseline

| Status | What a developer can rely on | Evidence |
| --- | --- | --- |
| Implemented | Plain `sync`, `precompile` and `run` start Julia with the selected project and ordered depots. Plain sync uses Pkg with automatic precompilation disabled. Explicit warm-up calls `Pkg.precompile`. Run forwards script arguments and the exit status. | [CLI and depot setup](src/main.rs) |
| Implemented | `resolve` previews with resolvo. On Julia 1.13, `lock` writes Manifest 2.1 and `update [NAME]` upgrades a direct dependency or all eligible packages. These commands keep registered pins and leave installation to the user. Use Pkg for workspaces, source overrides, paths and Git dependencies. | [Provider](src/resolver/resolvo.rs) · [Writer](src/resolver/manifest.rs) · [CLI checks](tests/workflow.py) |
| Implemented | RGV verifies registry snapshots by UUID and Git tree, rechecks cached contents offline and can refill damaged snapshots online. | [Snapshots](src/resolver/registry/snapshot.rs) · [Usage](README.md#reuse-a-verified-registry-snapshot) |
| Implemented | On Linux x86-64, `rgv provision` installs the Julia 1.12 release recorded in the selected Manifest and checks it against the installed standard libraries. | [Rattler integration](src/resolver/provision.rs) · [CLI checks](tests/provision.rs) |
| Experiment only | On Linux x86-64 with Julia 1.13.2, the fixed StochParticles snapshot produced the same 304 non-stdlib UUID/version pairs as Pkg. A JSON trial reused four source trees offline. StaticArrays has five paired cold/warm trials with an assertion on the computed result. | [Registry report](profiles/2026-12-10/report.md) · [Replay materials](profiles/README.md) · [Precompile trials](profiles/precompile/README.md) |
| Experiment only | A Linux Zstd probe identified the library actually loaded from an Artifact and from a manually mapped Conda prefix. A separate Pixi task ran CodecZstd using a warm depot. The observations and test conditions are recorded here. The [Zstd fixture](zstd-smoke/README.md) now supplies the locked inputs for native installation. | [Reference probes](docs/native-design.md#observations-used-to-design-acceptance-tests) |
| Implemented | `sync --locked` and `instantiate --locked` restore the Zstd project in Rust on Linux x86-64 and ARM64 with glibc. The installer reads the verified wrapper, selects eager Artifacts and reuses verified trees offline. | [Installer](src/resolver/install.rs) · [Julia smoke test](zstd-smoke/README.md#check-the-rust-installer) |
| Planned | Native plain `instantiate` and `sync`, official Julia installation and offline reuse, Pixi environment detection and Pkg-free warm-up. Today `instantiate` requires `--locked`. | [Cargo manifest](Cargo.toml) · [Current commands](src/main.rs) · [Target contracts](docs/native-design.md#commands-and-locks) |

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

**Target behavior.** From the fixture directory, set `JULIA_BIN` to the reference executable and put the candidate rgv binary on PATH.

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

A–C describe the acceptance criteria for native installation, resolution and updates. C7 is complete. Plain restore and resolution of more complex sources still have work outstanding. D1 unifies selection of existing Julia installations. Prioritize E1 next, with D2 in parallel. All paths pass the same runtime, platform, project root and ordered depots to the installer. [Runtime ownership and alternatives](docs/native-design.md#runtime-ownership)

### A. Restore more Julia sources and Artifacts

Users can move a checkout with relative dependencies, restore fixed Git trees and prepare a workload with platform hooks or lazy Artifacts for offline use. Extend the project reader and native installer with workspace roots, target ABI and extra tags, verified overrides and build scheduling. Reuse the first release's checked tree publisher and the existing [environment reader](src/resolver/environment.rs).

**Done when** the relocation and two-platform checks pass, Git restores the pinned tree, a disconnected workload finds all explicitly prepared lazy objects, and a failing build or unsupported hook names its package. Retrying a failed build must leave the source cache usable by another project.

### B. Solve Julia dependencies and write native Manifests

A Julia-only user can preview changes with `rgv resolve` and write the selected native Manifest with `rgv lock`. Preserve still-compatible locked versions. Ordinary `instantiate` and `sync` call the same lock logic if inputs drift or a lock is missing, then install. Strict restore never solves. Build against the first installer's read-back tests, adding complex sources as A lands.

Store raw General or private registry snapshots by registry UUID and tree. Supply generic resolvo with Julia UUIDs, versions including JLL build numbers, target stdlibs, compat predicates, weak dependencies and candidate ordering. Extend the existing [registry rules](src/resolver/registry.rs), [version ordering](src/resolver/versions.rs) and [compat parsing](src/resolver/compat.rs). The writer must preserve source identity, pins, dependencies, weakdeps/extensions and workspace relationships.

**Done when** fixed Julia/Pkg and registry inputs agree on the expected UUIDs, versions and trees for reference cases. Cover same-name/different-UUID packages, optional weak dependencies, activated extensions, path declaration changes, Git, pins, workspace and unsatisfiable cases with a conflict chain. Preview may cache solver metadata. It writes no project files, locks, package sources or Artifacts. Repeated lock on a current graph keeps original bytes. Julia loads from the result and Pkg reads and restores a copy. Serialize competing writers and inject interruption during lock replacement. A retry must yield a complete Manifest for the current project.

### C. Update selected packages and retire the prototype solver

[The public commands now use resolvo](https://github.com/VANvonZHANG/rgv/pull/91). [C7](https://github.com/VANvonZHANG/rgv/pull/93) determines the scope of a named update by UUID and required edges in the current Manifest. `update NAME` can upgrade the target and its indirect dependencies while preserving other direct dependencies and pins. `update` considers all eligible packages. Users can review changes before installing.

Keep the [preview](tests/resolve.py) and [public workflow](tests/workflow.py) regressions. Check renames, shared indirect dependencies, pins and conflicts. Failed updates leave the previous lock usable. Test recovery from an offline miss, migration diagnostics for retired flags and absence of legacy caches.

### D. Manage Julia runtimes

**Goal.** Start on Linux x86-64 with glibc and only RGV installed. Run the existing [Zstd project](zstd-smoke/README.md) with official Julia 1.12.7. Keep support for external Julia and Juliaup. The existing Manifest 2.0 covers this acceptance test. Writing Manifest 2.1 still uses Julia 1.13.

| Mode | Julia source | Dependencies and locks |
| --- | --- | --- |
| Standalone | Explicit executable, installed Juliaup channel, system Julia or an official release cached by RGV | `Project.toml` and the selected Manifest. No Pixi or Conda required. |
| Pixi | Named environment installed and activated by Pixi | RGV reads the Julia project and Manifest. Pixi owns Conda declarations, `pixi.lock` and the prefix. |

Neither mode introduces `rgv.lock`. The Manifest's Julia version can guide release selection. Verify the official archive digest for the target platform separately. Pixi locks Conda builds. [Runtime ownership and selection](docs/native-design.md#runtime-ownership)

| Delivery | Requires | Independently testable result |
| --- | --- | --- |
| D1. Select Julia consistently | Ready now | Put Julia A on `PATH`. Select Julia B via `--julia` or `--channel`. Check the actual executable, version, stdlibs and Manifest across strict restore, warm-up and execution. Fail on a missing or incompatible explicit target without switching or downloading. |
| D2. Install official Julia | D1 | Without a local Julia, fetch the official archive for the selected release and platform. Verify SHA-256, extract and check the runtime. Tampering, target mismatch or interruption leaves no partial install visible. Retry successfully. |
| D3. Share multiple versions | D2 | Two projects reuse one release without a second download. Install a second version alongside it and switch projects correctly. Concurrent requests publish one complete installation. |
| D4. Pin releases and reuse offline | D3 | Pin an exact release. Disconnect and reuse a verified installation or rebuild it from a cached archive. Report missing or damaged inputs and incompatible constraints without substituting versions. |
| D5. Run from a clean machine | D4 | Start with empty caches, obtain Julia online and restore the locked project. Move the project, clear the installation and depot, and keep only the prepared archive, verification metadata and Julia object cache. Rebuild offline with each strict command and run the same script. |

**Acceptance.** For D5 remove Julia, Pixi and Conda from `PATH`. Verify `sync --locked`, `instantiate --locked` and `run` use the same release. The loaded `libzstd` and executable come from the native Artifact, the version function returns 10507 and all 256 bytes round-trip. Record zero offline requests and byte-identical project files.

**Transition.** Today's [`rgv provision`](src/resolver/provision.rs) uses Rattler to install Conda Julia into `.rgv/env/`. Keep the command and its [regressions](tests/provision.rs) until D5 passes, then evaluate migration and retirement. Keep useful download, verification and cache components. Pause work on standalone Conda solving, lock generation and refresh.

### E. Integrate directly with Pixi

| Delivery | Requires | Independently testable result |
| --- | --- | --- |
| E1. Identify Pixi's runtime | D1 | Locate Julia in the activated named environment with a competing system Julia available. Verify the path belongs to the environment and fail when a matching Julia is missing. |
| E2. Ship a task template | E1 | Provide a reproducible Pixi workspace and specify how it obtains RGV. Restore and run Zstd in a Julia subproject. Forward arguments and exit status. |
| E3. Test both locks together | E2 | Pixi installs from its lock and RGV restores from the Manifest. Pass section 4's read-only prefix checks. Make each lock stale separately and observe the owning tool's error. |
| E4. Reuse binaries optionally | E3 | Keep the JLL wrapper. Try overrides only for verified Pixi builds. Test native and mapped Zstd separately, checking the library, `zstd`, `zstdmt`, versions and round trips. A cold mapped restore makes no request for the original Artifact. |
| E5. Evaluate deeper integration | E3 | Document gaps in the task template before deciding on `pixi-rgv` or a plugin. Demonstrate any benefit on the same project and retain the task entry point. |

**Ownership.** Declare Conda requirements only in the Pixi workspace. RGV neither installs into the Pixi prefix nor collects a second set of Conda constraints from Julia dependencies. Existing JLLs use native Artifacts by default. Matching names, files or versions alone cannot establish compatibility. [Binary reuse criteria](docs/native-design.md#native-libraries-and-jlls)

### F. Warm with Julia and remove Pkg from production

Warm-up needs an installed environment. Pkg removal requires the core paths in A–D, plain native restore and E1–E3. E4 and E5 do not block Pkg removal.

Users can run directly or warm explicitly with `precompile --jobs N`. Reuse [process and exit-code handling](src/main.rs) and the [StaticArrays assertions](profiles/precompile/StaticArrays/smoke.jl). Rust schedules package identities, applicable extensions and required build steps. The target Julia produces and validates compiled caches. Test module initialization, triggered extensions, failed builds, precompile failures and invalidation after source or compile-time preferences change.

**Exit test.** Prepare one project with only Project and a fixed registry snapshot, and another with an existing lock. Seed the required objects, disconnect the network, use an empty first writable depot and cover both standalone and Pixi. Solve or read the lock, install, precompile and run real assertions. For fixtures that do not themselves depend on Pkg, trace child arguments and module loads in every managed Julia helper, including at startup and exit. Inject a conflict, damaged object and unsupported hook. Each must return its native failure without invoking Pkg. Remove production Pkg instantiate/precompile calls and fallback switches. Rerun against the release binary. Independent Pkg comparison tests can remain. Report package-authored imports separately from rgv's own calls.

## 4. Filesystem and lock acceptance tests

Use isolated project roots, a fresh first writable depot and explicitly named caches. The proposed lookup order is ordered depots, verified tree cache, then network. Choose the object-cache root from an explicit `--cache-dir`, then `RGV_CACHE_DIR`, then a cache path supplied by the Pixi integration, then the platform default. An ordinary Pixi task can pass the root explicitly. Cache objects and depot installs each publish on their destination filesystem. Portable locks contain selections, digests and relative references. Prefix paths, depot paths, generated absolute overrides and compiled images are local installation state. [Path and lock contracts](docs/native-design.md)

| Test | Passing observation | Reuse or add |
| --- | --- | --- |
| Empty depot and offline recovery | A restores online with empty cache/depot. Move Project and Manifest to B, give B only the object cache and a fresh depot, block network. Check zero requests, same trees and successful execution. Remove the download cache and rerun both installed projects. With a required object missing and an empty depot, report its UUID or Artifact tree. | Repeat the [native mirror test](src/resolver/install/tests/mirror.rs) through the strict commands. The [JSON report](profiles/2026-12-10/report.md) covers source prefetch. |
| Shared sources | A and B use separate first depots and a read-only shared depot. The same locked UUID/tree gives the same `pathof` in two processes. Put a different tree in B's lock and check a different slug while A retains its path and lock. | Add two real trees and projects. Use pre-generated locks for the first release and a directed update after C. [Earlier sharing probe](docs/native-design.md#observations-used-to-design-acceptance-tests) |
| Relative path dependency | Move the project together with sibling `../LocalPkg`. Start from another directory, check `pathof` and observe a source edit in a fresh process. Missing paths name the dependency. Changing its declared dependencies makes strict restore fail until the lock is refreshed. | Reuse the locked [path](tests/locked_paths.py), [pinned Git](tests/locked_git.py) and [workspace](tests/locked_workspace.py) cases. Test fresh resolution of these sources separately. |
| Artifact platform and integrity | Check the Linux/glibc tree and actual handle first. Add another target for the same Artifact name, compare selections against Julia and load on each claimed runner. Missing matches identify target tags. Corrupt an archive, executable bit or link target. Concurrent and interrupted installs publish only complete verified trees and permit retry. | Run on each additional target before claiming support. Keep [integrity and retry checks](src/resolver/install/tests/artifacts.rs) and exercise concurrent installs across filesystems. [Linux reference](docs/native-design.md#observations-used-to-design-acceptance-tests) |
| Strict lock preservation | Provide ordinary and versioned Manifests selecting different trees, then try the ordinary one alone. Compare selection with target Julia. Save Project and every applicable lock and compare bytes with `cmp` after both strict commands. Missing required locks, changed compat or an incompatible runtime fail before solving, writing locks or placing packages. | Extend [selection tests](tests/resolve.py) and [real Manifest](profiles/precompile/StaticArrays/Manifest.toml) with two distinct trees and drift cases. |
| Pixi prefix ownership | Run `pixi install --locked`. Snapshot `pixi.lock`, prefix file list and digests including `conda-meta/`. Use `pixi run --as-is` for the rgv task. Check `Sys.BINDIR`, active project, actual library and exit status. Repeat with read-only, named and relocated prefixes and a different task directory. Only Pixi installs into its prefix. | Add a replayable task and cold-cache test. [Warm Linux probe](docs/native-design.md#observations-used-to-design-acceptance-tests) |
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
