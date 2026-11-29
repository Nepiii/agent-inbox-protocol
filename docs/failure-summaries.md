# Failure summaries

Some checks stop a local run before anything expensive starts. When they do, they
print a short summary for the person or agent that ran them, and the same summary as
one JSON line that starts with `aip-failure: `, so it can be found with
`grep '^aip-failure: '` and parsed. Both go to standard error; the exit status is
nonzero. Summaries list only paths inside the worktree. The next step they give is a
read-only inspection command: a summary never prints a deletion command, and the person
or seat decides what to free. The check deletes nothing.

## `scripts/disk-guard.sh`

Called first by `scripts/ci-check.sh`, `scripts/rust-check.sh` and the site build.
Skipped in CI (`CI=true`), where runners are not the shared disk.

| Code | Meaning | Exit status |
|---|---|---|
| `infra.disk.low_space` | Less free space than the threshold (default 3 GiB) on the filesystem of the working directory | 1 |
| `infra.disk.free_space_unreadable` | `df` gave no usable figure for the working directory | 1 |

`AIP_DISK_GUARD_MIN_KIB` is read as a decimal number of KiB (a leading zero is still
decimal) with at most 15 digits; anything else exits 2 with a one-line message and no
summary, which also stops the calling script.

JSON fields:

| Field | Meaning |
|---|---|
| `code` | One of the codes above |
| `check` | `disk-guard` |
| `entry` | The script that ran the check, as one of the fixed labels `ci-check.sh`, `rust-check.sh`, `site-build.sh`, else `unknown` (raw arguments are never printed) |
| `cwd`, `worktree` | Working directory and the worktree root (`git rev-parse --show-toplevel`) |
| `filesystem` | Mount point of the working directory's filesystem, or `null` if unreadable |
| `expected_min_free_mib` | Threshold in MiB |
| `threshold_source` | `default` or `AIP_DISK_GUARD_MIN_KIB` |
| `observed_free_mib` | Free space in MiB, or `null` if unreadable |
| `largest_build_dirs` | Project-local directories that exist in this worktree and do not lead outside it through a symlink (`target`, `target/tmp`, `.toolchain`, `.relay`, `.venv-test`, `site/node_modules`, `site/.toolchain`, `site/.npm-cache`, `site/dist`, `site/.astro`), largest first, as `{path, size_mib, owner}`. `owner` names the tool that creates the directory; toolchains and relay data are marked as not build output |
| `inspect_command` | A read-only command to look before deciding: `du -sh` on those paths, then `df -h .` (only `df -h .` if none exist) |
| `threshold_override` | `AIP_DISK_GUARD_MIN_KIB`, the variable that overrides the threshold for testing |
| `exit_status` | The exit status of the check |

### Opt-in failure journal (for agent teams)

Off by default: an ordinary clone writes nothing. A team whose agents share one machine
can turn it on for a repository, so that the daily review sees local failures, which CI
never shows (the guard is skipped there):

```
git config aip.failureJournal true          # enable, for this repository
git config --unset aip.failureJournal       # disable
```

The key is read from the repository's local git config only (`git config --local`),
which all its worktrees share; a global or system setting never turns it on. Any value
other than `true` leaves it off, and then no file is created or touched.

When enabled, a blocked run appends one JSON object per line to the fixed path
`$(git rev-parse --git-common-dir)/aip-failures.jsonl`; no other path is ever written.
The file is inside `.git`: it is never committed or pushed and stays on the machine.

- Only these fields are written: `ts` (UTC, ISO 8601), `code`, `check`, `entry`,
  `expected_min_free_mib`, `observed_free_mib` and `worktree` (the worktree directory's
  name, not its path). No command output, environment, secrets or paths.
- Retention: at most 200 entries and nothing older than 14 days; lines that do not match
  the schema above are dropped. It is applied by every **local** run of the guard while
  the journal is enabled, successful ones included (a successful run prunes and never
  appends), and by `scripts/disk-guard.sh --prune-journal`, which prunes and does nothing
  else. Pruning never creates the file. Runs that stop before the check, a CI run
  (`CI=true`, where the guard does nothing) or a malformed `AIP_DISK_GUARD_MIN_KIB`
  (exit 2), do not prune.
- **Without a regular run, nothing enforces the 14 days.** `--prune-journal` is meant to
  be called by the team's daily review so the bound holds within a day even when nothing
  is built; until a review actually calls it, a quiet checkout keeps its entries until
  the next local run. Writers take an exclusive lock,
  so concurrent seats do not interleave.
- Only a regular file with a single name is rewritten. A symlink, a hard-linked file or
  a directory at that path is refused and left untouched.
- If the journal cannot be written, the summary and the exit status are unchanged, and
  one short note is printed.
- With the key off, neither a run nor `--prune-journal` creates or touches the file.
