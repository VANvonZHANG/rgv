"""Compare Julia Pkg and the native preview on a small local registry."""

import argparse
from pathlib import Path
from tempfile import TemporaryDirectory
from uuid import UUID

import resolve
from solvers import Package, build_tests, comparison_solvers, differences, solve


RELEASES = {
    "Left": ("1.0.0",),
    "Right": ("1.0.0",),
    "TwinA": ("1.0.0",),
    "TwinB": ("2.0.0",),
    "Lib_jll": ("1.0.0+2", "1.0.0+10"),
    "Early": ("0.2.2", "0.2.9", "0.3.0", "0.4.9"),
    "Target": ("1.0.0", "2.0.0", "3.0.0", "4.0.0"),
}
IDS = {key: str(UUID(int=i)) for i, key in enumerate(RELEASES, 1)}
DATES = "ade2ca70-3891-5945-98fb-dc099432e06a"
PRINTF = "de0858da-6303-5e67-8744-51eddeeeb8d7"
UNICODE = "4ec0a83e-493e-50e2-b9ac-8f72acf5a8f5"


def tree(key, version):
    return f"{UUID(IDS[key]).int * 10 + RELEASES[key].index(version):040x}"


def identity(registry):
    registry.mkdir()
    index = f'name = "Identity"\nuuid = "{UUID(int=10)}"\n[packages]\n'
    for key, versions in RELEASES.items():
        name = "Twin" if key in ("TwinA", "TwinB") else key
        uuid = IDS[key]
        index += f'{uuid} = {{ name = "{name}", path = "{key}" }}\n'
        package = registry / key
        package.mkdir()
        (package / "Package.toml").write_text(
            f'name = "{name}"\nuuid = "{uuid}"\nrepo = "file:///unused"\n'
        )
        data = ""
        for version in versions:
            data += f'["{version}"]\ngit-tree-sha1 = "{tree(key, version)}"\n'
            if key == "Target" and version == "4.0.0":
                data += "yanked = true\n"
        (package / "Versions.toml").write_text(data)
    (registry / "Registry.toml").write_text(index)
    for parent, child in (("Left", "TwinA"), ("Right", "TwinB")):
        (registry / parent / "Deps.toml").write_text(f'["1"]\nTwin = "{IDS[child]}"\n')
    (registry / "Target/Deps.toml").write_text(f'["1 - 4"]\nDates = "{DATES}"\n')
    (registry / "Target/Compat.toml").write_text('["2"]\nDates = "999"\n["3"]\njulia = "999"\n')


def expected(solver, early):
    # Pkg 1.13.2 accepts Target 2 despite its incompatible Dates requirement.
    target = "2.0.0" if solver == "pkg" else "1.0.0"
    return {
        IDS["Left"]: Package("Left", "1.0.0", IDS["TwinA"], tree("Left", "1.0.0")),
        IDS["Right"]: Package("Right", "1.0.0", IDS["TwinB"], tree("Right", "1.0.0")),
        IDS["TwinA"]: Package("Twin", "1.0.0", "", tree("TwinA", "1.0.0")),
        IDS["TwinB"]: Package("Twin", "2.0.0", "", tree("TwinB", "2.0.0")),
        IDS["Lib_jll"]: Package("Lib_jll", "1.0.0+10", "", tree("Lib_jll", "1.0.0+10")),
        IDS["Early"]: Package("Early", early, "", tree("Early", early)),
        IDS["Target"]: Package("Target", target, DATES, tree("Target", target)),
        DATES: Package("Dates", "1.11.0", PRINTF, "stdlib"),
        PRINTF: Package("Printf", "1.11.0", UNICODE, "stdlib"),
        UNICODE: Package("Unicode", "1.11.0", "", "stdlib"),
    }


def twin_preview(base, registry, julia, binary):
    project = base / "twins"
    project.mkdir()
    left, right = IDS["TwinA"], IDS["TwinB"]
    (project / "Project.toml").write_text(f'[deps]\nLeft = "{IDS["Left"]}"\nRight = "{IDS["Right"]}"\n')
    (project / "Manifest.toml").write_text(
        f'[[Twin]]\nuuid = "{left}"\nversion = "1.0.0"\n'
        f'[[Twin]]\nuuid = "{right}"\nversion = "1.0.0"\n'
    )
    report = resolve.internal_preview(binary, project, registry, julia, "preview")
    assert f"= Twin [{left}] 1.0.0" in report and f"~ Twin [{right}] 1.0.0 -> 2.0.0" in report, report

    (registry / "Right/Compat.toml").write_text('["1"]\nTwin = "1"\n')
    error = resolve.internal_preview(binary, project, registry, julia, "conflict")
    assert "Right 1.0.0" in error and f"Twin [{right}] 1" in error, error
    assert left not in error, error


def weak_cases(base, julia, binary, solvers):
    registry = base / "Weak"
    registry.mkdir()
    resolve.registry_at(registry)
    core = resolve.IDS["CoreLib"]
    client = resolve.IDS["WeakClient"]
    for case, compat in (("alone", None), ("compatible", "2"), ("conflict", "1")):
        project = f'[deps]\nWeakClient = "{client}"\n'
        expected = {client: Package("WeakClient", "1.0.0", "", "0" * 40)}
        if compat:
            project += f'CoreLib = "{core}"\n[compat]\nCoreLib = "{compat}"\n'
            expected[core] = Package("CoreLib", "2.0.0", "", "0" * 40)
            expected[client] = expected[client]._replace(links=core)
        for solver in solvers:
            graph = solve(solver, base / case, project.encode(), registry, julia, binary,
                          conflict=case == "conflict")
            if graph is not None:
                yield from differences(f"{solver} {case}", expected, graph)
        print(f"WeakClient {case} checked with {', '.join(solvers)}")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--julia", type=Path, required=True)
    args, solvers = comparison_solvers(parser)
    julia = args.julia.resolve()
    binary = build_tests(release=False)
    roots = ("Left", "Right", "Lib_jll", "Early", "Target")
    deps = "".join(f'{key} = "{IDS[key]}"\n' for key in roots)
    errors = []
    with TemporaryDirectory() as tmp:
        base = Path(tmp).resolve()
        registry = base / "Identity"
        identity(registry)
        for compat, early in (("0.2.2, =0.4.8", "0.2.9"), ("0.2.2, =0.4.9", "0.4.9")):
            project = f'[deps]\n{deps}[compat]\nEarly = "{compat}"\n'.encode()
            for solver in solvers:
                graph = solve(solver, base / early, project, registry, julia, binary)
                label = f"{solver} with Early {compat}"
                errors.extend(differences(label, expected(solver, early), graph))
                print(label, *(graph.get(IDS[key]) for key in ("Early", "Lib_jll", "Target")))
        twin_preview(base, registry, julia, binary)
        errors.extend(weak_cases(base, julia, binary, solvers))
    if errors:
        raise SystemExit("\n".join(errors))


if __name__ == "__main__":
    main()
