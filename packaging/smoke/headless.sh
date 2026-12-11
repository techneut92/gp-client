#!/bin/sh
# Starts GP Client under a headless weston, with the mock backend on a private bus, and checks that it
# maps its window (an xdg_toplevel with a buffer) and still runs 10 seconds later (design 7.8).
#
# It runs in a network namespace of its own (unshare -rn), with its own HOME, runtime dir and D-Bus,
# so it never reaches a running GP Client, the desktop, the network or the user's files. Mesa's
# software drivers are used when present, so the desktop's GPU is never touched either.
#
# Usage: headless.sh GP_CLIENT GP_MOCK_SERVICE SCENARIO
set -eu

if [ $# -ne 3 ]; then
  echo "usage: headless.sh GP_CLIENT GP_MOCK_SERVICE SCENARIO" >&2
  exit 2
fi

if [ -z "${GP_SMOKE_NAMESPACE-}" ]; then
  unset WAYLAND_DISPLAY WAYLAND_SOCKET DISPLAY
  for path in "$1" "$2" "$3"; do
    [ -e "$path" ] || { echo "headless.sh: $path does not exist" >&2; exit 2; }
  done
  set -- "$(realpath "$1")" "$(realpath "$2")" "$(realpath "$3")"
  exec env GP_SMOKE_NAMESPACE=1 unshare -rn "$(realpath "$0")" "$@"
fi

app=$1
mock=$2
scenario=$3
work=$(mktemp -d)
pids=

cleanup() {
  for pid in $pids; do
    kill "$pid" 2>/dev/null || true
  done
  for pid in $pids; do
    wait "$pid" 2>/dev/null || true
  done
  rm -rf "$work"
}
trap cleanup EXIT
trap 'exit 1' INT TERM

# wait_for WHAT COMMAND...: runs COMMAND every 0.1 s until it succeeds, for at most 10 s.
wait_for() {
  what=$1
  shift
  tries=0
  until "$@"; do
    tries=$((tries + 1))
    if [ "$tries" -gt 100 ]; then
      echo "headless.sh: timed out waiting for $what" >&2
      return 1
    fi
    sleep 0.1
  done
}

show() {
  echo "--- $1" >&2
  tail -n 40 "$work/$1" >&2 || true
}

unset WAYLAND_DISPLAY WAYLAND_SOCKET DISPLAY XDG_CURRENT_DESKTOP XDG_SESSION_TYPE XDG_SESSION_DESKTOP
export HOME="$work/home"
export XDG_CONFIG_HOME="$HOME/.config" XDG_DATA_HOME="$HOME/.local/share" XDG_STATE_HOME="$HOME/.local/state"
export XDG_CACHE_HOME="$HOME/.cache" XDG_RUNTIME_DIR="$work/run"
mkdir -p "$HOME" "$XDG_RUNTIME_DIR"
chmod 700 "$XDG_RUNTIME_DIR"

if [ -z "${VK_DRIVER_FILES-}" ] && [ -z "${VK_ICD_FILENAMES-}" ]; then
  for icd in /usr/share/vulkan/icd.d/lvp_icd.x86_64.json /usr/share/vulkan/icd.d/lvp_icd.aarch64.json \
    /usr/share/vulkan/icd.d/lvp_icd.json; do
    if [ -f "$icd" ]; then
      export VK_DRIVER_FILES="$icd"
      break
    fi
  done
fi
if [ -z "${__EGL_VENDOR_LIBRARY_FILENAMES-}" ] && [ -f /usr/share/glvnd/egl_vendor.d/50_mesa.json ]; then
  export __EGL_VENDOR_LIBRARY_FILENAMES=/usr/share/glvnd/egl_vendor.d/50_mesa.json
fi
export LIBGL_ALWAYS_SOFTWARE=1

bus="unix:path=$work/bus"
dbus-daemon --session --nofork --nopidfile --address="$bus" >"$work/dbus.log" 2>&1 &
pids="$pids $!"
wait_for "the private bus" test -S "$work/bus"
export DBUS_SESSION_BUS_ADDRESS="$bus" DBUS_SYSTEM_BUS_ADDRESS="$bus"

"$mock" "$scenario" >"$work/mock.log" 2>&1 &
pids="$pids $!"
wait_for "the mock backend" grep -q ready "$work/mock.log" || { show mock.log; exit 1; }

# GPUI needs a wl_seat, which headless weston offers only with --fake-seat, from weston 15 on.
weston --backend=headless --fake-seat --renderer=pixman --no-config --socket=gp-smoke --idle-time=0 \
  >"$work/weston.log" 2>&1 &
pids="$pids $!"
wait_for "weston" test -S "$XDG_RUNTIME_DIR/gp-smoke" || { show weston.log; exit 1; }

WAYLAND_DISPLAY=gp-smoke WAYLAND_DEBUG=client LANGUAGE=en "$app" >"$work/app.log" 2>&1 &
app_pid=$!
pids="$pids $app_pid"
sleep 10

failed=0
if ! kill -0 "$app_pid" 2>/dev/null; then
  echo "FAIL: GP Client exited within 10 seconds" >&2
  failed=1
fi
# libwayland logs objects as wl_surface@3 before 1.24 and as wl_surface#3 since.
for call in 'xdg_surface[@#][0-9]*\.get_toplevel' 'xdg_surface[@#][0-9]*\.ack_configure' \
  'wl_surface[@#][0-9]*\.attach' 'wl_surface[@#][0-9]*\.commit'; do
  if ! grep -q -e "-> $call" "$work/app.log"; then
    echo "FAIL: GP Client sent no $call" >&2
    failed=1
  fi
done
if [ "$failed" -ne 0 ]; then
  show app.log
  show mock.log
  show weston.log
  exit 1
fi
echo "headless.sh: GP Client mapped its window and ran for 10 seconds"
