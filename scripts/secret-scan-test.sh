#!/usr/bin/env bash
# Tests for scripts/secret-scan.sh in throwaway repositories. The planted value is
# a synthetic AWS-shaped token assembled at run time; it is never written to this
# repository and is not a real credential.
set -euo pipefail
here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
# shellcheck source=scripts/tools.sh
source "$here/tools.sh"
base="$(mktemp -d)"
trap 'rm -rf "$base" "$TOOLS_DIR"' EXIT
install_gitleaks
export TOOLS_DIR
token="AKIA""QYLPMN5HHHFPZAM2"
fail=0

new_repo() {
  repo="$(mktemp -d -p "$base")"
  git init -q "$repo"
  mkdir "$repo/scripts"
  cp "$here/secret-scan.sh" "$here/tools.sh" "$repo/scripts/"
  printf 'ignored/\n' > "$repo/.gitignore"
  printf 'clean\n' > "$repo/readme.txt"
  git -C "$repo" add -A
  git -C "$repo" -c user.name=test -c user.email=test@example.invalid commit -q -m init
}
# expect NAME WANT_RC [ARGS...]: run the scan in $repo and compare its exit status.
expect() {
  local name="$1" want="$2" rc=0
  shift 2
  (cd "$repo" && scripts/secret-scan.sh "$@") >"$base/out" 2>&1 || rc=$?
  if [ "$rc" -ne "$want" ]; then
    echo "secret-scan test FAILED: $name: exit $rc, expected $want" >&2
    fail=1
  fi
  if grep -q "$token" "$base/out"; then
    echo "secret-scan test FAILED: $name: output is not redacted" >&2
    fail=1
  fi
}
plant() { mkdir -p "$(dirname "$repo/$1")"; printf 'aws_access_key_id = %s\n' "$token" > "$repo/$1"; }

new_repo; expect "clean tree" 0
new_repo; expect "clean tree, full directory" 0 --full-directory
new_repo; plant readme.txt; expect "modified tracked file" 1
new_repo; plant staged.txt; git -C "$repo" add staged.txt; expect "staged new file" 1
new_repo; plant notes/untracked.txt; expect "untracked file that git does not ignore" 1
new_repo; plant ignored/local.txt; expect "git-ignored file is not swept locally" 0
new_repo; plant ignored/local.txt; expect "git-ignored file is found with --full-directory" 1 --full-directory
new_repo; plant readme.txt; expect "pushable file is found with --full-directory" 1 --full-directory
new_repo; plant old.txt; git -C "$repo" add old.txt
git -C "$repo" -c user.name=test -c user.email=test@example.invalid commit -q -m add
git -C "$repo" rm -q old.txt
git -C "$repo" -c user.name=test -c user.email=test@example.invalid commit -q -m remove
expect "secret only in history" 1
new_repo; expect "unknown option" 2 --no-such-option

[ "$fail" -eq 0 ] && echo "secret-scan tests: 10 cases passed"
exit "$fail"
