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
# has aip.failureJournal = true, a blocked run also appends an entry with allowlisted
# fields (timestamp, code, check, entry point, expected and observed space, worktree
# name) to $(git rev-parse --git-common-dir)/aip-failures.jsonl, shared by all worktrees,
# never committed or pushed, kept to 200 entries and 14 days. A clone without the key
# writes nothing. A failed write never changes the summary or the exit status.
# AIP_FAILURE_LOG overrides the journal path, for testing this script.
#
# Usage: scripts/disk-guard.sh [ENTRY]   (ENTRY defaults to the calling script's name)
set -euo pipefail
[ "${CI:-}" = "true" ] && exit 0

default_kib=3145728
min_kib="${AIP_DISK_GUARD_MIN_KIB:-$default_kib}"
threshold_source="default"
[ -n "${AIP_DISK_GUARD_MIN_KIB:-}" ] && threshold_source="AIP_DISK_GUARD_MIN_KIB"
if ! [[ "$min_kib" =~ ^[0-9]+$ ]]; then
  echo "disk-guard: AIP_DISK_GUARD_MIN_KIB must be a whole number of KiB" >&2
  exit 2
fi
cwd="$(pwd -P)"
worktree="$(git rev-parse --show-toplevel 2>/dev/null || pwd -P)"
common_dir="$(git rev-parse --path-format=absolute --git-common-dir 2>/dev/null || true)"
failure_log=""
if [ "$(git config --get aip.failureJournal 2>/dev/null || true)" = "true" ]; then
  failure_log="${AIP_FAILURE_LOG:-${common_dir:+$common_dir/aip-failures.jsonl}}"
fi

# The entry point: an explicit argument, else the script that called us.
entry="${1:-}"
if [ -z "$entry" ] && [ -r "/proc/$PPID/cmdline" ]; then
  while IFS= read -r -d '' arg; do
    case "$arg" in *.sh) entry="$(basename "$arg")"; break ;; esac
  done < "/proc/$PPID/cmdline"
fi
entry="${entry:-unknown}"

df_line="$(df -Pk . 2>/dev/null | awk 'NR == 2' || true)"
free_kib="$(awk '{ print $4 }' <<< "$df_line")"
filesystem="$(awk '{ print $6 }' <<< "$df_line")"

# summary CODE OBSERVED_KIB: print the summary and its JSON line, then exit 1.
summary() {
  local code="$1" observed_kib="$2" sizes="" path kib
  # Project-local build directories only, largest first. `du` is bounded in time.
  for path in target target/tmp .toolchain .relay .venv-test site/node_modules \
              site/.toolchain site/.npm-cache site/dist site/.astro; do
    [ -d "$worktree/$path" ] || continue
    kib="$(timeout 20 du -sk "$worktree/$path" 2>/dev/null | awk '{ print $1 }' || true)"
    sizes+="${kib:-0} $worktree/$path"$'\n'
  done
  sizes="$(printf '%s' "$sizes" | sort -rn)"
  python3 -I - "$code" "$entry" "$cwd" "$worktree" "$filesystem" "$min_kib" "$threshold_source" \
      "$observed_kib" "$sizes" "$failure_log" <<'PY' >&2 || true
import datetime, json, os, shlex, sys
code, entry, cwd, worktree, fs, min_kib, source, observed, sizes, log_path = sys.argv[1:]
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
line = json.dumps(record, sort_keys=True, separators=(",", ":"))
print("aip-failure: " + line)

# The opt-in journal: allowlisted fields only, bounded by count and age, locked against
# concurrent seats. A failure to write it changes nothing but one short note.
if log_path:
    try:
        import fcntl
        now = datetime.datetime.now(datetime.timezone.utc)
        entry_line = json.dumps({
            "ts": now.strftime("%Y-%m-%dT%H:%M:%SZ"), "code": code, "check": "disk-guard",
            "entry": entry, "expected_min_free_mib": need_mib, "observed_free_mib": free_mib,
            "worktree": os.path.basename(worktree.rstrip("/")),
        }, sort_keys=True, separators=(",", ":"))
        cutoff = now - datetime.timedelta(days=14)

        def recent(line):
            try:
                ts = datetime.datetime.strptime(json.loads(line)["ts"], "%Y-%m-%dT%H:%M:%SZ")
                return ts.replace(tzinfo=datetime.timezone.utc) >= cutoff
            except Exception:  # noqa: BLE001 - unreadable entries are dropped
                return False

        fd = os.open(log_path, os.O_RDWR | os.O_CREAT, 0o600)
        with os.fdopen(fd, "r+") as log:
            fcntl.flock(log, fcntl.LOCK_EX)
            kept = [l for l in log.read().splitlines() if recent(l)][-199:]
            log.seek(0)
            log.truncate()
            log.write("\n".join(kept + [entry_line]) + "\n")
    except Exception:  # noqa: BLE001 - the journal must never change the outcome
        print("disk-guard: note: the failure journal could not be written")
PY
  exit 1
}

if ! [[ "$free_kib" =~ ^[0-9]+$ ]]; then
  summary infra.disk.free_space_unreadable ""
fi
if [ "$free_kib" -lt "$min_kib" ]; then
  summary infra.disk.low_space "$free_kib"
fi
