# Why RGV for Julia?

<img src="../../assets/rgv-icon.png" alt="RGV package icon" width="64">

The project and command take their name from Julia's three-dot icon. From left to right, its dots are red, green and purple. R and G name the first two colors. We chose V for *violet* to connect the purple dot with *ultraviolet*. Julia's own graphics code calls the color `julia_purple`. [Julia icon](https://github.com/JuliaLang/julia-logo-graphics/blob/master/images/julia-dots.svg) · [Julia color names](https://github.com/JuliaLang/julia-logo-graphics/blob/master/src/compare_color_to_named_colors.jl)

Use **RGV for Julia** for the project and `rgv` for the command. The original prototype was called `jv`; that spelling still appears in its Git tags, benchmark reports and recorded output.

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
