#!/usr/bin/env bash
# Tests for scripts/disk-guard.sh, on the real entry points. Nothing fills the disk:
# the low-space case raises the threshold above the free space with
# AIP_DISK_GUARD_MIN_KIB, and the unreadable case puts a fake `df` first on PATH.
# A stub directory first on PATH records any call to cargo, rustup, npm or node, to
# show that nothing expensive starts when the guard blocks. The journal tests run in a
# disposable repository with its own git config and journal. Every run against this
# repository sets AIP_FAILURE_JOURNAL=off, so its deliberate failures never reach this
# repository's journal; the disposable repository shows that the override writes nothing
# (2c). The tests never read this repository's journal.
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
  # A time limit on every run: if the guard ever failed open, an entry point would start
  # real work, and this stops it quickly (exit 124 fails the test).
  # Against this repository, never its journal; the disposable repository's journal
  # tests leave it on.
  [ -n "${RUN_DIR:-}" ] || envs=(AIP_FAILURE_JOURNAL=off "${envs[@]}")
  (cd "${RUN_DIR:-$root}" && timeout 60 env -u CI PATH="$base/stubs:$PATH" "${envs[@]}" "$@") \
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

# 2b. The opt-in failure journal, in a disposable repository. Global git config is
# isolated per run (GIT_CONFIG_GLOBAL), system config is ignored (GIT_CONFIG_NOSYSTEM).
repo="$base/repo"
git init -q "$repo"
mkdir "$repo/scripts"
cp "$here/disk-guard.sh" "$repo/scripts/"
journal="$repo/.git/aip-failures.jsonl"
: > "$base/global-off"
printf '[aip]\n\tfailureJournal = true\n' > "$base/global-on"
G_OFF=(GIT_CONFIG_NOSYSTEM=1 GIT_CONFIG_GLOBAL="$base/global-off")
G_ON=(GIT_CONFIG_NOSYSTEM=1 GIT_CONFIG_GLOBAL="$base/global-on")
local_key() { if [ -n "$1" ]; then git -C "$repo" config --local aip.failureJournal "$1"; else git -C "$repo" config --local --unset aip.failureJournal || true; fi; }
# shellcheck disable=SC2329  # called indirectly, through check
journal_ok() {
  python3 -I -c '
import json, sys
lines = open(sys.argv[1]).read().splitlines()
assert len(lines) == int(sys.argv[2]), len(lines)
for line in lines:
    rec = json.loads(line)
    assert set(rec) == {"ts", "code", "check", "entry", "expected_min_free_mib",
                        "observed_free_mib", "worktree"}, sorted(rec)
    assert "/" not in rec["worktree"] and rec["entry"] in ("ci-check.sh", "rust-check.sh", "site-build.sh", "unknown")
last = json.loads(lines[-1])
assert last["code"] == "infra.disk.low_space" and last["ts"].endswith("Z")
assert last["entry"] == sys.argv[3], last["entry"]' "$journal" "$1" "${2:-ci-check.sh}"
}
# shellcheck disable=SC2329  # called indirectly, through check
no_journal() { test ! -e "$journal"; }
RUN_DIR="$repo"

local_key ""
run "key unset" "${G_OFF[@]}" AIP_DISK_GUARD_MIN_KIB=$huge -- scripts/disk-guard.sh ci-check.sh
check "key unset: blocked run exits 1" test "$rc" -eq 1
check "key unset: no journal" no_journal
run "global-only true" "${G_ON[@]}" AIP_DISK_GUARD_MIN_KIB=$huge -- scripts/disk-guard.sh ci-check.sh
check "global-only true: no journal" no_journal
local_key false
run "local false, global true" "${G_ON[@]}" AIP_DISK_GUARD_MIN_KIB=$huge -- scripts/disk-guard.sh ci-check.sh
check "local false: no journal" no_journal
local_key true
run "local true, success" "${G_OFF[@]}" AIP_DISK_GUARD_MIN_KIB=1 -- scripts/disk-guard.sh ci-check.sh
check "local true, success: appends nothing and creates no journal" no_journal
# 2c. AIP_FAILURE_JOURNAL=off on an opted-in repository with a journal: a blocked run
# still blocks and reports, and neither it, a passing run nor --prune-journal changes a
# byte of the journal (seeded with a synthetic entry and an old one that pruning would
# otherwise remove).
python3 -I -c '
import datetime, json, sys
now = datetime.datetime.now(datetime.timezone.utc)
def rec(age):
    return json.dumps({"ts": (now - age).strftime("%Y-%m-%dT%H:%M:%SZ"), "code": "infra.disk.low_space",
                       "check": "disk-guard", "entry": "ci-check.sh", "expected_min_free_mib": 1,
                       "observed_free_mib": 0, "worktree": "synthetic-seed"})
open(sys.argv[1], "w").write(rec(datetime.timedelta(days=20)) + "\n" + rec(datetime.timedelta(hours=1)) + "\n")' "$journal"
cp "$journal" "$base/seeded.jsonl"
run "local true, opted out, blocked" "${G_OFF[@]}" AIP_FAILURE_JOURNAL=off AIP_DISK_GUARD_MIN_KIB=$huge -- scripts/disk-guard.sh ci-check.sh
check "local true, opted out: still blocks" test "$rc" -eq 1
check "local true, opted out: still prints the summary" json_quiet
check "local true, opted out, blocked: journal bytes unchanged" cmp -s "$journal" "$base/seeded.jsonl"
run "local true, opted out, success" "${G_OFF[@]}" AIP_FAILURE_JOURNAL=off AIP_DISK_GUARD_MIN_KIB=1 -- scripts/disk-guard.sh ci-check.sh
check "local true, opted out, success: exits 0" test "$rc" -eq 0
check "local true, opted out, success: journal bytes unchanged" cmp -s "$journal" "$base/seeded.jsonl"
run "local true, opted out, prune" "${G_OFF[@]}" AIP_FAILURE_JOURNAL=off -- scripts/disk-guard.sh --prune-journal
check "local true, opted out, prune: journal bytes unchanged" cmp -s "$journal" "$base/seeded.jsonl"
rm -f "$journal"
run "local true, blocked" "${G_OFF[@]}" AIP_DISK_GUARD_MIN_KIB=$huge -- scripts/disk-guard.sh ci-check.sh
check "local true, blocked: exits 1" test "$rc" -eq 1
check "local true, blocked: exactly one allowlisted entry" journal_ok 1
canary="aip-canary-entry; echo injected"
run "raw entry text" "${G_OFF[@]}" AIP_DISK_GUARD_MIN_KIB=$huge -- scripts/disk-guard.sh "$canary"
check "raw entry: journal stores 'unknown'" journal_ok 2 unknown
# shellcheck disable=SC2329  # called indirectly, through check
no_canary() { ! grep -q 'aip-canary-entry' "$base/err" "$journal"; }
check "raw entry: text appears nowhere" no_canary

# Retention on write: 200 entries, nothing older than 14 days, schema enforced on old lines.
python3 -I -c '
import datetime, json, sys
now = datetime.datetime.now(datetime.timezone.utc)
fmt = lambda d: d.strftime("%Y-%m-%dT%H:%M:%SZ")
def rec(ts, **extra):
    r = {"ts": fmt(ts), "code": "infra.disk.low_space", "check": "disk-guard", "entry": "ci-check.sh",
         "expected_min_free_mib": 3072, "observed_free_mib": 100, "worktree": "w"}
    r.update(extra); return json.dumps(r)
old = [rec(now - datetime.timedelta(days=20))] * 10
bad = [rec(now - datetime.timedelta(hours=2), extra_field="x"), rec(now - datetime.timedelta(hours=2), worktree="/abs/path"),
       rec(now - datetime.timedelta(hours=2), entry="rm -rf /"), "not json"]
new = [rec(now - datetime.timedelta(hours=1)) for _ in range(250)]
open(sys.argv[1], "w").write("\n".join(old + bad + new) + "\n")' "$journal"
run "retention" "${G_OFF[@]}" AIP_DISK_GUARD_MIN_KIB=$huge -- scripts/disk-guard.sh ci-check.sh
check "retention: 200 entries, all allowlisted" journal_ok 200
# shellcheck disable=SC2329  # called indirectly, through check
no_old_or_bad() { ! grep -qE 'extra_field|/abs/path|rm -rf|not json' "$journal" && python3 -I -c '
import datetime, json, sys
cut = datetime.datetime.now(datetime.timezone.utc) - datetime.timedelta(days=14)
for l in open(sys.argv[1]):
    ts = datetime.datetime.strptime(json.loads(l)["ts"], "%Y-%m-%dT%H:%M:%SZ").replace(tzinfo=datetime.timezone.utc)
    assert ts >= cut' "$journal"; }
check "retention: old and malformed lines dropped" no_old_or_bad

# Retention on every enabled run and through --prune-journal, never appending on success.
# write_old_and_recent: one entry 20 days old, one 1 hour old.
write_old_and_recent() {
  python3 -I -c '
import datetime, json, sys
now = datetime.datetime.now(datetime.timezone.utc)
def rec(delta):
    return json.dumps({"ts": (now - delta).strftime("%Y-%m-%dT%H:%M:%SZ"), "code": "infra.disk.low_space",
        "check": "disk-guard", "entry": "ci-check.sh", "expected_min_free_mib": 3072,
        "observed_free_mib": 100, "worktree": "w"})
open(sys.argv[1], "w").write(rec(datetime.timedelta(days=20)) + "\n" + rec(datetime.timedelta(hours=1)) + "\n")' "$journal"
}
# shellcheck disable=SC2329  # called indirectly, through check
only_recent_left() { python3 -I -c '
import datetime, json, sys
lines = open(sys.argv[1]).read().splitlines()
assert len(lines) == 1, len(lines)
ts = datetime.datetime.strptime(json.loads(lines[0])["ts"], "%Y-%m-%dT%H:%M:%SZ").replace(tzinfo=datetime.timezone.utc)
assert datetime.datetime.now(datetime.timezone.utc) - ts < datetime.timedelta(days=1)' "$journal"; }
local_key true
write_old_and_recent
run "success prunes" "${G_OFF[@]}" AIP_DISK_GUARD_MIN_KIB=1 -- scripts/disk-guard.sh ci-check.sh
check "success prunes: exit 0" test "$rc" -eq 0
check "success prunes: old entry removed, nothing appended" only_recent_left
check "success prunes: prints nothing" test ! -s "$base/err"
write_old_and_recent
run "prune-journal" "${G_OFF[@]}" -- scripts/disk-guard.sh --prune-journal
check "prune-journal: exit 0" test "$rc" -eq 0
check "prune-journal: old entry removed, nothing appended" only_recent_left
rm -f "$journal"
run "prune-journal with no journal" "${G_OFF[@]}" -- scripts/disk-guard.sh --prune-journal
check "prune-journal creates nothing" no_journal
write_old_and_recent
cp "$journal" "$base/before.jsonl"
local_key ""
run "prune-journal, opt-in off" "${G_ON[@]}" -- scripts/disk-guard.sh --prune-journal
check "prune-journal, opt-in off: file untouched" cmp -s "$journal" "$base/before.jsonl"
run "success, opt-in off" "${G_OFF[@]}" AIP_DISK_GUARD_MIN_KIB=1 -- scripts/disk-guard.sh ci-check.sh
check "success, opt-in off: file untouched" cmp -s "$journal" "$base/before.jsonl"
rm -f "$journal"
local_key true

# Only a regular, singly linked file is written; links are never followed.
outside="$base/outside.jsonl"
printf 'keep\n' > "$outside"
rm -f "$journal"; ln -s "$outside" "$journal"
run "symlinked journal" "${G_OFF[@]}" AIP_DISK_GUARD_MIN_KIB=$huge -- scripts/disk-guard.sh ci-check.sh
check "symlinked journal: exit 1" test "$rc" -eq 1
check "symlinked journal: one note" test "$(grep -c 'failure journal could not be written' "$base/err")" -eq 1
check "symlinked journal: target untouched" test "$(cat "$outside")" = "keep"
rm -f "$journal"; ln "$outside" "$journal"
run "hard-linked journal" "${G_OFF[@]}" AIP_DISK_GUARD_MIN_KIB=$huge -- scripts/disk-guard.sh ci-check.sh
check "hard-linked journal: other name untouched" test "$(cat "$outside")" = "keep"
rm -f "$journal"; mkdir "$journal"
run "directory journal" "${G_OFF[@]}" AIP_DISK_GUARD_MIN_KIB=$huge -- scripts/disk-guard.sh ci-check.sh
check "directory journal: exit 1 and summary kept" grep -q '^aip-failure: ' "$base/err"
check "directory journal: exit status 1" test "$rc" -eq 1
rmdir "$journal"

# A scan target that is a symlink out of the worktree is never listed.
mkdir -p "$base/elsewhere"
ln -s "$base/elsewhere" "$repo/target"
local_key ""
run "symlinked target" "${G_OFF[@]}" AIP_DISK_GUARD_MIN_KIB=$huge -- scripts/disk-guard.sh ci-check.sh
# shellcheck disable=SC2329  # called indirectly, through check
target_not_listed() { ! grep -q "$base/elsewhere\|$repo/target" "$base/err"; }
check "symlinked target is not listed" target_not_listed
unset RUN_DIR

# 3. Unreadable free space: its own code.
mkdir "$base/fakedf"
printf '#!/bin/sh\necho "Filesystem 1024-blocks Used Available Capacity Mounted on"\necho "broken - - - - /"\n' > "$base/fakedf/df"
chmod +x "$base/fakedf/df"
run "unreadable" PATH="$base/fakedf:$base/stubs:/usr/bin:/bin" -- scripts/disk-guard.sh rust-check.sh
check "unreadable exits 1" test "$rc" -eq 1
check "unreadable code" grep -q 'disk-guard \[infra.disk.free_space_unreadable\]: rust-check.sh' "$base/err"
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

# 3b. Numbers are decimal only: a zero-padded threshold above free space still blocks
# (it was once read as octal, and a blocked guard exited 0), with the journal on and off;
# an over-long one is refused with exit 2, which also stops the caller.
for key in "" true; do
  RUN_DIR="$repo"
  local_key "$key"
  rm -f "$journal"
  run "zero-padded threshold, journal '${key:-off}'" "${G_OFF[@]}" AIP_DISK_GUARD_MIN_KIB=0999999999999 -- scripts/disk-guard.sh ci-check.sh
  check "zero-padded (journal ${key:-off}): exit 1" test "$rc" -eq 1
  check "zero-padded (journal ${key:-off}): summary" grep -q 'infra.disk.low_space' "$base/err"
  # shellcheck disable=SC2329  # called indirectly, through check
  no_bash_error() { ! grep -qiE 'value too great|syntax error|invalid number' "$base/err"; }
  check "zero-padded (journal ${key:-off}): no arithmetic error" no_bash_error
  unset RUN_DIR
done
local_key ""
run "zero-padded threshold on the real entry point" AIP_DISK_GUARD_MIN_KIB=0999999999999 -- scripts/rust-check.sh
check "zero-padded rust-check.sh: exit 1" test "$rc" -eq 1
check "zero-padded rust-check.sh: started nothing" test ! -s "$base/calls"
check "zero-padded rust-check.sh: no work after the guard" test ! -s "$base/out"
run "over-long threshold" AIP_DISK_GUARD_MIN_KIB=1234567890123456 -- scripts/rust-check.sh
check "over-long threshold: exit 2" test "$rc" -eq 2
check "over-long threshold: started nothing" test ! -s "$base/calls"
run "small zero-padded threshold" AIP_DISK_GUARD_MIN_KIB=08 -- scripts/disk-guard.sh
check "small zero-padded threshold (08) passes as decimal 8" test "$rc" -eq 0

# 4. CI skip and a malformed override.
run "CI skip" CI=true AIP_DISK_GUARD_MIN_KIB=$huge -- scripts/disk-guard.sh
check "CI skip exits 0" test "$rc" -eq 0
run "bad override" AIP_DISK_GUARD_MIN_KIB=3G -- scripts/disk-guard.sh
check "bad override exits 2" test "$rc" -eq 2
check "bad override names the variable" grep -q 'AIP_DISK_GUARD_MIN_KIB must be a whole number' "$base/err"

[ "$fail" -eq 0 ] && echo "disk-guard tests: $cases runs passed"
exit "$fail"
