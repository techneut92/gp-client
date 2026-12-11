#!/bin/sh
# Runs an install script of GP Client against stub tools (design R19) as the host runs it, the file
# SCRIPT as the argument of `sh -c` with this script's stdin as its stdin, under umask 000. curl
# serves a package and SHA256SUMS over HTTPS only, and only when told first to read no curlrc; the
# package managers, flatpak and gpservice only log, and a package manager refuses a package that
# others could write. Asked for the installed backend, each package manager names 1.6.1 in its own
# format. apk refuses --allow-untrusted unless the network is off, and offline it installs the
# package only once the dependencies that tar reads from the package went in. The script finds no
# other tools than these and the few it needs, so nothing real is installed.
#
#   test-install.sh SCRIPT          checks every case, exits 0 when all pass
#   test-install.sh SCRIPT CASE     runs one case and exits with the script's code
#
# Cases: ok, busy (gpservice --stop-idle exits 3), stop-idle-fails, pm-fails (the package manager
# exits 4 on the package), tampered (the package does not match SHA256SUMS), unlisted (SHA256SUMS
# does not list it), download-fails, no-curl (curl is missing until a package manager installs it),
# locked (another program holds the lock of apt-get or zypper, which wait for it only when told
# to), newer (backend 9.9.9 is installed), removed (backend 9.9.9 was removed; dpkg still lists its
# configuration). One case only: pm-informs (the package manager installs and exits 106, as zypper
# does after skipping a repository).
set -eu

usage() {
  echo "usage: $0 SCRIPT [ok|busy|stop-idle-fails|pm-fails|pm-informs|tampered|unlisted|download-fails|no-curl|locked|newer|removed]" >&2
  exit 2
}

[ $# -ge 1 ] && [ $# -le 2 ] || usage
script=$1
[ -f "$script" ] || usage

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
mkdir "$work/bin" "$work/tmp"
code_text=$(cat "$script")
if [ -t 0 ]; then : > "$work/input"; else cat > "$work/input"; fi
for tool in sh mktemp chmod rm awk sed grep sha256sum cat basename ln find; do
  ln -s "$(command -v "$tool")" "$work/bin/$tool"
done

# Refuses a download that may leave HTTPS, lacks the bounds that stop it from hanging, or reads a
# curlrc, which only -q as the first argument prevents.
cat > "$work/curl" <<'EOF'
#!/bin/sh
if [ "${1-}" != -q ]; then
  echo "curl: reads the caller's curlrc" >&2
  exit 2
fi
out= url= bounds=0 https=no
while [ $# -gt 0 ]; do
  case $1 in
    -o) out=$2; shift 2 ;;
    --proto) [ "$2" != =https ] || https=yes; shift 2 ;;
    --connect-timeout | --speed-time) bounds=$((bounds + 1)); shift 2 ;;
    --speed-limit | --retry) shift 2 ;;
    -*) shift ;;
    *) url=$1; shift ;;
  esac
done
if [ "$https" != yes ]; then
  echo "curl: not limited to HTTPS" >&2
  exit 2
fi
if [ "$bounds" -ne 2 ]; then
  echo "curl: no connect timeout or stall limit" >&2
  exit 2
fi
name=${url##*/}
echo "curl $name${https_proxy:+ via $https_proxy}" >> "$STUB_LOG"
if [ "$name" = SHA256SUMS ]; then
  pkg=$(cat "$STUB_DIR/served")
  hash=$(printf 'package %s\n' "$pkg" | sha256sum)
  {
    echo "0000000000000000000000000000000000000000000000000000000000000000  other-file"
    [ "$STUB_CASE" = unlisted ] || echo "${hash%% *}  $pkg"
  } > "$out"
elif [ "$STUB_CASE" = download-fails ]; then
  echo "curl: (22) The requested URL returned error: 404" >&2
  exit 22
else
  echo "$name" > "$STUB_DIR/served"
  if [ "$STUB_CASE" = tampered ]; then
    echo tampered > "$out"
  else
    printf 'package %s\n' "$name" > "$out"
  fi
fi
EOF

# The .PKGINFO of a downloaded package lists dependencies of the kinds the backend's lists.
cat > "$work/bin/tar" <<'EOF'
#!/bin/sh
if [ $# -eq 3 ] && [ "$1" = -xzOf ] && [ "$3" = .PKGINFO ] && grep -q '^package ' "$2"; then
  printf '%s\n' 'pkgname = backend' 'depend = openconnect' 'depend = so:libc.musl-x86_64.so.1' 'depend = /bin/sh'
else
  echo "tar: unexpected use: $*" >&2
  exit 1
fi
EOF

# Installing the package `curl` puts the curl stub on PATH. The exit code of a case is the one of
# the install of a package file.
cat > "$work/bin/pm" <<'EOF'
#!/bin/sh
last=
for arg; do last=$arg; done
tool=$(basename "$0")
case "$tool ${1-}" in
  "rpm -q" | "dpkg-query -W" | "pacman -Q" | "apk info")
    have=1.6.1
    [ "$STUB_CASE" != newer ] || have=9.9.9
    if [ "$STUB_CASE" = removed ]; then
      case $tool in
        rpm) echo "package $last is not installed"; exit 1 ;;
        dpkg-query) echo "config-files 9.9.9-1"; exit 0 ;;
        pacman) echo "error: package '$last' was not found" >&2; exit 1 ;;
        apk) exit 1 ;;
      esac
    fi
    case $tool in
      rpm) echo "$have" ;;
      dpkg-query) echo "installed $have-1" ;;
      pacman) echo "$last $have-1" ;;
      apk) echo "$last-$have-r1" ;;
    esac
    exit 0 ;;
esac
if [ -e "$last" ] && [ -n "$(find "$last" -perm /022)" ]; then
  echo "$tool: $last is writable by others" >&2
  exit 2
fi
if [ "$STUB_CASE" = locked ]; then
  case $tool in
    apt-get)
      case " $* " in
        *" -o DPkg::Lock::Timeout="*) ;;
        *) echo "E: Could not get lock /var/lib/dpkg/lock-frontend. It is held by process 1 (unattended-upgr)" >&2; exit 100 ;;
      esac ;;
    zypper)
      if [ -z "${ZYPP_LOCK_TIMEOUT-}" ]; then
        echo "System management is locked by the application with pid 1 (packagekitd)." >&2
        exit 7
      fi ;;
  esac
fi
if [ "$tool" = apk ]; then
  case " $* " in
    *" --allow-untrusted "*)
      case " $* " in
        *" --no-network "*) ;;
        *) echo "apk: --allow-untrusted with the network on also takes unsigned repository indexes" >&2; exit 2 ;;
      esac
      if ! grep -qx openconnect "$STUB_DIR/world" 2>/dev/null; then
        echo "ERROR: unable to select packages: openconnect: masked in: --no-network" >&2
        exit 1
      fi ;;
    " add --virtual "*) shift 3; printf '%s\n' "$@" > "$STUB_DIR/world" ;;
  esac
fi
echo "$tool $* [$(cat -- "$last" 2>/dev/null)]" >> "$STUB_LOG"
[ "$last" != curl ] || ln -sf "$STUB_DIR/curl" "$STUB_DIR/bin/curl"
[ -f "$last" ] || exit 0
exit "$PM_EXIT"
EOF

cat > "$work/bin/gpservice" <<'EOF'
#!/bin/sh
echo "gpservice $*" >> "$STUB_LOG"
exit "$STOP_IDLE_EXIT"
EOF

chmod +x "$work/curl" "$work/bin/tar" "$work/bin/pm" "$work/bin/gpservice"
for tool in dnf apt-get pacman zypper apk rpm-ostree flatpak rpm dpkg-query; do
  ln -s pm "$work/bin/$tool"
done

# Sets code to the script's exit code; the log is in $work/log.
run_case() {
  pm_exit=0
  stop_idle_exit=0
  curl=yes
  case $1 in
    ok | tampered | unlisted | download-fails | locked | newer | removed) ;;
    busy) stop_idle_exit=3 ;;
    stop-idle-fails) stop_idle_exit=5 ;;
    pm-fails) pm_exit=4 ;;
    pm-informs) pm_exit=106 ;;
    no-curl) curl=no ;;
    *) usage ;;
  esac
  : > "$work/log"
  rm -f "$work/served" "$work/world" "$work/bin/curl"
  [ "$curl" = no ] || ln -s "$work/curl" "$work/bin/curl"
  code=0
  (
    umask 000
    PATH="$work/bin" TMPDIR="$work/tmp" STUB_LOG="$work/log" STUB_DIR="$work" STUB_CASE=$1 \
      PM_EXIT=$pm_exit STOP_IDLE_EXIT=$stop_idle_exit "$work/bin/sh" -c "$code_text" sh < "$work/input" > "$work/out" 2>&1
  ) || code=$?
}

if [ $# -eq 2 ]; then
  run_case "$2"
  cat "$work/out" "$work/log" >&2
  exit "$code"
fi

stops=no
grep -q 'gpservice --stop-idle' "$script" && stops=yes
pending=0 idle_failed=0
[ "$stops" = yes ] && pending=3 idle_failed=1
# Without curl, a script that installs it goes on as in ok; any other stops before downloading.
no_curl_code=1 no_curl_installed=none no_curl_stopped=no
if grep -q ' curl || exit 1$' "$script"; then
  no_curl_code=0 no_curl_installed=yes no_curl_stopped=$stops
fi
# A script that asks for the installed backend keeps a newer one; any other installs as in ok.
newer_installed=yes
grep -q ' -v want=' "$script" && newer_installed=none

failed=0
# check CASE CODE INSTALLED STOPPED. INSTALLED: yes when a package manager got the verified package,
# no when only curl ran, none when neither did. STOPPED: gpservice --stop-idle was the last call.
check() {
  run_case "$1"
  installed=none stopped=no
  grep -q '^curl ' "$work/log" && installed=no
  grep -v -e '^curl ' -e '^gpservice ' "$work/log" | grep -q . && installed=other
  grep -q '\[package ' "$work/log" && installed=yes
  [ "$(tail -n 1 "$work/log")" = "gpservice --stop-idle" ] && stopped=yes
  got="code $code, installed $installed, stopped $stopped"
  if [ "$code" -ne "$2" ] || [ "$installed" != "$3" ] || [ "$stopped" != "$4" ]; then
    echo "FAIL $1: want code $2, installed $3, stopped $4; got $got"
    sed 's/^/  /' "$work/out" "$work/log"
    failed=1
  elif [ -n "$(ls -A "$work/tmp")" ]; then
    echo "FAIL $1: the script left its directory behind"
    failed=1
  else
    echo "ok   $1 ($got)"
  fi
}

check ok 0 yes "$stops"
check busy "$pending" yes "$stops"
check stop-idle-fails "$idle_failed" yes "$stops"
check pm-fails 1 yes no
check tampered 4 no no
check unlisted 4 no no
check download-fails 1 no no
check no-curl "$no_curl_code" "$no_curl_installed" "$no_curl_stopped"
check locked 0 yes "$stops"
check newer 0 "$newer_installed" "$stops"
check removed 0 yes "$stops"
exit "$failed"
