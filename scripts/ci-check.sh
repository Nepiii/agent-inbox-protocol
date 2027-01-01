#!/usr/bin/env bash
# Repository checks: hygiene lint, required files, static analysis, and
# self-tests that prove the gates really fail. These are repository checks only;
# they do not prove any protocol guarantee (none is implemented yet).
set -euo pipefail
cd "$(git rev-parse --show-toplevel)"
here="$(dirname "${BASH_SOURCE[0]}")"
"$here/disk-guard.sh"
fail=0
failed=()
# A check that failed: noted by name, so that the run always ends saying which.
note() { fail=1; failed+=("$1"); }
# A check run quietly: on failure, that run's own output is printed (never a second run,
# which could pass and hide the first one's failure), then its name.
quiet() {
  local name="$1" out
  shift
  if ! out="$("$@" 2>&1)"; then
    printf '%s\n' "$out" >&2
    echo "ci-check: $name failed (its output is above)" >&2
    note "$name"
  fi
}

# Hygiene lint.
if git ls-files | grep -E '(^|/)\.env($|\.)'; then echo "lint: .env file tracked" >&2; note "lint: .env file tracked"; fi
if git grep -nE '^(<<<<<<<|>>>>>>>) ' -- . ':!scripts/ci-check.sh'; then echo "lint: conflict marker" >&2; note "lint: conflict marker"; fi
for f in LICENSE README.md SECURITY.md CONTRIBUTING.md .github/CODEOWNERS \
         .github/pull_request_template.md docs/ROADMAP.md; do
  [ -s "$f" ] || { echo "test: missing $f" >&2; note "test: missing $f"; }
done
grep -qE '^  ci:' .github/workflows/ci.yml || { echo "test: job 'ci' missing" >&2; note "test: job 'ci' missing"; }
grep -q 'pull_request_target' .github/workflows/*.yml && { echo "lint: pull_request_target is forbidden" >&2; note "lint: pull_request_target is forbidden"; }

# No file under a licence that is accepted for unmodified dependencies only.
"$here/no-vendored-copyleft.sh" || note no-vendored-copyleft.sh
"$here/no-vendored-copyleft-test.sh" || note no-vendored-copyleft-test.sh
# The GitHub App token broker and its adapters, against a stub and a throwaway key.
quiet github-app-test.py python3 -I "$here/github-app-test.py"
# The installer's token placement: fresh private files only, nothing followed or replaced.
"$here/github-app-broker-install-test.sh" || note github-app-broker-install-test.sh
# The seats' gh shim: routed to the App adapter only, failing closed, never to an owner token.
"$here/aip-gh-shim-test.sh" || note aip-gh-shim-test.sh
# The review seat's narrow launcher: three operations, the post bound to a PR's live head.
quiet aip-gh-review-test.py python3 -I "$here/aip-gh-review-test.py"
# Its reads as a socket service: the tests check the reads, and that every post is refused, for every caller.
quiet aip-gh-review-service-test.py python3 -I "$here/aip-gh-review-service-test.py"
# The owner's root steps for that service: install, check, rollback, in an isolated harness.
quiet review-service-root-test.py python3 -I "$here/review-service-root-test.py"
# The person's tunnel to the pilot relay: a verified host key, one loopback forward, no own SSH config.
quiet relay-tunnel-test.py python3 -I "$here/relay-tunnel-test.py"
# Installing from a release: one exact archive, its provenance, a fresh private folder.
quiet install-release-test.py python3 -I "$here/install-release-test.py"
# The one-command installer (Decision 016) and its release composition: synthetic releases, strict archives.
quiet install-sh-test.py python3 -I "$here/install-sh-test.py"
# Your own relay in one command (Decision 008): rendering, faults, the real front and relay.
quiet own-relay-test.py python3 -I "$here/own-relay-test.py"
# The disposable test relay on Google Cloud: against a stand-in for Google; nothing is contacted.
quiet own-relay-gcloud-test.py python3 -I "$here/own-relay-gcloud-test.py"
# The retry of a macOS job that got no runner (Decision 012): its decision, and the one call it may make.
quiet macos-no-runner-test.py python3 -I "$here/macos-no-runner-test.py"
# The draft's Mac program on a hosted Mac: the read-back from the draft, and the check there.
quiet draft-mac-check-test.py python3 -I "$here/draft-mac-check-test.py"
# After the tests, nothing they started may still run: the check that both test scripts end with.
quiet leftovers-check-test.py python3 -I "$here/leftovers-check-test.py"
# The operator's message in the guide carries step 1's own blocks; unfilled, it stops at checkout.
quiet guide-step1-test.py python3 -I "$here/guide-step1-test.py"

# Static analysis (actionlint + shellcheck).
"$here/static-checks.sh" || note static-checks.sh

# Spec examples agree with the written contract (docs only; no implementation yet).
python3 -I "$here/spec-examples-check.py" || note spec-examples-check.py
"$here/spec-examples-check-test.sh" || note spec-examples-check-test.sh
# The acceptance run's check of the release test summary refuses every other shape.
"$here/release-summary-check-test.sh" || note release-summary-check-test.sh
# The release job's check of each tar against its build job's digest fails closed.
"$here/release-publish-check-test.sh" || note release-publish-check-test.sh
# The test-only symbol scan fails closed when a program cannot be read.
"$here/test-only-scan-test.sh" || note test-only-scan-test.sh
# The Linux release checks fail closed on an unreadable or unexpected program.
"$here/linux-release-check-test.sh" || note linux-release-check-test.sh
"$here/ubuntu-archive-install-test.sh" || note ubuntu-archive-install-test.sh

# Disk guard tests: failure summary, JSON line, entry points, nothing started.
"$here/disk-guard-test.sh" || note disk-guard-test.sh

# Secret scan tests: pushable files, history, ignored paths, redaction.
"$here/secret-scan-test.sh" || note secret-scan-test.sh

# Dependency gate tests: clean, valid and every required failure path
# (advisory match, bad locks, unsupported manifests, sources, licences, feed).
python3 -I "$here/dependency_audit_test.py" || note dependency_audit_test.py

# The relay forwarder's port file: a fresh private file, never an existing one reused.
python3 -I "$here/relay-forward-test.py" || note relay-forward-test.py

# CI: which jobs a pull request's files need.
quiet ci-changes-test.py python3 -I "$here/ci-changes-test.py"

if [ "$fail" -eq 0 ]; then
  echo "ci-check: all repository checks passed"
else
  echo "ci-check: FAILED: ${failed[*]}" >&2
fi
exit "$fail"
