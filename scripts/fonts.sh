#!/usr/bin/env bash
# Writes the fonts GP Client bundles to assets/fonts/ (design 1.11): static Adwaita Sans faces at
# every weight the UI uses, Adwaita Mono Regular and the licence. GPUI rasterizes a variable face at
# its default instance only, so each weight is instantiated once here and the TTFs are committed.
# Needs curl, tar, sha256sum and uv (for fonttools). Run it again only to move to a new release.
set -euo pipefail

version=51.0
sha256=fa104ae2c1b96580d322f563ffe8b2dfca5296b0eca4971efd2d8011405123d2
fonttools=4.69.1
# tokens::WEIGHTS; opsz stays at the default 14, as GPUI does no optical sizing.
weights=(400 500 550 560 600 620 640 650 680 700)

root=$(cd "$(dirname "$0")/.." && pwd)
out="$root/assets/fonts"
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

tarball="$work/adwaita-fonts-$version.tar.xz"
curl -fsSL -o "$tarball" "https://download.gnome.org/sources/adwaita-fonts/${version%%.*}/adwaita-fonts-$version.tar.xz"
echo "$sha256  $tarball" | sha256sum -c --quiet
tar -xJf "$tarball" -C "$work"
src="$work/adwaita-fonts-$version"

mkdir -p "$out"
for weight in "${weights[@]}"; do
  uvx --from "fonttools==$fonttools" fonttools varLib.instancer --static --quiet \
    -o "$out/AdwaitaSans-$weight.ttf" "$src/sans/AdwaitaSans-Regular.ttf" "wght=$weight" opsz=14
done
cp "$src/mono/AdwaitaMono-Regular.ttf" "$out/AdwaitaMono-Regular.ttf"
cp "$src/LICENSE" "$out/OFL.txt"
