#!/usr/bin/env bash
# Repository checks: hygiene lint, required files, static analysis, and
# self-tests that prove the gates really fail. These are repository checks only;
# they do not prove any protocol guarantee (none is implemented yet).
set -euo pipefail
cd "$(git rev-parse --show-toplevel)"
here="$(dirname "${BASH_SOURCE[0]}")"
fail=0

# Hygiene lint.
if git ls-files | grep -E '(^|/)\.env($|\.)'; then echo "lint: .env file tracked" >&2; fail=1; fi
if git grep -nE '^(<<<<<<<|>>>>>>>) ' -- . ':!scripts/ci-check.sh'; then echo "lint: conflict marker" >&2; fail=1; fi
for f in LICENSE README.md SECURITY.md CONTRIBUTING.md .github/CODEOWNERS \
         .github/pull_request_template.md docs/ROADMAP.md; do
  [ -s "$f" ] || { echo "test: missing $f" >&2; fail=1; }
done
grep -qE '^  ci:' .github/workflows/ci.yml || { echo "test: job 'ci' missing" >&2; fail=1; }
grep -q 'pull_request_target' .github/workflows/*.yml && { echo "lint: pull_request_target is forbidden" >&2; fail=1; }

# Static analysis (actionlint + shellcheck).
"$here/static-checks.sh" || fail=1

# Spec examples agree with the written contract (docs only; no implementation yet).
python3 -I "$here/spec-examples-check.py" || fail=1

# Self-test: the dependency audit must fail once a manifest is added.
tmp="$(mktemp -d)"
git init -q "$tmp"
mkdir "$tmp/scripts"
cp "$here/dependency-audit.sh" "$tmp/scripts/"
(cd "$tmp" && scripts/dependency-audit.sh >/dev/null) || { echo "test: audit should pass with no manifests" >&2; fail=1; }
echo '{}' > "$tmp/package.json"
git -C "$tmp" add package.json
if (cd "$tmp" && scripts/dependency-audit.sh >/dev/null 2>&1); then
  echo "test: audit passed with a manifest present (must fail closed)" >&2; fail=1
fi
rm -rf "$tmp"

[ "$fail" -eq 0 ] && echo "ci-check: all repository checks passed"
exit "$fail"
