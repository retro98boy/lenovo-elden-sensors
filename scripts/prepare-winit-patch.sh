#!/bin/bash
set -euo pipefail
root="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)"
ver="0.30.13"
sha="a6755fa58a9f8350bd1e472d4c3fcc25f824ec358933bba33306d0b63df5978d"
dest="$root/rust/target/winit"
crate_file=""

if [[ -f "$dest/.patched-wayland-touch-csd" ]]; then
    exit 0
fi

cargo_home="${CARGO_HOME:-$HOME/.cargo}"
for candidate in "$cargo_home"/registry/cache/*/winit-"$ver".crate; do
    if [[ -f "$candidate" ]]; then
        crate_file="$candidate"
        break
    fi
done

if [[ -z "$crate_file" ]]; then
    mkdir -p "$root/rust/target"
    crate_file="$root/rust/target/winit-$ver.crate"
    curl --fail --location --retry 3 --output "$crate_file" \
        "https://static.crates.io/crates/winit/winit-$ver.crate"
    if ! echo "$sha  $crate_file" | sha256sum --check --quiet; then
        rm -f "$crate_file"
        exit 1
    fi
else
    echo "$sha  $crate_file" | sha256sum --check --quiet
fi
rm -rf "$dest"
mkdir -p "$dest"
tar -xzf "$crate_file" --strip-components=1 -C "$dest"
patch --batch --forward --fuzz=0 -p1 -d "$dest" < "$root/patches/winit-wayland-touch-csd.patch"
touch "$dest/.patched-wayland-touch-csd"
