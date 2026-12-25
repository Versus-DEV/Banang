#!/bin/sh
set -eu
src="${1:-target/release/bn}"
dir="${BN_INSTALL_DIR:-$HOME/.local/bin}"
[ -f "$src" ] || { echo "$src not found; run: cargo build --release" >&2; exit 1; }
mkdir -p "$dir"
install -m 755 "$src" "$dir/bn"
echo "installed bn to $dir/bn"
