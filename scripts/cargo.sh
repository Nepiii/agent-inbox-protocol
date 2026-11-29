#!/usr/bin/env bash
# Runs cargo from the project-local toolchain (see scripts/dev-toolchain.sh).
set -euo pipefail
root="$(git -C "$(dirname "${BASH_SOURCE[0]}")" rev-parse --show-toplevel)"
export RUSTUP_HOME="$root/.toolchain/rustup" CARGO_HOME="$root/.toolchain/cargo"
[ -x "$CARGO_HOME/bin/cargo" ] || { echo "run scripts/dev-toolchain.sh first" >&2; exit 1; }
PATH="$CARGO_HOME/bin:$PATH" exec cargo "$@"
