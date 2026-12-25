#!/bin/sh
# Builds the source RPM of the committed HEAD from gp-client.spec and a git archive tarball. For an rc
# tag (vX.Y.Z-rc.N) the spec in the SRPM gets `%global prerelease rc.N`: the package is X.Y.Z~rc.N,
# which sorts before X.Y.Z, its programs say X.Y.Z-rc.N, and the SRPM rebuilds as that anywhere, COPR
# included. A tag whose version is not the spec's fails. Uncommitted changes are not in the tarball.
#
# Usage: packaging/rpm/srpm.sh [TAG] [OUT_DIR]   (OUT_DIR defaults to target/rpm)
set -eu

here=$(cd "$(dirname "$0")" && pwd)
root=$(cd "$here/../.." && pwd)
tag=${1-}
out=${2:-$root/target/rpm}

prerelease=
if [ -n "$tag" ]; then
  if ! printf '%s\n' "$tag" | grep -Eqx 'v[0-9]+\.[0-9]+\.[0-9]+(-rc\.[1-9][0-9]*)?'; then
    echo "srpm.sh: $tag is not vX.Y.Z or vX.Y.Z-rc.N" >&2
    exit 2
  fi
  case $tag in
    *-rc.*) prerelease=${tag#*-} ;;
  esac
fi

top=$(mktemp -d)
trap 'rm -rf "$top"' EXIT
mkdir -p "$top/SOURCES" "$top/SPECS" "$out"
spec=$top/SPECS/gp-client.spec
{
  if [ -n "$prerelease" ]; then
    echo "%global prerelease $prerelease"
  fi
  cat "$here/gp-client.spec"
} >"$spec"

version=$(rpmspec -q --srpm --qf '%{version}' "$spec")
if [ -n "$tag" ] && [ "$version" != "$(printf '%s' "${tag#v}" | tr '-' '~')" ]; then
  echo "srpm.sh: the spec builds $version, which is not the version of $tag" >&2
  exit 1
fi
git -C "$root" archive --format=tar.gz --prefix="gp-client-$version/" \
  -o "$top/SOURCES/gp-client-$version.tar.gz" HEAD
rpmbuild -bs --define "_topdir $top" "$spec"
cp "$top"/SRPMS/*.src.rpm "$out/"
ls "$out"/gp-client-"$version"-*.src.rpm
