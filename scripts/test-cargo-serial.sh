#!/bin/sh
# Checks which command lines scripts/cargo-serial refuses, that it passes the others to cargo unchanged,
# and that the lock is held while cargo runs but not by the processes cargo starts.
set -eu

root=$(cd "$(dirname "$0")/.." && pwd)
stub=$(mktemp -d)
trap 'rm -rf "$stub"' EXIT
mkdir "$stub/flock" "$stub/cargo"
printf '#!/bin/sh\nprintf "%%s\\n" "$*"\n' >"$stub/flock/flock"
cat >"$stub/cargo/cargo" <<'EOF'
#!/bin/sh
ls -l "/proc/$$/fd"
flock -n "$XDG_RUNTIME_DIR/gp-cargo.lock" true || echo held
EOF
chmod +x "$stub/flock/flock" "$stub/cargo/cargo"
failed=0

serial() {
  XDG_RUNTIME_DIR=$stub PATH="$stub/flock:$PATH" "$root/scripts/cargo-serial" "$@" 2>/dev/null
}

refused() {
  if out=$(serial "$@"); then status=0; else status=$?; fi
  if [ "$status" -ne 2 ] || [ -n "$out" ]; then
    echo "not refused: cargo-serial $*" >&2
    failed=1
  fi
}

passed() {
  if out=$(serial "$@"); then status=0; else status=$?; fi
  if [ "$status" -ne 0 ] || [ "$out" != "-o $stub/gp-cargo.lock cargo $*" ]; then
    echo "not passed to cargo: cargo-serial $*" >&2
    failed=1
  fi
}

refused run -p gp-mock-service -- scenarios/connected.jsonl
refused r -p gp-mock-service -- scenarios/connected.jsonl
refused +1.92 run
refused +stable r
refused --locked run -p gp-mock-service
refused -q run
refused -vv --offline r
refused --config net.offline=true run
refused --config=net.offline=true run
refused --color never run
refused -C crates run
refused -Z unstable-options r

passed check --workspace
passed build -p gp-mock-service
passed +1.92 check --workspace
passed --locked build --release -p gp-client
passed --config run.x=1 build
passed -C run build
passed test -p gp-client-core run
passed test -- run
passed help run

out=$(XDG_RUNTIME_DIR=$stub PATH="$stub/cargo:$PATH" "$root/scripts/cargo-serial" build)
if [ "$(printf '%s\n' "$out" | tail -n 1)" != held ]; then
  echo "cargo runs without the lock held" >&2
  failed=1
fi
if printf '%s\n' "$out" | grep -qF "$stub/gp-cargo.lock"; then
  echo "processes cargo starts inherit the lock" >&2
  failed=1
fi

exit "$failed"
