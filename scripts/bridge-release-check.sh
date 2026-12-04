#!/usr/bin/env bash
# The agent's side of the inbox through a release program's own bridge (#68), on Linux
# and macOS: the tests that start `agent-inbox bridge` as a separate process, run with
# AGENT_INBOX_BIN set to that program. Each is run by its exact name, and each must have
# run and passed (one test, none ignored or filtered out of what was asked for), so a
# renamed or skipped test fails this check instead of passing it silently.
#
# - tests/owner.rs over_the_socket::an_agent_asks_through_the_bridge_program: an agent
#   speaks MCP to the bridge, which reaches the real endpoint served by the real owner
#   loop (the relay leg played in memory); all three tools, published shapes.
# - tests/endpoint.rs the_bridge_program_sends_nothing_to_an_endpoint_of_another_account:
#   with a wrong --owner-uid the bridge sends no byte; the right one is the control.
#
# Usage: scripts/bridge-release-check.sh <release program>
set -euo pipefail
cd "$(git rev-parse --show-toplevel)"
fail() { echo "bridge-release-check: $*" >&2; exit 1; }
[ "$#" = 1 ] || fail "usage: bridge-release-check.sh <release program>"
[ -x "$1" ] || fail "$1 is not an executable file"
program="$(cd "$(dirname "$1")" && pwd)/$(basename "$1")"

run_exactly() {
  local suite="$1" name="$2" out
  out="$(AGENT_INBOX_BIN="$program" scripts/cargo.sh test --locked --features test-support \
    --test "$suite" -- --exact "$name" 2>&1)" || { printf '%s\n' "$out" >&2; fail "$suite $name failed"; }
  printf '%s\n' "$out" | grep -E "^test $name \.\.\. ok$" >/dev/null \
    || { printf '%s\n' "$out" >&2; fail "$suite $name did not run"; }
  printf '%s\n' "$out" | grep -E '^test result: ok\. 1 passed; 0 failed; 0 ignored; 0 measured; [0-9]+ filtered out' >/dev/null \
    || { printf '%s\n' "$out" >&2; fail "$suite $name: not exactly one test passed"; }
  echo "ok: $suite $name (through $program)"
}

run_exactly owner over_the_socket::an_agent_asks_through_the_bridge_program
run_exactly endpoint the_bridge_program_sends_nothing_to_an_endpoint_of_another_account
