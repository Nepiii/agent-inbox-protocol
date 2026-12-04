#!/usr/bin/env bash
# The documented command line against the real program (scripts/cli-docs-check.py): builds
# agent-inbox from this checkout, takes its `--help --json`, runs the check, then the
# check's own self-test against the same description. Run by CI after the agent tests,
# whose build fetched the crates: this build is --offline, so the guard adds no network.
set -euo pipefail
cd "$(git rev-parse --show-toplevel)"
export CARGO_TARGET_DIR="$PWD/target"
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
scripts/cargo.sh build --locked --offline --quiet --bin agent-inbox
env -i "$CARGO_TARGET_DIR/debug/agent-inbox" --help --json > "$work/help.json"
python3 -I scripts/cli-docs-check.py "$work/help.json"
scripts/cli-docs-check-test.sh "$work/help.json"
