# Benchmarks and reproduction

| Experiment | Data and materials |
| --- | --- |
| 2026-12-09. Move environment lookup to Rust and profile resolution stages and process reuse | [Report](2026-12-09/report.md) · [Fresh-process samples](2026-12-09/samples.json) · [Probes, fixtures, and scripts](2026-12-09/replay.tar.gz) |
| 2026-12-10. Cache the local registry and fetch GitHub metadata on demand | [Report](2026-12-10/report.md) · [Raw samples](2026-12-10/samples.json) · [Replay script](2026-12-10/compare.py) |
| Julia precompilation cache reuse | [Report and steps](precompile/README.md) · [StaticArrays fixture](precompile/StaticArrays/) |

## Restore the baseline

The `profile-2026-12-09` Git tag identifies the verified source baseline. The `source.sha256` file in `2026-12-09/replay.tar.gz` records the Rust and Cargo file hashes. Run the following commands from the repository root and set `julia` to the Julia 1.13.2 executable.

```bash
julia=/path/to/julia-1.13.2/bin/julia
replay_dir=$(mktemp -d)
git archive profile-2026-12-09 | tar -x -C "$replay_dir"
tar -xzf profiles/2026-12-09/replay.tar.gz -C "$replay_dir"
(cd "$replay_dir" && sha256sum -c replay/source.sha256)
```

Use the original `General.tar.zst` to reproduce the extraction measurements. The local workspace copy is at `profiles/fixtures/General.tar.zst` and can be copied alongside the replay materials. Its SHA-256 is `58b525753525f78a25e5867f5f51530c28e81c7b85a2cd5583a721036c416ed8`. The official server can return a different compression format for the same tree hash. That archive can be used in a separate version-selection check.

```bash
archive="$PWD/profiles/fixtures/General.tar.zst"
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
