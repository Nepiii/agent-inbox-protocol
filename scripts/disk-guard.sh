#!/usr/bin/env bash
# Refuses to start a local build or test run when the filesystem of the working
# directory has less than 3 GiB free. Skipped in CI: runners are not the shared
# disk. AIP_DISK_GUARD_MIN_KIB overrides the threshold, for testing this script.
#
# On failure it prints an actionable summary to stderr: a stable code, the entry
# point that ran the check, expected and observed space, the filesystem, and the
# largest project-local directories in this worktree with their sizes and the tool
# that owns each. The next step it gives is a read-only inspection command: it never
# prints a deletion command, and the person or seat decides what to remove. The same
# summary follows as one JSON line prefixed "aip-failure: " (fields:
# docs/failure-summaries.md). It lists nothing outside the worktree and deletes nothing.
#
# Opt-in failure journal, for agent teams: only if this repository's local git config
# has aip.failureJournal = true (read with --local only: a global or system setting
# never enables it), a blocked run appends an entry with allowlisted fields (timestamp,
# code, check, entry point, expected and observed space, worktree name) to the fixed
# file $(git rev-parse --git-common-dir)/aip-failures.jsonl, shared by all worktrees,
# never committed or pushed. Every run with the journal enabled, successful ones
# included, prunes it to at most 200 entries and nothing older than 14 days; a
# successful run never appends. A clone without the key creates or touches nothing.
# A journal problem never changes the summary or the exit status. AIP_FAILURE_JOURNAL=off
# turns the journal off for one run, whatever the config says: tests that exercise the
# guard on this repository set it, so their deliberate failures never reach the journal.
#
# Usage: scripts/disk-guard.sh [ENTRY]
#        scripts/disk-guard.sh --prune-journal   (prune only; nothing else is checked)
# ENTRY, or else the calling script's name, is reported only if it is one of the known
# entry points (ci-check.sh, rust-check.sh, site-build.sh); anything else is "unknown".
set -euo pipefail
[ "${CI:-}" = "true" ] && exit 0

common_dir="$(git rev-parse --path-format=absolute --git-common-dir 2>/dev/null || true)"
journal_path=""
if [ -n "$common_dir" ] && [ "$(git config --local --get aip.failureJournal 2>/dev/null || true)" = "true" ]; then
  journal_path="$common_dir/aip-failures.jsonl"
fi
[ "${AIP_FAILURE_JOURNAL:-}" = "off" ] && journal_path=""

# journal MODE [CODE ENTRY NEED_MIB FREE_MIB WORKTREE]
#   prune:  apply retention to an existing journal; never create it, never append.
#   append: apply retention, then append one allowlisted entry.
# Only a regular, singly linked file is rewritten, links are never followed, and lines
# that do not match the schema are dropped. Problems print one short note and are
# otherwise ignored.
journal() {
  [ -n "$journal_path" ] || return 0
  python3 -I - "$journal_path" "$@" <<'PY' >&2 || true
import datetime, fcntl, json, os, stat, sys
path, mode, *fields = sys.argv[1:]
CODES = {"infra.disk.low_space", "infra.disk.free_space_unreadable"}
ENTRIES = {"ci-check.sh", "rust-check.sh", "site-build.sh", "unknown"}
KEYS = {"ts", "code", "check", "entry", "expected_min_free_mib", "observed_free_mib", "worktree"}
TS_FORMAT = "%Y-%m-%dT%H:%M:%SZ"
now = datetime.datetime.now(datetime.timezone.utc)
cutoff = now - datetime.timedelta(days=14)


def valid(rec):
    try:
        ts = datetime.datetime.strptime(rec["ts"], TS_FORMAT).replace(tzinfo=datetime.timezone.utc)
        return (set(rec) == KEYS and ts >= cutoff and rec["code"] in CODES
                and rec["check"] == "disk-guard" and rec["entry"] in ENTRIES
                and isinstance(rec["expected_min_free_mib"], int)
                and (rec["observed_free_mib"] is None or isinstance(rec["observed_free_mib"], int))
                and isinstance(rec["worktree"], str) and "/" not in rec["worktree"]
                and 0 < len(rec["worktree"]) <= 255)
    except Exception:  # noqa: BLE001 - anything unexpected is dropped
        return False


try:
    flags = os.O_RDWR | os.O_NOFOLLOW | (os.O_CREAT if mode == "append" else 0)
    try:
        fd = os.open(path, flags, 0o600)
    except FileNotFoundError:
        sys.exit(0)  # prune: nothing to prune, and nothing is created
    with os.fdopen(fd, "r+") as log:
        fcntl.flock(log, fcntl.LOCK_EX)
        info = os.fstat(log.fileno())
        if not stat.S_ISREG(info.st_mode) or info.st_nlink != 1:
            raise OSError("journal is not a regular, singly linked file")
        kept = []
        for raw in log.read().splitlines():
            try:
                rec = json.loads(raw)
            except ValueError:
                continue
            if isinstance(rec, dict) and valid(rec):
                kept.append(json.dumps(rec, sort_keys=True, separators=(",", ":")))
        if mode == "append":
            code, entry, need_mib, free_mib, worktree = fields
            kept = kept[-199:] + [json.dumps({
                "ts": now.strftime(TS_FORMAT), "code": code, "check": "disk-guard", "entry": entry,
                "expected_min_free_mib": int(need_mib),
                "observed_free_mib": int(free_mib) if free_mib.isdigit() else None,
                "worktree": os.path.basename(worktree.rstrip("/")),
            }, sort_keys=True, separators=(",", ":"))]
        else:
            kept = kept[-200:]
        log.seek(0)
        log.truncate()
        if kept:
            log.write("\n".join(kept) + "\n")
except Exception:  # noqa: BLE001 - the journal must never change the outcome
    print("disk-guard: note: the failure journal could not be written")
PY
}

if [ "${1:-}" = "--prune-journal" ]; then
  journal prune
  exit 0
fi

default_kib=3145728
min_kib="${AIP_DISK_GUARD_MIN_KIB:-$default_kib}"
threshold_source="default"
[ -n "${AIP_DISK_GUARD_MIN_KIB:-}" ] && threshold_source="AIP_DISK_GUARD_MIN_KIB"
# Decimal only, at most 15 digits (well inside 64-bit arithmetic), normalised to base 10
# so a leading zero can never be read as octal. Anything else stops the caller (exit 2).
if ! [[ "$min_kib" =~ ^[0-9]{1,15}$ ]]; then
  echo "disk-guard: AIP_DISK_GUARD_MIN_KIB must be a whole number of KiB (at most 15 digits)" >&2
  exit 2
fi
min_kib=$((10#$min_kib))
cwd="$(pwd -P)"
worktree="$(git rev-parse --show-toplevel 2>/dev/null || pwd -P)"

# The entry point: an explicit argument, else the script that called us; reported only
# as one of the fixed known labels, never as raw text.
entry="${1:-}"
if [ -z "$entry" ] && [ -r "/proc/$PPID/cmdline" ]; then
  while IFS= read -r -d '' arg; do
    case "$arg" in *.sh) entry="$(basename "$arg")"; break ;; esac
  done < "/proc/$PPID/cmdline"
fi
case "$entry" in
  ci-check.sh|rust-check.sh|site-build.sh) ;;
  *) entry=unknown ;;
esac

df_line="$(df -Pk . 2>/dev/null | awk 'NR == 2' || true)"
free_kib="$(awk '{ print $4 }' <<< "$df_line")"
filesystem="$(awk '{ print $6 }' <<< "$df_line")"

# summary CODE OBSERVED_KIB: print the summary and its JSON line, journal it, exit 1.
summary() {
  local code="$1" observed_kib="$2" sizes="" path kib
  # Project-local build directories only, largest first. `du` is bounded in time.
  for path in target target/tmp .toolchain .relay .venv-test site/node_modules \
              site/.toolchain site/.npm-cache site/dist site/.astro; do
    [ -d "$worktree/$path" ] || continue
    # Never follow a symlink, at any level, out of this worktree.
    [ "$(cd "$worktree/$path" 2>/dev/null && pwd -P)" = "$(cd "$worktree" && pwd -P)/$path" ] || continue
    kib="$(timeout 20 du -sk "$worktree/$path" 2>/dev/null | awk '{ print $1 }' || true)"
    sizes+="${kib:-0} $worktree/$path"$'\n'
  done
  sizes="$(printf '%s' "$sizes" | sort -rn)"
  python3 -I - "$code" "$entry" "$cwd" "$worktree" "$filesystem" "$min_kib" "$threshold_source" \
      "$observed_kib" "$sizes" <<'PY' >&2 || true
import json, shlex, sys
code, entry, cwd, worktree, fs, min_kib, source, observed, sizes = sys.argv[1:]
# Which tool owns each project-local directory. Toolchains and relay data are not
# build output: the summary says so and never suggests removing anything.
OWNERS = {
    "target": "cargo build output (scripts/cargo.sh, scripts/rust-check.sh)",
    "target/tmp": "test scratch inside the cargo build output (the Rust tests)",
    ".toolchain": "pinned Rust toolchain (scripts/dev-toolchain.sh); not build output",
    ".relay": "test relay binary and its data (scripts/test-relay.sh); not build output",
    ".venv-test": "Python test environment (scripts/python-locked-install.sh)",
    "site/node_modules": "site npm install (scripts/site-build.sh)",
    "site/.toolchain": "pinned Node.js for local site builds; not build output",
    "site/.npm-cache": "npm cache for local site builds",
    "site/dist": "site build output (scripts/site-build.sh)",
    "site/.astro": "Astro build cache",
}
root = worktree.rstrip("/") + "/"
dirs = []
for line in sizes.splitlines():
    kib, _, path = line.partition(" ")
    rel = path[len(root):] if path.startswith(root) else None
    if rel in OWNERS:  # never anything outside the worktree, never an unknown path
        dirs.append({"path": path, "size_mib": int(kib or 0) // 1024, "owner": OWNERS[rel]})
inspect = "df -h ."
if dirs:
    inspect = "du -sh " + " ".join(shlex.quote(d["path"]) for d in dirs) + " && df -h ."
need_mib = int(min_kib) // 1024
free_mib = int(observed) // 1024 if observed.isdigit() else None
if code == "infra.disk.low_space":
    print(f"disk-guard [{code}]: {entry} stopped before building: {free_mib} MiB free on {fs}, "
          f"need at least {need_mib} MiB ({source}).")
else:
    print(f"disk-guard [{code}]: {entry} stopped before building: could not read free space "
          f"for {cwd} (df gave no usable figure).")
if dirs:
    print("  largest project-local directories in this worktree, and what owns them:")
    for d in dirs:
        print(f"    {d['size_mib']:>8} MiB  {d['path']}  ({d['owner']})")
print(f"  next step (read-only): inspect with  {inspect}")
print("  then decide what to free yourself; this check deletes nothing and lists nothing "
      "outside this worktree")
print("  testing only: AIP_DISK_GUARD_MIN_KIB=<KiB> overrides the threshold")
record = {
    "code": code, "check": "disk-guard", "entry": entry, "cwd": cwd, "worktree": worktree,
    "filesystem": fs or None, "expected_min_free_mib": need_mib, "threshold_source": source,
    "observed_free_mib": free_mib, "largest_build_dirs": dirs, "inspect_command": inspect,
    "threshold_override": "AIP_DISK_GUARD_MIN_KIB", "exit_status": 1,
}
print("aip-failure: " + json.dumps(record, sort_keys=True, separators=(",", ":")))
PY
  # The journal runs in a subshell: nothing in it can change this exit status.
  (
    free_mib=""
    [ -n "$observed_kib" ] && free_mib=$((observed_kib / 1024))
    journal append "$code" "$entry" "$((min_kib / 1024))" "$free_mib" "$worktree"
  ) || true
  exit 1
}

# The same bounded decimal rule for the observed figure.
if ! [[ "$free_kib" =~ ^[0-9]{1,15}$ ]]; then
  summary infra.disk.free_space_unreadable ""
fi
free_kib=$((10#$free_kib))
if [ "$free_kib" -lt "$min_kib" ]; then
  summary infra.disk.low_space "$free_kib"
fi
journal prune
