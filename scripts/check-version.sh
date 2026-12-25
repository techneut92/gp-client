#!/bin/sh
# Checks that every file that names the release version agrees with the workspace version (design
# 7.8): Cargo.lock, the rpm spec and its %changelog, the PKGBUILD, the APKBUILD, the Flatpak manifest's
# source tag, the newest metainfo release and CHANGELOG.md.
#
# With a tag, the tag must be v<version> or v<version>-rc.<n>. A release tag (no -rc) also needs
# CHANGELOG.md's newest entry to be `## [<version>] - <date>`, with no [Unreleased] section left, the
# newest metainfo release to carry that date and no `type="development"`, and no git source in
# Cargo.lock. Without a tag, or with an rc tag, CHANGELOG.md may still start with [Unreleased].
#
# --print prints the workspace version. --versions prints the package versions of TAG (or of the
# workspace without one) as key=value lines. An rc tag puts the rc in every package version, sorting
# before the release: deb X.Y.Z~rc.N-1, rpm and appstream X.Y.Z~rc.N, arch X.Y.ZrcN, apk X.Y.Z_rcN.
# version is what the programs print, X.Y.Z-rc.N for an rc tag, and prerelease is rc.N or empty, for the
# GP_PRERELEASE of their build (crates/gp-sso/build.rs).
#
# Usage: scripts/check-version.sh [TAG | --print | --versions [TAG]]
set -eu

root=$(cd "$(dirname "$0")/.." && pwd)
mode=check
case ${1-} in
  --print) mode=print tag= ;;
  --versions) mode=versions tag=${2-} ;;
  *) tag=${1-} ;;
esac
failed=0

fail() {
  echo "FAIL: $*" >&2
  failed=1
}

agree() {
  [ "$2" = "$version" ] || fail "$1 says '$2', the workspace says $version"
}

version=$(sed -n '/^\[workspace\.package\]/,/^\[/s/^version = "\(.*\)"$/\1/p' "$root/Cargo.toml")
if ! printf '%s\n' "$version" | grep -Eqx '[0-9]+\.[0-9]+\.[0-9]+'; then
  echo "FAIL: the workspace version '$version' in Cargo.toml is not X.Y.Z" >&2
  exit 1
fi
if [ "$mode" = print ]; then
  echo "$version"
  exit 0
fi

release=false
rc=
if [ -n "$tag" ]; then
  if [ "$tag" = "v$version" ]; then
    release=true
  elif printf '%s\n' "$tag" | grep -Eqx "v$(printf '%s' "$version" | sed 's/\./\\./g')-rc\.[1-9][0-9]*"; then
    rc=${tag##*-rc.}
  else
    fail "tag $tag is neither v$version nor v$version-rc.N"
  fi
fi

if [ "$mode" = versions ]; then
  [ "$failed" -eq 0 ] || exit 1
  if [ -n "$rc" ]; then
    printf 'version=%s-rc.%s\nprerelease=rc.%s\ndeb=%s~rc.%s-1\nrpm=%s~rc.%s\nappstream=%s~rc.%s\narch=%src%s\napk=%s_rc%s\n' \
      "$version" "$rc" "$rc" "$version" "$rc" "$version" "$rc" "$version" "$rc" "$version" "$rc" "$version" "$rc"
  else
    printf 'version=%s\nprerelease=\ndeb=%s-1\nrpm=%s\nappstream=%s\narch=%s\napk=%s\n' \
      "$version" "$version" "$version" "$version" "$version" "$version"
  fi
  exit 0
fi

agree "Cargo.lock (gp-client)" \
  "$(sed -n '/^name = "gp-client"$/{n;s/^version = "\(.*\)"$/\1/p;}' "$root/Cargo.lock")"

spec=$root/packaging/rpm/gp-client.spec
agree "packaging/rpm/gp-client.spec Version" "$(sed -n 's/^Version:[[:space:]]*\([0-9][0-9.]*\).*/\1/p' "$spec")"
agree "packaging/rpm/gp-client.spec %changelog" \
  "$(sed -n '/^%changelog/,$s/^\* .* - \([0-9][0-9.]*\)-[0-9][0-9]*$/\1/p' "$spec" | head -n 1)"
agree "packaging/arch/PKGBUILD pkgver" "$(sed -n 's/^pkgver=//p' "$root/packaging/arch/PKGBUILD")"
agree "packaging/alpine/APKBUILD pkgver" "$(sed -n 's/^pkgver=//p' "$root/packaging/alpine/APKBUILD")"
agree "packaging/flatpak/io.github.techneut92.GPClient.yml source tag" \
  "$(sed -n 's/^ *tag: v\([0-9][0-9.]*\)$/\1/p' "$root/packaging/flatpak/io.github.techneut92.GPClient.yml" | sort -u)"

metainfo=$root/packaging/linux/io.github.techneut92.GPClient.metainfo.xml
newest=$(grep -m 1 '<release ' "$metainfo" || true)
agree "the newest release in packaging/linux/io.github.techneut92.GPClient.metainfo.xml" \
  "$(printf '%s\n' "$newest" | sed -n 's/.*version="\([^"]*\)".*/\1/p')"

changelog=$root/CHANGELOG.md
first=$(grep -m 1 '^## \[' "$changelog" || true)
dated=$(grep -m 1 -E '^## \[[0-9]' "$changelog" || true)
if $release; then
  date=$(printf '%s\n' "$dated" | sed -n "s/^## \[$version\] - \([0-9]\{4\}-[0-9]\{2\}-[0-9]\{2\}\)$/\1/p")
  if [ -z "$date" ]; then
    fail "CHANGELOG.md's newest entry is '$dated', expected '## [$version] - YYYY-MM-DD'"
  elif [ "$first" != "$dated" ]; then
    fail "CHANGELOG.md still has '$first' above the $version entry"
  else
    case $newest in
      *"date=\"$date\""*) ;;
      *) fail "the metainfo release $version is not dated $date as in CHANGELOG.md" ;;
    esac
    case $newest in
      *'type="development"'*) fail "the metainfo release $version is still marked as development" ;;
    esac
  fi
  if grep -q '^source = "git+' "$root/Cargo.lock"; then
    fail "Cargo.lock has a git source; a release builds only from crates.io, so publish gp-protocol first"
  fi
else
  case $first in
    "## [Unreleased]" | "## [$version] - "*) ;;
    *) fail "CHANGELOG.md starts with '$first', expected [Unreleased] or [$version]" ;;
  esac
fi

[ "$failed" -eq 0 ] && echo "check-version.sh: every file names $version${tag:+ for $tag}"
exit "$failed"
