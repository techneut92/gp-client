#!/bin/sh
# Prints the text for the GitHub release of TAG: the entry of its version in CHANGELOG.md. An rc takes [Unreleased]
# while the changelog still has one, below what its reader has to know about an rc.
#
# Usage: scripts/release-notes.sh TAG
set -eu

if [ $# -ne 1 ]; then
  echo "usage: release-notes.sh TAG" >&2
  exit 2
fi
tag=$1
root=$(cd "$(dirname "$0")/.." && pwd)
versions=$("$root/scripts/check-version.sh" --versions "$tag") || exit 2
version=$(printf '%s\n' "$versions" | sed -n 's/^version=//p')
release=${version%-rc.*}
section=$release

if [ "$version" != "$release" ]; then
  if grep -qx '## \[Unreleased\]' "$root/CHANGELOG.md"; then
    section=Unreleased
  fi
  cat <<END
**This is a release candidate of GP Client $release, to try before the release.** GP Client says that it is $version, and offers $release as an update as soon as that is out. It never offers a release candidate, so you install the next one by hand too. The [README of this version](https://github.com/techneut92/gp-client/blob/$tag/README.md#install) says how to install each file below.
END
fi

# GitHub shows every line break of a release text, and the changelog is wrapped: a line that begins nothing of its own
# goes behind the one before it.
awk -v v="$section" '
  $0 ~ "^## \\[" v "\\]" { p = 1; next }
  /^## \[/ { p = 0 }
  !p { next }
  joins && /[^ ]/ && !/^ *([-*] |[0-9]+\. |[#>|]|```)/ { sub(/^ +/, ""); printf " %s", $0; next }
  { printf "\n%s", $0; joins = /[^ ]/ && !/^#/ }
  END { print "" }
' "$root/CHANGELOG.md"
