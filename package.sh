#!/bin/sh
set -eu
cd "$(dirname "$0")"
cargo build --release --locked
out=${CARGO_TARGET_DIR:-target}
dir="$out/dog-companion"
mkdir -p "$dir"
install -m755 "$out/release/dog-companion" packaging/install.sh "$dir/"
install -m644 packaging/dog-companion.png "$dir/"
tar -C "$out" -czf "$out/dog-companion-linux-$(uname -m).tar.gz" dog-companion
