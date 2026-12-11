#!/bin/sh
# Records the peak memory of clean release builds of the app and the sign-in helper, or of the packages given:
# the largest sum of the proportional set sizes of all build processes alive at the same time, sampled every 0.5 s.
set -eu

budget_kib=$((${BUILD_BUDGET_MIB:-12288} * 1024))
root=$(cd "$(dirname "$0")/.." && pwd)
target_dir="$root/target/build-budget"
cd "$root"
[ "$#" -gt 0 ] || set -- gp-client gp-client-sso

gib() {
  awk -v kib="$1" 'BEGIN { printf "%.2f GiB", kib / 1048576 }'
}

running() {
  state=$(ps -o stat= -p "$1") || return 1
  case $state in
    Z*) return 1 ;;
  esac
}

session_kib() {
  for pid in $(ps -o pid=,stat= -s "$1" | awk '$2 !~ /^Z/ { print $1 }'); do
    cat "/proc/$pid/smaps_rollup"
  done 2>/dev/null | awk '$1 == "Pss:" { kib += $2 } END { print kib + 0 }'
}

for package do
  scripts/cargo-serial clean --target-dir "$target_dir"
  setsid scripts/cargo-serial build --release --locked --target-dir "$target_dir" -p "$package" &
  build=$!
  trap 'kill -s TERM -- "-$build" 2>/dev/null || true' EXIT
  trap 'exit 1' HUP INT TERM
  peak_kib=0
  while running "$build"; do
    kib=$(session_kib "$build")
    [ "$kib" -le "$peak_kib" ] || peak_kib=$kib
    sleep 0.5
  done
  wait "$build"
  trap - EXIT HUP INT TERM
  echo "$package: build peak $(gib "$peak_kib") ($peak_kib KiB) with ${CARGO_BUILD_JOBS:-$(nproc)} jobs, all build processes together"
  if [ "$peak_kib" -gt "$budget_kib" ]; then
    message="$package: build peak $(gib "$peak_kib") is above the budget of $(gib "$budget_kib")"
    if [ "${GITHUB_ACTIONS:-}" = true ]; then
      echo "::warning title=Build memory::$message"
    else
      echo "warning: $message" >&2
    fi
  fi
done
