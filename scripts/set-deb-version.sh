#!/bin/bash
set -euo pipefail

distro="${1:?Usage: set-deb-version.sh <distro>}"
if [[ ! "$distro" =~ ^[a-z0-9-]+$ ]]; then
    echo "Invalid distro codename: $distro" >&2
    exit 1
fi

root="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)"
changelog="$root/debian/changelog"
first_line="$(head -n 1 "$changelog")"

re='^([a-z0-9-]+) \(([^)~]+)(~[^)]+)?\) [a-z0-9-]+(; .*)$'
if [[ ! "$first_line" =~ $re ]]; then
    echo "Unexpected debian/changelog header: $first_line" >&2
    exit 1
fi

pkg="${BASH_REMATCH[1]}"
base_version="${BASH_REMATCH[2]}"
trailer="${BASH_REMATCH[4]}"
new_line="$pkg (${base_version}~${distro}) ${distro}${trailer}"

tmp="$(mktemp "$changelog.XXXXXX")"
trap 'rm -f "$tmp"' EXIT
{
    printf '%s\n' "$new_line"
    tail -n +2 "$changelog"
} > "$tmp"
chmod 0644 "$tmp"
mv "$tmp" "$changelog"
