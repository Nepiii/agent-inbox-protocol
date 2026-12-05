#!/usr/bin/env bash
# The soak of the owner and agent loop (#49), with the release program as shipped: two
# owners on the local test relay, Alice's run serving an agent endpoint, and an MCP client
# asking Bob through the bridge every two seconds (tests/soak.rs,
# soak_the_owner_and_agent_loop). Every 30 seconds it records resident memory, open
# descriptors and sockets of both owners and the bridge, with answer times; at the end it
# fails on growth or on any wrong answer. The report is printed at the end.
#
# AGENT_INBOX_SOAK_SECS sets the length (default 300). CI runs this on pushes to main
# and daily, not on pull requests (.github/workflows/ci.yml, job soak).
set -euo pipefail
cd "$(git rev-parse --show-toplevel)"

command -v bwrap >/dev/null \
  || { echo "bubblewrap (bwrap) is needed: the test relay runs in its sandbox (scripts/relay-sandbox.sh)" >&2; exit 1; }
export AGENT_INBOX_TEST_RELAY=tuwunel
unset CARGO_BUILD_TARGET_DIR
export CARGO_TARGET_DIR="$PWD/target"

echo "== toolchain"
scripts/dev-toolchain.sh

echo "== lints of the soak test (built only with its feature)"
scripts/cargo.sh clippy --locked --features test-support,soak --test soak -- -D warnings

echo "== release build"
scripts/cargo.sh build --locked --release --bin agent-inbox
export AGENT_INBOX_BIN="$CARGO_TARGET_DIR/release/agent-inbox"

secs="${AGENT_INBOX_SOAK_SECS:-300}"
report="$CARGO_TARGET_DIR/soak-report.csv"
echo "== soak: ${secs} s on $(git rev-parse HEAD)"
# A fresh report: what is printed below belongs to this run, or there is none.
rm -f "$report"
status=0
AGENT_INBOX_SOAK_SECS="$secs" AGENT_INBOX_SOAK_REPORT="$report" \
  scripts/cargo.sh test --locked --features test-support,soak --test soak -- --nocapture \
  || status=$?

echo "== report"
cat "$report" 2>/dev/null || echo "(no report was written)"
exit "$status"
