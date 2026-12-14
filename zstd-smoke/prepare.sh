#!/usr/bin/env bash
set -euo pipefail
fixture=$(dirname "$0")
inventory=$(cat "$fixture/objects.sha256" "$fixture/$(uname -m)-linux-gnu.sha256")
mkdir -p "${1:?usage: prepare.sh MIRROR_DIRECTORY}"
while read -r digest path; do
    mkdir -p "$1/$(dirname "$path")"
    curl --fail --location --silent --show-error --retry 3 \
        "https://storage.julialang.net/$path" --output "$1/$path"
    if [[ $path == registry/* ]]; then
        printf '/%s\n' "$path" > "$1/registries"
    fi
done <<< "$inventory"
(cd "$1" && sha256sum --check -) <<< "$inventory"
