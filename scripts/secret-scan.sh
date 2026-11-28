#!/usr/bin/env bash
# Secret scan of current files AND full git history, with redaction.
# Fails on any finding or scanner error. First proves the scanner can detect a
# synthetic secret generated at run time (never committed, never a real credential).
set -euo pipefail
cd "$(git rev-parse --show-toplevel)"
here="$(dirname "${BASH_SOURCE[0]}")"
# shellcheck source=scripts/tools.sh
source "$here/tools.sh"
trap 'rm -rf "$TOOLS_DIR"' EXIT
install_gitleaks

# Detection self-test: synthetic AWS-shaped token assembled from fragments.
fx="$(mktemp -d)"
printf 'aws_access_key_id = %s%s\n' "AKIA" "QYLPMN5HHHFPZAM2" > "$fx/fixture.txt"
rc=0
gitleaks dir --redact --no-banner --exit-code 1 "$fx" >/dev/null 2>&1 || rc=$?
rm -rf "$fx"
if [ "$rc" -ne 1 ]; then
  echo "secret scan self-test FAILED: scanner exit $rc on synthetic fixture (expected 1)" >&2
  exit 1
fi
echo "secret scan self-test: synthetic fixture detected"

gitleaks dir --redact --no-banner --exit-code 1 .
gitleaks git --redact --no-banner --exit-code 1 .
echo "secret scan: current files and full history clean"
