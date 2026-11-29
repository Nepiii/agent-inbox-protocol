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

A malformed `AIP_DISK_GUARD_MIN_KIB` exits 2 with a one-line message and no summary.

JSON fields:

| Field | Meaning |
|---|---|
| `code` | One of the codes above |
| `check` | `disk-guard` |
| `entry` | The script that ran the check (its first argument, else the calling script's name) |
| `cwd`, `worktree` | Working directory and the worktree root (`git rev-parse --show-toplevel`) |
| `filesystem` | Mount point of the working directory's filesystem, or `null` if unreadable |
| `expected_min_free_mib` | Threshold in MiB |
| `threshold_source` | `default` or `AIP_DISK_GUARD_MIN_KIB` |
| `observed_free_mib` | Free space in MiB, or `null` if unreadable |
| `largest_build_dirs` | Project-local directories that exist in this worktree (`target`, `target/tmp`, `.toolchain`, `.relay`, `.venv-test`, `site/node_modules`, `site/.toolchain`, `site/.npm-cache`, `site/dist`, `site/.astro`), largest first, as `{path, size_mib, owner}`. `owner` names the tool that creates the directory; toolchains and relay data are marked as not build output |
| `inspect_command` | A read-only command to look before deciding: `du -sh` on those paths, then `df -h .` (only `df -h .` if none exist) |
| `threshold_override` | `AIP_DISK_GUARD_MIN_KIB`, the variable that overrides the threshold for testing |
| `exit_status` | The exit status of the check |
