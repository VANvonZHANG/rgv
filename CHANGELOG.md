# Changelog

## [0.2.0](https://github.com/VANvonZHANG/rgv/compare/v0.1.0...v0.2.0)

This is the first native release of RGV. If you used the v0.1.0 prototype, replace `jv` with `rgv` in your commands.

- Create a Julia project with `rgv init`, edit dependencies with `add` and `remove`, and write compatible upgrades to the Manifest with `update`. RGV handles registry packages, local paths, Git sources and workspaces.
- Run `rgv sync` or `rgv instantiate` to create or refresh a Manifest and install packages. Pass `--locked` to require a current Manifest and preserve its bytes. Verified package and Artifact caches support offline restores.
- Select an existing Julia installation, a Juliaup channel or a Pixi environment. On Linux x86-64 with glibc, `rgv julia install` can also install an official Julia release.
- Precompile installed packages with Julia Base using `rgv precompile` and run scripts with `rgv run`.
- Use Pixi tasks to run Julia with PythonCall and NumPy. A separate opt-in example reuses one verified conda-forge Zstd build on Linux x86-64. The default still uses Julia's native Artifacts.

Linux archives are built and tested on Ubuntu 24.04 for x86-64 and ARM64. They contain the CLI and its MIT license. Bring a compatible Julia 1.12 or 1.13 runtime for project commands. See the [installation instructions](https://github.com/VANvonZHANG/rgv/blob/v0.2.0/README.md#build-and-run).
