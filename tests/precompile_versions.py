"""Select the pinned and latest patch releases once each, plus advisory builds."""

import json
import re
import sys


def matrix(catalog):
    stable = {tuple(map(int, v.split("."))) for v, entry in catalog.items()
              if entry["stable"] and re.fullmatch(r"\d+\.\d+\.\d+", v)}
    versions = {(1, 12, 7), (1, 13, 2)}
    for series in ((1, 12), (1, 13)):
        versions.add(max(v for v in stable if v[:2] == series))
    for version in sorted(versions):
        yield dict(version=".".join(map(str, version)), runner="ubuntu-24.04", advisory=False)
    yield dict(version="1.12.7", runner="ubuntu-24.04-arm", advisory=False)

    candidates = {}
    for name in catalog:
        match = re.fullmatch(r"(\d+)\.(\d+)\.(\d+)-rc(\d+)", name)
        if match:
            *version, rc = map(int, match.groups())
            version = tuple(version)
            if version > max(stable):
                candidates[version] = max(rc, candidates.get(version, 0))
    if candidates:
        next_version = min(candidates)
        release = ".".join(map(str, next_version))
        yield dict(version=f"{release}-rc{candidates[next_version]}", runner="ubuntu-24.04", advisory=True)
    yield dict(version="nightly", runner="ubuntu-24.04", advisory=True)


if __name__ == "__main__":
    print(json.dumps({"include": list(matrix(json.load(sys.stdin)))}))
