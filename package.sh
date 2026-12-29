#!/bin/sh
set -eu
cd "$(dirname "$0")"

if ! command -v makepkg >/dev/null 2>&1; then
    printf '%s\n' 'Arch packaging requires makepkg from the pacman package.' >&2
    exit 1
fi

version=$(
    cargo metadata --format-version 1 --no-deps --locked |
        python3 -c 'import json, sys; print(next(p["version"] for p in json.load(sys.stdin)["packages"] if p["name"] == "dog-companion"))'
)
out=${CARGO_TARGET_DIR:-target}
mkdir -p "$out"
out=$(cd "$out" && pwd)

export DOG_COMPANION_SOURCE="$PWD"
export DOG_COMPANION_TARGET="$out"
export DOG_COMPANION_PKGVER="$(printf '%s' "$version" | tr '-' '_')"
export PKGDEST="$out"

build_dir=$(mktemp -d)
trap 'rm -rf -- "$build_dir"' EXIT
cp packaging/arch/PKGBUILD "$build_dir/"
cd "$build_dir"
makepkg --force
