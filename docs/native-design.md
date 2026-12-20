# Native package management in RGV for Julia

This is the design for the Rust implementation. The [current architecture](architecture.md) describes the commands that work today. An installation has three independent inputs: the Julia project and its selected Manifest, the Julia executable and target platform, and an ordered list of depots. Resolve those inputs once and pass the same values to installation, precompilation and execution. This matters in a Pixi workspace where the Julia project can be in a subdirectory and the prefix can live outside the checkout.

## Commands and locks

| Target command | Reads and writes | Result |
| --- | --- | --- |
| `resolve` | Read Project, the applicable Manifest and candidate metadata. | Print proposed changes or a conflict. No project, lock or installation writes. |
| `lock` | Reuse compatible locked versions. Write the selected native Manifest if needed. | Preserve the bytes of a current Manifest. Changes require revalidation of any runtime binding. |
| `provision` in standalone mode | Explicitly prepare the runtime for an existing Manifest. Strict replay uses the saved Conda records. | Install Julia into `.rgv/env/`. Only creation or explicit refresh may publish a runtime lock. |
| `update [name]` | Prefer newer compatible versions within pin and source constraints. For a named update, follow required edges by UUID in the current Manifest. Allow the target and its indirect dependencies to move. Keep all other direct dependencies and pins fixed. | Write the lock for review. Installation is a separate operation. |
| `instantiate`, `sync` | Share one restore implementation. When the Julia Manifest is missing or stale, call the same logic as `lock`. | Install the selected trees. |
| Either restore command with `--locked` | Validate the selected Manifest, project inputs, target and any required runtime or mapping lock before installation. | Consume existing locks. A missing lock or input drift fails without solving or rewriting. |
| `precompile`, `run` | Use the selected executable, project and ordered depots. | Julia warms caches on request and executes the user's script. |

## Runtime ownership

The [roadmap](../ROADMAP.md#d-rebuild-the-standalone-runtime-from-a-lock) proposes one place to declare dependencies in a standalone Julia project. Authors keep their Julia dependencies in `Project.toml`. A project that calls an external tool directly can add a Conda requirement there. An application using a Julia package such as [CodecZstd](https://github.com/JuliaIO/CodecZstd.jl/blob/master/Project.toml) only declares that package. Its author already declared `Zstd_jll`.

| Runtime selection | Authoritative records | Write boundary |
| --- | --- | --- |
| External executable | Julia's selected Manifest | Use the supplied Julia. No Conda lock required. |
| RGV standalone | Same Manifest plus generated `rgv.lock` | RGV manages the runtime lock and `.rgv/env/`. Commit the lock with the Manifest. |
| Pixi task | Same Manifest plus `pixi.lock` for the named environment | Pixi installs and activates. RGV reads its Julia and checks required products. Missing dependencies go back to the workspace owner. |

Select the owner before trying to find Julia. Preserve explicit external selection for existing projects. Enter standalone replay explicitly so a missing lock cannot silently select a Julia on `PATH`. A Pixi task supplies the environment and project separately. Reject conflicting selections. Carry the result through restore, warm-up and execution.

**Why separate the generated records?** The [Julia Manifest](https://pkgdocs.julialang.org/v1/toml-files/#Manifest.toml) records the Julia version used to create it. RGV uses that release as a provisioning input. Several Conda builds can satisfy it. The [provisioning tests](../tests/provision.rs) require unchanged Julia files. A generated companion lock preserves that contract and avoids duplicating Julia's dependency graph. The [current installer](../src/resolver/provision.rs) still solves on each invocation.

**Alternatives considered**

- A single extended Manifest, possibly selected via `manifest = "rgv.lock"`, would remove the cross-file binding. Reading an extension does not establish that writers maintain its meaning. Before adopting it, test Pkg and RGV across Manifest 2.0 and 2.1, including add/remove, update, regeneration, version-specific selection and strict replay after edits. The [current renderer](../src/resolver/manifest/render.rs) generates 2.1 from Julia metadata. It would need explicit extension support.
- [Pixi's Rust workflow](https://pixi.prefix.dev/latest/tutorials/rust/) lets Cargo manage crates. [Pixi's Python integration](https://pixi.prefix.dev/latest/concepts/conda_pypi/) instead embeds uv to resolve PyPI dependencies alongside Conda and [locks both in Pixi](https://pixi.prefix.dev/latest/switching_from/uv/). Keep Julia's native reader and writer as in the Cargo workflow. Reusing `rattler_lock` alone gives RGV no authority to update a Pixi workspace, its platforms or its other environments.

## Standalone replay

D1 starts with the [provisioning fixture](../tests/provision.rs) on Linux x86-64. Read the existing Julia 1.12.7 Manifest without requiring an installed Julia. Native Julia lock generation currently targets 1.13. Keep the two workflows independently testable.

1. **Capture.** Select the Manifest and check the project hash. Solve once using the existing Rattler gateway and host virtual packages. Record the relative Manifest path and digest, exact Julia release, target, ordered channels and required host constraints. Store a versioned Rattler solution covering every platform-specific and `noarch` package, including name, version, build, source URL and checksum. Keep machine paths out of the lock.
2. **Publish.** Verify the installed Julia executable, version and stdlibs. Serialize writers, recheck inputs and atomically replace the runtime lock. A failed solve, changed input or interrupted write must leave the previous lock intact. Test that a retry succeeds.
3. **Replay.** Validate the binding, host compatibility, format and record completeness before touching the prefix. Feed verified locked records to the installer without repodata or a solver. In a controlled mirror, add a newer eligible build and deny index access. Assert zero solver calls even with cached indexes. Compare installed `conda-meta` identities to the lock, check the actual Julia path and run the computation. Repeat with the versioned Manifest and test explicit Manifest selection.
4. **Disconnect.** D2 needs the Rattler package cache even when the lock is present. D5 also needs Julia source and Artifact objects. Test each missing or corrupt input separately with fresh destinations. Deny the network externally and count attempted requests. Keep strict input files byte-identical and report which object must be replenished.

**Direct requirements and refresh.** D3 initially reads only the root project. One proposed spelling is `[tool.rgv.dependencies]` with `jq = "1.7.*"`. Verify Pkg round trips before freezing the syntax. Include these requirements and channel policy in runtime validation independently of Julia's `project_hash`. D4 may rebind a changed Manifest on explicit refresh after checking the same release, runtime requirements, channels, platform and host compatibility. Reuse the locked builds when those inputs match. Otherwise solve the changed requirements and report conflicting constraints or unavailable builds. Strict replay always rejects drift.

## Native libraries and JLLs

[Julia Artifacts](https://pkgdocs.julialang.org/v1/artifacts/) already let a pinned wrapper select its binary for each platform. A Conda package can independently bring in the same library. Two copies on disk do not establish which one a process loaded. Check the actual handle as the [Zstd smoke test](../zstd-smoke/smoke.jl) does. Keep native Artifacts as the default.

**Direct use (E2).** A new package can experiment with declaring a Conda dependency and locating its library in the selected environment. This needs a portable lookup API and tests for loading the exact product. A declaration alone cannot redirect existing Julia code that imports a JLL. Collect requirements from verified sources of selected Julia packages, resolve their intersection in standalone mode and lock the result. Test a shared library and an incompatible pair. Recheck these inputs before reusing a runtime binding. Document a fallback or an explicit RGV requirement for Pkg users. [CondaPkg.jl](https://github.com/JuliaPy/CondaPkg.jl) offers a precedent for package-level declarations.

**Existing JLLs (E3).** First look for candidates in an already locked environment. The [Linux Zstd wrapper](https://github.com/JuliaBinaryWrappers/Zstd_jll.jl/blob/Zstd-v1.5.7%2B1/src/wrappers/x86_64-linux-gnu.jl) needs `lib/libzstd.so`, `bin/zstd` and `bin/zstdmt`. Compare those products with the installed Conda file inventory. Upstream source, version and filenames narrow the search. Require build-specific checks for ABI, symbols, variants, executable behavior and the actual loaded paths. No global hand-maintained name table is needed for this experiment.

Keep the native choice unless a verified mapping is selected at lock time. Bind the wrapper UUID, version and tree, Artifact name, platform and products to the exact Conda build and checksum. In standalone mode store the binding with the runtime. Only an explicitly mapped Pixi project needs a small `rgv.lock` binding both lock digests and its named environment. Reference the exact build already locked by Pixi. Generate local [Artifact overrides](https://pkgdocs.julialang.org/v1/artifacts/#Overriding-artifact-locations) in a dedicated first depot. Never commit absolute paths. A required mapping that no longer matches fails strict replay, even if native downloads are available.

## Installing and running

1. Select the Manifest for the target Julia version, including the applicable versioned filename. Validate the Julia-compatible project hash and the dependency graph by UUID. Keep relative development paths relative to their owning project or Manifest when moving a checkout.
2. For a registered source, request `/package/<uuid>/<tree>` when needed. Verify the unpacked Git tree, including executable bits and symbolic links. Compute Julia's slug from UUID and tree. Publish into `packages/<name>/<slug>/` in the first writable depot. Projects sharing a matching tree can use the same source location.
3. Read each package's `Artifacts.toml`. Match OS, architecture, libc and applicable ABI or additional tags against the target Julia platform. For an eager native Artifact, try the package server's `/artifact/<tree>` or a declared mirror. Verify the download SHA-256 when using that download record and the Git tree after extraction. Publish into `artifacts/<tree>/`. Offline workflows must first materialize the lazy objects their workloads use. Identify unsupported platform hooks and builds by package.
4. Search ordered depots, then verified objects, then the network. Store raw registry snapshots under `registries-v1/<registry-uuid>/<tree>/` and verified trees under `trees-v1/<tree>/` in rgv's cache. Serialize publishers for a given object, verify in a temporary directory on the destination filesystem, and publish atomically. Reflink or copy to the depot so removing the download cache leaves installed projects runnable. A trusted shared depot can instead be a read-only search path.
5. Start Julia with the chosen project and load path. Julia validates its own compiled caches and can rebuild them in the writable depot. For a verified binary mapping, generate `artifacts/Overrides.toml` in a project-specific first depot. Check library symbols, the resolved library path and companion executables before accepting the mapped product.

**Solver and runtime interfaces.** Julia candidate identity is a UUID. A provider for generic resolvo supplies Julia versions (including JLL build numbers), stdlibs from the target runtime, compat predicates, weak dependencies and a preserve/update policy. The Julia provider consumes General or private Julia registry snapshots. On the Conda side, use Rattler's repodata gateway for channel queries including noarch, virtual packages for host constraints, `rattler_solve` for Conda records, and its cache, package streaming and installer crates for the standalone prefix. Pixi supplies the already activated environment in its mode. Both feed the same native Julia restorer.

## Observations used to design acceptance tests

These historical Linux probes supplied expected values. Their complete project inputs and harnesses still need to be added for repeatable native-installer tests. The [registry trials](../profiles/README.md) and [StaticArrays replay](../profiles/precompile/README.md) already have in-repository materials.

| Probe | Observation | What to reproduce |
| --- | --- | --- |
| Native Zstd, Linux x86-64/glibc, Julia 1.12.7, `Zstd_jll 1.5.7+1` | The wrapper loaded `artifacts/4db1e58d71ac6bbb35ecc832033264c630d5d3b3/lib/libzstd.so.1.5.7`. `ZSTD_versionNumber()` returned `10507`. | Restore the locked wrapper and Artifact into a fresh depot, check the actual library handle in Julia, then compress and decompress known bytes. |
| Manual Conda override, same Julia and wrapper | With a prepared prefix and a project-local override, Julia loaded `<prefix>/lib/libzstd.so.1.6.0` and returned `10600`. The packaged tools round-tripped 900 bytes with Pkg offline. | Start with an empty depot, verify the pinned build and required products, and record zero requests for the mapped native Artifact. |
| Shared source and relocation, Julia 1.12.7 | Two projects using the same local Git package returned the same `pathof(DepotDemo)` in a shared depot. In a separate relocation trial, two different depots restored the same registered source slug, returned 42 and retained identical Manifest bytes. | Run A and B in distinct processes. Check both the shared-tree case and independent restoration after moving the project and cache. |
| Pixi task, Linux, Conda Julia 1.13.4 | With an existing Conda cache and warmed Julia depot, the task used the environment's Julia, passed a CodecZstd round trip and preserved Project, Manifest and `pixi.lock` digests. The missing-Manifest control failed. | Add cold-cache, named-environment and relocated-prefix tests. Assert the prefix is read-only to rgv. |
