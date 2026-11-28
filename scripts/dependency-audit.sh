#!/usr/bin/env bash
# Dependency audit gate. No dependency manifests exist yet; that is verified and
# reported explicitly. Any manifest or lockfile fails the gate until a
# lockfile-based audit of the complete graph is wired in here (fail closed).
set -euo pipefail
cd "$(git rev-parse --show-toplevel)"
pattern='(^|/)(package(-lock)?\.json|npm-shrinkwrap\.json|pnpm-lock\.yaml|yarn\.lock|bun\.lockb?|requirements[^/]*\.(txt|in)|pyproject\.toml|poetry\.lock|uv\.lock|Pipfile(\.lock)?|setup\.(py|cfg)|Cargo\.(lock|toml)|go\.(mod|sum)|Gemfile(\.lock)?|composer\.(json|lock)|pom\.xml|build\.gradle(\.kts)?|gradle\.lockfile|mix\.(exs|lock)|pubspec\.(yaml|lock)|Package\.swift|packages\.config|[^/]*\.csproj|Dockerfile[^/]*)$'
manifests="$(git ls-files | grep -E "$pattern" || true)"
if [ -z "$manifests" ]; then
  echo "dependency audit: verified no dependency manifests or lockfiles are tracked; nothing to audit"
  exit 0
fi
echo "dependency audit FAILED: manifests present but no audit is wired in for them:" >&2
echo "$manifests" >&2
exit 1
