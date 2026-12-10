#!/usr/bin/env bash
# Repository checks: hygiene lint, required files, static analysis, and
# self-tests that prove the gates really fail. These are repository checks only;
# they do not prove any protocol guarantee (none is implemented yet).
set -euo pipefail
cd "$(git rev-parse --show-toplevel)"
here="$(dirname "${BASH_SOURCE[0]}")"
"$here/disk-guard.sh"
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

# No file under a licence that is accepted for unmodified dependencies only.
"$here/no-vendored-copyleft.sh" || fail=1
"$here/no-vendored-copyleft-test.sh" || fail=1
# The GitHub App token broker and its adapters, against a stub and a throwaway key.
python3 -I "$here/github-app-test.py" > /dev/null 2>&1 || { python3 -I "$here/github-app-test.py"; fail=1; }
# The installer's token placement: fresh private files only, nothing followed or replaced.
"$here/github-app-broker-install-test.sh" || fail=1
# The seats' gh shim: routed to the App adapter only, failing closed, never to an owner token.
"$here/aip-gh-shim-test.sh" || fail=1
# The review seat's narrow launcher: three operations, the post bound to a PR's live head.
python3 -I "$here/aip-gh-review-test.py" > /dev/null 2>&1 || { python3 -I "$here/aip-gh-review-test.py"; fail=1; }
# Its reads as a socket service: the tests check the reads, and that every post is refused, for every caller.
python3 -I "$here/aip-gh-review-service-test.py" > /dev/null 2>&1 || { python3 -I "$here/aip-gh-review-service-test.py"; fail=1; }
# The person's tunnel to the pilot relay: a verified host key, one loopback forward, no own SSH config.
python3 -I "$here/relay-tunnel-test.py" > /dev/null 2>&1 || { python3 -I "$here/relay-tunnel-test.py"; fail=1; }
# Installing from a release: one exact archive, its provenance, a fresh private folder.
python3 -I "$here/install-release-test.py" > /dev/null 2>&1 || { python3 -I "$here/install-release-test.py"; fail=1; }
python3 -I "$here/own-relay-test.py" > /dev/null 2>&1 || { python3 -I "$here/own-relay-test.py"; fail=1; }

# Static analysis (actionlint + shellcheck).
"$here/static-checks.sh" || fail=1

# Spec examples agree with the written contract (docs only; no implementation yet).
python3 -I "$here/spec-examples-check.py" || fail=1
"$here/spec-examples-check-test.sh" || fail=1
# The acceptance run's check of the release test summary refuses every other shape.
"$here/release-summary-check-test.sh" || fail=1
# The release job's check of each tar against its build job's digest fails closed.
"$here/release-publish-check-test.sh" || fail=1
# The test-only symbol scan fails closed when a program cannot be read.
"$here/test-only-scan-test.sh" || fail=1
# The Linux release checks fail closed on an unreadable or unexpected program.
"$here/linux-release-check-test.sh" || fail=1

# Disk guard tests: failure summary, JSON line, entry points, nothing started.
"$here/disk-guard-test.sh" || fail=1

# Secret scan tests: pushable files, history, ignored paths, redaction.
"$here/secret-scan-test.sh" || fail=1

# Dependency gate tests: clean, valid and every required failure path
# (advisory match, bad locks, unsupported manifests, sources, licences, feed).
python3 -I "$here/dependency_audit_test.py" || fail=1

# The relay forwarder's port file: a fresh private file, never an existing one reused.
python3 -I "$here/relay-forward-test.py" || fail=1

# CI: which jobs a pull request's files need.
python3 -I "$here/ci-changes-test.py" > /dev/null || { python3 -I "$here/ci-changes-test.py"; fail=1; }

[ "$fail" -eq 0 ] && echo "ci-check: all repository checks passed"
exit "$fail"
