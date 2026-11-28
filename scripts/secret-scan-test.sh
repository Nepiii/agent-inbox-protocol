#!/usr/bin/env bash
# Tests for scripts/secret-scan.sh in throwaway repositories. The planted value is
# a synthetic AWS-shaped token assembled at run time; it is never written to this
# repository and is not a real credential.
set -euo pipefail
here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
base="$(mktemp -d)"
trap 'rm -rf "$base"' EXIT
# Every scan below makes its own verified scanner install; the archive is fetched
# once into a cache that is checksum-verified again on each use.
export TOOL_CACHE_DIR="$base/cache"
mkdir "$TOOL_CACHE_DIR"
unset TOOLS_DIR
token="AKIA""QYLPMN5HHHFPZAM2"
fail=0
cases=0
commit() { git -C "$repo" -c user.name=test -c user.email=test@example.invalid commit -q -m "$1"; }

new_repo() {
  repo="$(mktemp -d -p "$base")"
  git init -q "$repo"
  mkdir "$repo/scripts" "$repo/docs"
  cp "$here/secret-scan.sh" "$here/tools.sh" "$repo/scripts/"
  printf 'ignored/\n' > "$repo/.gitignore"
  printf 'clean\n' > "$repo/readme.txt"
  printf 'clean\n' > "$repo/docs/page.txt"
  git -C "$repo" add -A
  commit init
}
# expect NAME WANT_RC [ARGS...]: run the scan in $repo and compare its exit status.
expect() {
  local name="$1" want="$2" rc=0
  shift 2
  cases=$((cases + 1))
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
plant() { mkdir -p "$(dirname "$1")"; printf 'aws_access_key_id = %s\n' "$token" > "$1"; }

new_repo; expect "clean tree" 0
new_repo; expect "clean tree, full directory" 0 --full-directory
new_repo; plant "$repo/readme.txt"; expect "modified tracked file" 1
new_repo; plant "$repo/staged.txt"; git -C "$repo" add staged.txt; expect "staged new file" 1
new_repo; plant "$repo/notes/untracked.txt"; expect "untracked file that git does not ignore" 1
new_repo; plant "$repo/ignored/local.txt"; expect "git-ignored file is not swept locally" 0
new_repo; plant "$repo/ignored/local.txt"; expect "git-ignored file is found with --full-directory" 1 --full-directory
new_repo; plant "$repo/readme.txt"; expect "pushable file is found with --full-directory" 1 --full-directory

# Staged content that differs from the working tree: the index holds the secret,
# the working copy has been restored to clean text.
for mode in "" --full-directory; do
  new_repo; plant "$repo/readme.txt"; git -C "$repo" add readme.txt; printf 'clean\n' > "$repo/readme.txt"
  expect "staged blob differs from clean working copy ${mode}" 1 ${mode:+"$mode"}
  new_repo; plant "$repo/new.txt"; git -C "$repo" add new.txt; rm "$repo/new.txt"
  expect "staged new file deleted from working tree ${mode}" 1 ${mode:+"$mode"}
done

# Raw staged bytes are scanned even when a checkout conversion would hide them:
# a smudge filter rewrites the token on checkout, and the working copy is clean.
for mode in "" --full-directory; do
  new_repo
  git -C "$repo" config filter.hide.clean cat
  git -C "$repo" config filter.hide.smudge "sed s/AKIA/XXXX/"
  printf 'hidden.txt filter=hide\n' > "$repo/.gitattributes"
  plant "$repo/hidden.txt"; git -C "$repo" add .gitattributes hidden.txt
  printf 'clean\n' > "$repo/hidden.txt"
  git -C "$repo" checkout-index --prefix="$base/converted/" hidden.txt
  if grep -q "$token" "$base/converted/hidden.txt"; then
    echo "secret-scan test FAILED: fixture does not exercise a checkout conversion" >&2; fail=1
  fi
  rm -rf "$base/converted"
  expect "staged blob hidden by a smudge filter on checkout ${mode}" 1 ${mode:+"$mode"}
done

# Unmerged index entry (stage 2) holding the token, with a clean working copy.
new_repo; plant "$base/blob.txt"; object="$(git -C "$repo" hash-object -w "$base/blob.txt")"; rm "$base/blob.txt"
printf '100644 %s 2\tconflict.txt\n' "$object" | git -C "$repo" update-index --index-info
expect "unmerged index entry" 1

# Submodule entry (gitlink): no blob to read; reported, and the rest is still scanned.
new_repo
git -C "$repo" update-index --add --cacheinfo 160000,"$(git -C "$repo" rev-parse HEAD)",vendor/sub
expect "gitlink entry is reported and skipped" 0
grep -q "submodule entr" "$base/out" || { echo "secret-scan test FAILED: gitlink not reported" >&2; fail=1; }
plant "$repo/readme.txt"; git -C "$repo" add readme.txt; printf 'clean\n' > "$repo/readme.txt"
expect "staged secret beside a gitlink entry" 1

# A tracked symlink is scanned as its target text, not followed.
new_repo; outside="$(mktemp -d -p "$base")"; plant "$outside/target.txt"
ln -s "$outside/target.txt" "$repo/link.txt"; git -C "$repo" add link.txt
expect "tracked symlink to an outside file is not followed" 0

new_repo; plant "$repo/old.txt"; git -C "$repo" add old.txt; commit add
git -C "$repo" rm -q old.txt; commit remove
expect "secret only in history" 1

# A tracked directory replaced by a symlink to a directory outside the checkout:
# the scoped copy must not read through it (the staged content is still scanned).
new_repo; outside="$(mktemp -d -p "$base")"; plant "$outside/page.txt"
rm -r "$repo/docs"; ln -s "$outside" "$repo/docs"
expect "symlinked parent directory is not followed" 0
grep -q "were not read from the working tree" "$base/out" || { echo "secret-scan test FAILED: symlink skip not reported" >&2; fail=1; }

# A scanner supplied through the caller's environment is never used.
new_repo; plant "$repo/readme.txt"; fake="$(mktemp -d -p "$base")"
printf '#!/bin/sh\nexit 0\n' > "$fake/gitleaks"; chmod +x "$fake/gitleaks"
cases=$((cases + 1)); rc=0
(cd "$repo" && TOOLS_DIR="$fake" PATH="$fake:$PATH" scripts/secret-scan.sh) >"$base/out" 2>&1 || rc=$?
[ "$rc" -eq 1 ] || { echo "secret-scan test FAILED: caller-supplied scanner was trusted (exit $rc)" >&2; fail=1; }
[ -x "$fake/gitleaks" ] || { echo "secret-scan test FAILED: caller-owned tool directory was modified" >&2; fail=1; }

new_repo; expect "unknown option" 2 --no-such-option

# A tampered cached archive must fail the checksum, not be used. Keep this last.
new_repo
for archive in "$TOOL_CACHE_DIR"/gitleaks_*; do printf 'tampered' > "$archive"; done
cases=$((cases + 1)); rc=0
(cd "$repo" && scripts/secret-scan.sh) >"$base/out" 2>&1 || rc=$?
if [ "$rc" -eq 0 ] || ! grep -q "checksum mismatch" "$base/out"; then
  echo "secret-scan test FAILED: tampered scanner archive was accepted (exit $rc)" >&2; fail=1
fi

[ "$fail" -eq 0 ] && echo "secret-scan tests: $cases cases passed"
exit "$fail"
