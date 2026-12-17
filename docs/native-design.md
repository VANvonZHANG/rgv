# Native package management in RGV for Julia

This is the design for the Rust implementation. The [current architecture](architecture.md) describes the commands that work today. An installation has three independent inputs: the Julia project and its selected Manifest, the Julia executable and target platform, and an ordered list of depots. Resolve those inputs once and pass the same values to installation, precompilation and execution. This matters in a Pixi workspace where the Julia project can be in a subdirectory and the prefix can live outside the checkout.

## Commands and locks

| Target command | Reads and writes | Result |
| --- | --- | --- |
| `resolve` | Read Project, the applicable Manifest and candidate metadata. | Print proposed changes or a conflict. No project, lock or installation writes. |
| `lock` | Reuse compatible locked versions. Write the selected native Manifest if needed and refresh any required additional bindings. | A pure Julia project can commit this Manifest. An already current lock keeps its bytes. |
| `update [name]` | Prefer newer compatible versions within pin and source constraints. For a named update, follow required edges by UUID in the current Manifest. Allow the target and its indirect dependencies to move. Keep all other direct dependencies and pins fixed. | Write the lock for review. Installation is a separate operation. |
| `instantiate`, `sync` | Share one restore implementation. When the lock is missing or stale, call the same logic as `lock`. | Install the selected trees. |
| Either restore command with `--locked` | Validate the selected Manifest, project inputs, target and any required runtime or mapping lock before installation. | Consume existing locks. A missing lock or input drift fails without solving or rewriting. |
| `precompile`, `run` | Use the selected executable, project and ordered depots. | Julia warms caches on request and executes the user's script. |

**Lock ownership.** An external Julia and native Artifacts need only Project and Manifest. In standalone mode, a project that also locks a Conda runtime records the platform, exact builds, URLs and checksums in a versioned Rattler lock model inside `rgv.lock`, bound to the selected Manifest by path and digest. In a Pixi environment, Pixi owns `pixi.lock` and the prefix. Manifest plus `pixi.lock` suffice for ordinary native Artifacts. If the project requires a JLL to use a particular Conda product, a small `rgv.lock` binds both lock digests, the named environment and the per-platform mapping. Refer to the build already locked by Pixi. Generate machine-specific absolute paths during restore.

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
