#!/usr/bin/env bash
# Nothing may reach the desktop's display: grim, wtype and swaymsg only ever see the headless sway below.
unset WAYLAND_DISPLAY WAYLAND_SOCKET DISPLAY SWAYSOCK I3SOCK

# Re-shoots the GP Client 1.6.1 references of design 7.5 into crates/gp-client/tests/golden/v161/, one
# PNG per case of crates/gp-client/tests/golden/reshoot.toml.
#
# Runs inside the gp-build toolbox, which has sway, grim, wtype, dbus-daemon and python3. Per case it
# starts the installed 1.6.1 Flatpak on the host through flatpak-spawn, on a headless sway, with:
# - a fresh temporary HOME holding the case's fixture config and vault;
# - a private session bus on which gp-mock-service serves GPService1 with the case's scenario, and
#   GP_DBUS_SESSION=1 so the app looks for the backend there;
# - a private system bus that lists GPService as activatable (or not, for the backend-missing case),
#   so the install gate passes without the real system bus;
# - its own network namespace, so its single-instance socket never reaches a running GP Client;
# - no X11, no GPU device and no smart-card socket.
# grim, wtype and the virtual pointer get the headless sway's Wayland socket by its absolute path, and
# swaymsg its IPC socket with -s; the script checks both belong to the sway it started.
# It aborts and names the files if anything under the real ~/.var/app/io.github.techneut92.GPClient
# changed (path, size or mtime), and stops only what it started.
#
# usage: scripts/reshoot-1.6.1.sh [CASE]...
set -euo pipefail

root=$(cd "$(dirname "$0")/.." && pwd)
golden=$root/crates/gp-client/tests/golden
fixtures=$root/crates/gp-client-core/tests/fixtures/v1_6_1
mock=$root/target/debug/gp-mock-service
app=io.github.techneut92.GPClient
real_data=$HOME/.var/app/$app
pin=000000

die() {
  echo "reshoot: $*" >&2
  exit 1
}

[ -e /run/.toolboxenv ] || die "run this inside the gp-build toolbox"
for tool in sway swaymsg grim wtype dbus-daemon python3 flatpak-spawn; do
  command -v "$tool" >/dev/null || die "$tool is missing"
done
[ -x "$mock" ] || die "build the mock first: scripts/cargo-serial build -p gp-mock-service"
installed=$(flatpak-spawn --host --env=LC_ALL=C flatpak list --app --columns=application,version </dev/null |
  awk -v app="$app" '$1 == app { print $2 }')
[ "$installed" = 1.6.1 ] || die "$app 1.6.1 is not installed (found: ${installed:-nothing})"
[ -d "$real_data" ] || die "$real_data does not exist"

# Every file and directory under the real app data, with its type, size and mtime.
snapshot() {
  find "$real_data" -printf '%p\t%y\t%s\t%T@\n' | LC_ALL=C sort
}
real_before=$(snapshot)

real_unchanged() {
  local now
  now=$(snapshot)
  [ "$now" = "$real_before" ] && return 0
  echo "reshoot: $real_data changed during the run:" >&2
  LC_ALL=C comm -3 <(echo "$real_before") <(echo "$now") | sed 's/^\t//' | cut -f1 | LC_ALL=C sort -u |
    sed 's/^/  /' >&2
  return 1
}

run=$(mktemp -d "${XDG_RUNTIME_DIR:?}/gp-reshoot.XXXXXX")
pids=()
instances=()
home=
wayland=
swaysock=
real_changed=

stop() {
  local pid
  for pid in "$@"; do
    kill "$pid" 2>/dev/null || true
  done
  for pid in "$@"; do
    for _ in $(seq 50); do
      kill -0 "$pid" 2>/dev/null || break
      sleep 0.1
    done
    kill -KILL "$pid" 2>/dev/null || true
  done
}

# Ends a Flatpak instance this script started: its sandbox's init, killed, takes every process in
# the sandbox with it.
stop_instance() {
  local info=$XDG_RUNTIME_DIR/.flatpak/$1/bwrapinfo.json init
  [ -f "$info" ] || return 0
  init=$(python3 -c 'import json, sys; print(json.load(open(sys.argv[1]))["child-pid"])' "$info") || return 0
  kill -KILL "$init" 2>/dev/null || true
  for _ in $(seq 50); do
    kill -0 "$init" 2>/dev/null || return 0
    sleep 0.1
  done
}

cleanup() {
  local instance
  for instance in "${instances[@]}"; do
    stop_instance "$instance"
  done
  stop "${pids[@]}"
  [ -z "$home" ] || rm -rf "$home"
  rm -rf "$run"
  [ -n "$real_changed" ] || real_unchanged || exit 1
}
trap cleanup EXIT
trap 'exit 1' INT TERM HUP

bus_config() { # name, servicedir or empty
  local dir=
  [ -z "$2" ] || dir="<servicedir>$2</servicedir>"
  cat >"$run/$1.conf" <<EOF
<!DOCTYPE busconfig PUBLIC "-//freedesktop//DTD D-Bus Bus Configuration 1.0//EN"
 "http://www.freedesktop.org/standards/dbus/1.0/busconfig.dtd">
<busconfig>
  <type>session</type>
  <listen>unix:path=$run/$1.sock</listen>
  <auth>EXTERNAL</auth>
  $dir
  <policy context="default">
    <allow send_destination="*" eavesdrop="true"/>
    <allow eavesdrop="true"/>
    <allow own="*"/>
  </policy>
</busconfig>
EOF
}

mkdir -p "$run/services"
printf '[D-BUS Service]\nName=io.github.techneut92.GPService\nExec=/bin/false\n' \
  >"$run/services/io.github.techneut92.GPService.service"
bus_config session ""
bus_config system "$run/services"
bus_config system-empty ""

# The headless sway's sockets, passed explicitly on every call; nothing reads them from the environment.
hswaymsg() {
  [ -n "$swaysock" ] || die "no headless sway"
  swaymsg -s "$swaysock" "$@"
}
hgrim() {
  [ -n "$wayland" ] || die "no headless sway"
  WAYLAND_DISPLAY=$wayland grim "$@"
}

cat >"$run/sway.conf" <<EOF
xwayland disable
output * mode 1920x1080 scale 1 bg #000000 solid_color
default_border none
default_floating_border none
focus_follows_mouse no
for_window [app_id=".*"] floating enable
for_window [app_id="gp-client" title="^GP Client\$"] resize set 460 822
for_window [app_id="gp-client" title="^Identity\$"] resize set 600 640
for_window [app_id="gp-client" title="^Advanced settings\$"] resize set 560 620
exec printf '%s\n%s\n' "\$WAYLAND_DISPLAY" "\$SWAYSOCK" >"$run/sway.env"
EOF
wayland_sockets() {
  find "$XDG_RUNTIME_DIR" -maxdepth 1 -type s -name 'wayland-*' | LC_ALL=C sort
}
sockets_before=$(wayland_sockets)
env -u WAYLAND_DISPLAY -u WAYLAND_SOCKET -u DISPLAY -u SWAYSOCK -u I3SOCK WLR_BACKENDS=headless \
  WLR_RENDERER=pixman WLR_HEADLESS_OUTPUTS=1 WLR_LIBINPUT_NO_DEVICES=1 \
  sway -c "$run/sway.conf" >"$run/sway.log" 2>&1 </dev/null &
sway_pid=$!
pids+=("$sway_pid")
for _ in $(seq 100); do
  [ -s "$run/sway.env" ] && break
  sleep 0.1
done
[ -s "$run/sway.env" ] || die "sway did not start: $(tail -5 "$run/sway.log")"
{
  read -r display_name
  read -r ipc
} <"$run/sway.env"
# sway names its IPC socket after its own pid, and its Wayland socket is one that did not exist before.
[ "$ipc" = "$XDG_RUNTIME_DIR/sway-ipc.$(id -u).$sway_pid.sock" ] && [ -S "$ipc" ] ||
  die "the sway IPC socket $ipc is not the one of sway $sway_pid"
case $display_name in
  wayland-[0-9]*) ;;
  *) die "unexpected Wayland display name $display_name" ;;
esac
[ -S "$XDG_RUNTIME_DIR/$display_name" ] || die "no Wayland socket $XDG_RUNTIME_DIR/$display_name"
if grep -qxF "$XDG_RUNTIME_DIR/$display_name" <<<"$sockets_before"; then
  die "$display_name existed before the headless sway started"
fi
swaysock=$ipc
wayland=$XDG_RUNTIME_DIR/$display_name
hswaymsg -t get_outputs | python3 -c '
import json, sys
names = [o["name"] for o in json.load(sys.stdin)]
sys.exit(0 if names and all(n.startswith("HEADLESS-") for n in names) else f"not headless: {names}")
' || die "the sway on $swaysock is not the headless one"

# A headless sway has no pointer, so its clients never bind one and miss every `seat cursor` click.
# This client holds a virtual pointer on the seat for the whole run, and turns each number written to
# pointer.fifo into that many wheel notches (negative scrolls up), each closed by a frame, which sway's
# own `cursor press button5` does not send.
mkfifo "$run/pointer.fifo"
python3 -c 'import ctypes, os, select, sys, time

wl = ctypes.CDLL("libwayland-client.so.0")


class Message(ctypes.Structure):
    _fields_ = [("name", ctypes.c_char_p), ("signature", ctypes.c_char_p), ("types", ctypes.POINTER(ctypes.c_void_p))]


class Interface(ctypes.Structure):
    _fields_ = [("name", ctypes.c_char_p), ("version", ctypes.c_int), ("method_count", ctypes.c_int),
                ("methods", ctypes.POINTER(Message)), ("event_count", ctypes.c_int), ("events", ctypes.POINTER(Message))]


registry_interface = Interface.in_dll(wl, "wl_registry_interface")
seat_interface = Interface.in_dll(wl, "wl_seat_interface")
no_types = (ctypes.c_void_p * 5)()
pointer_requests = (Message * 9)(*(Message(n, s, no_types) for n, s in (
    (b"motion", b"uff"), (b"motion_absolute", b"uuuuu"), (b"button", b"uuu"), (b"axis", b"uuf"), (b"frame", b""),
    (b"axis_source", b"u"), (b"axis_stop", b"uu"), (b"axis_discrete", b"uufi"), (b"destroy", b""))))
pointer = Interface(b"zwlr_virtual_pointer_v1", 1, 9, pointer_requests, 0, None)
create_types = (ctypes.c_void_p * 2)(ctypes.addressof(seat_interface), ctypes.addressof(pointer))
create = (Message * 1)(Message(b"create_virtual_pointer", b"?on", create_types))
manager = Interface(b"zwlr_virtual_pointer_manager_v1", 1, 1, create, 0, None)

wl.wl_display_connect.restype = ctypes.c_void_p
wl.wl_proxy_marshal_flags.restype = ctypes.c_void_p
wl.wl_proxy_get_version.restype = ctypes.c_uint32
display = wl.wl_display_connect(sys.argv[1].encode())
if not display:
    sys.exit("no Wayland display")
registry = wl.wl_proxy_marshal_flags(ctypes.c_void_p(display), 1, ctypes.byref(registry_interface),
                                     wl.wl_proxy_get_version(ctypes.c_void_p(display)), 0, ctypes.c_void_p(None))
found = {}
Global = ctypes.CFUNCTYPE(None, ctypes.c_void_p, ctypes.c_void_p, ctypes.c_uint32, ctypes.c_char_p, ctypes.c_uint32)
Remove = ctypes.CFUNCTYPE(None, ctypes.c_void_p, ctypes.c_void_p, ctypes.c_uint32)


def on_global(data, proxy, name, interface, version):
    found[interface] = name


callbacks = (Global(on_global), Remove(lambda data, proxy, name: None))
listener = (ctypes.c_void_p * 2)(*(ctypes.cast(c, ctypes.c_void_p) for c in callbacks))
wl.wl_proxy_add_listener(ctypes.c_void_p(registry), listener, None)
wl.wl_display_roundtrip(ctypes.c_void_p(display))
name = found.get(b"zwlr_virtual_pointer_manager_v1")
if name is None:
    sys.exit("no virtual pointer manager")
bound = wl.wl_proxy_marshal_flags(ctypes.c_void_p(registry), 0, ctypes.byref(manager), 1, 0, ctypes.c_uint32(name),
                                  manager.name, ctypes.c_uint32(1), ctypes.c_void_p(None))
virtual = ctypes.c_void_p(wl.wl_proxy_marshal_flags(ctypes.c_void_p(bound), 0, ctypes.byref(pointer), 1, 0,
                                                    ctypes.c_void_p(None), ctypes.c_void_p(None)))
wl.wl_display_roundtrip(ctypes.c_void_p(display))


def request(opcode, *args):
    wl.wl_proxy_marshal_flags(virtual, opcode, None, 1, 0, *args)


def notches(count):
    step = 1 if count > 0 else -1
    for _ in range(abs(count)):
        now = ctypes.c_uint32(int(time.monotonic() * 1000) & 0xFFFFFFFF)
        request(5, ctypes.c_uint32(0))
        request(7, now, ctypes.c_uint32(0), ctypes.c_int32(step * 15 * 256), ctypes.c_int32(step))
        request(4)
        wl.wl_display_flush(ctypes.c_void_p(display))
        time.sleep(0.02)


fifo = os.open(sys.argv[2], os.O_RDWR | os.O_NONBLOCK)
fd = wl.wl_display_get_fd(ctypes.c_void_p(display))
pending = b""
print("ready", flush=True)
while True:
    wl.wl_display_flush(ctypes.c_void_p(display))
    ready = select.select([fd, fifo], [], [])[0]
    if fd in ready and wl.wl_display_dispatch(ctypes.c_void_p(display)) == -1:
        break
    if fifo in ready:
        pending += os.read(fifo, 4096)
        while b"\n" in pending:
            line, pending = pending.split(b"\n", 1)
            notches(int(line))
            print("scrolled", int(line), flush=True)
' "$wayland" "$run/pointer.fifo" >"$run/pointer.log" 2>&1 </dev/null &
pids+=($!)
for _ in $(seq 50); do
  grep -q ready "$run/pointer.log" && break
  sleep 0.1
done
grep -q ready "$run/pointer.log" || die "no virtual pointer: $(cat "$run/pointer.log")"

# The window of a surface as "x,y width,height" when it is mapped at its 2.0 content size.
window() {
  local title size
  case $1 in
    main) title="GP Client" size=460x822 ;;
    editor) title=Identity size=600x640 ;;
    settings) title="Advanced settings" size=560x620 ;;
    *) die "unknown window $1" ;;
  esac
  hswaymsg -t get_tree | python3 -c '
import json, sys
title, want = sys.argv[1:]
def walk(node):
    yield node
    for child in node.get("nodes", []) + node.get("floating_nodes", []):
        yield from walk(child)
for node in walk(json.load(sys.stdin)):
    r = node.get("rect", {})
    x, y, w, h = (r.get(k) for k in ("x", "y", "width", "height"))
    if node.get("pid") and node.get("visible") and node.get("name") == title and f"{w}x{h}" == want:
        print(f"{x},{y} {w}x{h}")
        break
' "$title" "$size"
}

wait_window() {
  local geometry
  for _ in $(seq 300); do
    geometry=$(window "$1")
    if [ -n "$geometry" ]; then
      echo "$geometry"
      return
    fi
    sleep 0.1
  done
}

click() { # window, x, y
  local geometry
  geometry=$(wait_window "$1")
  [ -n "$geometry" ] || return 1
  local origin=${geometry% *}
  hswaymsg -q seat seat0 cursor set $((${origin%,*} + $2)) $((${origin#*,} + $3))
  hswaymsg -q seat seat0 cursor press button1
  sleep 0.05
  hswaymsg -q seat seat0 cursor release button1
}

scroll() { # window, x, y, notches (negative scrolls up)
  local geometry
  geometry=$(wait_window "$1")
  [ -n "$geometry" ] || return 1
  local origin=${geometry% *}
  hswaymsg -q seat seat0 cursor set $((${origin%,*} + $2)) $((${origin#*,} + $3))
  sleep 0.1
  echo "$4" >"$run/pointer.fifo"
  sleep 0.5
}

# wtype's virtual keyboard appears with each call; the pause lets the app bind it before the keys.
keyboard() {
  [ -n "$wayland" ] || die "no headless sway"
  WAYLAND_DISPLAY=$wayland timeout 20 wtype -s 400 "$@" </dev/null || die "wtype failed"
}

# One case per line: name, window, scenario, data (vault, config or gpgui), backend, settle_ms and the
# steps, separated by tabs; the steps are kind=value items separated by the unit separator.
cases() {
  python3 - "$golden/reshoot.toml" "$@" <<'EOF'
import sys, tomllib
with open(sys.argv[1], "rb") as f:
    cases = tomllib.load(f).get("case", [])
only = set(sys.argv[2:])
unknown = only - {c["name"] for c in cases}
if unknown:
    sys.exit(f"reshoot: no case {', '.join(sorted(unknown))}")
for c in cases:
    if only and c["name"] not in only:
        continue
    steps = []
    for step in c.get("steps", []):
        if "click" in step:
            x, y = step["click"]
            steps.append(f"click={step.get('in', c['window'])},{x},{y}")
        elif "scroll" in step:
            x, y, n = step["scroll"]
            steps.append(f"scroll={step.get('in', c['window'])},{x},{y},{n}")
        elif "type" in step:
            steps.append(f"type={step['type']}")
        elif "key" in step:
            steps.append(f"key={step['key']}")
        elif "wait_ms" in step:
            steps.append(f"wait={step['wait_ms']}")
        elif step.get("unlock"):
            steps.append("unlock=")
        else:
            sys.exit(f"reshoot: {c['name']}: unknown step {step}")
    data = "gpgui" if c.get("gpgui") else "vault" if c.get("vault", True) else "config"
    fields = [c["name"], c["window"], c["scenario"], data, c.get("backend", "installed"),
              str(c.get("settle_ms", 1500)), "\x1f".join(steps)]
    print("\t".join(fields))
EOF
}

# The sorted instance IDs of the app's running Flatpak instances.
running() {
  flatpak-spawn --host flatpak ps --columns=instance,application </dev/null |
    awk -v app="$app" '$2 == app { print $1 }' | sort
}

shoot() { # name window scenario data backend settle steps
  local name=$1 window=$2 scenario=$3 data=$4 backend=$5 settle=$6 steps=$7
  local case_pids=() system=system step kind value out geometry before new instance at keys
  [ "$backend" = missing ] && system=system-empty

  home=$(mktemp -d "$root/target/reshoot-home.XXXXXX")
  local config=$home/.var/app/$app/config/gp-client
  local gpgui=$home/.var/app/io.github.techneut92.gpgui/config/gpgui-ng
  case $data in
    gpgui)
      mkdir -p "$gpgui"
      cp "$fixtures/config-legacy.json" "$gpgui/config.json"
      cp "$fixtures/identities-pre-1.5.enc" "$gpgui/identities.enc"
      ;;
    *)
      mkdir -p "$config"
      cp "$fixtures/config-default.json" "$config/config.json"
      [ "$data" = config ] || cp "$fixtures/identities.enc" "$config/identities.enc"
      ;;
  esac
  # GTK keeps room for a window shadow around the undecorated window; without it the page gets the
  # 2.0 content size instead of 52 px more each way.
  mkdir -p "$home/.var/app/$app/config/gtk-3.0"
  printf 'decoration, decoration:backdrop { box-shadow: none; margin: 0; }\n' \
    >"$home/.var/app/$app/config/gtk-3.0/gtk.css"

  rm -f "$run/session.sock" "$run/$system.sock" "$run/mock.log"
  dbus-daemon --nofork --config-file="$run/session.conf" </dev/null &
  case_pids+=($!)
  pids+=($!)
  dbus-daemon --nofork --config-file="$run/$system.conf" </dev/null &
  case_pids+=($!)
  pids+=($!)
  for _ in $(seq 50); do
    [ -S "$run/session.sock" ] && [ -S "$run/$system.sock" ] && break
    sleep 0.1
  done
  DBUS_SESSION_BUS_ADDRESS=unix:path=$run/session.sock "$mock" "$golden/v161/scenarios/$scenario.jsonl" \
    >"$run/mock.log" 2>&1 </dev/null &
  case_pids+=($!)
  pids+=($!)
  for _ in $(seq 100); do
    grep -q '"kind":"ready"' "$run/mock.log" 2>/dev/null && break
    sleep 0.1
  done
  grep -q '"kind":"ready"' "$run/mock.log" || die "$name: the mock did not start: $(tail -3 "$run/mock.log")"

  before=$(running)
  flatpak-spawn --host --watch-bus --clear-env --directory="$home" \
    --env=PATH=/usr/bin:/bin \
    --env=HOME="$home" \
    --env=XDG_RUNTIME_DIR="$XDG_RUNTIME_DIR" \
    --env=FLATPAK_USER_DIR="$HOME/.local/share/flatpak" \
    --env=WAYLAND_DISPLAY="$display_name" \
    --env=DBUS_SESSION_BUS_ADDRESS="unix:path=$run/session.sock" \
    --env=DBUS_SYSTEM_BUS_ADDRESS="unix:path=$run/$system.sock" \
    --env=LANG=en_US.UTF-8 \
    flatpak run --unshare=network --nosocket=x11 --nosocket=fallback-x11 --nosocket=pcsc \
    --nodevice=dri --nofilesystem=xdg-config/autostart --no-documents-portal --no-a11y-bus \
    --talk-name=io.github.techneut92.GPService --env=GP_DBUS_SESSION=1 --env=GDK_BACKEND=wayland \
    "$app" >"$run/app.log" 2>&1 </dev/null &
  case_pids+=($!)
  pids+=($!)
  for _ in $(seq 100); do
    new=$(comm -13 <(echo "$before") <(running))
    [ -n "$new" ] && break
    sleep 0.2
  done
  [ -n "$new" ] || die "$name: the Flatpak did not start: $(tail -5 "$run/app.log")"
  # Two new instances means someone else started GP Client meanwhile: touch neither.
  [ "$(wc -l <<<"$new")" = 1 ] || die "$name: more than one new $app instance: $new"
  instance=$new
  instances+=("$instance")

  geometry=$(wait_window main)
  if [ -z "$geometry" ]; then
    hgrim "$root/target/reshoot-$name-screen.png" || true
    hswaymsg -t get_tree >"$root/target/reshoot-$name-tree.json" || true
    die "$name: the main window did not appear: $(tail -5 "$run/app.log")"
  fi
  sleep 1.5

  local IFS=$'\x1f'
  for step in $steps; do
    kind=${step%%=*}
    value=${step#*=}
    case $kind in
      click)
        IFS=, read -r -a at <<<"$value"
        click "${at[0]}" "${at[1]}" "${at[2]}" || die "$name: no ${at[0]} window to click"
        ;;
      scroll)
        IFS=, read -r -a at <<<"$value"
        scroll "${at[0]}" "${at[1]}" "${at[2]}" "${at[3]}" || die "$name: no ${at[0]} window to scroll"
        ;;
      type) keyboard "$value" ;;
      key)
        IFS=' ' read -r -a keys <<<"$value"
        keyboard $(printf -- '-k\x1f%s\x1f' "${keys[@]}")
        ;;
      wait) sleep "$(awk -v ms="$value" 'BEGIN { print ms / 1000 }')" ;;
      unlock)
        click main 230 435 || die "$name: no main window to unlock"
        keyboard "$pin"
        keyboard -k Return
        ;;
    esac
    sleep 0.3
  done
  unset IFS

  hswaymsg -q seat seat0 cursor set 1 1
  sleep "$(awk -v ms="$settle" 'BEGIN { print ms / 1000 }')"
  geometry=$(window "$window")
  if [ -z "$geometry" ]; then
    hgrim "$root/target/reshoot-$name-screen.png" || true
    hswaymsg -t get_tree >"$root/target/reshoot-$name-tree.json" || true
    die "$name: no $window window"
  fi
  out=$golden/v161/$window/$name.png
  mkdir -p "$(dirname "$out")"
  hgrim -g "$geometry" "$out"
  echo "reshoot: $window/$name.png"

  stop_instance "$instance"
  instances=()
  stop "${case_pids[@]}"
  pids=("${pids[@]:0:$base}")
  rm -rf "$home"
  home=
  if ! real_unchanged; then
    real_changed=1
    exit 1
  fi
}

base=${#pids[@]}

while IFS=$'\t' read -r -u 3 name window scenario data backend settle steps; do
  shoot "$name" "$window" "$scenario" "$data" "$backend" "$settle" "$steps"
done 3< <(cases "$@")
