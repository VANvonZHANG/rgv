"""Build a local registry where two parents depend on different Twins."""

import os
from pathlib import Path
import subprocess
from uuid import UUID


def archive(source, target):
    env = {k: v for k, v in os.environ.items() if not k.startswith("GIT_")}
    env.update(GIT_CONFIG_GLOBAL=os.devnull, GIT_CONFIG_NOSYSTEM="1")

    def git(*args):
        return subprocess.check_output(["git", *args], cwd=source, env=env, text=True,
                                       timeout=30).strip()

    git("init", "-q", "--object-format=sha1")
    git("add", ".")
    tree = git("write-tree")
    target = target / tree
    target.parent.mkdir(parents=True, exist_ok=True)
    git("archive", "--format=tar.gz", "-o", target, tree)
    return tree


def fixtures(root: Path):
    mirror = root / "mirror"
    registry = root / "fixture/registries/Identity"
    registry.mkdir(parents=True)
    registry_id = UUID(int=10)
    index = f'name = "Identity"\nuuid = "{registry_id}"\n[packages]\n'
    project = "[deps]\n"
    for i, name, child in [(1, "Left", 2), (2, "Twin", None), (3, "Twin", None), (4, "Right", 3)]:
        uuid = UUID(int=i)
        index += f'{uuid} = {{name = "{name}", path = "{i}"}}\n'
        package = registry / str(i)
        package.mkdir()
        identity = f'name = "{name}"\nuuid = "{uuid}"\n'
        (package / "Package.toml").write_text(identity + 'repo = "file:///unused"\n')
        source = root / "sources" / str(i)
        (source / "src").mkdir(parents=True)
        metadata = identity + 'version = "1.0.0"\n'
        if child:
            deps = f'Twin = "{UUID(int=child)}"\n'
            (package / "Deps.toml").write_text('["1"]\n' + deps)
            metadata += "[deps]\n" + deps
            project += f'{name} = "{uuid}"\n'
            body = "import Twin\nvalue() = Twin.value()"
        else:
            body = f"value() = {i}"
        entry = "src/Alt.jl" if i == 2 else f"src/{name}.jl"
        if i == 2:
            metadata += f'entryfile = "{entry}"\n'
        (source / "Project.toml").write_text(metadata)
        (source / entry).write_text(f"module {name}\n{body}\nend\n")
        tree = archive(source, mirror / "package" / str(uuid))
        (package / "Versions.toml").write_text(f'["1.0.0"]\ngit-tree-sha1 = "{tree}"\n')
    (registry / "Registry.toml").write_text(index)
    tree = archive(registry, mirror / "registry" / str(registry_id))
    (mirror / "registries").write_text(f"/registry/{registry_id}/{tree}\n")
    return mirror, registry, project.encode(), """
using Left, Right
@assert Left.value() == 2
@assert Right.value() == 3
"""
