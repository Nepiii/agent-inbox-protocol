#!/usr/bin/env bash
# Tests for scripts/disk-guard.sh, on the real entry points. Nothing fills the disk:
# the low-space case raises the threshold above the free space with
# AIP_DISK_GUARD_MIN_KIB, and the unreadable case puts a fake `df` first on PATH.
# A stub directory first on PATH records any call to cargo, rustup, npm or node, to
# show that nothing expensive starts when the guard blocks. Every run points the journal
# at its own file (AIP_FAILURE_LOG); the journal is enabled only through git's
# environment config (GIT_CONFIG_COUNT), never in this repository's real config.
set -euo pipefail
here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
root="$(cd "$here/.." && pwd -P)"
base="$(mktemp -d)"
trap 'rm -rf "$base"' EXIT
fail=0
cases=0
huge=999999999999

mkdir "$base/stubs"
for tool in cargo rustup npm node; do
  printf '#!/bin/sh\necho "%s $*" >> "%s/calls"\n' "$tool" "$base" > "$base/stubs/$tool"
  chmod +x "$base/stubs/$tool"
done

# run NAME ENV... -- COMMAND...: runs outside CI with the stubs first on PATH.
run() {
  local name="$1"; shift
  local envs=()
  while [ "$1" != "--" ]; do envs+=("$1"); shift; done
  shift
  cases=$((cases + 1))
  : > "$base/calls"
  rc=0
  (cd "$root" && env -u CI PATH="$base/stubs:$PATH" AIP_FAILURE_LOG="$base/failures.jsonl" "${envs[@]}" "$@") \
    >"$base/out" 2>"$base/err" || rc=$?
}
check() {  # check NAME CONDITION...
  local name="$1"; shift
  if ! "$@"; then echo "disk-guard test FAILED: $name" >&2; fail=1; fi
}
json() {  # the aip-failure line of the last run, parsed and printed as key=value lines
  grep '^aip-failure: ' "$base/err" | sed 's/^aip-failure: //' | python3 -I -c '
import json, sys
lines = sys.stdin.read().splitlines()
assert len(lines) == 1, f"expected one aip-failure line, got {len(lines)}"
for k, v in json.loads(lines[0]).items():
    print(f"{k}={json.dumps(v)}")'
}

# shellcheck disable=SC2329  # called indirectly, through check
json_quiet() { json > /dev/null; }

# The summary and its JSON line must never contain a deleting command.
# shellcheck disable=SC2329  # called indirectly, through check
no_deletion() {
  ! grep -qiE '(^|[^a-z_-])(rm|rmdir|unlink|shred|truncate)([[:space:]]|$)|cargo[[:space:]]+clean|git[[:space:]]+clean|-delete|--force|cleanup_command' "$1"
}

# 1. Low space on both real entry points: summary, JSON line, exit 1, nothing started.
for entry in rust-check.sh ci-check.sh; do
  run "low space via $entry" AIP_DISK_GUARD_MIN_KIB=$huge -- "scripts/$entry"
  check "$entry exits 1" test "$rc" -eq 1
  check "$entry prints the code" grep -q 'disk-guard \[infra.disk.low_space\]: '"$entry"' stopped before building' "$base/err"
  check "$entry prints a read-only next step" grep -q 'next step (read-only): inspect with' "$base/err"
  check "$entry suggests no deletion" no_deletion "$base/err"
  check "$entry names the override" grep -q 'AIP_DISK_GUARD_MIN_KIB' "$base/err"
  check "$entry JSON line" json_quiet
  json > "$base/fields" 2>/dev/null || true
  check "$entry JSON code" grep -qx 'code="infra.disk.low_space"' "$base/fields"
  check "$entry JSON entry" grep -qx "entry=\"$entry\"" "$base/fields"
  check "$entry JSON expected" grep -qx "expected_min_free_mib=$((huge / 1024))" "$base/fields"
  check "$entry JSON observed" grep -qE '^observed_free_mib=[0-9]+$' "$base/fields"
  check "$entry JSON exit status" grep -qx 'exit_status=1' "$base/fields"
  check "$entry nothing outside the worktree" python3 -I -c '
import json, sys
rec = json.loads(open(sys.argv[1]).read().split("aip-failure: ", 1)[1].splitlines()[0])
assert all(d["path"].startswith(rec["worktree"].rstrip("/") + "/") for d in rec["largest_build_dirs"])
assert all(d["owner"] for d in rec["largest_build_dirs"])
assert rec["inspect_command"].endswith("df -h .")' "$base/err"
  check "$entry started nothing" test ! -s "$base/calls"
  check "$entry did no work after the guard" test ! -s "$base/out"
done

# 2. Success path: low threshold, no summary, nothing logged.
rm -f "$base/failures.jsonl"
run "success" AIP_DISK_GUARD_MIN_KIB=1 -- scripts/disk-guard.sh
check "success exits 0" test "$rc" -eq 0
check "success prints nothing" test ! -s "$base/err"
check "success logs nothing" test ! -e "$base/failures.jsonl"

# 2b. The opt-in failure journal.
ENABLE=(GIT_CONFIG_COUNT=1 GIT_CONFIG_KEY_0=aip.failureJournal GIT_CONFIG_VALUE_0=true)
# shellcheck disable=SC2329  # called indirectly, through check
journal_ok() {
  python3 -I -c '
import json, sys
lines = open(sys.argv[1]).read().splitlines()
assert len(lines) == int(sys.argv[2]), len(lines)
last = json.loads(lines[-1])
assert set(last) == {"ts", "code", "check", "entry", "expected_min_free_mib",
                     "observed_free_mib", "worktree"}, sorted(last)
assert last["code"] == "infra.disk.low_space" and last["ts"].endswith("Z")
assert "/" not in last["worktree"], last["worktree"]' "$base/failures.jsonl" "$1"
}
rm -f "$base/failures.jsonl"
run "default writes nothing" AIP_DISK_GUARD_MIN_KIB=$huge -- scripts/disk-guard.sh log-test
check "default blocked run exits 1" test "$rc" -eq 1
check "default (key unset) writes no journal" test ! -e "$base/failures.jsonl"
run "enabled success" "${ENABLE[@]}" AIP_DISK_GUARD_MIN_KIB=1 -- scripts/disk-guard.sh log-test
check "enabled success writes nothing" test ! -e "$base/failures.jsonl"
run "enabled blocked" "${ENABLE[@]}" AIP_DISK_GUARD_MIN_KIB=$huge -- scripts/disk-guard.sh log-test
check "enabled blocked exits 1" test "$rc" -eq 1
check "enabled blocked writes exactly one allowlisted entry" journal_ok 1
run "enabled blocked again" "${ENABLE[@]}" AIP_DISK_GUARD_MIN_KIB=$huge -- scripts/disk-guard.sh log-test
check "a second blocked run appends one more" journal_ok 2
python3 -I -c '
import json, sys
old = [json.dumps({"ts": "2020-01-01T00:00:00Z", "code": "old"})] * 10
new = [json.dumps({"ts": "2099-01-01T00:00:00Z", "code": "keep", "i": i}) for i in range(250)]
open(sys.argv[1], "w").write("\n".join(old + new) + "\n")' "$base/failures.jsonl"
run "retention" "${ENABLE[@]}" AIP_DISK_GUARD_MIN_KIB=$huge -- scripts/disk-guard.sh log-test
check "retention keeps 200 entries and drops ones older than 14 days" journal_ok 200
# shellcheck disable=SC2329  # called indirectly, through check
no_old_entries() { ! grep -q "2020-01-01" "$base/failures.jsonl"; }
check "retention dropped the old entries" no_old_entries
mkdir -p "$base/not-a-file.jsonl"
run "unwritable journal" "${ENABLE[@]}" AIP_DISK_GUARD_MIN_KIB=$huge AIP_FAILURE_LOG="$base/not-a-file.jsonl" -- scripts/disk-guard.sh log-test
check "unwritable journal keeps exit status 1" test "$rc" -eq 1
check "unwritable journal keeps the summary" grep -q '^aip-failure: ' "$base/err"
check "unwritable journal adds one short note" test "$(grep -c 'failure journal could not be written' "$base/err")" -eq 1

# 3. Unreadable free space: its own code.
mkdir "$base/fakedf"
printf '#!/bin/sh\necho "Filesystem 1024-blocks Used Available Capacity Mounted on"\necho "broken - - - - /"\n' > "$base/fakedf/df"
chmod +x "$base/fakedf/df"
run "unreadable" PATH="$base/fakedf:$base/stubs:/usr/bin:/bin" -- scripts/disk-guard.sh check-test
check "unreadable exits 1" test "$rc" -eq 1
check "unreadable code" grep -q 'disk-guard \[infra.disk.free_space_unreadable\]: check-test' "$base/err"
json > "$base/fields" 2>/dev/null || true
check "unreadable JSON code" grep -qx 'code="infra.disk.free_space_unreadable"' "$base/fields"
check "unreadable JSON observed is null" grep -qx 'observed_free_mib=null' "$base/fields"
check "unreadable suggests no deletion" no_deletion "$base/err"

# 5. The deletion check itself: it must catch a summary that suggests removing files.
printf '  next step: rm -rf /x\n' > "$base/bad1"
printf '{"cleanup_command":"cargo clean"}\n' > "$base/bad2"
printf '  next step (read-only): inspect with  du -sh /w/target && df -h .\n' > "$base/ok1"
# shellcheck disable=SC2329  # called indirectly, through check
catches() { ! no_deletion "$1"; }
check "deletion check catches rm" catches "$base/bad1"
check "deletion check catches cargo clean" catches "$base/bad2"
check "deletion check accepts the inspect line" no_deletion "$base/ok1"

# 4. CI skip and a malformed override.
run "CI skip" CI=true AIP_DISK_GUARD_MIN_KIB=$huge -- scripts/disk-guard.sh
check "CI skip exits 0" test "$rc" -eq 0
run "bad override" AIP_DISK_GUARD_MIN_KIB=3G -- scripts/disk-guard.sh
check "bad override exits 2" test "$rc" -eq 2
check "bad override names the variable" grep -q 'AIP_DISK_GUARD_MIN_KIB must be a whole number' "$base/err"

[ "$fail" -eq 0 ] && echo "disk-guard tests: $cases runs passed"
exit "$fail"
