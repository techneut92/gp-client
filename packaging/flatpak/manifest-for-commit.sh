#!/bin/sh
# Writes the Flatpak manifest of a commit of a local clone, with its gp-client source pointed at that
# commit instead of the release tag on GitHub, plus the commit's cargo-sources.json beside it, into
# OUT_DIR. With DEVELOPMENT_VERSION (an rc, such as 2.0.0~rc.1), the app's newest metainfo release
# becomes a development release of that version, and the programs say 2.0.0-rc.1.
# Usage: manifest-for-commit.sh REPO COMMIT OUT_DIR [DEVELOPMENT_VERSION]
set -eu

if [ $# -lt 3 ] || [ $# -gt 4 ]; then
  echo "usage: manifest-for-commit.sh REPO COMMIT OUT_DIR [DEVELOPMENT_VERSION]" >&2
  exit 2
fi
repo=$(cd "$1" && pwd)
commit=$(git -C "$repo" rev-parse --verify "$2^{commit}")
out=$3
development=${4-}
manifest=io.github.techneut92.GPClient.yml
metainfo=packaging/linux/io.github.techneut92.GPClient.metainfo.xml

if [ -n "$development" ] && ! printf '%s\n' "$development" | grep -Eqx '[0-9]+\.[0-9]+\.[0-9]+~rc\.[1-9][0-9]*'; then
  echo "manifest-for-commit.sh: $development is not X.Y.Z~rc.N" >&2
  exit 2
fi

mkdir -p "$out"
git -C "$repo" show "$commit:packaging/flatpak/$manifest" >"$out/$manifest.in"
sed -e "s|url: https://github.com/techneut92/gp-client.git|path: $repo|" \
  -e "s|tag: v[0-9][0-9.]*\$|commit: $commit|" \
  "$out/$manifest.in" >"$out/$manifest"
rm "$out/$manifest.in"
git -C "$repo" show "$commit:packaging/flatpak/cargo-sources.json" >"$out/cargo-sources.json"

expected=2
found=$(grep -c "commit: $commit" "$out/$manifest")
if [ "$found" -ne "$expected" ]; then
  echo "manifest-for-commit.sh: pointed $found sources at the commit, expected $expected" >&2
  exit 1
fi

if [ -n "$development" ]; then
  # A build in Flatpak gets no variable that its module does not name.
  sed -i "s|^\( *\)CARGO_HOME: .*|&\n\1GP_PRERELEASE: ${development#*~}|" "$out/$manifest"
  found=$(grep -c '^ *GP_PRERELEASE: ' "$out/$manifest" || true)
  if [ "$found" -ne "$expected" ]; then
    echo "manifest-for-commit.sh: named the rc in $found modules, expected $expected" >&2
    exit 1
  fi
  # The gp-client module comes last, so its sources end the file.
  if [ "$(tail -n 1 "$out/$manifest")" != "      - cargo-sources.json" ]; then
    echo "manifest-for-commit.sh: the manifest does not end with the gp-client sources" >&2
    exit 1
  fi
  cat >>"$out/$manifest" <<EOF
      - type: shell
        commands:
          - sed -i -e '0,/<release /{s/<release version="[^"]*"/<release version="$development"/;/type="development"/!s/<release /<release type="development" /;}' $metainfo
EOF
fi
