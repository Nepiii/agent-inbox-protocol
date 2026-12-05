#!/usr/bin/env bash
# Self-test of scripts/third-party-notices.py --check: the committed THIRD-PARTY-NOTICES
# passes; a copy with one crate's text changed, with a different Cargo.lock line, with a
# crate left out, or no file at all fails. Works on copies; the repository is not changed.
# Needs the pinned toolchain (scripts/dev-toolchain.sh), as the generator does.
set -euo pipefail
cd "$(git rev-parse --show-toplevel)"
tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT
fails=0

# expect <exit status> <name> <file>
expect() {
  local got=0
  python3 -I scripts/third-party-notices.py --check "$3" > "$tmp/out" 2>&1 || got=$?
  if [ "$got" = "$1" ]; then
    echo "ok: $2"
  else
    echo "FAILED: $2: expected exit $1, got $got"; sed 's/^/  /' "$tmp/out"; fails=1
  fi
}

cp THIRD-PARTY-NOTICES "$tmp/same"
expect 0 "the committed notices" "$tmp/same"
sed '0,/MIT License/s//MIT Licence/' THIRD-PARTY-NOTICES > "$tmp/text"
expect 1 "one licence text changed" "$tmp/text"
sed 's/^Cargo.lock sha256: .*/Cargo.lock sha256: 0000/' THIRD-PARTY-NOTICES > "$tmp/lock"
expect 1 "another Cargo.lock" "$tmp/lock"
python3 -I -c 'import re, sys
t = open(sys.argv[1]).read()
rule = "-" * 78
parts = t.split(rule + "\n")
# Drop the first crate section after the standard library (its header and its body).
i = next(k for k, p in enumerate(parts) if re.match(r"[a-z0-9_-]+ \d", p) and k > 2)
del parts[i:i + 2]
open(sys.argv[2], "w").write((rule + "\n").join(parts))' THIRD-PARTY-NOTICES "$tmp/dropped"
expect 1 "a crate left out" "$tmp/dropped"
sed 's/$/\r/' THIRD-PARTY-NOTICES > "$tmp/crlf"
expect 1 "the same text with CRLF line ends (compared byte for byte)" "$tmp/crlf"
expect 1 "no file" "$tmp/none"

[ "$fails" = 0 ] && echo "third-party notices self-test: all cases behave as expected"
exit "$fails"
