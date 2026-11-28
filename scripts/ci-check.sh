#!/usr/bin/env bash
# Placeholder test + lint that really runs. Replace with the real suite
# once the first code lands (issue #4); keep this script as the entry point.
set -euo pipefail
cd "$(git rev-parse --show-toplevel)"

fail=0
# Lint: no .env files, no merge-conflict markers, shell scripts parse.
if git ls-files | grep -E '(^|/)\.env($|\.)' ; then echo "lint: .env file tracked"; fail=1; fi
if git grep -nE '^(<<<<<<<|>>>>>>>) ' -- . ':!scripts/ci-check.sh'; then echo "lint: conflict marker"; fail=1; fi
for f in $(git ls-files '*.sh'); do bash -n "$f" || fail=1; done
# Test: required public files exist and workflow job is named ci.
for f in LICENSE README.md SECURITY.md CONTRIBUTING.md .github/CODEOWNERS \
         .github/pull_request_template.md docs/ROADMAP.md; do
  [ -s "$f" ] || { echo "test: missing $f"; fail=1; }
done
grep -qE '^  ci:' .github/workflows/ci.yml || { echo "test: job 'ci' missing"; fail=1; }
exit "$fail"
