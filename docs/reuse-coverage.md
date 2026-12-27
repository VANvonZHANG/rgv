# Keep the current Pixi provider coverage

Retain the two reviewed builds and the single reviewed combination. Keep native Artifacts as the default. The [five paired trials](../profiles/reuse/README.md) found useful cold download savings for an existing installation, no avoided bytes on a warm cache and no reliable startup improvement. The [samples](../profiles/reuse/samples.csv) cover small workloads. They cannot establish ecosystem-wide demand.

## What could justify a third record?

| Opportunity | Evidence and cost | Decision |
| --- | --- | --- |
| Libiconv for newer YAML | [YAML 0.4.17](../profiles/reuse/yaml/Manifest.toml) saved 2,001,926 bytes. The [newer resolution](../profiles/reuse/current/yaml/Manifest.toml) uses Libiconv_jll 1.18.2 with LazyJLLWrappers. Its native transfer size and compatible product set remain unknown. | First candidate to revisit if multiple independent locks use that wrapper with the same installed Conda build. Repeat the character conversion, error, handle and ABI checks. Verify lazy activation before counting downloads. |
| Zstd for SquashFS | The [SquashFS lock](../profiles/reuse/current/squashfs/Manifest.toml) selects Zstd_jll 1.6.0+1. The 680,454 bytes in the combined workload belong to 1.5.7+2 only. The [1.6.0 comparison](reuse-records.md#reproduce-the-comparison) lost two exports relative to 1.5.7 despite matching all sample bytes. | Keep the rejection for the older wrapper. It says nothing conclusive about compatibility with a new 1.6.0 native reference. Require real demand for that exact pair, a new baseline and an archive-reading workload before reconsidering. |
| StaticArrays | The [matrix workload](../profiles/reuse/static/Manifest.toml) needed no external Artifact. | No additional provider could remove a request here. |

A pin can change unrelated packages. The [original Pixi lock](../examples/pixi-zstd/pixi.lock) selects zstd 1.6.0 h5c3369b_0, curl 8.24.0 and libcurl 8.24.0. The [qualification lock](../examples/pixi-zstd-reuse/pixi.lock) selects zstd 1.5.7 hb78ec9c_7 and both curl packages at 8.23.0. Both already include libiconv 1.18 h0cb94f2_3. The cost of changing an existing workspace must include that wider change.

A candidate should recur in independently maintained locks with the exact provider already installed. Measure cold misses and unique bytes across shared stores before allocating qualification work. Subtract any additional provider downloads and storage. Compare verification time and first correct execution against the native distribution. Require reproducible benefit without changing an application's version constraints or forcing a provider pin. There is no basis here for automatic selection or fallback.

## Limits by product type

- A split Conda package needs a verified owner for each required product and dependency. A missing executable or static archive blocks workloads that need it. The [Libiconv qualification](reuse-libiconv.md) covers two shared libraries for StringEncodings. It does not supply `bin/iconv`.
- Julia's bundled libraries are already installed. Exclude them from savings. A matching system filename does not establish an interchangeable ABI.
- MPI needs an exact implementation, ABI, launcher and dependent-library combination. No MPI workload or compatibility evidence was collected.
- Where a package provides a supported preferences API, test that API separately. A path preference can split library and executable providers. The current planner refuses such ambiguity.

## Maintain or withdraw coverage

The [catalog](../src/resolver/reuse.rs) and [joint approval](../src/resolver/reuse/plan.rs) pin evidence for the [Zstd](reuse-records.md) and [Libiconv](reuse-libiconv.md) inputs. A provider, wrapper or target change needs independent native qualification. Do not overwrite a digest just to accept an update.

To withdraw a record, remove its catalog entry and every combination containing its digest. Retain a rejection test for the changed build. Update the CLI expectations and supported examples. Rebuild, inspect `rgv reuse records`, and check that an old private mapping fails before Julia starts. Verify both native restores, precompile and the native workload with unchanged locks. Users on older binaries must update to receive the withdrawal.

To add a record, review exact builds, products, dependencies and both positive and negative workloads. Test every proposed combination separately, including both import orders, both locked commands, offline precompile and execution, actual loaded paths, zero mapped requests and clean opt-out. Publish the corresponding regression in CI before widening the catalog.
