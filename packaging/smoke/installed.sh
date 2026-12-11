#!/bin/sh
# Smoke checks of an installed native package (design 7.8): both binaries load every library and print
# the version, the helper sits at its fixed path and refuses a bad request with `internal`, the
# desktop file and metainfo are in place under the one app id, and the licence of the embedded fonts
# is installed.
# Usage: installed.sh VERSION [PREFIX]   (PREFIX defaults to /usr)
set -eu

if [ $# -lt 1 ] || [ $# -gt 2 ]; then
  echo "usage: installed.sh VERSION [PREFIX]" >&2
  exit 2
fi
version=$1
prefix=${2:-/usr}
app=$prefix/bin/gp-client
helper=$prefix/libexec/gp-client/gp-client-sso
id=io.github.techneut92.GPClient
desktop=$prefix/share/applications/$id.desktop
metainfo=$prefix/share/metainfo/$id.metainfo.xml
failed=0

fail() {
  echo "FAIL: $*" >&2
  failed=1
}

for binary in "$app" "$helper"; do
  if [ ! -x "$binary" ]; then
    fail "$binary is missing"
    continue
  fi
  missing=$(ldd "$binary" | grep 'not found' || true)
  [ -z "$missing" ] || fail "$binary misses libraries: $missing"
done

out=$("$app" --version) || fail "gp-client --version exited $?"
[ "$out" = "gp-client $version" ] || fail "gp-client --version printed '$out', expected 'gp-client $version'"

out=$("$helper" --version) || fail "gp-client-sso --version exited $?"
case $out in
  "gp-client-sso $version (GTK "*", WebKitGTK "*")") ;;
  *) fail "gp-client-sso --version printed '$out'" ;;
esac

# Helper case 14: a request of another contract version ends as failed{internal} with exit 3.
status=0
out=$(printf '{"v":2}\n' | "$helper" 2>/dev/null) || status=$?
[ "$status" -eq 3 ] || fail "the helper answered a bad request with exit $status, expected 3"
case $out in
  *'"result":"failed"'*'"internal"'*) ;;
  *) fail "the helper answered a bad request with '$out'" ;;
esac

if [ -f "$desktop" ]; then
  grep -qx 'MimeType=x-scheme-handler/globalprotectcallback;' "$desktop" || fail "$desktop has no MimeType line"
  if command -v desktop-file-validate >/dev/null 2>&1; then
    desktop-file-validate "$desktop" || fail "desktop-file-validate $desktop"
  fi
else
  fail "$desktop is missing"
fi
[ ! -e "$prefix/share/applications/gp-client.desktop" ] || fail "the 1.x desktop file gp-client.desktop is installed"

if [ -f "$metainfo" ]; then
  if command -v appstreamcli >/dev/null 2>&1; then
    appstreamcli validate --no-net "$metainfo" || fail "appstreamcli validate $metainfo"
  fi
else
  fail "$metainfo is missing"
fi

[ -f "$prefix/share/licenses/gp-client/OFL.txt" ] || [ -f "$prefix/share/doc/gp-client/OFL.txt" ] ||
  fail "the font licence OFL.txt is not in $prefix/share/licenses/gp-client or $prefix/share/doc/gp-client"

[ "$failed" -eq 0 ] && echo "installed.sh: all checks passed for gp-client $version in $prefix"
exit "$failed"
