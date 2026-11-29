#!/usr/bin/env bash
# Self-test of scripts/release-summary-check.sh with synthetic summaries: the control
# passes, and every other shape of result is refused.
set -euo pipefail
cd "$(git rev-parse --show-toplevel)"
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
fail=0
case_() {
  local want="$1" expected="$2" body="$3" got=0
  printf '%b' "$body" > "$work/log"
  scripts/release-summary-check.sh "$work/log" "$expected" 2> "$work/err" || got=$?
  if { [ "$want" = pass ] && [ "$got" != 0 ]; } || { [ "$want" = refuse ] && [ "$got" = 0 ]; }; then
    echo "release summary self-test: expected $want for:" >&2
    cat "$work/log" >&2
    fail=1
  fi
}
ok2='test a ... ok\ntest b ... ok\n'
case_ pass 2 "${ok2}test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 2.81s\n"
case_ refuse 2 "test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s\n"
case_ refuse 2 "test a ... ok\ntest b ... ignored\ntest result: ok. 1 passed; 0 failed; 1 ignored; 0 measured; 0 filtered out; finished in 1.00s\n"
case_ refuse 2 "test a ... ok\ntest result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 1 filtered out; finished in 1.00s\n"
case_ refuse 2 "${ok2}test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 1 filtered out; finished in 1.00s\n"
case_ refuse 2 "test a ... ok\ntest b ... FAILED\ntest result: FAILED. 1 passed; 1 failed; 0 ignored; 0 measured; 0 filtered out; finished in 1.00s\n"
case_ refuse 2 "${ok2}test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 2.81s\n${ok2}test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 2.81s\n"
case_ refuse 3 "${ok2}test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 2.81s\n"
case_ refuse 2 "test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 2.81s\n"
[ "$fail" = 0 ] && echo "release summary self-test: all cases behave as expected"
exit "$fail"
