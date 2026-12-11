#!/bin/sh
# Generates cargo-sources.json, the vendored crates of the offline Flatpak build, from Cargo.lock with
# the vendored flatpak-cargo-generator.py (needs Python 3 with aiohttp, PyYAML and tomlkit).
# With --check, fails when the committed file differs from a fresh one.
set -eu

here=$(cd "$(dirname "$0")" && pwd)
root=$(cd "$here/../.." && pwd)
python=${PYTHON:-python3}

case ${1-} in
  --check)
    fresh=$(mktemp)
    trap 'rm -f "$fresh"' EXIT
    "$python" "$here/flatpak-cargo-generator.py" "$root/Cargo.lock" -o "$fresh"
    if ! cmp -s "$fresh" "$here/cargo-sources.json"; then
      echo "cargo-sources.json is stale: run packaging/flatpak/cargo-sources.sh and commit the result" >&2
      exit 1
    fi
    ;;
  "")
    "$python" "$here/flatpak-cargo-generator.py" "$root/Cargo.lock" -o "$here/cargo-sources.json"
    ;;
  *)
    echo "usage: cargo-sources.sh [--check]" >&2
    exit 2
    ;;
esac
