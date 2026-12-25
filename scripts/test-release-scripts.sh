#!/bin/sh
# Checks scripts/check-version.sh, scripts/check-service-tag.sh, scripts/release-notes.sh and
# scripts/release-assets-check.sh on a copy of the files they read: which tags and repository states pass, the
# package versions of an rc and a release, which release of the service is refused, what a release says, and
# which asset sets are complete. Then that the Arch, Alpine and Flatpak builds and the spec get the rc, and that
# srpm.sh writes it into the spec. The deb, the rpm and the installer of the release are checked where they are built.
set -eu

root=$(cd "$(dirname "$0")/.." && pwd)
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
fake=$work/root
for file in scripts/check-version.sh scripts/check-service-tag.sh scripts/release-assets-check.sh scripts/release-notes.sh \
  Cargo.toml Cargo.lock CHANGELOG.md \
  packaging/rpm/gp-client.spec packaging/arch/PKGBUILD packaging/alpine/APKBUILD \
  packaging/flatpak/io.github.techneut92.GPClient.yml packaging/linux/io.github.techneut92.GPClient.metainfo.xml \
  packaging/windows/service-tag.txt; do
  mkdir -p "$(dirname "$fake/$file")"
  cp "$root/$file" "$fake/$file"
done
version=$("$fake/scripts/check-version.sh" --print)
failed=0

check() {
  expected=$1
  shift
  if "$@" >"$work/out" 2>&1; then status=0; else status=$?; fi
  if { [ "$expected" = pass ] && [ "$status" -ne 0 ]; } || { [ "$expected" = fail ] && [ "$status" -eq 0 ]; }; then
    command=$*
    echo "expected $expected, got exit $status: ${command#"$fake/"}" >&2
    sed 's/^/  /' "$work/out" >&2
    failed=1
  fi
}

versions() {
  out=$("$fake/scripts/check-version.sh" --versions "$1")
  if [ "$out" != "$2" ]; then
    printf 'check-version.sh --versions %s printed\n%s\n' "$1" "$out" >&2
    failed=1
  fi
}

# The repository as it is: an rc may start the changelog with [Unreleased], a release may not.
first=$(grep -m 1 '^## \[' "$fake/CHANGELOG.md")
check pass "$fake/scripts/check-version.sh"
check pass "$fake/scripts/check-version.sh" "v$version-rc.1"
check fail "$fake/scripts/check-version.sh" v0.0.1
check fail "$fake/scripts/check-version.sh" "v$version-rc1"
check fail "$fake/scripts/check-version.sh" "v$version-rc.0"
check fail "$fake/scripts/check-version.sh" "v$version-rc.01"
check fail "$fake/scripts/check-version.sh" "v$version-beta.1"
if [ "$first" = "## [Unreleased]" ]; then
  check fail "$fake/scripts/check-version.sh" "v$version"
fi

# Ready for the release: a dated changelog entry, a dated metainfo release that is not a development
# one, and crates.io sources only. A git source or a stale metainfo release fails again.
date=2030-01-02
sed -i "0,/^## \[/s/^## \[.*/## [$version] - $date/" "$fake/CHANGELOG.md"
metainfo=$fake/packaging/linux/io.github.techneut92.GPClient.metainfo.xml
sed -i -e "0,/<release /s/<release .*>/<release version=\"$version\" date=\"$date\">/" "$metainfo"
sed -i '/^source = "git+/d' "$fake/Cargo.lock"
check pass "$fake/scripts/check-version.sh" "v$version"
check pass "$fake/scripts/check-version.sh" "v$version-rc.4"
printf 'source = "git+https://example.org/x?rev=1#1"\n' >>"$fake/Cargo.lock"
check fail "$fake/scripts/check-version.sh" "v$version"
check pass "$fake/scripts/check-version.sh" "v$version-rc.4"
sed -i '/^source = "git+/d' "$fake/Cargo.lock"
sed -i -e "0,/<release /s/<release .*>/<release version=\"$version\" date=\"$date\" type=\"development\">/" "$metainfo"
check fail "$fake/scripts/check-version.sh" "v$version"
sed -i -e "0,/<release /s/<release .*>/<release version=\"$version\" date=\"2030-01-03\">/" "$metainfo"
check fail "$fake/scripts/check-version.sh" "v$version"
sed -i "s/^pkgver=.*/pkgver=0.0.1/" "$fake/packaging/arch/PKGBUILD"
check fail "$fake/scripts/check-version.sh"
cp "$root/packaging/arch/PKGBUILD" "$fake/packaging/arch/PKGBUILD"

versions "v$version-rc.12" "version=$version-rc.12
prerelease=rc.12
deb=$version~rc.12-1
rpm=$version~rc.12
appstream=$version~rc.12
arch=${version}rc12
apk=${version}_rc12"
versions "v$version" "version=$version
prerelease=
deb=$version-1
rpm=$version
appstream=$version
arch=$version
apk=$version"
versions "" "version=$version
prerelease=
deb=$version-1
rpm=$version
appstream=$version
arch=$version
apk=$version"
check fail "$fake/scripts/check-version.sh" --versions v0.0.1

# service EXPECTED FILE [TAG...]: the releases TAG of the service, with FILE as service-tag.txt.
service() {
  expected=$1
  printf "$2" >"$fake/packaging/windows/service-tag.txt"
  shift 2
  printf '%s\n' "$@" >"$work/tags"
  check "$expected" "$fake/scripts/check-service-tag.sh" <"$work/tags"
}

service pass "$(cat "$root/packaging/windows/service-tag.txt")\n" "$(head -n 1 "$root/packaging/windows/service-tag.txt")"
service pass 'v1.10.0\n' v1.10.0 v1.9.0 v1.9.1
service pass 'v1.10.0\n' v1.9.0 v1.10.0 v2.0.0-rc.1
service fail 'v1.9.0\n' v1.10.0 v1.9.0
service fail 'v2.0.0\n' v1.10.0
service fail 'v2.0.0-rc.1\n' v1.10.0 v2.0.0-rc.1
service fail 'v1.10.0\n'
service pass 'v1.9.0\nwithout v1.10.0: it needs another gp-protocol\n' v1.10.0 v1.9.0
service fail 'v1.9.0\nwithout v1.10.0: it needs another gp-protocol\n' v1.10.1 v1.10.0 v1.9.0
service fail 'v1.9.0\nwithout v1.10.0\n' v1.10.0 v1.9.0
service fail 'without v1.10.0: no tag\n' v1.10.0

# notes TAG TEXT: what scripts/release-notes.sh prints for TAG, without what an rc has above the changelog.
notes() {
  out=$("$fake/scripts/release-notes.sh" "$1")
  case $1 in
    *-rc.*)
      case $out in
        *"release candidate of GP Client $version"*"says that it is ${1#v}"*"/blob/$1/README.md#install"*) ;;
        *) echo "release-notes.sh $1 does not say that it is an rc" >&2; failed=1 ;;
      esac
      out=$(printf '%s\n' "$out" | sed '1,/README\.md#install/d')
      ;;
  esac
  out=$(printf '%s\n' "$out" | sed '/^$/d')
  if [ "$out" != "$2" ]; then
    printf 'release-notes.sh %s printed\n%s\n' "$1" "$out" >&2
    failed=1
  fi
}

cat >"$fake/CHANGELOG.md" <<'EOF'
# Changelog

## [Unreleased]

### Added
- **A wrapped line.** It goes
  on, up to
  1.8.0. And - on.
  - Of its own.
- Another.

EOF
printf '## [%s] - %s\n\nIt is\nout.\n\n## [0.0.1] - 2020-01-01\n- Old.\n' "$version" "$date" >>"$fake/CHANGELOG.md"
notes "v$version-rc.3" '### Added
- **A wrapped line.** It goes on, up to 1.8.0. And - on.
  - Of its own.
- Another.'
notes "v$version" 'It is out.'
sed -i '/^## \[Unreleased\]/,/^- Another/d' "$fake/CHANGELOG.md"
notes "v$version-rc.3" 'It is out.'
check fail "$fake/scripts/release-notes.sh" v0.0.1

# assets DIR TAG [APK]: a complete asset set of TAG, with Alpine packages when APK is set.
assets() {
  rm -rf "$1"
  mkdir -p "$1"
  installer=gp-client-${2#v}-x64-setup.exe
  case $2 in
    *-rc.*) n=${2##*-rc.} deb="$version-rc.$n-1" rpm="$version-rc.$n" arch="${version}rc$n" apk="${version}_rc$n" ;;
    *) deb="$version-1" rpm=$version arch=$version apk=$version ;;
  esac
  for name in io.github.techneut92.GPClient-x86_64.flatpak io.github.techneut92.GPClient-aarch64.flatpak \
    "gp-client_${deb}_amd64.deb" "gp-client_${deb}_arm64.deb" "gp-client-$rpm-1.x86_64.rpm" \
    "gp-client-$rpm-1.aarch64.rpm" "gp-client-$arch-1-x86_64.pkg.tar.zst" "$installer"; do
    echo "$name" >"$1/$name"
  done
  if [ -n "${3-}" ]; then
    echo apk >"$1/gp-client-$apk-r0-x86_64.apk"
    echo apk >"$1/gp-client-$apk-r0-aarch64.apk"
  fi
  cp "$1/io.github.techneut92.GPClient-x86_64.flatpak" "$1/io.github.techneut92.GPClient.flatpak"
  sums "$1"
}

sums() {
  (cd "$1" && rm -f SHA256SUMS && sha256sum -- * >"$work/SHA256SUMS" && mv "$work/SHA256SUMS" SHA256SUMS)
}

assets_check() {
  check "$1" "$fake/scripts/release-assets-check.sh" "$2" "$3"
}

rc=v$version-rc.2
dir=$work/assets
assets "$dir" "$rc"
assets_check pass "$dir" "$rc"
assets_check fail "$dir" "v$version"
assets "$dir" "$rc" apk
assets_check pass "$dir" "$rc"
assets "$dir" "v$version"
assets_check pass "$dir" "v$version"
assets_check fail "$dir" "$rc"
assets_check fail "$dir" v0.0.1

assets "$dir" "$rc"
rm "$dir/gp-client_$version-rc.2-1_arm64.deb"
sums "$dir"
assets_check fail "$dir" "$rc"

assets "$dir" "$rc"
rm "$dir/io.github.techneut92.GPClient.flatpak"
sums "$dir"
assets_check fail "$dir" "$rc"

assets "$dir" "$rc"
echo other >"$dir/io.github.techneut92.GPClient.flatpak"
sums "$dir"
assets_check fail "$dir" "$rc"

assets "$dir" "$rc"
mv "$dir/gp-client_$version-rc.2-1_amd64.deb" "$dir/gp-client_$version~rc.2-1_amd64.deb"
sums "$dir"
assets_check fail "$dir" "$rc"

for tag in "$rc" "v$version"; do
  assets "$dir" "$tag"
  rm "$dir/$installer"
  sums "$dir"
  assets_check fail "$dir" "$tag"
done

# The installer of an rc under the name of the release, which the app would take for it.
assets "$dir" "$rc"
mv "$dir/$installer" "$dir/gp-client-$version-x64-setup.exe"
sums "$dir"
assets_check fail "$dir" "$rc"

for extra in GP.Client_1.6.1_amd64.AppImage gp-client-flathub.tar.gz notes.txt "gp-client-$version-rc.2-x64-setup.exe.sha256"; do
  assets "$dir" "$rc"
  echo extra >"$dir/$extra"
  sums "$dir"
  assets_check fail "$dir" "$rc"
done

assets "$dir" "$rc"
echo tampered >>"$dir/gp-client-$version-rc.2-1.x86_64.rpm"
assets_check fail "$dir" "$rc"

assets "$dir" "$rc"
echo late >"$dir/gp-client-${version}_rc2-r0-x86_64.apk"
assets_check fail "$dir" "$rc"

# says EXPECTED PRINTED WHAT
says() {
  if [ "$1" != "$2" ]; then
    printf '%s says\n%s\nexpected\n%s\n' "$3" "$2" "$1" >&2
    failed=1
  fi
}

# The commands on the page of an rc, run with programs that take the files of its assets and print what they install.
assets "$dir" "$rc"
mkdir "$work/commands" "$work/downloads"
cat >"$work/commands/curl" <<EOF
#!/bin/sh
cp "$dir/\${2#https://github.com/techneut92/gp-client/releases/download/$rc/}" .
EOF
cat >"$work/commands/flatpak" <<'EOF'
#!/bin/sh
for file; do :; done
cat "$file"
EOF
cp "$work/commands/flatpak" "$work/commands/sudo"
"$fake/scripts/release-notes.sh" "$rc" | sed -n '/^```bash$/,/^```$/ { /^```/d; p; }' >"$work/commands/page"
for machine in x86_64 aarch64; do
  printf '#!/bin/sh\necho %s\n' "$machine" >"$work/commands/uname"
  chmod +x "$work"/commands/*
  out=$(cd "$work/downloads" && PATH="$work/commands:$PATH" sh -eu "$work/commands/page" 2>&1) || out="failed: $out"
  says "io.github.techneut92.GPClient-$machine.flatpak
gp-client-$version-rc.2-1.$machine.rpm" "$out" "the page of an rc on $machine"
done

# A cargo whose gp-client prints what the real one would, built with the same GP_PRERELEASE.
mkdir "$work/bin"
cat >"$work/bin/cargo" <<EOF
#!/bin/sh
mkdir -p "\$CARGO_TARGET_DIR/release"
echo "echo gp-client $version\${GP_PRERELEASE:+-\$GP_PRERELEASE}" >"\$CARGO_TARGET_DIR/release/gp-client"
chmod +x "\$CARGO_TARGET_DIR/release/gp-client"
EOF
chmod +x "$work/bin/cargo"

# package SHELL FILE PKGVER VERSION: the build and the check of FILE, which pass only when gp-client says VERSION.
package() {
  # The quotes are for the other shell.
  # shellcheck disable=SC2016
  out=$(GP_PRERELEASE=rc.99 PATH="$work/bin:$PATH" "$1" -euc '
    startdir=$(dirname "$1") srcdir=$2
    . "$1"
    pkgver=$3
    build
    check
    "$srcdir/target/release/gp-client"
  ' "$1" "$root/$2" "$work/src" "$3" 2>&1) || out="failed: $out"
  says "gp-client $4" "$out" "$2 with $3"
}

package bash packaging/arch/PKGBUILD "$version" "$version"
package bash packaging/arch/PKGBUILD "${version}rc12" "$version-rc.12"
package sh packaging/alpine/APKBUILD "$version" "$version"
package sh packaging/alpine/APKBUILD "${version}_rc12" "$version-rc.12"

# The manifest of the committed HEAD: both programs get the rc, and no other module.
flatpak() {
  "$root/packaging/flatpak/manifest-for-commit.sh" "$root" HEAD "$work/flatpak" "$@"
  awk '/^  - name: / { name = $3 } /^ *GP_PRERELEASE: / { print name, $2 }' "$work/flatpak/io.github.techneut92.GPClient.yml"
}

says "" "$(flatpak)" 'the Flatpak manifest of a release'
says 'gp-client-sso rc.12
gp-client rc.12' "$(flatpak "$version~rc.12")" 'the Flatpak manifest of an rc'
check fail "$root/packaging/flatpak/manifest-for-commit.sh" "$root" HEAD "$work/flatpak" "$version~rc.01"

# spec [PRERELEASE]: what the spec sets for the build, and what its check expects gp-client to say.
spec() {
  rpmspec -P ${1+--define "prerelease $1"} "$root/packaging/rpm/gp-client.spec" |
    sed -n -e 's/^export GP_PRERELEASE=\(.*\)$/echo "for \1"/p' -e 's/^test .* = "gp-client \(.*\)"$/echo "is \1"/p' | sh -s
}

if command -v rpmspec >/dev/null 2>&1; then
  says "for $(printf '\nis %s' "$version")" "$(spec)" 'the spec'
  says "for rc.12$(printf '\nis %s' "$version-rc.12")" "$(spec rc.12)" 'the spec of an rc'
  check pass "$root/packaging/rpm/srpm.sh" "v$version-rc.12" "$work/srpm"
else
  echo "test-release-scripts.sh: without rpmspec, so without the spec and srpm.sh" >&2
fi

exit "$failed"
