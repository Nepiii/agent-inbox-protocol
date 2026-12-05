#!/usr/bin/env bash
# The agent's side of the inbox through a release program (#68), on Linux and macOS: the
# tests that start the program as a separate process, run with AGENT_INBOX_BIN set to
# that program. Each is run by its exact name, and each must have run and passed (one
# test, none ignored), so a renamed or skipped test fails this check instead of passing
# it silently.
#
# - tests/owner.rs over_the_socket::an_agent_asks_through_the_bridge_program: an agent
#   speaks MCP to the bridge, which reaches the real endpoint served by the real owner
#   loop (the relay leg played in memory); all three tools, published shapes.
# - tests/endpoint.rs the_bridge_program_sends_nothing_to_an_endpoint_of_another_account:
#   with a wrong --owner-uid the bridge sends no byte; the right one is the control.
# - tests/endpoint.rs run_refuses_an_endpoint_path_over_the_bound_before_anything: the
#   program's `run --agent-endpoint` refuses a socket path one byte over this platform's
#   bound, with nothing created and no prompt.
#
# Negative controls: the same tests through two stand-ins for the program, one that
# exits at once and one that says nothing and never exits, must each fail, and fail by
# the tests' own bounded checks rather than by this script's time limit.
#
# Usage: scripts/bridge-release-check.sh <release program>
set -euo pipefail
cd "$(git rev-parse --show-toplevel)"
fail() { echo "bridge-release-check: $*" >&2; exit 1; }
[ "$#" = 1 ] || fail "usage: bridge-release-check.sh <release program>"
[ -x "$1" ] || fail "$1 is not an executable file"
program="$(cd "$(dirname "$1")" && pwd)/$(basename "$1")"

tests=(
  "owner over_the_socket::an_agent_asks_through_the_bridge_program"
  "endpoint the_bridge_program_sends_nothing_to_an_endpoint_of_another_account"
  "endpoint run_refuses_an_endpoint_path_over_the_bound_before_anything"
)

# Runs one test through `$2`; prints its output; returns its status.
run_test() {
  local suite="$1" name="$2" through="$3"
  AGENT_INBOX_BIN="$through" scripts/cargo.sh test --locked --features test-support \
    --test "$suite" -- --exact "$name" 2>&1
}

# Runs "$@" with its output in the file $LIMITED_OUT, for at most $1 seconds; returns its
# status, or 124 if it was still running then (it is killed, by its own PID). Portable:
# macOS has no timeout(1).
run_limited() {
  local limit="$1" waited=0 pid
  shift
  "$@" >"$LIMITED_OUT" 2>&1 &
  pid=$!
  while kill -0 "$pid" 2>/dev/null; do
    if [ "$waited" -ge "$limit" ]; then
      kill -KILL "$pid" 2>/dev/null || true
      wait "$pid" 2>/dev/null || true
      return 124
    fi
    sleep 1
    waited=$((waited + 1))
  done
  wait "$pid"
}

# The tests themselves, built once before anything is timed.
scripts/cargo.sh test --locked --features test-support --test owner --test endpoint --no-run >/dev/null 2>&1 \
  || fail "the tests do not build"

for entry in "${tests[@]}"; do
  read -r suite name <<<"$entry"
  out="$(run_test "$suite" "$name" "$program")" || { printf '%s\n' "$out" >&2; fail "$suite $name failed"; }
  printf '%s\n' "$out" | grep -E "^test $name \.\.\. ok$" >/dev/null \
    || { printf '%s\n' "$out" >&2; fail "$suite $name did not run"; }
  printf '%s\n' "$out" | grep -E '^test result: ok\. 1 passed; 0 failed; 0 ignored; 0 measured; [0-9]+ filtered out' >/dev/null \
    || { printf '%s\n' "$out" >&2; fail "$suite $name: not exactly one test passed"; }
  echo "ok: $suite $name (through $program)"
done

# Negative controls.
stubs="$(mktemp -d)"
trap 'rm -rf "$stubs"' EXIT
printf '#!/bin/sh\nexit 0\n' >"$stubs/exits-at-once"
printf '#!/bin/sh\nexec sleep 600\n' >"$stubs/says-nothing"
chmod 755 "$stubs/exits-at-once" "$stubs/says-nothing"
for stub in exits-at-once says-nothing; do
  for entry in "${tests[@]}"; do
    read -r suite name <<<"$entry"
    # The tests' own bounds are well under this limit; reaching it is a failure here.
    LIMITED_OUT="$stubs/out"
    set +e
    run_limited 300 run_test "$suite" "$name" "$stubs/$stub"
    status=$?
    set -e
    out="$(cat "$LIMITED_OUT")"
    [ "$status" != 124 ] || { printf '%s\n' "$out" >&2; fail "$suite $name hung with the stand-in $stub"; }
    [ "$status" != 0 ] || { printf '%s\n' "$out" >&2; fail "$suite $name passed with the stand-in $stub"; }
    printf '%s\n' "$out" | grep -E "^test $name \.\.\. FAILED$" >/dev/null \
      || { printf '%s\n' "$out" >&2; fail "$suite $name did not fail as a test with the stand-in $stub"; }
    echo "ok (control): $suite $name fails with a program that $(tr '-' ' ' <<<"$stub")"
  done
done
