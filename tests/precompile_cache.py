"""Exercise Julia cache reuse, concurrent writers and interrupted precompilation."""

import argparse
from hashlib import sha256
import os
from pathlib import Path
import shutil
import signal
import subprocess
from tempfile import TemporaryDirectory
import time

from precompile_cli import Project


def cache(depot):
    return {path.relative_to(depot): sha256(path.read_bytes()).digest()
            for path in (depot / "compiled").rglob("*") if path.is_file()}


def strict(p, value=42, *, app=None, julia=None, env=None, cold=False):
    result = subprocess.run(
        [julia or p.julia, "--startup-file=no", "--compiled-modules=strict",
         f"--project={app or p.app}", "-e",
         f"using CacheTop, CacheOther; @assert CacheTop.value() + CacheOther.value() == {value}"],
        env=env or p.env, text=True, capture_output=True, timeout=120)
    if cold:
        assert result.returncode and "CacheTop" in result.stderr, result
    else:
        assert result.returncode == 0, result


def pkg(p, depot):
    subprocess.run(
        [p.julia, "--startup-file=no", f"--project={p.app}", "-e",
         "using Pkg; Pkg.precompile(; already_instantiated=true, strict=true)"],
        env=dict(p.env, JULIA_DEPOT_PATH=f"{depot}:"), timeout=180, check=True)


def setup(p):
    p.env.update(TRACE=str(p.root), JULIA_NUM_PRECOMPILE_TASKS="1", JULIA_PKG_SERVER="")
    trace = '''
open(joinpath(ENV["TRACE"], string(nameof(@__MODULE__)) * ".log"), "a") do io
    println(io, ENV["JULIA_NUM_PRECOMPILE_TASKS"])
end
'''
    leaf = p.package("CacheLeaf", 851, trace + "value() = 20")
    top = p.package("CacheTop", 852, trace + "import CacheLeaf\nvalue() = 2 * CacheLeaf.value()",
                    f'[deps]\n{leaf}[sources]\nCacheLeaf = {{path = "../CacheLeaf"}}\n')
    other = p.package("CacheOther", 853, trace + "value() = 2")
    (p.app / "Project.toml").write_text(
        f'[deps]\n{top}{other}[sources]\nCacheTop = {{path = "../CacheTop"}}\n'
        'CacheOther = {path = "../CacheOther"}\n')
    p.run("sync", "--registry", p.registry, "--offline")


def reuse(p, compatible, other_minor):
    setup(p)
    leaf = p.root / "CacheLeaf.log"
    top = p.root / "CacheTop.log"
    other = p.root / "CacheOther.log"
    strict(p, cold=True)
    p.run("precompile", "--offline", "--jobs", "2")
    first = cache(p.depot)
    assert any(path.suffix == ".ji" and "CacheTop" in path.parts for path in first)
    strict(p)
    p.run("precompile")
    pkg(p, p.depot)
    copy = shutil.copytree(p.app, p.root / "Copy")
    p.run("precompile", app=copy)
    strict(p, app=copy)
    if compatible:
        assert compatible.resolve() != p.julia.resolve()
        strict(p, julia=compatible)
        p.run("precompile", julia=compatible)
    assert cache(p.depot) == first

    writable = p.root / "writable"
    try:
        subprocess.run(["chmod", "-R", "a-w", p.depot], check=True)
        assert not os.access(p.depot, os.W_OK), "Use an unprivileged account"
        p.run("--reuse-depot", p.depot, "precompile", depot=writable)
        strict(p, env=dict(p.env, JULIA_DEPOT_PATH=f"{writable}:{p.depot}:"))
        assert not cache(writable)
        assert cache(p.depot) == first
    finally:
        subprocess.run(["chmod", "-R", "u+w", p.depot], check=True)
    assert all(log.read_text() == "2\n" for log in (leaf, top, other))

    reference = p.root / "pkg"
    pkg(p, reference)
    original = cache(reference)
    assert any(path.suffix == ".ji" and "CacheTop" in path.parts for path in original)
    p.run("precompile", depot=reference)
    strict(p, env=dict(p.env, JULIA_DEPOT_PATH=f"{reference}:"))
    assert cache(reference) == original
    assert all(log.read_text() == "2\n1\n" for log in (leaf, top, other))

    source = p.root / "CacheLeaf/src/CacheLeaf.jl"
    source.write_text(source.read_text().replace("value() = 20", "value() = 123"))
    p.run("precompile")
    strict(p, value=248)
    assert top.read_text() == leaf.read_text() == "2\n1\n1\n"
    assert other.read_text() == "2\n1\n"
    if other_minor:
        before = cache(p.depot)
        checkout = p.root / "OtherMinor"
        checkout.mkdir()
        shutil.copyfile(p.app / "Project.toml", checkout / "Project.toml")
        p.run("sync", "--registry", p.registry, app=checkout, julia=other_minor)
        strict(p, app=checkout, julia=other_minor, cold=True)
        p.run("precompile", app=checkout, julia=other_minor)
        strict(p, 248, app=checkout, julia=other_minor)
        strict(p, 248)
        after = cache(p.depot)
        assert before.items() <= after.items()
        assert {path.parts[1] for path in after if "CacheTop" in path.parts} == {"v1.12", "v1.13"}


def workspace_limit(p):
    p.env.update(TRACE=str(p.root), JULIA_NUM_PRECOMPILE_TASKS="3")
    source = """
@assert ENV["JULIA_NUM_PRECOMPILE_TASKS"] == "1"
slot = mkdir(joinpath(ENV["TRACE"], "worker"))
sleep(0.25)
rm(slot)
"""
    a = p.package("BudgetA", 861, source)
    b = p.package("BudgetB", 862, source)
    c = p.package("BudgetC", 863, source)
    (p.root / "Project.toml").write_text(
        f'[workspace]\nprojects = ["App"]\n[deps]\n{a}{b}[sources]\n'
        'BudgetA = {path = "BudgetA"}\nBudgetB = {path = "BudgetB"}\n')
    (p.app / "Project.toml").write_text(
        f'[deps]\n{c}[sources]\nBudgetC = {{path = "../BudgetC"}}\n')
    p.run("sync", "--registry", p.registry, "--offline", "--precompile", "--workspace", "--jobs", "1")
    for name in ("BudgetA", "BudgetB", "BudgetC"):
        assert list(p.depot.glob(f"compiled/*/{name}/*.ji")), name


def wait_for_marker(process, path):
    deadline = time.monotonic() + 90
    while not path.exists() or not path.stat().st_size:
        assert process.poll() is None and time.monotonic() < deadline, path
        time.sleep(0.05)


def writers(p, interrupt):
    setup(p)
    source = p.root / "CacheLeaf/src/CacheLeaf.jl"
    with source.open("a") as f:
        f.write('while isfile(joinpath(ENV["TRACE"], "pause"))\n    sleep(0.05)\nend\n')
    hold = p.root / "pause"
    hold.touch()
    trace = p.root / "CacheLeaf.log"
    command = [p.rgv, "--project", p.app, "--julia", p.julia, "--depot", p.depot,
               "precompile", "CacheTop"]
    with subprocess.Popen(command, env=p.env, start_new_session=True) as first:
        try:
            wait_for_marker(first, trace)
            if interrupt:
                os.killpg(first.pid, signal.SIGKILL)
                assert first.wait(timeout=10) == -signal.SIGKILL
                hold.unlink()
                strict(p, cold=True)
            else:
                competing = [*command, "CacheOther", "--jobs", "2"]
                with subprocess.Popen(competing, env=p.env, start_new_session=True) as second:
                    try:
                        wait_for_marker(second, p.root / "CacheOther.log")
                        assert second.poll() is None and first.poll() is None
                        hold.unlink()
                        assert second.wait(timeout=120) == 0
                    finally:
                        if second.poll() is None:
                            os.killpg(second.pid, signal.SIGKILL)
                assert first.wait(timeout=120) == 0
        finally:
            if first.poll() is None:
                os.killpg(first.pid, signal.SIGKILL)
    p.run("precompile", "--offline")
    strict(p)
    assert trace.read_text().splitlines() == ["1"] * (2 if interrupt else 1)
    assert len((p.root / "CacheTop.log").read_text().splitlines()) == 1
    assert (p.root / "CacheOther.log").read_text() == ("1\n" if interrupt else "2\n")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("rgv", type=Path)
    parser.add_argument("julia", type=Path)
    parser.add_argument("--compatible", type=Path)
    parser.add_argument("--other-minor", type=Path)
    args = parser.parse_args()
    with TemporaryDirectory() as tmp:
        reuse(Project(Path(tmp), args.rgv, args.julia), args.compatible, args.other_minor)
    with TemporaryDirectory() as tmp:
        workspace_limit(Project(Path(tmp), args.rgv, args.julia))
    for interrupt in (False, True):
        with TemporaryDirectory() as tmp:
            writers(Project(Path(tmp), args.rgv, args.julia), interrupt)
