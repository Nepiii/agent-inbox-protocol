#!/usr/bin/env bash
# MPL-2.0 is accepted for unmodified crates.io dependencies only. Files under it
# are never patched, vendored or copied into this repository. This is a notice
# check: it refuses any tracked file that carries the licence's standard markers
# (the per-file notice URL, the licence title, or an SPDX identifier naming it)
# and prints paths and a count only, never file content. It cannot detect copied
# code whose notice was removed.
#
# Two paths are exempt, because they are licence notices, not MPL-licensed code
# (docs/dependency-audit.md): the MPL-2.0 licence text that THIRD-PARTY-NOTICES
# reproduces for the crates that publish none, pinned here to its SHA-256 (SPDX License
# List v3.29.0, scripts/notices/README.md), and THIRD-PARTY-NOTICES itself, which is
# generated (CI checks it is exactly what scripts/third-party-notices.py makes). Only
# these exact paths; the same name anywhere else is refused.
set -euo pipefail
cd "$(git rev-parse --show-toplevel)"
# The pattern is split so that this script does not match itself.
pattern='mozilla\.org/MP''L/|Mozilla Public Lic''ense|SPDX-License-Identifier:.*MP''L-'
licence_text=scripts/notices/MPL-2.0.txt
licence_sha256=66a3107d5ad6a058aab753eaac2047ccb2ed0e39465dd0fe5844da3e300d5172
# The licence text must be there, tracked, a regular file, and exactly the pinned bytes,
# whether or not it carries a marker: a replacement without one would otherwise pass.
[ -f "$licence_text" ] && [ ! -L "$licence_text" ] \
  || { echo "copyleft notice check FAILED: $licence_text is missing or not a regular file" >&2; exit 1; }
git ls-files --error-unmatch -- "$licence_text" >/dev/null 2>&1 \
  || { echo "copyleft notice check FAILED: $licence_text is not tracked" >&2; exit 1; }
[ "$(sha256sum "$licence_text" | cut -d' ' -f1)" = "$licence_sha256" ] \
  || { echo "copyleft notice check FAILED: $licence_text is not the pinned MPL-2.0 licence text" >&2; exit 1; }
rc=0
# Paths only (-l). Matching lines are never printed: this runs in public CI logs.
paths="$(git grep -lIiE "$pattern" -- .)" || rc=$?
# git grep exits 1 for "no match"; anything above that is an error.
if [ "$rc" -gt 1 ]; then echo "copyleft notice check FAILED: git grep error" >&2; exit 2; fi
refused=""
exempt=0
while IFS= read -r path; do
  [ -n "$path" ] || continue
  case "$path" in
    THIRD-PARTY-NOTICES) exempt=$((exempt + 1)) ;;
    "$licence_text") exempt=$((exempt + 1)) ;;  # pinned above
    *) refused+="$path"$'\n' ;;
  esac
done <<< "$paths"
if [ -n "$refused" ]; then
  count="$(printf '%s' "$refused" | wc -l)"
  echo "copyleft notice check FAILED: $count tracked file(s) carry an MPL notice (never vendor or copy MPL-licensed files):" >&2
  printf '%s' "$refused" >&2
  exit 1
fi
echo "copyleft notice check: no tracked file carries an MPL notice ($exempt licence notice file(s) exempt by path)"
