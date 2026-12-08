#!/usr/bin/env bash
# The browser check's negative controls (scripts/site-browser-check-test.py): synthetic
# sites, each breaking one condition, must fail the check; a clean one must pass. Inside a
# loopback-only network namespace, as in scripts/site-build.sh, which runs this script
# itself unless given --controls-elsewhere (CI then runs this as its own job, at the same
# commit).
set -euo pipefail
cd "$(git rev-parse --show-toplevel)"
scripts/loopback-only.sh python3 -I scripts/site-browser-check-test.py
