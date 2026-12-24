#!/bin/sh
# Checks the release assets of TAG in DIR before they are uploaded (design 1.16, 7.8). The Flatpak
# bundle exists per architecture, which the update flow downloads, plus an x86_64 copy without the
# architecture in its name, which GP Client 1.6.1 downloads to update itself. The deb, rpm and Arch
# packages carry the package versions of TAG (scripts/check-version.sh --versions), and the installer for
# Windows the version of its programs, X.Y.Z also for an rc. An Alpine package is optional (it ships only
# when the musl build passed the capture tests), and SHA256SUMS lists every file in DIR exactly once and
# matches it. Nothing else is released, so no AppImage, Flathub tarball or 1.x asset. Asset names have `-`
# where a package version has `~`, which GitHub would turn into a dot.
#
# Usage: scripts/release-assets-check.sh DIR TAG
set -eu

if [ $# -ne 2 ]; then
  echo "usage: release-assets-check.sh DIR TAG" >&2
  exit 2
fi
dir=$1
tag=$2
root=$(cd "$(dirname "$0")/.." && pwd)
versions=$("$root/scripts/check-version.sh" --versions "$tag") || exit 2
failed=0

fail() {
  echo "FAIL: $*" >&2
  failed=1
}

get() {
  printf '%s\n' "$versions" | sed -n "s/^$1=//p" | tr '~' '-'
}

bundle=io.github.techneut92.GPClient
installer=gp-client-$(get version)-x64-setup.exe
deb=$(get deb)
rpm=$(get rpm)
arch=$(get arch)
apk=$(get apk)

for asset in \
  SHA256SUMS \
  "$bundle.flatpak" \
  "$bundle-x86_64.flatpak" \
  "$bundle-aarch64.flatpak" \
  "gp-client_${deb}_amd64.deb" \
  "gp-client_${deb}_arm64.deb" \
  "gp-client-$rpm-1.x86_64.rpm" \
  "gp-client-$rpm-1.aarch64.rpm" \
  "gp-client-$arch-1-x86_64.pkg.tar.zst" \
  "$installer"; do
  [ -f "$dir/$asset" ] || fail "$asset is missing"
done

if [ -f "$dir/$bundle.flatpak" ] && [ -f "$dir/$bundle-x86_64.flatpak" ]; then
  cmp -s "$dir/$bundle.flatpak" "$dir/$bundle-x86_64.flatpak" || fail "$bundle.flatpak is not the x86_64 bundle"
fi

for path in "$dir"/*; do
  name=${path##*/}
  case $name in
    SHA256SUMS | "$bundle.flatpak" | "$bundle-x86_64.flatpak" | "$bundle-aarch64.flatpak") ;;
    "gp-client_${deb}_amd64.deb" | "gp-client_${deb}_arm64.deb") ;;
    "gp-client-$rpm-1.x86_64.rpm" | "gp-client-$rpm-1.aarch64.rpm") ;;
    "gp-client-$arch-1-x86_64.pkg.tar.zst") ;;
    "gp-client-$apk-r0-x86_64.apk" | "gp-client-$apk-r0-aarch64.apk") ;;
    "$installer") ;;
    *.AppImage | *flathub.tar.gz | GP.Client*) fail "$name must not be released" ;;
    *) fail "$name is not a release asset of $tag" ;;
  esac
done

if [ -f "$dir/SHA256SUMS" ]; then
  work=$(mktemp -d)
  trap 'rm -rf "$work"' EXIT
  awk '{ sub(/^\*/, "", $2); print $2 }' "$dir/SHA256SUMS" | sort >"$work/listed"
  (cd "$dir" && find . -maxdepth 1 -type f ! -name SHA256SUMS) | sed 's|^\./||' | sort >"$work/present"
  if ! diff "$work/listed" "$work/present" >"$work/diff"; then
    fail "SHA256SUMS does not list exactly the assets (<: listed only, >: present only)"
    cat "$work/diff" >&2
  fi
  duplicates=$(uniq -d "$work/listed")
  [ -z "$duplicates" ] || fail "SHA256SUMS lists twice: $duplicates"
  (cd "$dir" && sha256sum --check --strict --quiet SHA256SUMS) || fail "SHA256SUMS does not match the assets"
fi

[ "$failed" -eq 0 ] && echo "release-assets-check.sh: the assets of $tag are complete and match SHA256SUMS"
exit "$failed"
