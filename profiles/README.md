# Benchmarks and reproduction

| Experiment | Data and materials |
| --- | --- |
| 2026-12-09. Move environment lookup to Rust and profile resolution stages and process reuse | [Report](2026-12-09/report.md) · [Fresh-process samples](2026-12-09/samples.json) · [Probes, fixtures, and scripts](2026-12-09/replay.tar.gz) |
| 2026-12-10. Cache the local registry and fetch GitHub metadata on demand | [Report](2026-12-10/report.md) · [Raw samples](2026-12-10/samples.json) · [Replay script](2026-12-10/compare.py) |
| Julia precompilation cache reuse | [Report and steps](precompile/README.md) · [StaticArrays fixture](precompile/StaticArrays/) |

## What is available in a fresh clone

The replay bundle contains the StochParticles project, the synthetic eight-to-seven registry, the profiling scripts, and source checksums. The StaticArrays project, Manifest and smoke script are tracked directly. You can run the [ordinary CLI checks](../README.md#run-the-checks) without a General snapshot. The commands below that measure registry archive extraction require the original compressed archive as a separate input.

## Restore the baseline

The `profile-2026-12-09` Git tag identifies the verified source baseline. The `source.sha256` file in `2026-12-09/replay.tar.gz` records the Rust and Cargo file hashes. Run the following commands from the repository root and set `julia` to the Julia 1.13.2 executable.

```bash
julia=/path/to/julia-1.13.2/bin/julia
replay_dir=$(mktemp -d)
git archive profile-2026-12-09 | tar -x -C "$replay_dir"
tar -xzf profiles/2026-12-09/replay.tar.gz -C "$replay_dir"
(cd "$replay_dir" && sha256sum -c replay/source.sha256)
```

Supply the original `General.tar.zst` to reproduce extraction measurements. The repository ignores `profiles/fixtures/`. Set `archive` to a copy you obtained separately and verify the compressed bytes before running the benchmark. A different encoding of the same registry tree can be used to check version selection, but compression and extraction timings depend on the exact archive.

```bash
archive=/path/to/original/General.tar.zst
printf '%s  %s\n' 58b525753525f78a25e5867f5f51530c28e81c7b85a2cd5583a721036c416ed8 "$archive" | sha256sum -c -
bash "$replay_dir/replay/run.sh" "$replay_dir" "$julia" "$archive" "$replay_dir/first-profile"
```

## Replay the cache and remote lookup benchmarks

```bash
cargo build --release --locked
cargo build --manifest-path "$replay_dir/Cargo.toml" --release --locked
commit=233a5b993488663ac4ff9917fb3d8d965875fab9
mkdir "$replay_dir/general" "$replay_dir/json"
curl -fsSL "https://codeload.github.com/JuliaRegistries/General/tar.gz/$commit" \
  | tar -xz --strip-components=1 -C "$replay_dir/general"
cp "$archive" "$replay_dir/replay/inputs/general/General.tar.zst"
cp profiles/2026-12-10/JSON.Project.toml "$replay_dir/json/Project.toml"
python3 profiles/2026-12-10/compare.py \
  --jv "$PWD/target/release/jv" --before "$replay_dir/target/release/jv" \
  --julia "$julia" --fixtures "$replay_dir/replay/inputs" \
  --github-tree "$replay_dir/general" --json-project "$replay_dir/json" --commit "$commit" \
  --pkg-preview "$PWD/profiles/2026-12-10/pkg_preview.jl" \
  --output "$replay_dir/registry-profile.json"
```

Absolute paths in the historical samples record the original run. The commands above supply input and output paths for a new run.
