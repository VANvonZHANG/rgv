# RGV for Julia architecture

## Runtime and project files

The CLI and Julia subprocess arguments are defined in [src/main.rs](../src/main.rs). `rgv resolve` reads the Julia version header and standard library project files from a local installation. It can select an installed Juliaup channel. It then reads `Project.toml` and the applicable Manifest to collect direct dependencies, locked versions, and compatibility constraints. Rust handles this part of the command. [Runtime lookup](../src/resolver/runtime.rs) · [Project loading](../src/resolver/environment.rs)

[`rgv provision`](../src/resolver/provision.rs) selects the Julia 1.12 Manifest and checks the project hash before it contacts conda-forge. Rattler queries linux-64 and noarch, solves against the host virtual packages, and installs into `.rgv/env/`. RGV reads the resulting Julia distribution with the same runtime reader as `resolve`. The [locked reader](../src/resolver/environment/locked.rs) uses its standard libraries to distinguish bundled packages from registered trees. Other commands still take an explicit `--julia` path or use the Julia on `PATH`.

## Locked restores

`sync --locked` and `instantiate --locked` use the runtime reader and validate the selected Manifest before they call the [Rust installer](../src/resolver/install.rs). They skip registry lookup and PubGrub. The installer checks the ordered depots first, then the cache, then the package server. It verifies each source tree before it reads the package's Artifact declarations. Only verified trees enter the first writable depot. A native error ends the restore.

## Registry sources

| Source | Package index | Versions and dependencies |
| --- | --- | --- |
| Local directory | Parse its `Registry.toml` | Read each package directory as needed |
| Local archive | Unpack and prepare the index on first use. On a cache hit, load the index from SQLite by archive SHA-256 | Read raw TOML from the unpacked archive or SQLite |
| GitHub | Fetch or reuse `Registry.toml` at a pinned Git commit | Fetch metadata for the packages the resolver visits. Multiple files for one package can be fetched concurrently |

General maps package UUIDs to names and directories. A package's `Versions.toml` lists versions, yanked flags, and source tree hashes. `Deps.toml`, `Compat.toml`, and their weak-dependency counterparts provide version-specific constraints.

When preparing a local archive cache, rgv writes the TOML bytes and parsed index to a temporary SQLite database and publishes it once complete. Changes to the archive bytes produce a new cache key. The GitHub cache stores retrieved files and missing optional files by commit. In offline mode, the CLI identifies any required metadata missing from the cache. [Registry implementation](../src/resolver/registry.rs) · [SQLite cache](../src/resolver/registry/cache.rs) · [GitHub client](../src/resolver/registry/github.rs)

## Resolution and installation

`rgv` supplies PubGrub with candidate versions and interprets package rules as the search needs them. The candidate list excludes yanked versions. A weak dependency may remain absent. If another dependency pulls it in, its version must satisfy the weak constraint. With a Manifest, rgv first tries to preserve the other locked versions, then retries with looser version constraints if the first attempt conflicts. [Resolver and selection policy](../src/resolver.rs) · [Version comparison and intervals](../src/resolver/versions.rs) · [Project compatibility syntax](../src/resolver/compat.rs)

After a successful solve, `--fetch` passes package names, UUIDs, and `git-tree-sha1` values to one Julia subprocess. Pkg uses its standard depot and locks, fetches source trees from the official package server or the server configured by `JULIA_PKG_SERVER`, and verifies each tree hash before adding it to the depot. Pkg handles full installation, artifacts, and builds through plain `sync`. Use Pkg resolution for workspaces, `[sources]`, path dependencies, explicit Git sources, and pins. [Source fetching](../src/resolver/fetch.jl) · [Package server protocol](https://pkgdocs.julialang.org/v1/protocol/#Resources)

## Dependencies

| Component | Purpose |
| --- | --- |
| Rust, Cargo, and Clap | Build the CLI and parse arguments |
| Rattler and Tokio | Query conda-forge, solve Conda dependencies, cache packages, and install Julia |
| PubGrub | Solve Julia version constraints and explain conflicts |
| Serde, toml, serde_json, regex, and uuid | Read Julia metadata and Juliaup settings, parse UUIDs and compatibility ranges, and write profiling JSON |
| tar, flate2, and zstd | Read registry archives |
| rusqlite, sha2, and tempfile | Store registry data, identify archives by SHA-256, and publish cache files atomically |
| ureq | Fetch metadata from a pinned GitHub commit |
| Julia, Juliaup, and Pkg | Select or provide the runtime, fetch and verify source, install packages, precompile, and run scripts |
| Python 3 | Run CLI checks and collect benchmark samples |

[Cargo.lock](../Cargo.lock) records the exact Rust dependency versions. Cargo resolves PubGrub from the published crate. The early code review used [PubGrub commit 65355b4](https://github.com/pubgrub-rs/pubgrub/tree/65355b4).
