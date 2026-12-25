#!/bin/sh
# Builds the GP Client Flatpak bundle from the committed HEAD of this checkout, through the release
# manifest with its source pointed at this clone. Uncommitted changes are not in the build.
#
# Needs flatpak-builder (or the org.flatpak.Builder app) and the manifest's runtime and SDK:
#   flatpak install --user flathub org.gnome.Platform//51 org.gnome.Sdk//51 \
#     org.freedesktop.Sdk.Extension.rust-stable//26.08
#
# Usage: packaging/flatpak/flatpak-build.sh [OUT_DIR]   (default: target/flatpak)
set -eu

here=$(cd "$(dirname "$0")" && pwd)
root=$(cd "$here/../.." && pwd)
out=${1:-$root/target/flatpak}
arch=$(uname -m)
app=io.github.techneut92.GPClient

"$here/manifest-for-commit.sh" "$root" HEAD "$out"

if command -v flatpak-builder >/dev/null 2>&1; then
  set -- flatpak-builder
else
  set -- flatpak run org.flatpak.Builder
fi
"$@" --force-clean --disable-rofiles-fuse --state-dir="$out/state" --repo="$out/repo" \
  "$out/build" "$out/$app.yml"
flatpak build-bundle --runtime-repo=https://dl.flathub.org/repo/flathub.flatpakrepo \
  "$out/repo" "$out/$app-$arch.flatpak" "$app" master
echo "Built $out/$app-$arch.flatpak"
