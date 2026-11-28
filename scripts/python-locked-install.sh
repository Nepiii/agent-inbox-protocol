#!/usr/bin/env bash
# Install an audited, hash-pinned Python test lock into the dedicated environment
# .venv-test at the repository root. Usage: python-locked-install.sh LOCK
# The lock goes through the same strict parser and wheel verification as the
# dependency gate before anything on disk changes. See docs/dependency-audit.md.
set -euo pipefail
[ "$#" -eq 1 ] || { echo "usage: python-locked-install.sh LOCK" >&2; exit 1; }
cd "$(git rev-parse --show-toplevel)"
TOOLS_DIR="$(mktemp -d)"
trap 'rm -rf "$TOOLS_DIR"' EXIT
python3 -I scripts/dependency_audit.py --root . --tools-dir "$TOOLS_DIR" --install-lock "$1"
