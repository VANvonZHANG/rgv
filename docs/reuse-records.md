# Review a Pixi build for a Julia Artifact

Run `rgv reuse records` to print the records shipped in this binary. This works offline, outside a project and without Julia or Pixi. It reports the scope of the tests. It does not inspect installed files or turn on reuse. Native Artifacts remain the default.

The [Zstd record](../src/resolver/reuse/zstd.json) covers the Linux x86-64 glibc wrapper in Zstd_jll 1.5.7+2 and CodecZstd 0.8.7. Keep the 1.5.7+1 release fixture separate. The wrapper tree, selected Artifact, consumers and support packages identify the Julia side across projects. The Conda side lists the exact Julia, zstd and libzlib archives. File hashes cover the installed bytes at the end of each link chain. Each link records its immediate target.

Like [Pixi's mapping sources](https://github.com/prefix-dev/pixi/blob/v0.86.0/crates/pypi_mapping/src/lib.rs), the record identifies where the match came from. RGV only accepts bundled evidence. A name match or a PURL can suggest a candidate. Neither changes Julia resolution.

## Reproduce the comparison

Use Linux x86-64 with glibc, Pixi 0.86.0, Python 3.11 or later, curl, a C compiler, strace and GNU binutils. Run these commands at the repository root.

```sh
cargo +1.92.0 build --locked
export PATH="${CARGO_TARGET_DIR:-$PWD/target}/debug:$PATH"
python3 tests/pixi_zstd_compat.py
cargo +1.92.0 test --locked --offline reuse
```

The [qualification test](../tests/pixi_zstd_compat.py) downloads the native reference in a temporary workspace. It uses the two example locks, separate depots and fresh Julia processes. It compares headers, runs the [C probe](../tests/zstd_abi.c), checks dynamic dependencies and looks up the native exports on the loaded handle. The export digest covers sorted names, one per line with a final newline. CI repeats the comparison and checks the record byte for byte.

Both builds round-trip all 256 byte values through CodecZstd, zstd and zstdmt. Only 1.5.7 hb78ec9c_7 provides all 189 native exports. The rejection in the evidence records the missing ZSTD_copyCCtx and ZSTD_copyDCtx exports on 1.6.0 h5c3369b_0. A rejection cannot supply a product.

## Review or withdraw a build

See the [coverage decision](reuse-coverage.md) for the evidence needed to reconsider a build and the steps for retiring joint approvals.

1. To capture a candidate, run `python3 tests/pixi_zstd_compat.py --emit candidate.json` with a new output path. Compare it with the bundled record. Review the wrapper declarations, target, consumers, package sources, ownership, links, digests and workload results. Check the negative control independently.
2. If any input changes, repeat qualification. After review, include the data file and its `sha256sum` in [APPROVED](../src/resolver/reuse.rs). The digest detects edits to reviewed bytes. Code review establishes trust. Keep discovery hints outside this list.
3. To withdraw support, remove the entry from APPROVED, keep the rejection test and update the expected catalog in the CLI test. Rebuild and check the printed list. Older binaries retain their bundled records.

## Verify an installed Pixi build

Inside an attached Pixi 0.86.0 workspace, run the following command for an installed environment.

```sh
pixi run --as-is -e zstd rgv reuse verify Zstd
```

RGV checks the selected environment and linux-64 entries in a version 7 lock. It compares the [Pixi environment hash](https://github.com/prefix-dev/pixi/blob/v0.86.0/crates/pixi_core/src/environment/mod.rs#L312-L364) with the installed marker. Different environments can have identical package lists, so RGV also checks the workspace, name and prefix location. It checks the qualified Conda packages, scans every installed package for conflicting owners, follows the recorded link targets and hashes the required files. It never launches Julia or a candidate product.

This checks the installed provider only. Pixi owns workspace constraint checks. Run `pixi install --locked` separately after changing the workspace or moving it. RGV rejects detached prefixes and products that need prefix rewriting. A failure leaves both locks and the environment intact. Fix the reported input and repeat the command.

## Inspect a project without installing anything

Run these commands in an installed copy of [the example](../examples/pixi-zstd-reuse). The ordinary restore keeps native Artifacts.

```sh
pixi run --as-is -e zstd rgv --project app reuse inspect
pixi run --as-is -e shared rgv --project app reuse inspect
```

The first command sees only the zstd environment. The second requires a separately installed shared environment. Each report names the selected Julia Manifest, prefix, wrapper tree and evidence. Inspection reads local metadata without running Julia, hooks, build scripts or products.

An exact reviewed wrapper can use the bundled product list even with an empty Julia depot. The report counts an absent native tree once. A verified tree in a depot or the RGV cache contributes zero. The byte count stays unknown without transfer evidence. These counts describe potential downloads before any project opts in.

The [other example](../examples/pixi-zstd) selects zstd 1.6.0 h5c3369b_0. The same command reports a conflict there. For unreviewed wrappers, RGV can read simple product declarations from a locally verified source tree. A matching name is a hint. The report lists missing products, marks unavailable metadata as unknown and excludes lazy resources and Julia's bundled libraries from savings.

## Check a complete mapping

After the Julia sources are available locally, run `rgv --project app reuse plan Zstd` inside the activated workspace. The command validates the entire request before printing the proposed mapping. It does not publish it. Use the same depot selection as the restore.

Julia 1.12.7 expands a UUID and name override to tree hashes when the package loads. In the [reference test](../tests/reuse_overrides.py), that changed a second platform and made the result for a shared tree depend on import order. RGV targets only the selected tree. Every consumer of that tree still sees the override, including hash aliases. RGV scans all platform declarations in the project and locked sources and rejects other owners, incoming chains and competing overrides. A higher priority reset removes the lower priority override. Ordinary native commands retain Julia's existing override behavior.

The planner rejects dynamic selectors whose aliases it cannot determine, local wrapper overrides, product path preferences and dynamic loader overrides. A path preference can split one wrapper between a native library and Pixi executables. The error names the conflicting input so you can keep using native Artifacts without changing preferences.

## Restore a locked project

In an installed example workspace, choose the provider on each command.

```sh
pixi run --as-is -e zstd rgv --project app --depot .julia sync --locked --reuse Zstd
pixi run --as-is -e zstd rgv --project app --depot .julia instantiate --locked --reuse Zstd
```

Both commands retain the Julia packages in the Manifest. They verify the source trees and all bindings before requesting Artifacts. A missing or altered provider stops the restore. Omit `--reuse Zstd` to restore native Artifacts. Projects requiring build scripts or dynamic selectors need the native path and its usual permissions.

RGV puts a private depot first, under `app/.rgv/reuse/`. Its key includes the project location, Manifest and complete tree mapping with the absolute prefix. Keep this directory out of version control. The ordinary depots remain available for reads. Concurrent writers publish a complete file without replacing an existing one. A conflicting file is an error. Restore the original file or move the private depot aside before retrying. The shared cache stores native objects only.

## Precompile, run and switch back

Use the same choices on every command. In [the example](../examples/pixi-zstd-reuse), the `mapped-*` tasks call the Rust CLI directly. The `reuse-*` tasks still run the Python reference.

```sh
pixi install --locked -e zstd
pixi run --as-is -e zstd mapped-sync
pixi run --as-is -e zstd mapped-instantiate --offline
pixi run --as-is -e zstd mapped-precompile --offline
pixi run --as-is -e zstd mapped-check
```

For other scripts, use `rgv --project app --depot .julia run --reuse Zstd script.jl [args...]`. Put the option before the script. RGV checks the active installation, executable, product and dependency bytes, current Manifest, installed trees, effective preferences and private mapping before launching Julia. It repeats those checks for `sync --locked --reuse Zstd --precompile`. An older compiled wrapper can retain a previous override. If a lower depot contains compiled packages from the project, Julia sees only its packages and Artifacts. This keeps bundled standard library caches available in clean installations. Native build receipts grant no permission to reuse a changed file. The checks assume that another process does not replace files between verification and loading.

After moving the workspace, recreate the attached prefix with Pixi and repeat the mapped restore. A moved mapping cannot authorize a new prefix. Repair the reported input before retrying. No command repairs Pixi or falls back to native downloads on its own.

To prepare for a disconnected switch, run `pixi run --as-is -e zstd restore` while online. This explicitly downloads any missing native objects into the ordinary depot and cache. Later, run `pixi run --as-is -e zstd restore --offline` and `pixi run --as-is -e zstd check`. Without a prepared copy, offline restore reports the missing tree. The private mapping remains available for the next explicit mapped command.

On Linux x86-64 with the CLI on PATH, run `python3 tests/reuse_run.py` to replay the CI checks. Preparation needs Pixi 0.86.0 and network access. The replay uses strace to deny sockets and checks that a control attempt fails.

## Use two providers together

The [joint project](../tests/joint/Project.toml) pairs CodecZstd with [StringEncodings](reuse-libiconv.md). With the E4 Pixi environment active, run the following commands from the repository root. Set `depot` to an empty test directory.

```sh
rgv --project tests/joint --depot "$depot" sync --locked --reuse Zstd --reuse Libiconv
rgv --project tests/joint --depot "$depot" precompile --offline --reuse Zstd --reuse Libiconv
rgv --project tests/joint --depot "$depot" run --reuse Zstd --reuse Libiconv tests/joint/check.jl Zstd Zstd Libiconv
```

The first script argument selects the first import. Each remaining argument names an expected Pixi provider. The [CI regression](../tests/reuse_joint.py) also checks the other import order, both locked commands, each provider alone and ordinary native execution. Every cold restore requests the seven Julia sources. Native requests both Artifact trees. Each single choice requests only the other tree. The pair requests neither.

The pair requires the exact [Manifest](../tests/joint/Manifest.toml) bytes and both approved record digests. Even a formatting change to that Manifest requires a separate review. Flag order does not matter. A project with an additional local dependency passes both individual plans but fails joint selection before publication. This intentionally narrow qualification does not cover arbitrary combinations or a missing iconv command.

The workload checks three loaded library paths and both Zstd commands. It exchanges GB18030 text between the two codecs and checks all 256 byte values. Both commands resolve libzstd under the chosen root. Only the Pixi commands also require libz from that prefix. The Libiconv libraries directly require libc. The libgcc package belongs to the Conda dependency check.
