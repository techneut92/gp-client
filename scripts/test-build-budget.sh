#!/bin/sh
# Checks that scripts/build-budget.sh measures all build processes together, warns above the budget,
# and fails when the build fails.
set -eu

root=$(cd "$(dirname "$0")/.." && pwd)
stub=$(mktemp -d)
trap 'rm -rf "$stub"' EXIT
mkdir "$stub/scripts"
ln -s "$root/scripts/build-budget.sh" "$stub/scripts/build-budget.sh"
cat >"$stub/scripts/cargo-serial" <<'EOF'
#!/bin/sh
[ "$1" = build ] || exit 0
for _ in $(seq "$STUB_JOBS"); do
  python3 -I -c 'import time; b = bytearray(32 << 20); time.sleep(2)' &
done
wait
exit "$STUB_STATUS"
EOF
chmod +x "$stub/scripts/cargo-serial"
failed=0

budget() {
  STUB_JOBS=$1 STUB_STATUS=$2 BUILD_BUDGET_MIB=$3 GITHUB_ACTIONS=false \
    "$stub/scripts/build-budget.sh" gp-client 2>&1
}

check() {
  jobs=$1 budget_mib=$2 warning=$3
  if out=$(budget "$jobs" 0 "$budget_mib"); then status=0; else status=$?; fi
  case $out in
    *"is above the budget"*) warned=true ;;
    *) warned=false ;;
  esac
  kib=$(printf '%s\n' "$out" | sed -n 's/^gp-client: build peak .* (\([0-9]*\) KiB).*/\1/p')
  if [ "$status" -ne 0 ] || [ "$warned" != "$warning" ] || [ "${kib:-0}" -lt $((jobs * 32 * 1024)) ]; then
    echo "$jobs builders of 32 MiB, budget $budget_mib MiB: expected warning $warning and at least $((jobs * 32)) MiB," \
      "got status $status and: $out" >&2
    failed=1
  fi
}

check 1 100 false
check 4 1024 false
check 4 100 true

if out=$(budget 1 3 1024); then status=0; else status=$?; fi
if [ "$status" -ne 3 ] || printf '%s\n' "$out" | grep -q 'build peak'; then
  echo "failed build: expected status 3 and no figure, got status $status and: $out" >&2
  failed=1
fi

exit "$failed"
