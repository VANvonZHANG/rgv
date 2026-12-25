# RGV for Julia architecture

## Runtime and project files

The [CLI](../src/main.rs) accepts a Julia executable or finds one on `PATH`. For a Juliaup launcher, the [runtime reader](../src/resolver/runtime.rs) resolves the installed channel from `juliaup.json`. It reads the selected installation's version header and standard library projects. All commands that need a Julia process start that installation directly. Channels with extra launch arguments require an explicit path to the Julia executable.

In standalone mode, a workspace can [pin an exact release](../README.md#pin-julia-for-a-standalone-project). Implicit selection checks the pin against workspace constraints and the selected Manifest. A matching Julia on `PATH` takes precedence. On Linux x86-64 with glibc, RGV can also select a unique installation from its trusted official cache. Without a pin, cache lookup requires both an absent Julia on `PATH` and an unambiguous Manifest. RGV checks the runtime metadata and project lock locally. It never switches to a cached release after a failed explicit selection or a broken Juliaup configuration.

The [resolver](../src/resolver/environment.rs) reads `Project.toml` and the applicable Manifest to collect direct dependencies, locked versions and compatibility constraints. `precompile` and `run` check the workspace's Julia compatibility constraints before launch. A script can run without a Manifest. When a private build exists, `precompile` and `run` use the selected Julia version to find the matching Manifest and prepend its build depot.

[Precompilation](../src/resolver/precompile.rs) uses the shared lock to select packages by UUID. It verifies installed sources and eager Artifacts before handing the active member to the [Julia adapter](../src/resolver/precompile.jl). The adapter compares Julia's project, Manifest and depot order with Rust's selection. It calls `Base.Precompilation.precompilepkgs` with strict errors and per-package timing. Base owns cache locks, scheduling and invalidation. The command checks the subprocess exit status and a completion message because a launcher can exit successfully without running the batch.

Build and Artifact selector receipts live in the writable depot. They include digests of script inputs, platform data and environment values. RGV checks the selected trees and the contents of built package trees, including generated files at the package root. Local build checks skip Git metadata and nested Julia depots. A receipt cannot describe every external file or service an arbitrary script accesses.

[`rgv julia install [VERSION]`](../src/resolver/runtime/official.rs) accepts an exact version without a project. If the user omits the version, RGV uses the workspace pin or selects one exact `julia_version` from the workspace's applicable Manifests. It checks Julia compatibility and lock freshness before contacting the release index. Project commands never trigger this download.

With `julia install --offline`, RGV checks the installed runtime before returning its path. It skips the release index and creates no HTTP client. It trusts the local cache and reports the archive digest recorded in the installation path. Only a missing installation permits reconstruction. RGV selects one retained digest for the requested release and host. The installer locks that destination, checks for a concurrent publication and verifies the saved archive against the retained metadata. It extracts from the same open file and uses the usual staged runtime checks and atomic publication.

Online on Linux x86-64 with glibc, the installer selects the archive from Julia's official index and verifies its size and SHA-256 before extraction. It checks the staged version header and starts Julia with an isolated load path to verify the version, platform, executable directory and bundled TOML directory. If a lock selected the release, RGV also checks it against the staged standard libraries. RGV publishes the checked directory under `julia-v1/<version>/<triplet>/<sha256>` in its cache and prints the executable path for `--julia`.

With `--keep-archive`, the installer publishes the verified archive and selected release record together under `julia-archives-v1/<version>/<triplet>/<sha256>`. The installation and archive share a destination lock for that digest. Readers recheck retained bytes before reuse. The cache must be writable only by trusted users.

[`rgv provision`](../src/resolver/provision.rs) selects the Julia 1.12 Manifest and checks the project hash before it contacts conda-forge. Rattler queries linux-64 and noarch, solves against the host virtual packages, and installs into `.rgv/env/`. RGV reads the resulting Julia distribution with the same runtime reader as `resolve`. The [locked reader](../src/resolver/environment/locked.rs) uses its standard libraries to distinguish bundled packages from registered trees. Pass `--julia` to use the provisioned executable with other commands.

## Native restores

`sync` and `instantiate` use the runtime reader and validate the selected Manifest before they call the [Rust installer](../src/resolver/install.rs). A current lock skips registry lookup and dependency resolution. With `--locked`, a missing or stale Manifest stops both commands. The installer checks the ordered depots first, then the cache, then the package server. It verifies each source tree before it reads the package's Artifact declarations. Only verified trees enter the first writable depot. A native error ends the restore.

For ordinary restore, a missing Manifest triggers the same solve as `lock`. RGV publishes the validated lock before installation so a retry can reuse it. If the project hash changes, the writer validates the old graph against the registry and prepares a replacement. RGV installs from the validated replacement before publishing it. The publisher rechecks the inputs to avoid overwriting concurrent edits. Other validation errors stop the restore.

## Resolve and write

The [resolvo provider](../src/resolver/resolvo.rs) identifies packages by UUID. It orders versions, including numeric JLL builds, from the [registry](../src/resolver/registry.rs). It skips yanked releases and constrains a weak dependency only when the graph includes it. The project, Julia runtime and pinned versions limit the choices in every mode.

- `resolve` reports the proposed selection relative to the current Manifest. It never invokes the writer or installer.
- `lock` reuses a current Manifest. For a changed project it first tries the locked selections. After a conflict it treats ordinary versions as preferences and keeps pins fixed.
- `update NAME` tries compatible releases of a direct dependency from newest to oldest. It relaxes ordinary locks implicated in a conflict. A metadata error stops the solve.
- `update` drops ordinary version preferences for the solve and compares the result with the original selections. Both update modes require a current lock.

The [Manifest writer](../src/resolver/manifest.rs) reads verified package metadata for weak dependencies and extensions. The locked reader and writer share the format selection. Julia 1.12 uses Manifest 2.0. Julia 1.13 uses 2.1, which also records registry references. The reader validates the rendered bytes before publication. The [publisher](../src/resolver/manifest/publish.rs) locks the destination directory and checks the input files again before it replaces the selected Manifest. The `lock` and `update` commands stop after publication. Ordinary restore includes installation.

## Registry and source caches

The [snapshot reader](../src/resolver/registry/snapshot.rs) verifies the Git tree and the registry UUID before publishing a snapshot under `registries-v1/<uuid>/<tree>/`. It checks cached contents again on reuse. A missing or damaged snapshot fails offline. An online retry can refill it. Writers stage downloads separately and serialize publication for each destination.

The [tree store](../src/resolver/install.rs) keeps downloaded archives in `downloads/` and verified source trees in `trees/<tree>/`. A writer can inspect a source tree here without installing it into a Julia depot. Only a restore needs to select Artifacts or run explicitly permitted package hooks.

## Dependencies

| Component | Purpose |
| --- | --- |
| Rust, Cargo and Clap | Build the CLI and parse arguments |
| Rattler and Tokio | Install Julia and cache package downloads |
| resolvo | Solve Julia version constraints and explain conflicts |
| Serde, toml, serde_json, regex and uuid | Read project, registry and runtime metadata |
| gix-hash and gix-object | Identify and verify Git trees |
| rustix and tempfile | Stage and publish files safely on Linux |
| Julia and Juliaup | Select a runtime, run scripts and precompile through Julia Base |
| Python 3 | Run CLI checks and compare results with Julia Pkg |

[Cargo.lock](../Cargo.lock) records the resolved dependencies. The [historical reports](../profiles/README.md) document the retired solver and caches.
