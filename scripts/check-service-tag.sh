#!/bin/sh
# Checks that packaging/windows/service-tag.txt names the newest release of the service, which goes into the
# installer for Windows. Reads the tags of the releases from standard input, one on each line and without the
# pre-releases, and says what it found.
#
# To release with another one on purpose, add a line to the file that names the newest release and says why:
#   without vX.Y.Z: <reason>
# It counts until the service has a newer release.
#
# Usage: scripts/check-service-tag.sh <TAGS
set -eu

file=$(cd "$(dirname "$0")/.." && pwd)/packaging/windows/service-tag.txt
tag=$(head -n 1 "$file")
newest=$(grep -Ex 'v[0-9]+\.[0-9]+\.[0-9]+' | sort -V | tail -n 1)

if [ -z "$newest" ]; then
  echo "FAIL: no release of the service was found" >&2
  exit 1
fi
if [ "$tag" = "$newest" ]; then
  echo "The service is $tag, its newest release."
  exit 0
fi
reason=$(awk -v start="without $newest: " 'NR > 1 && index($0, start) == 1 { print substr($0, length(start) + 1) }' "$file")
if [ -n "$reason" ]; then
  echo "The service is $tag, without $newest: $reason"
  exit 0
fi
echo "FAIL: service-tag.txt names $tag, and the newest release of the service is $newest" >&2
exit 1
