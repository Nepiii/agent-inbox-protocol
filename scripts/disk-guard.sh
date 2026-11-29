#!/usr/bin/env bash
# Refuses to start a local build or test run when the filesystem of the working
# directory has less than 3 GiB free. Skipped in CI: runners are not the shared
# disk. AIP_DISK_GUARD_MIN_KIB overrides the threshold, for testing this script.
set -euo pipefail
[ "${CI:-}" = "true" ] && exit 0
min_kib="${AIP_DISK_GUARD_MIN_KIB:-3145728}"
free_kib="$(df -Pk . | awk 'NR == 2 { print $4 }')"
if ! [[ "$free_kib" =~ ^[0-9]+$ ]]; then
  echo "disk-guard: could not read free space for $(pwd)" >&2
  exit 1
fi
if [ "$free_kib" -lt "$min_kib" ]; then
  echo "disk-guard: only $((free_kib / 1024)) MiB free on the filesystem of $(pwd); need at least $((min_kib / 1024)) MiB before building" >&2
  exit 1
fi
