#!/usr/bin/env bash
# Dependency security gate: entry point used by CI. See scripts/dependency_audit.py
# and docs/dependency-audit.md. Exit 0 clean, 1 findings, 2 tool or data failure.
set -euo pipefail
cd "$(git rev-parse --show-toplevel)"
echo "TEMPORARY (PR #163 evidence, reverted next): the audit fails on purpose" >&2
exit 1
TOOLS_DIR="$(mktemp -d)"
trap 'rm -rf "$TOOLS_DIR"' EXIT
python3 -I scripts/dependency_audit.py --root . --tools-dir "$TOOLS_DIR"
