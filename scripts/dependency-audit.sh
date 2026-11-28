#!/usr/bin/env bash
# Dependency audit. No manifests exist yet, so this fails closed the moment
# one appears without an audit wired in, instead of silently passing.
set -euo pipefail
cd "$(git rev-parse --show-toplevel)"
manifests="$(git ls-files | grep -E '(^|/)(package(-lock)?\.json|pnpm-lock\.yaml|yarn\.lock|requirements[^/]*\.txt|pyproject\.toml|poetry\.lock|Cargo(\.lock|\.toml)|go\.(mod|sum))$' || true)"
if [ -z "$manifests" ]; then echo "dependency audit: no manifests, nothing to audit"; exit 0; fi
echo "dependency manifests found; wire a real audit for them in this script:"; echo "$manifests"; exit 1
