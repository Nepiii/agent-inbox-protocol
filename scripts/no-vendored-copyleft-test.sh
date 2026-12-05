#!/usr/bin/env bash
# shellcheck disable=SC2016  # each setup is code for the inner shell, expanded there
# Self-test of scripts/no-vendored-copyleft.sh, in throwaway git repositories: the two
# exempt licence-notice paths pass; the licence text must be there, tracked and exactly
# the pinned bytes, marker or not; any other tracked file with an MPL marker fails,
# including the same names at another path; an MPL text that is not the pinned one fails.
set -euo pipefail
here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT
fails=0
# A marker built at run time, so that this file does not carry one.
marker="Mozilla Public Lic""ense Version 2.0"

# expect <pass|fail> <name> <setup run in a new repository>
expect() {
  local want="$1" name="$2" setup="$3" repo got
  repo="$(mktemp -d "$tmp/repo.XXXXXX")"
  git -C "$repo" init -q
  mkdir -p "$repo/scripts/notices"
  cp "$here/no-vendored-copyleft.sh" "$repo/scripts/"
  (cd "$repo" && MARKER="$marker" MPL_TEXT="$here/notices/MPL-2.0.txt" bash -c "$setup" && git add -A)
  if (cd "$repo" && bash scripts/no-vendored-copyleft.sh) >"$tmp/out" 2>&1; then got=pass; else got=fail; fi
  if [ "$got" = "$want" ]; then
    echo "ok: $name"
  else
    echo "FAILED: $name: expected $want, got $got"; sed 's/^/  /' "$tmp/out"; fails=1
  fi
}

expect pass "no other marker (the pinned licence text only)" \
  'echo plain > README; cp "$MPL_TEXT" scripts/notices/MPL-2.0.txt'
expect fail "the licence text missing" 'echo plain > README'
expect fail "the licence text replaced by a file without a marker" \
  'echo "synthetic, no marker" > scripts/notices/MPL-2.0.txt'
expect fail "the licence text a symlink to the real text" \
  'cp "$MPL_TEXT" real.txt; ln -s ../../real.txt scripts/notices/MPL-2.0.txt'
expect pass "the two exempt paths" \
  'cp "$MPL_TEXT" scripts/notices/MPL-2.0.txt; printf "%s\n" "$MARKER" > THIRD-PARTY-NOTICES'
expect fail "a marker in any other file" \
  'cp "$MPL_TEXT" scripts/notices/MPL-2.0.txt; printf "%s\n" "$MARKER" > THIRD-PARTY-NOTICES; printf "%s\n" "$MARKER" > src.rs'
expect fail "THIRD-PARTY-NOTICES at another path" \
  'cp "$MPL_TEXT" scripts/notices/MPL-2.0.txt; mkdir docs; printf "%s\n" "$MARKER" > docs/THIRD-PARTY-NOTICES'
expect fail "the MPL text at another path" \
  'cp "$MPL_TEXT" scripts/notices/MPL-2.0.txt; cp "$MPL_TEXT" MPL-2.0.txt'
expect fail "an MPL text that is not the pinned one" \
  '{ cat "$MPL_TEXT"; echo "changed"; } > scripts/notices/MPL-2.0.txt'

[ "$fails" = 0 ] && echo "copyleft notice self-test: all cases behave as expected"
exit "$fails"
