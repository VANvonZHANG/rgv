"""A package with one scalar extension and a second requiring two triggers."""

from uuid import UUID

from manifest_twins import archive


NAMES = ("Palette", "Ink", "Paper")
IDS = {name: UUID(int=i) for i, name in enumerate(NAMES, 30)}
TRIGGERS = "".join(f'{name} = "{IDS[name]}"\n' for name in NAMES[1:])


def fixtures(root):
    mirror = root / "mirror"
    registry = root / "fixture/registries/Optional"
    registry.mkdir(parents=True)
    rid = UUID(int=29)
    index = f'name = "Optional"\nuuid = "{rid}"\n[packages]\n'
    for name, uuid in IDS.items():
        index += f'{uuid} = {{name = "{name}", path = "{name}"}}\n'
        package = registry / name
        package.mkdir()
        header = f'name = "{name}"\nuuid = "{uuid}"\n'
        (package / "Package.toml").write_text(header + 'repo = "file:///unused"\n')
        source = root / "sources" / name
        (source / "src").mkdir(parents=True)
        project = header + 'version = "1.0.0"\n'
        body = ""
        if name == "Palette":
            (package / "WeakDeps.toml").write_text('["1"]\n' + TRIGGERS)
            (package / "WeakCompat.toml").write_text('["1"]\nInk = "1"\nPaper = "1"\n')
            project += (f'[deps]\nInk = "{IDS["Ink"]}"\n[weakdeps]\n' + TRIGGERS
                        + '[extensions]\nInkExt = "Ink"\nPrintExt = ["Paper", "Ink"]\n')
            body = "shade(::Any) = :plain\nprintable(::Any) = false"
            ext = source / "ext"
            ext.mkdir()
            (ext / "InkExt.jl").write_text("""module InkExt
using Palette, Ink
Palette.shade(::Ink.Sample) = :black
end
""")
            (ext / "PrintExt.jl").write_text("""module PrintExt
using Palette, Ink, Paper
Palette.printable(::Paper.Sample) = true
end
""")
        else:
            body = "struct Sample end"
        (source / "Project.toml").write_text(project)
        (source / f"src/{name}.jl").write_text(f"module {name}\n{body}\nend\n")
        tree = archive(source, mirror / "package" / str(uuid))
        (package / "Versions.toml").write_text(f'["1.0.0"]\ngit-tree-sha1 = "{tree}"\n')
    (registry / "Registry.toml").write_text(index)
    tree = archive(registry, mirror / "registry" / str(rid))
    (mirror / "registries").write_text(f"/registry/{rid}/{tree}\n")
    return mirror, registry


def case(count):
    project = "[deps]\n" + "".join(f'{name} = "{IDS[name]}"\n' for name in NAMES[:count])
    smoke = """
using Palette
@assert Palette.shade(nothing) == :plain
@assert isnothing(Base.get_extension(Palette, :InkExt))
@assert isnothing(Base.get_extension(Palette, :PrintExt))
"""
    if count >= 2:
        smoke += """
using Ink
@assert Palette.shade(Ink.Sample()) == :black
@assert which(Palette.shade, (Ink.Sample,)).module === Base.get_extension(Palette, :InkExt)
@assert isnothing(Base.get_extension(Palette, :PrintExt))
"""
    if count == 3:
        smoke += """
using Paper
@assert Palette.printable(Paper.Sample())
@assert which(Palette.printable, (Paper.Sample,)).module === Base.get_extension(Palette, :PrintExt)
"""
    return project.encode(), smoke
