# Benchmarks and reproduction

| Experiment | Data and materials |
| --- | --- |
| 2026-12-09. Move environment lookup to Rust and profile resolution stages and process reuse | [Report](2026-12-09/report.md) · [Fresh-process samples](2026-12-09/samples.json) · [Probes, fixtures, and scripts](2026-12-09/replay.tar.gz) |
| 2026-12-10. Cache the local registry and fetch GitHub metadata on demand | [Report](2026-12-10/report.md) · [Raw samples](2026-12-10/samples.json) · [Historical replay script](https://github.com/VANvonZHANG/rgv/blob/378d99df02328e1e30e32f1e6e8e813fd1027486/profiles/2026-12-10/compare.py) |
| 2026-12-15. Compare resolvo, PubGrub and Julia Pkg on StochParticles and an unsatisfiable project | [Report and steps](2026-12-15/report.md) · [Raw samples](2026-12-15/samples.csv) · [Historical replay script](https://github.com/VANvonZHANG/rgv/blob/378d99df02328e1e30e32f1e6e8e813fd1027486/tests/benchmark.py) |
| Julia precompilation cache reuse | [Report and steps](precompile/README.md) · [StaticArrays fixture](precompile/StaticArrays/) |

## What is available in a fresh clone

The replay bundle contains the StochParticles project, the synthetic eight-to-seven registry, the profiling scripts, and source checksums. The StaticArrays project, Manifest and smoke script are tracked directly. You can run the [ordinary CLI checks](../README.md#run-the-checks) without a General snapshot. The commands below that measure registry archive extraction require the original compressed archive as a separate input.

## Restore the baseline

The `profile-2026-12-09` Git tag identifies the verified source baseline. The `source.sha256` file in `2026-12-09/replay.tar.gz` records the Rust and Cargo file hashes. Run the following commands from the repository root and set `julia` to the Julia 1.13.2 executable.

```bash
julia=/path/to/julia-1.13.2/bin/julia
replay_dir=$(mktemp -d)
git archive profile-2026-12-09 | tar -x -C "$replay_dir"
cp LICENSE "$replay_dir/LICENSE"
tar -xzf profiles/2026-12-09/replay.tar.gz -C "$replay_dir"
(cd "$replay_dir" && sha256sum -c replay/source.sha256)
```

Fetch the zstd-compressed snapshot from Julia storage or use an existing copy with the same SHA-256. The URL identifies the General registry UUID and tree. The script below also checks the compressed bytes because extraction timings depend on the encoding.

```bash
set -e
archive="$replay_dir/General.tar.zst"
curl --fail --location --output "$archive" \
  https://storage.julialang.net/registry/23338594-aafe-5451-b93e-139f81909106/5468eb9bc237fd36a0b9f767c0c79c0ff7ba87db.tar.zst
printf '%s  %s\n' 58b525753525f78a25e5867f5f51530c28e81c7b85a2cd5583a721036c416ed8 "$archive" | sha256sum -c -
bash "$replay_dir/replay/run.sh" "$replay_dir" "$julia" "$archive" "$replay_dir/first-profile"
```

## Compare current previews with Julia Pkg

After unpacking the replay bundle and verifying the archive above, run the current CLI against the same local registries as Pkg. One trial checks the StochParticles and JSON selections and the eight-to-seven conflict.

```bash
cargo build --release --locked
mkdir -p "$replay_dir/replay/inputs/general"
cp "$archive" "$replay_dir/replay/inputs/general/General.tar.zst"
python3 profiles/2026-12-10/compare.py \
  --rgv "$PWD/target/release/rgv" --julia "$julia" \
  --fixtures "$replay_dir/replay/inputs" --trials 1 \
  --output "$replay_dir/current-previews.json"
```

## Replay the cache and remote lookup benchmarks

These experiments require the retired solver, registry caches and profiling flags. Build the candidate from the last revision before the switch to resolvo. The [current comparison suite](../tests/README.md) checks resolvo against Julia Pkg.

```bash
prototype="$replay_dir/prototype"
mkdir "$prototype"
git archive 378d99df02328e1e30e32f1e6e8e813fd1027486 | tar -x -C "$prototype"
cargo build --manifest-path "$prototype/Cargo.toml" --release --locked
cargo build --manifest-path "$replay_dir/Cargo.toml" --release --locked
commit=233a5b993488663ac4ff9917fb3d8d965875fab9
mkdir "$replay_dir/general" "$replay_dir/json"
curl -fsSL "https://codeload.github.com/JuliaRegistries/General/tar.gz/$commit" \
  | tar -xz --strip-components=1 -C "$replay_dir/general"
cp "$archive" "$replay_dir/replay/inputs/general/General.tar.zst"
cp profiles/2026-12-10/JSON.Project.toml "$replay_dir/json/Project.toml"
python3 "$prototype/profiles/2026-12-10/compare.py" \
  --rgv "$prototype/target/release/rgv" --before "$replay_dir/target/release/jv" \
  --julia "$julia" --fixtures "$replay_dir/replay/inputs" \
  --github-tree "$replay_dir/general" --json-project "$replay_dir/json" --commit "$commit" \
  --pkg-preview "$PWD/profiles/2026-12-10/pkg_preview.jl" \
  --output "$replay_dir/registry-profile.json"
```

Absolute paths in the historical samples record the original run. The commands above supply input and output paths for a new run.

## Fixture sources

- The replay bundle includes project metadata for StochParticles 0.14.0, copyright (c) 2026 Fan Zhang. Its MIT license uses the same terms as the [repository license](../LICENSE). [Upstream project](https://github.com/VANvonZHANG/StochParticles.jl/tree/v0.14.0)
- The replay's Julia tracing script instruments the user's installed Pkg.jl and includes short fragments of its resolver. Pkg.jl is MIT licensed, copyright (c) 2017-2021 Stefan Karpinski, Kristoffer Carlsson, Fredrik Ekre, David Varela, Ian Butterworth, and contributors. [License terms](../LICENSE) · [Upstream attribution](https://github.com/JuliaLang/Pkg.jl/blob/v1.13.0/LICENSE.md)
- The General snapshot is downloaded separately and contains its own `LICENSE.md`. The StaticArrays fixture includes a Julia project, a generated Manifest and a smoke script. Julia retrieves the listed packages separately under their respective licenses.
