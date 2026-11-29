#!/usr/bin/env bash
# Checks the summary of a test run of one test file against the release build: exactly
# EXPECTED tests ran and passed, and none failed, was ignored, measured or filtered out.
# Usage: release-summary-check.sh <log> <expected>. Exit 0 only for that.
set -euo pipefail
log="$1"
expected="$2"
[[ "$expected" =~ ^[1-9][0-9]*$ ]] || { echo "release summary: no expected count" >&2; exit 1; }
summaries="$(grep -cE '^test result: ' "$log" || true)"
[ "$summaries" = 1 ] || { echo "release summary: $summaries result lines, expected 1" >&2; exit 1; }
grep -qxE "test result: ok\. $expected passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in [0-9.]+s" "$log" \
  || { echo "release summary: not exactly $expected passed with nothing failed, ignored or filtered" >&2; exit 1; }
ok="$(grep -cE '^test [^ ]+ \.\.\. ok$' "$log" || true)"
[ "$ok" = "$expected" ] || { echo "release summary: $ok tests ok, expected $expected" >&2; exit 1; }
other="$(grep -E '^test [^ ]+ \.\.\. ' "$log" | grep -cvE '\.\.\. ok$' || true)"
[ "$other" = 0 ] || { echo "release summary: $other tests did not pass" >&2; exit 1; }
