# Registry caching and on-demand remote lookup profile, 2026-12-10

## Local snapshot

| Configuration | StochParticles median end to end | Sample range | Median registry preparation | Median peak RSS |
| --- | ---: | ---: | ---: | ---: |
| Previous jv | 566.0 ms | 559.3–575.4 ms | — | 363 MiB |
| Current jv, cache disabled | 566.8 ms | 562.9–570.0 ms | 169.0 ms | 366 MiB |
| Current jv, first use | 782.2 ms | 776.5–789.9 ms | 382.5 ms | 367 MiB |
| Current jv, cache hit | 421.6 ms | 417.2–424.7 ms | 12.5 ms | 319 MiB |
| Pkg.jl | 3,705.8 ms | 3,699.5–3,735.2 ms | — | 577 MiB |

Both tools used the same General snapshot and selected identical UUIDs and versions for all 304 non-stdlib packages in StochParticles. With caching disabled, unpacking the registry took **140.4 ms** and parsing the main index took **28.5 ms**. On a cache hit, reading the archive and computing its SHA-256 took **5.7 ms**, while opening SQLite and loading the prepared index took **6.8 ms**. The cache saved about **156 ms** in registry preparation and **145 ms (25.6%)** end to end. Median peak RSS fell by about **47 MiB**.

Creating the database and syncing it to disk took about **203 ms** on first use. The database occupied about **49 MiB**. Across the measured medians, using the same snapshot three times costs less in total than unpacking it on every run. On a cache hit, PubGrub search took **298 ms**, and on-demand dependency reads and conversion took **84 ms**, about **19 ms** more than the **65 ms** from the in-process archive. The median for each stage is calculated separately, so stage medians can differ slightly from the end-to-end total when added.

The unsatisfiable case with eight jobs and seven exclusive slots used a registry directory. Current jv took **245.6 ms** at the median, and previous jv took **237.3 ms**. Their ranges overlapped. Current jv spent about **0.083 ms** preparing the registry and **185.6 ms** searching, excluding dependency queries. Pkg.jl took **20.691 s** end to end, about **84 times** the current jv median on this case. The archive cache mainly helps when a large registry must be prepared.

## GitHub metadata and the Julia package server

Both GitHub and a local directory at General commit `233a5b993488663ac4ff9917fb3d8d965875fab9` selected the same four package versions for `JSON = "=0.21.4"`.

| Configuration | End-to-end time | GitHub requests | Samples |
| --- | ---: | ---: | ---: |
| Local directory at the same commit | 34.1 ms | 0 | 1 |
| GitHub metadata, empty cache | 2,051.6 ms (1,564.0–3,336.1 ms) | 25 | 3 |
| Cached GitHub metadata, offline | 36.9 ms (35.9–39.8 ms) | 0 | 3 |
| Cached metadata, fetch four source trees from the Julia package server | 2,481.6 ms | 0 | 1 |
| Cached metadata and source trees, offline | 744.5 ms | 0 | 1 |

The successful cold response bodies totaled **1,401,631 bytes**, most of which came from `Registry.toml`. The request count includes 404 responses for optional dependency files. The source-fetch stage took **2,445.1 ms**, including Julia startup, download, extraction, and source tree verification. With sources cached, that stage still took **704.4 ms** to start Julia and check the depot. The test verified that four source trees entered the depot and that all four were reused offline with zero downloads. Online timings depend on network and cache conditions. [Julia package server protocol](https://pkgdocs.julialang.org/v1/protocol/#Resources)

## Method and reproduction

- The tests used Linux x86-64, Intel Xeon Platinum 8488C, Julia 1.13.2, and a Rust release build. [samples.json](samples.json) records the SHA-256 of both jv binaries.
- Local runs used a warm OS file cache. Each jv configuration used five fresh processes, Pkg.jl used three, and the run order rotated. Trial 0 was a warmup and is excluded from those counts. Current jv recorded stages with `--profile`. Previous jv and Pkg.jl recorded end-to-end time. Pkg.jl used `targeted_resolve` with a fixed registry. The end-to-end measurements include startup and output.
- Each trial checked project TOML files, including the Project and Manifest, for unintended changes. The script checked the version digest for successful solves and the exit status and explanation for conflicts. Source download was measured separately from resolution previews.
- Get the StochParticles and eight-to-seven projects from the earlier `replay.tar.gz`. The compressed General snapshot SHA-256 is `58b525753525f78a25e5867f5f51530c28e81c7b85a2cd5583a721036c416ed8`. Copy `JSON.Project.toml` to a separate directory as `Project.toml`. For the local GitHub comparison, unpack General at the same commit. [Measurement script](compare.py)

```bash
python3 compare.py \
  --jv /path/to/jv --before /path/to/prior-jv --julia /path/to/julia \
  --fixtures /path/to/inputs --github-tree /path/to/general-commit-directory \
  --json-project /path/to/json-project --commit 233a5b993488663ac4ff9917fb3d8d965875fab9 \
  --pkg-preview ./pkg_preview.jl --output ./retest.json
```
