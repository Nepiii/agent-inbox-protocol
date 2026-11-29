#!/usr/bin/env bash
# MPL-2.0 is accepted for unmodified third-party dependencies only. Files under it
# are never patched, vendored or copied into this repository. This cheap check
# refuses any tracked file that carries the licence's standard markers: the
# per-file notice URL, the licence title, or an SPDX identifier naming it.
# It cannot detect copied code whose notice was removed.
set -euo pipefail
cd "$(git rev-parse --show-toplevel)"
# The pattern is split so that this script does not match itself.
pattern='mozilla\.org/MP''L/|Mozilla Public Lic''ense|SPDX-License-Identifier:.*MP''L-'
rc=0
hits="$(git grep -nIiE "$pattern" -- .)" || rc=$?
# git grep exits 1 for "no match"; anything above that is an error.
if [ "$rc" -gt 1 ]; then echo "copyleft file check FAILED: git grep error" >&2; exit 2; fi
if [ -n "$hits" ]; then
  echo "copyleft file check FAILED: tracked files carry MPL notices (never vendor or copy MPL-licensed files):" >&2
  echo "$hits" | cut -c1-200 >&2
  exit 1
fi
echo "copyleft file check: no tracked file carries an MPL notice"
