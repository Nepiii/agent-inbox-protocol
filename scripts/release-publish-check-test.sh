#!/usr/bin/env bash
# shellcheck disable=SC2016  # the fake program and the check are code for an inner shell, expanded there
# Tests the release job's check() in .github/workflows/release.yml, extracted from the workflow
# itself (so the code tested is the code that runs): a tar passes only when it is a regular
# file whose SHA-256 is computed successfully and equals the 64-hex digest its build job
# printed. A checksum program that prints the expected digest and then fails must not pass.
set -euo pipefail
cd "$(git rev-parse --show-toplevel)"
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
fail=0

# The function, from its "check() {" line to the matching closing brace at the same indent.
python3 -I - .github/workflows/release.yml > "$work/check.sh" <<'PY'
import sys
lines = open(sys.argv[1]).read().split("\n")
starts = [i for i, l in enumerate(lines) if l.strip() == "check() {"]
if len(starts) != 1:
    sys.exit("expected one check() in the workflow, found %d" % len(starts))
i = starts[0]
indent = lines[i][: len(lines[i]) - len(lines[i].lstrip())]
end = next(j for j in range(i + 1, len(lines)) if lines[j] == indent + "}")
print("\n".join(l[len(indent):] for l in lines[i : end + 1]))
PY

printf 'synthetic tar\n' > "$work/a.tar"
good="$(sha256sum "$work/a.tar" | cut -d' ' -f1)"
ln -s "$work/a.tar" "$work/link.tar"
mkdir "$work/bin"
# A checksum program that prints the expected digest, then fails.
printf '#!/bin/sh\necho "%s  $1"\nexit 1\n' "$good" > "$work/bin/sha256sum"
chmod +x "$work/bin/sha256sum"

# case WANT NAME PATH-PREFIX TAR DIGEST: runs check() as the release step does (pipefail on).
case_() {
  local want="$1" name="$2" prefix="$3" got=pass
  env PATH="$prefix$PATH" bash -c 'set -euo pipefail; . "$1"; check "$2" "$3"' bash "$work/check.sh" "$4" "$5" \
    > "$work/out" 2>&1 || got=fail
  if [ "$got" = "$want" ]; then echo "ok: $name"; else echo "FAILED: $name: expected $want, got $got" >&2; cat "$work/out" >&2; fail=1; fi
}
case_ pass "the tar its build job made" "" "$work/a.tar" "$good"
case_ fail "the checksum program prints the expected digest, then fails" "$work/bin:" "$work/a.tar" "$good"
case_ fail "another digest" "" "$work/a.tar" "$(printf '0%.0s' $(seq 1 64))"
case_ fail "a missing tar" "" "$work/missing.tar" "$good"
case_ fail "a link to the tar" "" "$work/link.tar" "$good"
case_ fail "an empty digest" "" "$work/a.tar" ""
case_ fail "a malformed digest" "" "$work/a.tar" "${good:0:63}g"

[ "$fail" = 0 ] && echo "release publish check self-test: all cases behave as expected"
exit "$fail"
