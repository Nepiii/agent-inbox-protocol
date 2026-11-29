#!/usr/bin/env bash
# MPL-2.0 is accepted for unmodified crates.io dependencies only. Files under it
# are never patched, vendored or copied into this repository. This is a notice
# check: it refuses any tracked file that carries the licence's standard markers
# (the per-file notice URL, the licence title, or an SPDX identifier naming it)
# and prints paths and a count only, never file content. It cannot detect copied
# code whose notice was removed.
set -euo pipefail
cd "$(git rev-parse --show-toplevel)"
# The pattern is split so that this script does not match itself.
pattern='mozilla\.org/MP''L/|Mozilla Public Lic''ense|SPDX-License-Identifier:.*MP''L-'
rc=0
# Paths only (-l). Matching lines are never printed: this runs in public CI logs.
paths="$(git grep -lIiE "$pattern" -- .)" || rc=$?
# git grep exits 1 for "no match"; anything above that is an error.
if [ "$rc" -gt 1 ]; then echo "copyleft notice check FAILED: git grep error" >&2; exit 2; fi
if [ -n "$paths" ]; then
  count="$(printf '%s\n' "$paths" | wc -l)"
  echo "copyleft notice check FAILED: $count tracked file(s) carry an MPL notice (never vendor or copy MPL-licensed files):" >&2
  printf '%s\n' "$paths" >&2
  exit 1
fi
echo "copyleft notice check: no tracked file carries an MPL notice"
