# Julia package registration, distribution, and artifacts

## PyPI and Warehouse

PyPI is Python's public package index. Warehouse is the open-source web application behind `pypi.org`. It took over web and API traffic from the old PyPI on April 16, 2018. Warehouse handles publishing, package lookup, browsing, and project permissions. Maintainers can upload wheels and source distributions with Twine, or use OIDC-based Trusted Publishing to obtain short-lived credentials in CI. Installers such as pip use the Simple API to find distribution files and then follow the URLs in the index. [Warehouse source](https://github.com/pypi/warehouse) · [Migration announcement](https://blog.python.org/2018/04/new-pypi-launched-legacy-pypi-shutting) · [Publishing documentation](https://docs.pypi.org/publishing/publishing-to-pypi/) · [Index API](https://docs.pypi.org/api/index-api/)

Warehouse uses Python, Pyramid, and SQLAlchemy. Its production services use PostgreSQL for project and account metadata, Redis for caching, queues, and rate limiting, and OpenSearch for site search. Distribution files live in object storage and are cached and served by Fastly. [Warehouse architecture](https://dev.pypi.org/architecture/)

## Registering, distributing, and finding Julia packages

| Stage | Component | Responsibility |
| --- | --- | --- |
| Registration and indexing | General | The default public registry stores package names, UUIDs, repository URLs, source tree hashes, dependencies, and compatibility ranges as TOML in Git. [Registry format](https://pkgdocs.julialang.org/v1/registries/#Registry-format) |
| Release registration | Registrator.jl and TagBot | A maintainer prepares the release and triggers Registrator to submit a General PR. PRs that meet the rules can merge automatically. The rest go to maintainers for review. After registration, a configured TagBot can create a Git tag and GitHub Release in the source repository. [General registration](https://github.com/JuliaRegistries/General#registering-a-package-in-general) · [TagBot](https://github.com/JuliaRegistries/TagBot) |
| Download and retention | Pkg Server and Storage Service | By default, Pkg retrieves registry snapshots, source trees, and artifacts from `pkg.julialang.org`. PkgServer.jl implements distribution and caching. The Storage Service collects and retains upstream resources. Clients can select a server with `JULIA_PKG_SERVER`. Explicit Git sources can still use Git. [Server protocol](https://pkgdocs.julialang.org/v1/protocol/) · [PkgServer.jl](https://github.com/JuliaPackaging/PkgServer.jl) |
| Web discovery | Julia Packages | The community catalog aggregates General, GitHub, and other sources for search and browsing. For `Pkg.add("PackageName")`, Pkg looks up the name in its configured registries. [Julia Packages](https://juliapackages.com/) · [Catalog source](https://github.com/djsegal/julia_packages) · [Pkg registries](https://pkgdocs.julialang.org/v1/registries/) |

Private registries can use LocalRegistry.jl. The client still needs access to the Git repositories, file sources, or package servers that supply source trees and artifacts. `JULIA_PKG_SERVER` selects the download endpoint. Coverage depends on the resources that endpoint provides. [LocalRegistry.jl](https://github.com/GunnarFarneback/LocalRegistry.jl) · [Server protocol](https://pkgdocs.julialang.org/v1/protocol/)

## Artifacts for C and C++ dependencies

An artifact is a content-addressed file tree that Pkg manages. It can contain libraries, executables, datasets, and other resources. In `Artifacts.toml`, a package maps a logical name to a tree hash. It can use different hashes for different operating systems, architectures, or libc implementations. Platform-independent data can use one hash. [Pkg artifacts](https://pkgdocs.julialang.org/v1/artifacts/)

1. **Build and describe.** Build an archive for the target platform. `git-tree-sha1` identifies the extracted tree. The `sha256` in a `[[name.download]]` entry verifies the archive bytes from that URL. Different archive encodings can produce the same tree hash. [Artifact types and properties](https://pkgdocs.julialang.org/v1/artifacts/#Artifact-types-and-properties)
2. **Select and download.** Pkg matches the platform and fetches missing eager artifacts from a package server or declared URL. A matching prebuilt artifact can provide a native dependency without compiling it locally. Pkg downloads an artifact marked `lazy = true` when it is first accessed through the artifact mechanism. [Pkg artifacts](https://pkgdocs.julialang.org/v1/artifacts/) · [Server protocol](https://pkgdocs.julialang.org/v1/protocol/)
3. **Reuse from the depot.** In the default user depot, extracted content lives at `~/.julia/artifacts/<git-tree-sha1>`. Projects using the same depot can share the same tree. A Julia package can use `artifact"name"` to get its local path. [Using artifacts](https://pkgdocs.julialang.org/v1/artifacts/#Using-Artifacts) · [Depots](https://pkgdocs.julialang.org/v1/depots/)

Yggdrasil holds community build recipes. BinaryBuilder.jl can cross-compile from those recipes and generate `_jll` packages. A JLL package is a Julia dependency that supplies an `Artifacts.toml` and wrapper code for native libraries or executables. For example, a package can depend on `Zlib_jll` to use zlib. [Yggdrasil](https://github.com/JuliaPackaging/Yggdrasil) · [BinaryBuilder JLLs](https://docs.binarybuilder.org/stable/jll/)

A Python wheel is an installable distribution for Python code. It can contain native extensions for a specific platform and ABI. Julia can distribute JLL wrapper code and artifact payloads separately. Pkg selects the artifact for the platform, and projects can reuse the same payload by hash. [Wheel specification](https://packaging.python.org/en/latest/specifications/binary-distribution-format/) · [BinaryBuilder JLLs](https://docs.binarybuilder.org/stable/jll/)
