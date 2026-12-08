#!/usr/bin/env bash
# The program as shipped has none of the test-only entry points, and a test build that
# uses them has some (the control, which shows the scan can see them). Used by
# scripts/rust-check.sh (Linux) and scripts/macos-check.sh (macOS).
#
# Fails closed: if `nm` fails on either file, or lists no symbol of this crate (so its
# symbol table was not read), there is no count and the scan fails; a failed read is
# never taken for "none found".
#
# Usage: scripts/test-only-scan.sh <release program> <control test build>
set -euo pipefail
fail() { echo "test-only scan: $*" >&2; exit 1; }
[ "$#" = 2 ] || fail "usage: test-only-scan.sh <release program> <control test build>"

test_only='run_observed|send_unguarded|stage_unsupported|plant_stored_ciphertext|stored_ciphertext_in|serve_with_write_barrier|serve_with_expected_peer|serve_with_failing_watcher|bridge::schema::'

# The number of test-only symbols in one file; exits non-zero if it cannot be read.
count() {
  local file="$1" symbols
  [ -f "$file" ] || fail "$file is not a file"
  symbols="$(nm -C "$file")" || fail "nm could not read $file"
  grep -q 'agent_inbox' <<<"$symbols" || fail "no symbol of this crate in $file: its symbols were not read"
  grep -cE "$test_only" <<<"$symbols" || true
}

found="$(count "$1")"
echo "test-only symbols in the release binary: $found"
in_test="$(count "$2")"
echo "test-only symbols in the test build of tests/cli.rs (control): $in_test"
[ "$found" = 0 ] || fail "the release binary contains test-only code"
[ "$in_test" -gt 0 ] || fail "the control found no test-only symbol: the scan cannot see them"
