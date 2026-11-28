#!/usr/bin/env bash
# Secret scan with redaction. Fails on any finding or scanner error.
#
#   scripts/secret-scan.sh                   what can be pushed: the staged content of
#                                            every tracked file, every tracked file as it
#                                            is in the working tree, every untracked file
#                                            that git does not ignore, and the full history
#   scripts/secret-scan.sh --full-directory  the above, plus every file in the working
#                                            directory including git-ignored ones (CI)
#
# The scanner is always a private, checksum-verified install made by this run; a
# scanner supplied by the caller's environment is never used. Before scanning, the
# run proves the scanner detects a synthetic secret generated at run time (never
# committed, never a real credential).
set -euo pipefail
full=0
case "${1:-}" in
  "") ;;
  --full-directory) full=1 ;;
  *) echo "usage: secret-scan.sh [--full-directory]" >&2; exit 2 ;;
esac
[ "$#" -le 1 ] || { echo "usage: secret-scan.sh [--full-directory]" >&2; exit 2; }
here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
root="$(git rev-parse --show-toplevel)"
root="$(cd "$root" && pwd -P)"
cd "$root"

work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
TOOLS_DIR="$work/tools"
mkdir "$TOOLS_DIR"
# shellcheck source=scripts/tools.sh
source "$here/tools.sh"
install_gitleaks
gitleaks="$TOOLS_DIR/gitleaks"

scan_dir() { "$gitleaks" dir --redact --no-banner --exit-code 1 "$1"; }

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

# 1. Staged content: the raw blob bytes of every index entry, exactly as they would
#    be committed. Blobs are read with `git cat-file`, never checked out, so no
#    end-of-line, smudge or other checkout conversion can alter what is scanned.
#    Unmerged entries (stages 1-3) are scanned too; a symlink entry is scanned as
#    its target text; a submodule entry (gitlink) has no blob here and is counted.
git ls-files --stage -z > "$work/index-list"
mkdir "$work/index"
staged=0
gitlinks=0
while IFS= read -r -d '' entry; do
  meta="${entry%%$'\t'*}"
  path="${entry#*$'\t'}"
  read -r mode object stage <<< "$meta"
  case "$mode" in
    160000) gitlinks=$((gitlinks + 1)); continue ;;
    100644|100755|120000) ;;
    *) echo "secret scan FAILED: unexpected index entry mode $mode" >&2; exit 1 ;;
  esac
  [[ "$object" =~ ^[0-9a-f]{40,64}$ && "$stage" =~ ^[0-3]$ ]] || { echo "secret scan FAILED: unreadable index entry" >&2; exit 1; }
  mkdir -p "$work/index/stage$stage/$(dirname "$path")"
  git cat-file blob "$object" > "$work/index/stage$stage/$path"
  staged=$((staged + 1))
done < "$work/index-list"
[ "$staged" -gt 0 ] || { echo "secret scan FAILED: the index holds no file content to scan" >&2; exit 1; }
[ "$gitlinks" -eq 0 ] || echo "secret scan: $gitlinks submodule entr(y/ies) in the index: submodule content is not scanned here"
scan_dir "$work/index"

# 2. Working-tree content of pushable files: tracked (with local modifications) and
#    untracked-but-not-ignored. Files are copied out so that git-ignored directories
#    are never walked, and a path is skipped if any parent directory is a symlink.
git ls-files -z --cached --others --exclude-standard > "$work/list"
mkdir "$work/tree"
declare -A parent_ok
count=0
skipped=0
while IFS= read -r -d '' path; do
  dir="$(dirname "$path")"
  if [ -z "${parent_ok[$dir]:-}" ]; then
    if [ "$dir" = "." ] || [ "$(cd "$dir" 2>/dev/null && pwd -P)" = "$root/$dir" ]; then
      parent_ok[$dir]=yes
    else
      parent_ok[$dir]=no
    fi
  fi
  if [ "${parent_ok[$dir]}" = no ]; then
    skipped=$((skipped + 1))
    continue
  fi
  if [ -L "$path" ] || [ -f "$path" ]; then
    mkdir -p "$work/tree/$dir"
    cp -P -- "$path" "$work/tree/$path"
    count=$((count + 1))
  fi
done < "$work/list"
[ "$count" -gt 0 ] || { echo "secret scan FAILED: no files to scan" >&2; exit 1; }
[ "$skipped" -eq 0 ] || echo "secret scan: $skipped path(s) under a symlinked or missing directory were not read from the working tree"
scan_dir "$work/tree"

# 3. Full history.
"$gitleaks" git --redact --no-banner --exit-code 1 .

if [ "$full" -eq 1 ]; then
  scan_dir .
  echo "secret scan: $staged staged blob(s), $count pushable file(s), full history and the whole working directory clean"
else
  echo "secret scan: $staged staged blob(s), $count pushable file(s) and full history clean (git-ignored paths not scanned)"
fi
