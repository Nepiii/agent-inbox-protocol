#!/usr/bin/env bash
# Builds and tests the agent with the pinned, project-local toolchain: formatting, lints
# as errors, unit tests, and the relay tests against a local test relay on 127.0.0.1.
set -euo pipefail
cd "$(git rev-parse --show-toplevel)"
scripts/dev-toolchain.sh
scripts/test-relay.sh
scripts/cargo.sh fmt --check
scripts/cargo.sh clippy --locked --all-targets -- -D warnings
scripts/cargo.sh test --locked
