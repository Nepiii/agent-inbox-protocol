#!/usr/bin/env bash
# Tests scripts/test-only-scan.sh with a fake `nm` (synthetic symbol lists, no real
# program): it passes only when both files are read, the release has no test-only symbol
# and the control has some; a failing or empty `nm` never counts as "none found".
set -euo pipefail
here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT
mkdir "$tmp/bin"
: > "$tmp/release"
: > "$tmp/control"
fails=0

# A fake nm: what it prints and how it exits for each file is set per case.
cat > "$tmp/bin/nm" <<'EOF'
#!/usr/bin/env bash
file="${@: -1}"
case "$(basename "$file")" in
  release) printf '%s' "$RELEASE_SYMBOLS"; exit "${RELEASE_EXIT:-0}" ;;
  control) printf '%s' "$CONTROL_SYMBOLS"; exit "${CONTROL_EXIT:-0}" ;;
esac
EOF
chmod +x "$tmp/bin/nm"

clean=$'T agent_inbox::cli::parse\nT agent_inbox::agent::Agent::new\n'
with_test=$'T agent_inbox::cli::parse\nT agent_inbox::agent::Agent::send_unguarded\n'

# expect <pass|fail> <name> <env assignments...>
expect() {
  local want="$1" name="$2"
  shift 2
  if env PATH="$tmp/bin:$PATH" "$@" "$here/test-only-scan.sh" "$tmp/release" "$tmp/control" \
      >"$tmp/out" 2>&1; then got=pass; else got=fail; fi
  if [ "$got" = "$want" ]; then
    echo "ok: $name"
  else
    echo "FAILED: $name: expected $want, got $got"; sed 's/^/  /' "$tmp/out"; fails=1
  fi
}

expect pass "clean release, control with test-only symbols" \
  RELEASE_SYMBOLS="$clean" CONTROL_SYMBOLS="$with_test"
expect fail "nm fails on the release (would otherwise count 0)" \
  RELEASE_SYMBOLS="" RELEASE_EXIT=1 CONTROL_SYMBOLS="$with_test"
expect fail "nm fails on the release after printing clean symbols" \
  RELEASE_SYMBOLS="$clean" RELEASE_EXIT=1 CONTROL_SYMBOLS="$with_test"
expect fail "nm lists nothing of the crate for the release" \
  RELEASE_SYMBOLS=$'T main\n' CONTROL_SYMBOLS="$with_test"
expect fail "nm fails on the control" \
  RELEASE_SYMBOLS="$clean" CONTROL_SYMBOLS="$with_test" CONTROL_EXIT=1
expect fail "release contains a test-only symbol" \
  RELEASE_SYMBOLS="$with_test" CONTROL_SYMBOLS="$with_test"
expect fail "control without test-only symbols" \
  RELEASE_SYMBOLS="$clean" CONTROL_SYMBOLS="$clean"

# No line claiming a count is printed for a release that could not be read.
env PATH="$tmp/bin:$PATH" RELEASE_SYMBOLS="" RELEASE_EXIT=1 CONTROL_SYMBOLS="$with_test" \
  "$here/test-only-scan.sh" "$tmp/release" "$tmp/control" >"$tmp/out" 2>&1 || true
if grep -q "test-only symbols in the release binary" "$tmp/out"; then
  echo "FAILED: a count was printed for an unreadable release"; fails=1
else
  echo "ok: no count printed for an unreadable release"
fi

exit "$fails"
