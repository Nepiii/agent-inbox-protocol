#!/usr/bin/env bash
# Secret scan with redaction. Fails on any finding or scanner error.
#
#   scripts/secret-scan.sh                   what can be pushed: every tracked file as it
#                                            is in the working tree, every untracked file
#                                            that git does not ignore, and the full history
#   scripts/secret-scan.sh --full-directory  the above, plus every file in the working
#                                            directory including git-ignored ones (CI)
#
# It first proves the scanner detects a synthetic secret generated at run time
# (never committed, never a real credential).
set -euo pipefail
full=0
case "${1:-}" in
  "") ;;
  --full-directory) full=1 ;;
  *) echo "usage: secret-scan.sh [--full-directory]" >&2; exit 2 ;;
esac
[ "$#" -le 1 ] || { echo "usage: secret-scan.sh [--full-directory]" >&2; exit 2; }
here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
cd "$(git rev-parse --show-toplevel)"

owned_tools=0
[ -n "${TOOLS_DIR:-}" ] || owned_tools=1
# shellcheck source=scripts/tools.sh
source "$here/tools.sh"
work="$(mktemp -d)"
cleanup() {
  rm -rf "$work"
  if [ "$owned_tools" -eq 1 ]; then rm -rf "$TOOLS_DIR"; fi
}
trap cleanup EXIT
[ -x "$TOOLS_DIR/gitleaks" ] || install_gitleaks

scan_dir() { gitleaks dir --redact --no-banner --exit-code 1 "$1"; }

# Detection self-test: synthetic AWS-shaped token assembled from fragments.
mkdir "$work/fixture"
printf 'aws_access_key_id = %s%s\n' "AKIA" "QYLPMN5HHHFPZAM2" > "$work/fixture/fixture.txt"
rc=0
scan_dir "$work/fixture" >/dev/null 2>&1 || rc=$?
if [ "$rc" -ne 1 ]; then
  echo "secret scan self-test FAILED: scanner exit $rc on synthetic fixture (expected 1)" >&2
  exit 1
fi
echo "secret scan self-test: synthetic fixture detected"

# Pushable files: tracked (with local modifications) and untracked-but-not-ignored.
# They are copied out so that git-ignored directories are never walked.
mkdir "$work/tree"
count=0
while IFS= read -r -d '' path; do
  if [ -L "$path" ] || [ -f "$path" ]; then
    mkdir -p "$work/tree/$(dirname "$path")"
    cp -P -- "$path" "$work/tree/$path"
    count=$((count + 1))
  fi
done < <(git ls-files -z --cached --others --exclude-standard)
[ "$count" -gt 0 ] || { echo "secret scan FAILED: no files to scan" >&2; exit 1; }
scan_dir "$work/tree"
gitleaks git --redact --no-banner --exit-code 1 .
if [ "$full" -eq 1 ]; then
  scan_dir .
  echo "secret scan: $count pushable file(s), full history and the whole working directory clean"
else
  echo "secret scan: $count pushable file(s) and full history clean (git-ignored paths not scanned)"
fi
