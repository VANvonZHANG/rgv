# RGV for Julia

<img src="assets/rgv-wordmark.png" alt="A tricolor parcel beside a red R, green G and violet V" width="320">

RGV creates Julia projects, adds and removes dependencies, writes native Manifests and restores the versions you commit. You can review a package upgrade before you install anything.

Rust reads the project and solves it with resolvo. Julia loads packages and runs your scripts. Julia Base precompiles packages on request and reuses compatible caches in your depots. The workflow draws on [uv's project commands](https://docs.astral.sh/uv/guides/projects/). See the [roadmap](ROADMAP.md) for planned support.

## How RGV fits with Pixi

You can use RGV with an existing Julia installation or [install an official Julia release](#install-an-official-julia-release). In a mixed-language workspace, a Pixi task can invoke the same CLI. Pixi owns `pixi.lock` and the environment containing the Julia executable and system libraries. RGV uses that executable to [restore Julia packages](#restore-a-project-in-one-command) into a Julia depot. It can start with just `Project.toml` or reuse a current Manifest. [Pixi environments](https://pixi.prefix.dev/latest/) · [Integration design and tested Pixi task](docs/native-design.md)

[Run the Pixi Zstd example](examples/pixi-zstd/README.md) to restore a Julia subproject in a named environment, check the loaded library and pass arguments to a Julia script.

In an active Pixi environment on Linux x86-64 with glibc, run `rgv --project app reuse inspect` to check for [reviewed Zstd and Libiconv builds](docs/reuse-records.md) without installing anything. Native Artifacts remain the default. See the [Zstd example](examples/pixi-zstd-reuse/README.md), [measurements](profiles/reuse/README.md) and [coverage limits](docs/reuse-coverage.md).

[Call NumPy from Julia](examples/pixi-pythoncall/README.md) to check that PythonCall uses the interpreter, shared library and NumPy package from the active Pixi environment.

## Why RGV?

R and G stand for red and green in Julia's three-dot icon. We chose V for *violet*, a nod to the purple dot and to *ultraviolet*, the inspiration for uv's name. The project was previously called `jv`. [Naming notes](docs/notes/naming.md)

## Build and run

The [v0.2.0 release](https://github.com/VANvonZHANG/rgv/releases/tag/v0.2.0) includes Linux binaries built and tested on Ubuntu 24.04 for x86-64 and ARM64. Download and verify the CLI in an empty directory. Julia is installed separately.

```sh
(
  set -eu
  base=https://github.com/VANvonZHANG/rgv/releases/download/v0.2.0
  name="rgv-v0.2.0-$(uname -m)-unknown-linux-gnu"
  curl -fLO "$base/$name.tar.gz"
  curl -fLO "$base/SHA256SUMS"
  awk -v file="$name.tar.gz" '$2 == file' SHA256SUMS | sha256sum --check -
  tar -xzf "$name.tar.gz"
  "./$name/rgv" --version
)
```

Put the extracted `rgv` executable on your `PATH`. To build from source, use Rust 1.92 or later, a C and C++ toolchain, and CMake. Julia 1.12 writes Manifest 2.0 and Julia 1.13 writes Manifest 2.1. Native locked restores support Julia 1.12 and 1.13 on Linux with glibc (x86-64 or ARM64).

When Pixi sets `PIXI_ENVIRONMENT_NAME`, RGV uses `$CONDA_PREFIX/bin/julia` even if another Julia comes first on `PATH`. An explicit `--julia` or `--channel` must resolve to a Julia executable inside that prefix. If Julia is missing, install it with Pixi. A plain Conda environment keeps the standalone selection rules below.

Use `--julia /path/to/bin/julia` to select an installed Julia. If `julia` on `PATH` is a Juliaup launcher, use `--channel` to select an installed channel. You can also pass the launcher path with `--julia`. An explicit channel takes precedence over `JULIAUP_CHANNEL` and the default. RGV reads the local Juliaup configuration and runs the selected Julia directly. A missing channel stops the command without a download.

On Linux x86-64 with glibc, standalone projects can also use [official Julia releases in the RGV cache](#install-an-official-julia-release). If you omit `--julia` and `--channel` and there is no Julia on `PATH`, RGV looks for the exact release recorded in the project's Manifest. Keep the cache writable only by trusted users.

Install the CLI from GitHub with `cargo install --git https://github.com/VANvonZHANG/rgv --locked`. If you used the prototype, change `jv` to `rgv` in your commands.

### Create a Julia project

```sh
rgv init MyProject
cd MyProject
printf '%s\n' 'println(Base.active_project())' > hello.jl
rgv run hello.jl
```

`init` creates a `Project.toml` with an empty `[deps]` table. It needs no Julia installation or network connection. The directory must be new or empty. Repeating the command reports the nonempty directory and preserves its files.

Use `rgv init` in the current directory or `rgv --project MyProject init` to select the directory by flag. With Julia available, the example prints the path to the new project file.

### Add dependencies by name

With Julia selected, run these commands in the project directory.

```sh
rgv add CSV DataFrames
rgv add CSV@0.10
printf '%s\n' 'using CSV, DataFrames' > check.jl
rgv run check.jl
```

`rgv add` looks up each name in the selected registry and Julia standard libraries. A missing or ambiguous name fails the entire batch. A suffix such as `@0.10` sets a Julia `[compat]` bound. A bare name keeps existing bounds. If one bound contains the other, RGV keeps the narrower one. Otherwise it reports a conflict. It preserves valid pins and unrelated settings.

The command accepts the same registry, cache and offline options as `sync`. It solves and installs before it publishes changes to the project and selected Manifest. Failed solves and installs leave both files intact. A concurrent change can cause a conflict. Retry the edit to use the latest files. After an interruption, retry the command in the same workspace so RGV can recover the file pair. Keep any `.rgv-edit-*` recovery files until the retry completes.

### Remove a direct dependency

Run `rgv remove CSV` in the project directory. Use the same registry options as for `add`. RGV removes the direct declaration, clears bounds and sources that no other declaration needs, and solves the remaining dependencies. A package stays in the Manifest while another package needs it. You can still load that package through its dependents.

A missing or indirect name leaves both files unchanged. If removal would leave a target or extension without its dependency, the command reports which one still needs it. Removal keeps shared caches, installed packages and source directories.

### Add a local or Git package

Choose one source for each command. For a checkout you develop locally, run `rgv add --path ../OceanTools`. For a Git repository, run `rgv add --git https://example.org/OceanTools.jl.git --rev main`. If the package lives in a subdirectory, use `rgv add --git ../models --rev main --subdir packages/OceanTools`.

RGV reads the name and UUID from the package. Local arguments start at your current directory, including when you pass `--project`. RGV writes a relative path in `[sources]` for local development. For Git it records the repository, optional revision and subdirectory, then locks the exact tree. Repeating the command keeps the locked tree. To follow a branch, run `rgv update OceanTools` and then `rgv sync`.

In a [workspace](#restore-a-julia-workspace), use `rgv --project App add OceanTools` to depend on a named member, or `rgv --project App remove OceanTools` to remove that declaration. RGV edits only the selected project and solves the shared Manifest for all members. A name must identify one UUID across the workspace, registry and standard libraries. To change an explicit source, remove that dependency and add it again.

### Pin Julia for a standalone project

To use an exact Julia release even when another version comes first on `PATH`, add a pin to `Project.toml`.

```toml
[rgv]
julia = "1.12.7"
```

Run `rgv julia install` to install the pinned release. A pin works before you have a Manifest. Locked restores still require one. For project commands, RGV uses a matching Julia on `PATH` or looks for the exact release in its trusted official cache. With a Juliaup launcher, the pin takes precedence over automatic Manifest detection and the default channel when the exact channel is installed. If no runtime matches, the command stops without downloading Julia.

Workspace pins must agree and satisfy every member's Julia compatibility constraints. If a Manifest applies, its `julia_version` must match the pin down to the patch. RGV honors an explicit Manifest path and otherwise selects the pinned series before checking the ordinary Manifest.

An explicit `--julia` or `--channel` still selects the requested runtime. In a Pixi task, Julia must come from that environment. An explicit `rgv julia install VERSION` still installs that release independently of the project. The pin selects a version. RGV verifies the official archive separately.

## Review a dependency change

Build the CLI from a checkout. Choose a project that lists StaticArrays as a direct dependency. Set `julia` to the executable in a Julia 1.13 installation.

```bash
cargo build --release --locked
rgv="$PWD/target/release/rgv"
project=/path/to/julia/project
julia=/path/to/julia-1.13/bin/julia
args=(--project "$project" --julia "$julia")

"$rgv" "${args[@]}" resolve
"$rgv" "${args[@]}" lock
"$rgv" "${args[@]}" update StaticArrays
git -C "$project" diff -- Manifest.toml
"$rgv" "${args[@]}" sync --locked
```

| Command | What happens |
| --- | --- |
| `resolve` | Print the changes needed for the current project or explain a conflict. Leave Project, Manifest and the depot untouched. |
| `lock` | Create the selected Manifest or refresh it after a Project edit. Keep compatible selections. A current Manifest keeps its original bytes. |
| `update StaticArrays` | Try newer compatible versions of StaticArrays and allow its indirect dependencies to change. |
| `update` | Seek compatible upgrades across the dependency graph, including indirect dependencies. |

For a named update, RGV follows required dependencies from the named package in the current Manifest. It can upgrade an indirect dependency even if another package also uses it. RGV keeps other direct dependencies and packages outside that set at their locked versions. Weak dependencies alone do not expand the set. This follows Julia Pkg's `PRESERVE_DIRECT` policy for the update scope.

Both forms of `update` require a current Manifest. Run `lock` first if the project changed. Updates respect registered pins, including the build number and source tree. These commands can populate the RGV cache. Only the final `sync --locked` in the example installs packages.

Native writes support registered packages and bundled standard libraries on Linux x86-64 and ARM64 with glibc. RGV also solves [local packages and relative paths](#edit-a-local-package-in-place). It can [resolve Git sources](#restore-a-package-from-git). Workspace members [share one solution](#restore-a-julia-workspace). You can still [restore supported locks](#restore-a-locked-project) for those projects. Check the selected versioned or custom Manifest if your project uses one.

### Reuse a verified registry snapshot

On supported Linux systems, the default is General. RGV reads `/registries` from the Julia package server and prints the snapshot UUID and tree to stderr. For an unpacked local registry, use `--registry /path/to/General`. This reads the directory directly. On other platforms, preview requires a local registry.

To reproduce a solve, use the same registry UUID and Git tree SHA-1 for each command. The example uses the General snapshot from the [Zstd fixture](zstd-smoke/objects.sha256). Choose a snapshot that contains the releases your project needs.

```bash
snapshot=(--registry-uuid 23338594-aafe-5451-b93e-139f81909106
          --registry-tree bb9b0b8800af554b5120a967a38e0f1afe32f7ca)
export RGV_CACHE_DIR="$PWD/rgv-cache"
"$rgv" "${args[@]}" resolve "${snapshot[@]}"
"$rgv" "${args[@]}" lock "${snapshot[@]}"
"$rgv" "${args[@]}" resolve "${snapshot[@]}" --offline
```

Offline, specify either `--registry DIR` or both snapshot flags. Use `JULIA_PKG_SERVER` to select a package server for online runs. The first preview needs registry metadata. To write a lock, RGV may also need the selected source trees to read package metadata and extensions. For an offline miss, rerun the same command online to fill the cache, then retry with `--offline`. Use `--cache-dir` to override `RGV_CACHE_DIR`. The default cache lives under `$XDG_CACHE_HOME/rgv` or `~/.cache/rgv`. RGV also recognizes `JV_CACHE_DIR` and an existing `jv` cache directory when the new path is absent. It leaves old registry caches untouched.

### Migrate from the preview prototype

| Retired option | How to proceed |
| --- | --- |
| `resolve --update NAME` | Use `resolve` to inspect the current project. Run `update NAME` only when you intend to **write** the Manifest. |
| `resolve --add NAME` | Run `rgv add NAME` to edit and install. For a preview, edit a scratch copy and run `resolve`. |
| `resolve --fetch` | Review the Manifest and install it with `sync --locked` or `instantiate --locked`. |
| `--github-general` | Pin a registry UUID and tree as above. A Git commit hash and a registry tree hash identify different objects. |
| Archive or descriptor passed to `--registry` | Use an unpacked registry directory or a verified server snapshot. |
| `--no-registry-cache` and `--profile` | Use a fresh `--cache-dir` for a cold run. Stage profiling has been retired. |

## Restore a project in one command

With Julia 1.12 or 1.13 selected, run `rgv sync` or `rgv instantiate` in a supported project. If the Manifest is missing, RGV resolves the project, writes the format for your Julia version and installs the packages.

If dependencies or `[compat]` change, RGV preserves compatible versions and pins. It replaces a stale lock only after installation succeeds. Corrupt locks and unsupported sources return errors. The commands accept the same registry options as `lock`. For offline creation, provide a local registry or a pinned cached snapshot and prepare all required objects first.

The [three-provider check](tests/README.md#ordinary-restore-from-projecttoml) starts with the same CodecZstd project under Pixi, an installed Juliaup channel and standalone RGV. Each path generates the same Julia 1.12.7 Manifest.

## Precompile installed packages

`rgv precompile` checks the selected project and its Manifest. Run `rgv sync` first if the lock is missing or stale. The command never solves, installs, downloads or writes a lock. Package initialization code can run during precompilation.

```bash
rgv precompile --offline --jobs 4
rgv --project App precompile CSV DataFrames
rgv precompile --workspace
rgv sync --locked --precompile --workspace --jobs 4
rgv instantiate --precompile
rgv add CSV --precompile
```

Package names select direct dependencies, their required dependencies and applicable extensions. The shared lock must still be valid. Use `--workspace` without package names to check the whole workspace and warm each member in its own environment. Independent members continue after a compile failure. RGV lists failed and blocked members at the end.

By default, `sync`, `instantiate` and `add` stop after installation. Pass `--precompile` to warm caches afterward. For `add`, this includes the requested packages even on a repeat, changed packages, affected dependents and enabled extensions. This works for registry, path and Git sources. Only the restore commands accept `--workspace` with `--precompile`.

`--jobs N` requires a positive integer and sets `JULIA_NUM_PRECOMPILE_TASKS` for Julia. Without it, Julia uses your environment or its own default. Workspace members run one at a time under that limit. If compilation fails after installation, the project and lock are ready for a retry with `rgv precompile`.

`--offline` sets `JULIA_PKG_OFFLINE=true`. Package code can still access the network. Prepare lazy resources with `rgv sync --locked --prefetch-artifact PACKAGE:NAME`. RGV checks local records for trusted scripts. A missing or stale record requires a new locked restore with the specific permission in the error. Grant it only after you review the script.

RGV checks Julia 1.12 and 1.13 for the internal Base batch API. An incompatible runtime stops the command. Select a compatible installation with `--julia`. Julia decides cache validity and honors `__precompile__(false)`. The separate `run` command can still compile packages on demand.

## Restore a locked project

Use `sync --locked` or `instantiate --locked` with a current Manifest (format 2.0 for Julia 1.12 or 2.1 for Julia 1.13). RGV checks the project and the selected Julia installation before it downloads any package. It prefers the matching versioned Manifest and respects an explicit Manifest path. Both commands preserve your project files and skip resolution. Precompilation is opt-in. They restore pinned registry packages at the exact recorded version, build and tree. Pins on paths, Git sources and standard libraries are unsupported.

```bash
"$rgv" --project "$project" --depot /path/to/prepared-depot sync --locked
"$rgv" --project "$project" --depot /path/to/prepared-depot precompile --jobs 4
"$rgv" --project "$project" --depot /path/to/job-depot \
  --reuse-depot /path/to/prepared-depot run "$project/example.jl"
```

The [Zstd example](zstd-smoke/README.md#check-the-rust-installer) uses the same Manifest with an external Julia 1.12.7 on Linux x86-64 and ARM64 with glibc. RGV installs registered source trees and static, eager Artifacts by default. Set `JULIA_PKG_SERVER` to select a package server. RGV reports unsupported inputs such as absolute development paths. A native error stops the command.

For static Artifacts, RGV checks the CPU architecture, operating system, libc and `julia_version` without starting Julia. For other tags, such as the C++ string ABI, RGV asks the selected Julia runtime for its host tags once per restore. The query disables startup files and loads only standard libraries. Rust selects the compatible build and verifies the installed tree. If a tie depends on Julia's ordering of multiple extension tags, RGV reports an ambiguous match before it downloads the Artifact.

Plain `sync` and `instantiate` use the same Rust installer with a current Manifest. They accept `--offline` and `--cache-dir`. A current Manifest needs no registry. Use `--locked` to require the existing lock and to opt in to trusted hooks.

### Allow a package to select Artifacts

Some packages run `.pkg/select_artifacts.jl` to choose a build. The selector can load `platform_augmentation.jl` to add platform tags. Both locked commands stop before running a selector unless you pass `--allow-artifact-hooks`.

```bash
"$rgv" --project "$project" sync --locked --allow-artifact-hooks
"$rgv" --project "$project" instantiate --locked --allow-artifact-hooks --offline
```

Use this option only for trusted packages. Selectors run with your permissions. RGV passes the selected Julia runtime's platform triplet and verifies the trees the selector requests. Empty or malformed output stops the restore. The offline option restricts RGV downloads and sets `JULIA_PKG_OFFLINE=true`. It cannot prevent a script from accessing the network.

### Run trusted Julia build scripts

Review each package's `deps/build.jl` before you grant permission. Scripts run with your permissions and can change files or access the network. The Artifact selector flag grants no build permission.

```bash
rgv sync --locked --allow-build-scripts
rgv instantiate --locked --allow-build-scripts --offline
```

RGV installs the required Artifacts first, then builds dependencies before their consumers. Each script runs in its package's `deps` directory. A temporary project exposes the package's direct dependencies through the original Manifest. RGV rejects separate build projects and build targets that would need additional resolution.

Path packages build in place. RGV copies registered and Git packages with scripts into a private depot under the first writable depot. After all builds succeed, `rgv run` and `rgv precompile` search that copy first for the same Manifest. Launching Julia directly with the original depot path bypasses it.

RGV reuses the whole build when its recorded inputs and outputs match. It checks the Manifest path and contents, Julia executable path and version, depot order, environment, offline mode, selected Artifacts, override files, and private package trees. It also checks local package metadata and the contents of `src`, `deps`, and `.pkg`. A change to any of these can rerun every script. RGV stores a digest, so environment values stay out of the build record.

Scripts can also read system files or external tools that RGV cannot track. To force a fresh build after an external change, use a fresh writable depot. Keep the cache to restore offline. RGV passes `JULIA_PKG_OFFLINE=true` to offline builds. Scripts can still open network connections.

Each build saves its output under `logs/rgv/builds` in the first writable depot. If a script fails, RGV reports the package, exit status, log path, and last 8 KiB of output. Fix the cause and repeat the same command. The previous log remains available.

### Use a local Artifact or a replacement tree

Both locked commands read `artifacts/Overrides.toml` from Julia's depots after selecting the platform. To use a local Zstd installation, add this entry to the file in your first depot. Use the same depot order for restore and `rgv run`.

```toml
[3161d3a3-bdf6-5164-811a-617609db77b4]
Zstd = "/opt/zstd"
```

An absolute path must point to an existing directory. RGV leaves its contents untouched and trusts you to supply the library and executable. To select a verified replacement, use its 40-digit Git tree SHA-1 as the value. RGV checks the replacement in the depots and cache before requesting it from the package server. It skips the original Artifact and its download URLs.

You can also use the original tree hash as a top-level key, before any TOML tables. A package UUID and Artifact name take precedence over a hash entry. The override applies to all selected names that share that tree. For the same key, the first depot wins. Set the value to `""` to clear that key from later depots. RGV follows chained hashes and reports cycles, missing directories and unavailable offline trees.

### Restore a Julia workspace

List the member projects in the root `Project.toml`.

```toml
[workspace]
projects = ["Ocean", "Atmosphere", "Coupler"]
```

Run `rgv sync` or `rgv instantiate` at the root or in a member. RGV solves all members together and writes one Manifest at the location selected by the root. Each member declares its own dependencies and compatibility bounds. A member can depend on another member by name and UUID. If you also specify a path in `[sources]`, it must point to that member.

You can also select a member. For nested workspaces, RGV follows each parent that explicitly lists the current project. It restores the entire shared lock from the outermost workspace. Each member path is relative to the project that declares it. Julia runs with the selected member active. Unlisted subdirectories keep their own environments.

```bash
rgv --project App sync --locked --offline
rgv --project App run App/main.jl
```

### Restore a package from Git

The Git example above produces the following declarations. Omit `--subdir` for a package at the repository root.

```toml
[deps]
OceanTools = "4e79f4d0-96c0-4bde-82f3-84268f4b9369"

[sources]
OceanTools = { url = "../models", rev = "my-fix", subdir = "packages/OceanTools" }
```

Run `rgv sync` or `rgv instantiate` to solve and install. RGV reads the package metadata from the verified tree. A preview can cache that tree without installing it. With a prepared registry and source cache, an offline solve can reuse the last fetched revision.

If your Manifest records a Git repository, both locked commands restore the exact package tree identified by `git-tree-sha1`. A later commit on the recorded branch does not change the package you run. If the locked tree is unavailable, the command reports the package and tree hash.

Run `rgv update OceanTools` online to follow the branch and review the new tree in the Manifest. Run `rgv update` to check all branches and registered dependencies. RGV keeps full commit IDs fixed. Offline updates keep the locked Git trees. To switch branches or commits, edit `rev` and run `rgv lock` or a plain restore.

RGV accepts public HTTPS repositories, local Git paths and local `file://` URLs. Relative repository paths start at the selected Manifest's directory. On a cache miss, install Git on your `PATH`. RGV clones the repository history into a temporary directory and verifies the package files before it installs them. It skips user Git configuration and credential prompts. SSH, private authentication, submodules and nested source overrides inside Git packages remain unsupported.

For a package in a repository subdirectory, Julia records the directory in `repo-subdir` and the package tree in `git-tree-sha1`. When RGV fetches the repository, it checks that the selected directory contained that tree in the available history. It installs only the package directory.

Once you have restored the project, you can reuse a verified source tree from the cache or a shared depot with `--offline`. Neither case requires Git or access to the original repository. If a tree fails verification, remove the damaged copy reported in the error and retry with a trusted source.

### Edit a local package in place

Run `rgv sync` or `rgv instantiate` in a package project to solve its dependencies. In another project, `rgv add --path ../OceanTools` writes these declarations and installs the dependencies.

```toml
[deps]
OceanTools = "4e79f4d0-96c0-4bde-82f3-84268f4b9369"

[sources]
OceanTools = { path = "../OceanTools" }
```

The path starts at the project that declares it. With the usual registry inputs, run either restore command to create the Manifest. You can also preview with `rgv resolve` or write the lock without installing with `rgv lock`.

If a Manifest entry points to a sibling package with `path = "../LocalPkg"`, move the two directories together. Relative paths start at the directory containing the selected Manifest. Both locked commands check the local package name and UUID, then Julia loads the checkout directly. RGV skips downloads, depot copies and source caching for that package.

```bash
"$rgv" --project "$project" sync --locked --offline
"$rgv" --project "$project" run "$project/main.jl"
```

After editing the package source, repeat the run command. RGV restores registered dependencies and supported Artifacts as usual. If a local package changes its dependencies, version or extensions, or its compatibility bounds exclude a locked version, run `rgv sync` or `rgv instantiate` to refresh the shared Manifest. This also works after you change a workspace member or a source declaration. Use `rgv lock` to review the new lock before installing. With `--locked`, both restore commands report the mismatch and leave the Manifest untouched.

### Restore without network access

Keep the cache from an online restore. To rebuild a different depot, point either locked command at the same cache.

```bash
cache="$PWD/rgv-cache"
"$rgv" --project "$project" --depot /path/to/first sync --locked --cache-dir "$cache"
"$rgv" --project "$project" --depot /path/to/second instantiate --locked --offline --cache-dir "$cache"
```

`--cache-dir` overrides `RGV_CACHE_DIR`. Without either setting, the installer uses the same cache root as `resolve`. Both `JULIA_PKG_OFFLINE=true` and an empty `JULIA_PKG_SERVER` disable downloads. A missing object stops an offline restore and the error identifies its tree hash.

To share installed files between projects, pass `--depot` for your writable depot and repeat `--reuse-depot` for each trusted shared depot. Use the same order for restore and `run`. RGV checks those depots before the cache. A matching shared tree stays in place.

### Prepare lazy Artifacts for offline use

Both locked commands skip Artifacts marked `lazy = true` for the selected platform. If your workload needs one, pass `--prefetch-artifact PACKAGE:NAME` for each one. Use the package name from the Manifest and the exact Artifact name from that package's `Artifacts.toml` or `JuliaArtifacts.toml`.

For example, suppose `LocalPkg` declares a lazy Artifact named `Weights`. Start with an empty depot so RGV downloads and verifies the tree in the cache. To rebuild another depot offline, repeat the flag with the same cache.

```bash
cache="$PWD/rgv-cache"
"$rgv" --project "$project" --depot /path/to/first sync --locked \
  --cache-dir "$cache" --prefetch-artifact LocalPkg:Weights
"$rgv" --project "$project" --depot /path/to/second instantiate --locked --offline \
  --cache-dir "$cache" --prefetch-artifact LocalPkg:Weights
"$rgv" --project "$project" --depot /path/to/second run "$project/main.jl"
```

RGV reuses a verified copy in a depot or the cache without downloading it again. If the requested Artifact is missing offline, rerun the first command online.

## Install an official Julia release

On Linux x86-64 with glibc, run the installer outside Pixi. Choose one of the following commands. If you start in an empty directory without Julia or a project, supply an exact release number.

```bash
julia=$(rgv julia install 1.12.7)
"$julia" --version
```

If you have a locked Julia 1.12 or 1.13 project, you can omit the version. For example, the Zstd Manifest in this checkout selects Julia 1.12.7.

```bash
julia=$(rgv --project zstd-smoke julia install)
```

RGV honors the project's `manifest` path. Otherwise, a version-specific Manifest takes precedence over the ordinary Manifest for the same Julia minor version. Without a pin, if the project does not identify one exact stable release, RGV asks you to specify a version. It rejects stale locks and incompatible releases before downloading.

Both commands print only the absolute executable path to stdout. RGV reports the version, platform and archive SHA-256 on stderr. Use the returned path to select that installation even when another Julia is on `PATH`.

```bash
rgv --project zstd-smoke --julia "$julia" sync --locked
rgv --project zstd-smoke --julia "$julia" run zstd-smoke/smoke.jl
```

With no Julia on `PATH`, you can omit `--julia` after installation. Set `RGV_CACHE_DIR` for all commands if you installed into a custom cache. Switching projects then selects each Manifest's release for restore, precompilation and execution. If the release is missing or ambiguous, RGV stops. Only `rgv julia install` downloads official Julia releases.

RGV checks the download against [Julia's release index](https://julialang-s3.julialang.org/bin/versions.json) before extraction. It checks the executable and bundled standard libraries before publishing the installation.

The runtime lives in the RGV cache, separate from your Julia depot. Use `--cache-dir DIR` to override `RGV_CACHE_DIR`. Clearing that cache removes the runtime.

Run `rgv julia install` in each project that shares the cache. Online, RGV checks the official release index each time. If the version, platform and archive SHA-256 match an existing installation, RGV starts that Julia to verify it and checks the project's Manifest. It returns the same executable path without another archive download. If validation fails, RGV reports the error and leaves the installation in place.

To reuse an existing installation without contacting the release server, add `--offline`. Choose an exact release or let the project select one.

```bash
rgv julia install 1.12.7 --offline
rgv --project zstd-smoke julia install --offline
```

RGV looks for one matching installation in the selected cache and checks it by starting Julia. A read-only cache works for an existing installation. If the installation is missing, RGV can rebuild it from a [prepared archive](#keep-an-official-archive-for-offline-use). An ambiguous or damaged installation stops the command. RGV never tries another release.

Use a cache that only trusted users can modify. The SHA-256 identifies the original archive. It cannot detect every change to the extracted files.

When two projects request the same release, platform and archive at once, one installer downloads and publishes Julia. The other waits and checks the result against its own project. If the first installer stops before publication, the next one can start a fresh download without manual cleanup. Other versions can install independently.

### Keep an official archive for offline use

While online, add `--keep-archive` to save the verified download and its release metadata.

```bash
rgv julia install 1.12.7 --keep-archive
```

Run the same command if Julia is already installed. RGV checks the existing installation and downloads the archive only if the cache lacks a saved copy. When the archive is present, RGV checks its size and SHA-256 against the official index. A failed check leaves your installation intact.

Keep the entire `julia-archives-v1` directory in your trusted RGV cache. The archive and metadata must stay together. The checksum detects damage only when the metadata still comes from a trusted source. Ordinary installs discard their temporary download. Use `--keep-archive` and `--offline` in separate invocations.

### Rebuild Julia without network access

Copy the prepared `julia-archives-v1` directory into a writable RGV cache. You can start with just that directory. Run the offline installer on the same platform.

```bash
export RGV_CACHE_DIR=/path/to/rgv-cache
julia=$(rgv julia install 1.12.7 --offline)
"$julia" --version
```

Expect `julia version 1.12.7`. To let your project select the release, omit the version. RGV checks the saved platform, size and SHA-256 before extracting the archive. A missing or damaged archive stops the command. Prepare a fresh copy in a trusted cache while online.

The archive contains Julia and its bundled standard libraries. To [restore a project offline](#restore-without-network-access), also prepare the package sources and Artifacts.

### Repair one offline input

Use the original trusted copy of the [portable project](#prepare-the-standalone-zstd-project-for-an-offline-machine).
Keep the same project, cache and depot when you retry.

- If `julia install --offline` reports a missing or damaged archive or
  release record, replace the affected `archive.tar.gz` or `metadata.json`
  in the reported digest directory. Retry the offline install.
- If a locked restore reports a missing tree or a tree mismatch, look for
  the package name and UUID or the Artifact name. Replace that tree at the
  reported path with the matching directory from the trusted copy. Preserve
  executable bits and symlinks. Retry the same locked offline command.

Leave the Manifest unchanged. If you cannot verify the origin of the
release record, prepare the archive and metadata together again online.

### Prepare the standalone Zstd project for an offline machine

Use Linux x86-64 with glibc on both machines. Start in the repository root
with RGV on `PATH` and no Julia, Pixi or Conda. Use a fresh cache so it
contains only the objects for this project.

```bash
work=$(mktemp -d)
export RGV_CACHE_DIR="$work/cache"
rgv --project zstd-smoke julia install --keep-archive
rgv --project zstd-smoke --depot "$work/online" sync --locked
rgv --project zstd-smoke --depot "$work/online" run zstd-smoke/smoke.jl
```

Check for Julia 1.12.7, Zstd version 10507 and a match for all 256 bytes.
Copy the following inputs to a trusted location. Preserve executable bits
and symbolic links.

```bash
mkdir -p "$work/portable/project" "$work/portable/cache/trees"
cp zstd-smoke/{Project.toml,Manifest.toml,smoke.jl} "$work/portable/project/"
cp -a "$RGV_CACHE_DIR/julia-archives-v1" "$work/portable/cache/"
cp -a "$RGV_CACHE_DIR"/trees/*/ "$work/portable/cache/trees/"
```

Take `portable/` and an RGV executable for the destination. The archive
directory contains the official tarball and its trusted metadata. The four
tree directories contain three package sources and the native Zstd Artifact.
Leave the Julia installation, online depot, compiled files and raw package
downloads behind. The [fixture inventory](zstd-smoke/objects.sha256) lists
the package trees. The [x86-64 inventory](zstd-smoke/x86_64-linux-gnu.sha256)
identifies the Artifact. Locked restoration needs no registry snapshot.

### Run the copied project offline

From the copied `portable/` directory, start with an empty depot and no
Julia, Pixi or Conda on `PATH`. Keep RGV on `PATH`.

```bash
export RGV_CACHE_DIR="$PWD/cache"
rgv --project project julia install --offline
rgv --project project --depot depot sync --locked --offline
rgv --project project --depot depot run project/smoke.jl
```

To test the other restore command, start in another fresh copy. Run the
same commands with `instantiate --locked --offline` in place of
`sync --locked --offline`. Check that Julia 1.12.7 runs from the new cache
and both the library and executable come from the new depot. The script
checks Zstd version 10507 and all 256 bytes.

## Install Julia for a project

On Linux x86-64, run these commands from the repository root. The Zstd project's Manifest selects Julia 1.12.7. You need network access to conda-forge. You can start without Julia, Pixi, or Conda on your system.

```bash
target/release/rgv --project zstd-smoke provision
julia="$PWD/zstd-smoke/.rgv/env/bin/julia"
"$julia" --startup-file=no -e 'println(VERSION, " ", 6 * 7)'
```

Expect `1.12.7 42`. RGV installs Julia and its system libraries into `.rgv/env/`, then validates the Manifest against the installed standard libraries. The fixture has nine entries, including six standard libraries. The command leaves both Julia TOML files unchanged.

For your own project, supply a current v2 Manifest with an exact stable Julia 1.12 release available on conda-forge. RGV honors the project's explicit Manifest path and prefers a matching versioned Manifest over the ordinary one. Set `RATTLER_CACHE_DIR` to choose the cache for repodata and packages. Each run solves Conda dependencies again and can select newer builds. RGV does not yet write a Conda lock.

Pass `--julia "$julia"` to use this runtime with other commands. Run `target/release/rgv --project zstd-smoke --julia "$julia" sync --locked` separately to install Julia packages and Artifacts with Rust.

## Run the checks

```bash
cargo test --locked
cargo build --release --locked
python3 tests/resolve.py
```

Run the [public workflow tests](tests/README.md) with Julia 1.13.5 and the [native release checks](zstd-smoke/README.md#check-the-native-release-build) with Julia 1.12.7. The workflow tests use a local package server and a shared depot. They cover conflicts, cache corruption, offline recovery and project isolation.

Run `cargo test --release --locked --test official -- --ignored` on Linux x86-64 with glibc to download official Julia 1.12.7 and run a script with an empty `PATH`.

To check Manifest selection and both locked restores with the same Julia release, use a fresh cache.

```bash
cargo build --release --locked
work=$(mktemp -d)
bash zstd-smoke/prepare.sh "$work/mirror"
RGV="$PWD/target/release/rgv" python3 tests/official_manifest.py "$work/mirror" "$work/cache"
```

Run `cargo test --release --locked --test provision -- --ignored` to install the Zstd runtime in a temporary project and repeat the check with a versioned Manifest. This test downloads packages from conda-forge on Linux x86-64.

## Contributing and license

For a bug report, include the command, Julia version, operating system, and a small Project or registry that reproduces the problem. For a code change, open a pull request with the checks above and the behavior you verified. Linux CI runs them on Ubuntu 24.04 with Rust 1.92.0 and Julia 1.13.2. The [Manifest comparison](tests/README.md#compare-manifest-21-with-julia-1135-pkg) uses Julia 1.13.5. [Issue tracker](https://github.com/VANvonZHANG/rgv/issues) · [CI workflow](.github/workflows/ci.yml)

The [MIT License](LICENSE) covers RGV, including its source at the `profile-2026-12-09` and `v0.1.0` tags. When redistributing one of those older snapshots, include the current LICENSE file with its source.

## Project notes

- The [development roadmap](ROADMAP.md) defines the first native release, acceptance tests and starter issues. A [Simplified Chinese edition](ROADMAP.zh-CN.md) is also available.
- [Architecture and dependencies](docs/architecture.md) describes the responsibilities of Rust and Pkg, registry lookup, caching, and current resolver support.
- [Development lessons](docs/lessons.md) records the decisions behind PubGrub, registry caching, and precompilation, with links to the measurements.
- [Benchmarks and reproduction](profiles/README.md) links to the baseline, raw samples, scripts, and fixtures.
- [Julia package ecosystem](docs/notes/julia-package-ecosystem.md), [initial discussion and product validation](docs/notes/discussion.md), and [naming notes](docs/notes/naming.md) preserve the project background. The [interactive diagram](docs/notes/show-me-pubgrub.html) shows how a version choice can resolve a conflict.
