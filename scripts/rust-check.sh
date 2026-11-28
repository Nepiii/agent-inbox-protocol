#!/usr/bin/env bash
# Builds and tests the agent with the pinned, project-local toolchain: formatting, lints
# as errors, unit tests, and the relay tests against a local test relay on 127.0.0.1.
set -euo pipefail
cd "$(git rev-parse --show-toplevel)"
scripts/dev-toolchain.sh
scripts/test-relay.sh
scripts/cargo.sh fmt --check
# The normal build: no test-only API. Its doc tests include two that must NOT compile
# (a reply sent outside the release gate; a reply permit made outside the gate).
scripts/cargo.sh clippy --locked -- -D warnings
scripts/cargo.sh test --locked --doc
# Everything else, with the transport tests' general send enabled.
scripts/cargo.sh clippy --locked --all-targets --features test-support -- -D warnings
scripts/cargo.sh test --locked --features test-support --lib --tests
