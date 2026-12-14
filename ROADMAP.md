# RGV for Julia development roadmap

[简体中文](ROADMAP.zh-CN.md)

**Current status.** All five installation tasks in section 5 have merged into `main`. Projects with a matching Manifest can use the Rust installer through `rgv sync --locked` or `rgv instantiate --locked`. Section 2 shows a cold install and offline rebuild with Zstd. Section 4 lists the checks and their limits.

**Next.** Start milestone A with relative path dependencies. Developers should be able to move an application and a sibling package together, restore offline and run edited sources in place.

The [prototype architecture](docs/architecture.md) documents the CLI. The [native design](docs/native-design.md) covers planned commands, storage and runtime ownership.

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

**Verified scope.** Linux x86-64/glibc with external Julia 1.12.7, `Zstd_jll 1.5.7+1`, its locked registry dependencies and the bundled stdlibs. The installer reads a Pkg-generated v2 Manifest, preferring `Manifest-v1.12.toml` over `Manifest.toml`. It handles registered sources and statically declared eager Artifacts. Development paths, Git, workspaces, platform selection scripts, builds, lazy Artifacts and overrides belong to milestone A.

Both `--locked` commands return native errors directly. Plain `sync` still calls `Pkg.instantiate()`. For now, `instantiate` requires `--locked`.

**Reference fixture.** [zstd-smoke](zstd-smoke/README.md) pins the Julia build, registry snapshot, Manifest and archive digests. Its replay script uses Pkg as the reference installer. Use the same [object inventory](zstd-smoke/objects.sha256) and [load assertions](zstd-smoke/smoke.jl) to check the Rust installer.

**Native restore.** The [mirror test](src/resolver/install/tests/mirror.rs) fetches three package sources and the selected Zstd Artifact once each. It reuses a read-only depot and rebuilds an empty depot offline after deleting the archives. With the cache removed, Julia 1.12.7 loads the expected library in both depots, reports version 10507 and round-trips all 256 byte values. The test compares musl selection with Julia but runs the binary only on glibc.

| Step | Implementation for the first release |
| --- | --- |
| Fetch | Use `rattler_networking` with `OfflineMiddleware` for offline runs and `rattler_digest` for declared SHA-256 checks. Use `rattler_build_source_cache` for raw downloads from extensionless package-server URLs (tested with 0.1.18 on Rust 1.92). Keep its URL cache separate from verified trees keyed by Git tree hash. |
| Extract and verify | Request the raw archive with an explicit `UrlSource.file_name`. Automatic extraction stripped a sole top-level directory in a test archive. Preserve that directory with `flate2` and `tar` for gzip inputs. Walk the tree using Julia's file modes and symlink rules and use `gix-object` for Git encoding and hashing. On a tree mismatch, discard the bad cached archive so an online retry can fetch fresh bytes. |
| Publish | `rattler_package_streaming::fs::extract` rejected the extensionless archive and `rattler_cache` validation required Conda metadata. Use `rattler::install::link_file` with per-file entries under a temporary prefix on the destination filesystem. Verify and atomically rename only its payload into the depot. The probe copied 97 files and recreated eight symlinks per depot, keeping `conda-meta` outside the Julia tree. |

**Replay.** Run in [zstd-smoke](zstd-smoke/) with `JULIA_BIN` pointing to Julia 1.12.7 and `rgv` on `PATH`. The first install needs a reachable package server. The second uses the same cache and a fresh depot.

```sh
work=$(mktemp -d)
export RGV_CACHE_DIR="$work/cache"
sha256sum Project.toml Manifest.toml > "$work/inputs.sha256"
rgv --project . --julia "$JULIA_BIN" --depot "$work/depot" sync --locked
rgv --project . --julia "$JULIA_BIN" --depot "$work/depot" run smoke.jl
rgv --project . --julia "$JULIA_BIN" --depot "$work/offline" instantiate --locked --offline
rgv --project . --julia "$JULIA_BIN" --depot "$work/offline" run smoke.jl
sha256sum -c "$work/inputs.sha256"
```

- Rust validates the selected Manifest, dependency closure, identities and Pkg-compatible project hash before installing. The trace shows no registry query, solve, lock write or Pkg subprocess.
- On disk, registered sources are under `packages/<name>/<slug>/`. Derive the slug from UUID and Git tree using Julia's rules. Verify the unpacked tree from `/package/<uuid>/<tree>`. Read the installed `Artifacts.toml`, select the target entry and verify the tree from `/artifact/<tree>` or a declared mirror. When using a declared download, also verify that archive's SHA-256.
- In a fresh Julia process, assert that `pathof(Zstd_jll)` points inside the locked source directory and that `realpath(Libdl.dlpath(Zstd_jll.libzstd_handle))` is inside the depot's `artifacts/4db1e58d71ac6bbb35ecc832033264c630d5d3b3/`. Assert `ccall((:ZSTD_versionNumber, Zstd_jll.libzstd), Cuint, ()) == 10507`. Round-trip known bytes through the packaged zstd executable and compare the result byte for byte.
- `instantiate --locked --offline` rebuilds the second depot from cache with the same result. Both commands preserve the input bytes and require no `rgv.lock`. Restore skips warm-up. Julia can populate `compiled/v1.12/` on first load.

## 3. Milestones and dependencies

Extend the sources supported by strict restore first. Registry-only lock generation, Conda locks, Pixi integration and warm-up can proceed in parallel. Production solver cutover requires lock generation in B and update policy in C. Removing Pkg also depends on both runtime modes, build handling and warm-up.

### A. Restore more Julia sources and Artifacts

**A1. Move local packages with the project.** Start with `path = "../LocalPkg"` in an existing Manifest. Resolve the path relative to the selected Manifest. Julia loads the working tree directly. Skip downloads, depot copies and content-addressed caching for that package.

- Move `App/` and its sibling `LocalPkg/` together. From another directory, point `--project` at the moved `App/` and run both `sync --locked --offline` and `instantiate --locked --offline`. Both must succeed and preserve the project files.
- Use `rgv run` to check that `pathof(LocalPkg)` points into the moved tree. Edit only the source and verify the new result in a fresh process without reinstalling.
- If the directory is missing, the name or UUID differs, or declared dependencies disagree with the lock, report the package, path and cause before installing. Strict restore never solves or rewrites the lock.

**Later in A.** Extend the [environment reader](src/resolver/environment.rs) and [installer](src/resolver/install.rs) to support pinned Git trees, workspaces, more platforms and ABI tags, selection scripts, overrides and builds. Let users prepare selected lazy Artifacts for offline use.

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

Native restore checks ordered depots, verified `trees/<git-tree-sha1>/` and cached archives in `downloads/`. Only online runs can use the network. Cache root precedence is `--cache-dir`, `RGV_CACHE_DIR`, legacy `JV_CACHE_DIR`, then the platform default. Cache and depot entries publish atomically on their respective filesystems. Absolute installation paths and compiled images stay local. See [path and lock contracts](docs/native-design.md).

| Case | Observation or acceptance criterion | Evidence and limits |
| --- | --- | --- |
| Passed · Empty depot and offline recovery | Delete downloaded archives after an online install and move the project. Both commands rebuild fresh depots from cached trees with zero requests. A missing Artifact reports its name and tree. Installed projects still run after cache removal. | [Offline tests](tests/locked_reuse.py) |
| Passed · Shared sources | Two projects with separate writable depots load the same tree from a read-only depot at the same path. A different tree can coexist with the original. | [Sharing tests](tests/locked_reuse.py) synthesize a second wrapper version and reuse the same Zstd binary. Directed updates belong to C. |
| Passed · Strict lock preservation | Test an ordinary Manifest alone and two Manifests pointing to different trees. Neither command starts Julia or changes inputs. Missing or stale locks, unsupported format or Julia version, missing dependencies and unsupported paths fail before download. | [CLI tests](tests/locked.py) |
| Passed · Integrity and retry | Reject damaged archives, mode or symlink changes and bad download digests. After an interrupted transfer, one of two competing restores waits for the destination lock. Zstd runs after recovery. | [Recovery tests](tests/locked_recovery.py) also cover cross-filesystem installation when a second filesystem is available. |
| Next · Relative path dependency | Move the project and sibling package together. Check the loaded path, live edits and diagnostics as described in A1. | The [environment reader](src/resolver/environment.rs) currently rejects path dependencies. |
| Partial · Platform selection | Linux x86-64/glibc runs the real library. For musl, only tree selection was compared with Julia. | [Mirror test](src/resolver/install/tests/mirror.rs). Load the library and verify execution on each new platform before claiming support. Report the target tags when selection fails. |
| Planned · Pixi prefix ownership | Run `pixi install --locked`. Snapshot `pixi.lock`, prefix file list and digests including `conda-meta/`. Use `pixi run --as-is` for the rgv task. Check `Sys.BINDIR`, active project, actual library and exit status. Repeat with read-only, named and relocated prefixes and a different task directory. Only Pixi installs into its prefix. | Add a replayable task and cold-cache test. [Warm Linux probe](docs/native-design.md#observations-used-to-design-acceptance-tests) |
| Experimental · Precompile reuse | Time sync, warm-up and first correct result separately. Alternate cold and warm ordering with fresh writable depots. Record Julia build, CPU target, preferences, compiler options, workers and cache writes. For cross-machine transfer, measure transport, extraction and recompilation. | Use the [StaticArrays steps](profiles/precompile/README.md) and [five paired samples](profiles/precompile/samples.csv). The recorded run used Julia 1.13.2, generic CPU target and four workers on one Linux host. |

## 5. First installation tasks

All five tasks have merged into `main`. Three PRs completed item 5.

| Task | Deliverable | Issue | Merged PR |
| --- | --- | --- | --- |
| 1 | [Zstd reference project and runtime checks](zstd-smoke/README.md) | [#1](https://github.com/VANvonZHANG/rgv/issues/1) | [#2](https://github.com/VANvonZHANG/rgv/pull/2) |
| 2 | [Manifest selection and freshness checks](src/resolver/environment/locked.rs) | [#3](https://github.com/VANvonZHANG/rgv/issues/3) | [#4](https://github.com/VANvonZHANG/rgv/pull/4) |
| 3 | [Source tree download, verification and publication](src/resolver/install.rs) | [#8](https://github.com/VANvonZHANG/rgv/issues/8) | [#9](https://github.com/VANvonZHANG/rgv/pull/9) |
| 4 | [Zstd Artifact selection and installation](src/resolver/install/artifacts.rs) | [#10](https://github.com/VANvonZHANG/rgv/issues/10) | [#11](https://github.com/VANvonZHANG/rgv/pull/11) |
| 5 | [Both locked commands use the Rust installer](tests/locked.py) | [#12](https://github.com/VANvonZHANG/rgv/issues/12) | [#15](https://github.com/VANvonZHANG/rgv/pull/15) |
| 5 | [Offline rebuilds and read-only depot reuse](tests/locked_reuse.py) | [#13](https://github.com/VANvonZHANG/rgv/issues/13) | [#16](https://github.com/VANvonZHANG/rgv/pull/16) |
| 5 | [Corruption checks, interrupted transfers and concurrent retries](tests/locked_recovery.py) | [#14](https://github.com/VANvonZHANG/rgv/issues/14) | [#17](https://github.com/VANvonZHANG/rgv/pull/17) |

## 6. Maintaining the public prototype

rgv uses the [MIT license](LICENSE). The [contribution instructions](README.md#contributing-and-license) and [Linux CI workflow](.github/workflows/ci.yml) use the same locked build and CLI checks. The [fixture notes](profiles/README.md#fixture-sources) identify third-party inputs. The replay instructions fetch the exact compressed General snapshot and verify its digest.

Keep the original source history for benchmark comparisons. The `profile-2026-12-09` tag identifies the pre-cache implementation, and `v0.1.0` identifies the original prototype snapshot. The native installer is on the main branch. Tag its release separately. Keep behavior changes with their regression tests, and submit benchmark samples with their inputs and measurement conditions.
