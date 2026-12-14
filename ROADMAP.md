# RGV for Julia development roadmap

[简体中文](ROADMAP.zh-CN.md)

Start with a project that already has a valid Julia Manifest. The first deliverable is a Rust installer that can restore that project into an empty depot and run a Julia script that uses a real Artifact. An existing lock separates mistakes in installation from mistakes in version selection. When the solver is ready, feed its output to the same installer.

Rust will manage Julia dependencies. Julia will continue to load modules, compile them and execute user code. The [prototype architecture](docs/architecture.md) documents today's CLI. The [native design](docs/native-design.md) records the intended command semantics, storage layout, runtime ownership and the observations behind the acceptance tests. All rgv command examples after the baseline describe **target behavior**.

## 1. Current baseline

| Status | What a developer can rely on | Evidence |
| --- | --- | --- |
| Implemented | Plain `sync`, `precompile` and `run` start Julia with the selected project and ordered depots. Plain sync uses Pkg with automatic precompilation disabled. Explicit warm-up calls `Pkg.precompile`. Run forwards script arguments and the exit status. | [CLI and depot setup](src/main.rs) |
| Implemented | Rust reads the Julia version and stdlibs, Project, selected Manifest and registry. PubGrub previews an addition or update, filters yanked candidates, accounts for weak dependencies and tries preserving locked versions before relaxing constraints. The reader rejects workspace projects, source overrides, paths, explicit Git sources and pins. | [Runtime](src/resolver/runtime.rs) · [Environment](src/resolver/environment.rs) · [Provider](src/resolver.rs) · [CLI checks](tests/resolve.py) |
| Implemented | The prototype reads local registry directories and archives. It caches archive metadata in SQLite by archive SHA-256 and fetches General files on demand at a pinned GitHub commit. The optional `resolve --fetch` passes UUIDs and tree hashes to a Julia/Pkg subprocess that writes source trees into the depot. | [Registry](src/resolver/registry.rs) · [SQLite](src/resolver/registry/cache.rs) · [GitHub](src/resolver/registry/github.rs) · [Subprocess](src/resolver/fetch.rs) · [Pkg helper](src/resolver/fetch.jl) |
| Implemented | On Linux x86-64, `rgv provision` installs the Julia 1.12 release recorded in the selected Manifest and checks it against the installed standard libraries. | [Rattler integration](src/resolver/provision.rs) · [CLI checks](tests/provision.rs) |
| Experiment only | On Linux x86-64 with Julia 1.13.2, the fixed StochParticles snapshot produced the same 304 non-stdlib UUID/version pairs as Pkg. A JSON trial reused four source trees offline. StaticArrays has five paired cold/warm trials with an assertion on the computed result. | [Registry report](profiles/2026-12-10/report.md) · [Replay materials](profiles/README.md) · [Precompile trials](profiles/precompile/README.md) |
| Experiment only | A Linux Zstd probe identified the library actually loaded from an Artifact and from a manually mapped Conda prefix. A separate Pixi task ran CodecZstd using a warm depot. The observations and test conditions are recorded here. The [Zstd fixture](zstd-smoke/README.md) now supplies the locked inputs for native installation. | [Reference probes](docs/native-design.md#observations-used-to-design-acceptance-tests) |
| Implemented | `sync --locked` and `instantiate --locked` restore the Zstd project in Rust on Linux x86-64 with glibc. The installer reads the verified wrapper, selects eager Artifacts and reuses verified trees offline. | [Installer](src/resolver/install.rs) · [Julia smoke test](zstd-smoke/README.md#check-the-rust-installer) |
| Planned | Julia dependency resolution with resolvo, native Manifest writes, directed updates and plain `instantiate`. Conda lock replay, Pixi integration, optional `rgv.lock` and Pkg-free warm-up also need implementation. The current crate depends on PubGrub 0.4, rusqlite and ureq. | [Cargo manifest](Cargo.toml) · [Current commands](src/main.rs) · [Target contracts](docs/native-design.md#commands-and-locks) |

**First checkout.** Follow the README to build the release binary and run the Rust and Python checks. The Python registry uses placeholder tree hashes. Use it to test selection policy. Use the [Zstd fixture](zstd-smoke/README.md#check-the-rust-installer) to check both locked commands. Ordinary development does not require the historical General archive used for the extraction benchmark. [Build and checks](README.md) · [Preview fixture](tests/resolve.py) · [Benchmark inputs](profiles/README.md)

## 2. First deliverable: restore and run Zstd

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

Agree on the runtime, platform, project root and ordered depots at the installer boundary first. After the Zstd slice, the source/solver work and the two runtime integrations can proceed in parallel. Warm-up development can start with an installed fixture. Production solver cutover requires working lock generation **and** update policy. The final Pkg exit depends on both runtime modes, build handling and warm-up.

### A. Restore more Julia sources and Artifacts

Users can move a checkout with relative dependencies, restore fixed Git trees and prepare a workload with platform hooks or lazy Artifacts for offline use. Extend the project reader and native installer with workspace roots, target ABI and extra tags, verified overrides and build scheduling. Reuse the first release's checked tree publisher and the existing [environment reader](src/resolver/environment.rs).

**Done when** the relocation and two-platform checks pass, Git restores the pinned tree, a disconnected workload finds all explicitly prepared lazy objects, and a failing build or unsupported hook names its package. Retrying a failed build must leave the source cache usable by another project.

### B. Solve Julia dependencies and write native Manifests

A Julia-only user can preview changes with `rgv resolve` and write the selected native Manifest with `rgv lock`. Preserve still-compatible locked versions. Ordinary `instantiate` and `sync` call the same lock logic if inputs drift or a lock is missing, then install. Strict restore never solves. Build against the first installer's read-back tests, adding complex sources as A lands.

Store raw General or private registry snapshots by registry UUID and tree. Supply generic resolvo with Julia UUIDs, versions including JLL build numbers, target stdlibs, compat predicates, weak dependencies and candidate ordering. Extend the existing [registry rules](src/resolver/registry.rs), [version ordering](src/resolver/versions.rs) and [compat parsing](src/resolver/compat.rs). The writer must preserve source identity, pins, dependencies, weakdeps/extensions and workspace relationships.

**Done when** fixed Julia/Pkg and registry inputs agree on the expected UUIDs, versions and trees for reference cases. Cover same-name/different-UUID packages, optional weak dependencies, activated extensions, path declaration changes, Git, pins, workspace and unsatisfiable cases with a conflict chain. Preview may cache solver metadata. It writes no project files, locks, package sources or Artifacts. Repeated lock on a current graph keeps original bytes. Julia loads from the result and Pkg reads and restores a copy. Serialize competing writers and inject interruption during lock replacement. A retry must yield a consistent set of required locks.

### C. Update selected packages and retire the prototype solver

Use B's provider and writer to implement `rgv update CoreLib` and `rgv update`. A named update prefers a newer allowed version of that package and permits necessary transitive changes. An unnamed update considers all updatable packages. Writes refresh the Manifest and applicable lock bindings. Review the diff before installing. Reuse the [policy cases](tests/resolve.py) and [comparison harness](profiles/2026-12-10/compare.py).

**Done when** a fixture with a target, coupled dependency, unrelated package and pin shows the expected differences between a directed and full update. An unsatisfiable update leaves the old lock usable. Cut over production commands and remove the PubGrub provider, dedicated SQLite archive cache, per-file GitHub cache and their exclusive dependencies in the **same change**. Update Cargo.lock and the old cache-format tests. Give users of preview flags explicit migration diagnostics, especially for `resolve --update` and the side-effecting `--fetch`. Exercise success, conflict, offline miss and retry from fresh caches. No run recreates the old cache formats.

### D. Prepare a standalone Julia runtime with Rattler

Users can already [install Julia for a project](README.md#install-julia-for-a-project). Next, lock Julia and a system package with `rattler_lock`. Rebuild `.rgv/env/` from the locked records, activate it with Rattler, and restore the Julia project. [Layer boundaries](docs/native-design.md#installing-and-running)

**Done when** the first cold install records the actual Julia executable, build and external product. Rebuild an empty prefix offline from the populated Rattler cache. Check the same exact builds, runtime path and computation. Bind the selected Manifest digest and complete per-platform Conda lock model in `rgv.lock`. Missing target records, required locks or stale channel declarations fail before install. Report incompatible or unavailable channel builds.

### E. Use a Pixi environment and verify optional binary mappings

After the first release, run the same restorer as a Pixi task. Pixi installs and activates the named environment. Pass its actual Julia executable and the separately selected project root to rgv. Extract a `pixi-rgv` entry point once the task interface is established. Explicit mappings additionally depend on A and the extra lock model. Reuse rgv's [process invocation](src/main.rs) and the [recorded Pixi task conditions](docs/native-design.md#observations-used-to-design-acceptance-tests).

**Done when** the ownership test in section 4 passes. Manifest plus `pixi.lock` suffice for the native Artifact case. For a mapped JLL, bind the two lock digests, environment, package UUID, product and platform to the locked Conda build in a small `rgv.lock`. Generate `artifacts/Overrides.toml` in the project-specific first depot. Test native and mapped Zstd loads in separate processes. Verify library path, version, companion tools, round trip and zero downloads for the mapped Artifact. Refuse an incomplete prefix, missing mapping or changed binding.

### F. Warm with Julia and remove Pkg from production

Users can run directly or warm explicitly with `precompile --jobs N`. Reuse [process and exit-code handling](src/main.rs) and the [StaticArrays assertions](profiles/precompile/StaticArrays/smoke.jl). Rust schedules package identities, applicable extensions and required build steps. The target Julia produces and validates compiled caches. Test module initialization, triggered extensions, failed builds, precompile failures and invalidation after source or compile-time preferences change.

**Exit test.** Prepare one project with only Project and a fixed registry snapshot, and another with an existing lock. Seed the required objects, disconnect the network, use an empty first writable depot and cover both standalone and Pixi. Solve or read the lock, install, precompile and run real assertions. For fixtures that do not themselves depend on Pkg, trace child arguments and module loads in every managed Julia helper, including at startup and exit. Inject a conflict, damaged object and unsupported hook. Each must return its native failure without invoking Pkg. Remove production Pkg instantiate/precompile calls, the [fetch helper](src/resolver/fetch.jl) and fallback switches. Rerun against the release binary. Independent Pkg comparison tests can remain. Report package-authored imports separately from rgv's own calls.

## 4. Filesystem and lock acceptance tests

Use isolated project roots, a fresh first writable depot and explicitly named caches. The proposed lookup order is ordered depots, verified tree cache, then network. Choose the object-cache root from an explicit `--cache-dir`, then `RGV_CACHE_DIR`, then a cache path supplied by the Pixi integration, then the platform default. An ordinary Pixi task can pass the root explicitly. Cache objects and depot installs each publish on their destination filesystem. Portable locks contain selections, digests and relative references. Prefix paths, depot paths, generated absolute overrides and compiled images are local installation state. [Path and lock contracts](docs/native-design.md)

| Test | Passing observation | Reuse or add |
| --- | --- | --- |
| Empty depot and offline recovery | A restores online with empty cache/depot. Move Project and Manifest to B, give B only the object cache and a fresh depot, block network. Check zero requests, same trees and successful execution. Remove the download cache and rerun both installed projects. With a required object missing and an empty depot, report its UUID or Artifact tree. | Repeat the [native mirror test](src/resolver/install/tests/mirror.rs) through the strict commands. The [JSON report](profiles/2026-12-10/report.md) covers source prefetch. |
| Shared sources | A and B use separate first depots and a read-only shared depot. The same locked UUID/tree gives the same `pathof` in two processes. Put a different tree in B's lock and check a different slug while A retains its path and lock. | Add two real trees and projects. Use pre-generated locks for the first release and a directed update after C. [Earlier sharing probe](docs/native-design.md#observations-used-to-design-acceptance-tests) |
| Relative path dependency | Move the project together with sibling `../LocalPkg`. Start from another directory, check `pathof` and observe a source edit in a fresh process. Missing paths name the dependency. Changing its declared dependencies makes strict restore fail until the lock is refreshed. | Add a relocatable development package, pinned Git and workspace cases. [Existing reader](src/resolver/environment.rs) |
| Artifact platform and integrity | Check the Linux/glibc tree and actual handle first. Add another target for the same Artifact name, compare selections against Julia and load on each claimed runner. Missing matches identify target tags. Corrupt an archive, executable bit or link target. Concurrent and interrupted installs publish only complete verified trees and permit retry. | Run on each additional target before claiming support. Keep [integrity and retry checks](src/resolver/install/tests/artifacts.rs) and exercise concurrent installs across filesystems. [Linux reference](docs/native-design.md#observations-used-to-design-acceptance-tests) |
| Strict lock preservation | Provide ordinary and versioned Manifests selecting different trees, then try the ordinary one alone. Compare selection with target Julia. Save Project and every applicable lock and compare bytes with `cmp` after both strict commands. Missing required locks, changed compat, wrong platform or a broken additional binding fail before solving, writing locks or placing packages. | Extend [selection tests](tests/resolve.py) and [real Manifest](profiles/precompile/StaticArrays/Manifest.toml) with two distinct trees and drift cases. |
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
