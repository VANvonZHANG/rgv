# Naming the Julia project tool

The repository and CLI were named `jv` on December 10, 2026. The short command is easy to type, and the `j` suggests Julia. **jv for Julia** is a descriptive project title. One possible summary is "Restore Julia project dependencies, warm package caches, and run scripts."

## Where `uv` got its name

In October 2024, Charlie Marsh explained that to him, `uv` meant *ultraviolet*. The Astral team also liked associations such as *universal*. The team considered availability on channels such as PyPI, collisions with other software, and ease of typing. An earlier comment said the PyPI name was transferred to the team. *Universal Virtual* was a suggested reading in the original discussion. [Charlie Marsh's explanation](https://github.com/astral-sh/uv/issues/8149) · [Early Astral discussion](https://github.com/astral-sh/uv/issues/1349) · [LWN discussion](https://lwn.net/Articles/986657/)

`uv python` manages Python versions. For example, `uv python install` installs Python, `uv python list` lists versions, and `uv python pin` records a project's version. [uv documentation](https://docs.astral.sh/uv/guides/install-python/)

## Names considered

| Name | Idea | Trade-off |
| --- | --- | --- |
| `ir` | Infrared as a counterpart to ultraviolet | A direct reference to the spectrum. In isolation it gives little indication of Julia and can be confused with compiler IR. |
| `ray` | Light and speed | Easy to say. The Ray distributed framework already uses the command. [Ray documentation](https://docs.ray.io/en/latest/ray-core/starting-ray.html) |
| `lux` | A short name associated with light | An existing video downloader uses the name. [Lux](https://github.com/iawia002/lux) |
| `jlx` | Julia's `.jl` suffix and an association with execution | Suggests Julia, but can sound like a script launcher. A JSON logging tool already uses the name. [zig-jlx](https://github.com/hrgdavor/zig-jlx) |
| `rgb` | Three colored dots in the Julia logo | RGB stands for red, green, and blue. The dots to the right of the logo are red, green, and purple. [Julia logo](https://github.com/JuliaLang/julia-logo-graphics) |
| `c`, `v`, and `vel` | Speed of light or velocity | Very short names are harder to search for. `vel` is easier to distinguish, but leaves the Julia connection implicit. |
| `jup` | Julia Package and a resemblance to Juliaup | Can be mistaken for a short name for Juliaup, which already manages Julia installations and versions. [Juliaup](https://github.com/JuliaLang/juliaup) |
| `ion` | Scientific computing and particles | Easy to say. The Redox shell already uses the name. [Ion shell](https://github.com/redox-os/ion) |

## Why `jv`

The prototype already used `jv sync`, `jv resolve`, `jv precompile`, and `jv run`. The verbs tell users what each command does. One proposed reading takes **J from Julia and V from violet**. It recalls the purple dot in the Julia logo and the discussion of ultraviolet. [README](../../README.md) · [Julia logo](https://github.com/JuliaLang/julia-logo-graphics)

Typing `jv sync` and searching for `jv Julia` test different properties of the name. A JSON viewer already uses `jv`, so **jv for Julia** can help people recognize the project in search results. The initial checks covered the local zsh PATH and GitHub. Release channels and command names on target systems still need their own checks. [Existing jv JSON viewer](https://github.com/maxzender/jv)
