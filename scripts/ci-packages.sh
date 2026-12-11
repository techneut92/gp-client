#!/bin/sh
# Installs, as root, the Ubuntu packages of the CI groups given:
#   app      the libraries the app and the core build against
#   helper   GTK 4 and WebKitGTK 6 for the sign-in helper; Ubuntu 24.04 ships GTK 4.14, the oldest GTK it supports
#            (gtk4 feature v4_10)
#   tests    what the test suites start: dbus-daemon and dbus-run-session, Xvfb and xvfb-run, weston, sway and wtype,
#            xdg-mime, ip, and Mesa's software GL for WebKit
#   capture  Mesa lavapipe and its EGL for the headless captures, dbus-daemon for the bus tests
set -eu

packages=
for group do
  case $group in
    app) packages="$packages pkg-config libxkbcommon-dev libxkbcommon-x11-dev libxcb1-dev libfontconfig-dev libfreetype-dev libdbus-1-dev" ;;
    helper) packages="$packages libgtk-4-dev libwebkitgtk-6.0-dev" ;;
    tests) packages="$packages dbus-daemon dbus-bin xvfb weston sway wtype xdg-utils iproute2 libgl1-mesa-dri" ;;
    capture) packages="$packages dbus-daemon mesa-vulkan-drivers libegl-mesa0" ;;
    *)
      echo "ci-packages.sh: unknown group $group; the groups are app, helper, tests and capture" >&2
      exit 2
      ;;
  esac
done
if [ -z "$packages" ]; then
  echo "usage: ci-packages.sh GROUP..." >&2
  exit 2
fi

export DEBIAN_FRONTEND=noninteractive
apt-get update
# shellcheck disable=SC2086 # one word per package
apt-get install -y --no-install-recommends $packages
