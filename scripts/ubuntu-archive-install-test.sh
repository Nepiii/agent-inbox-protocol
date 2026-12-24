#!/usr/bin/env bash
# Tests scripts/ubuntu-archive-install.sh with no network, no root and no package changed:
# the sources it gives apt, and its check of the installed version, with fake dpkg-query and
# apt-cache. Also: no workflow calls apt-get itself.
# shellcheck disable=SC2016  # the checks are code for the inner shell
set -euo pipefail
here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT
fails=0
mkdir "$tmp/bin"
printf '#!/bin/sh\nprintf "%%s" "$FAKE_INSTALLED"\n' > "$tmp/bin/dpkg-query"
printf '#!/bin/sh\nprintf "%%s\\n" "$FAKE_OFFERED"\n' > "$tmp/bin/apt-cache"
chmod +x "$tmp/bin/dpkg-query" "$tmp/bin/apt-cache"

# expect <pass|fail> <name> <shell code run after sourcing the script> [env...]
expect() {
  local want="$1" name="$2" code="$3" got
  shift 3
  rm -rf "$tmp/d"; mkdir "$tmp/d"
  if env PATH="$tmp/bin:$PATH" d="$tmp/d" "$@" \
      bash -c "source '$here/ubuntu-archive-install.sh'; $code" >"$tmp/out" 2>&1; then got=pass; else got=fail; fi
  if [ "$got" = "$want" ]; then echo "ok: $name"; else
    echo "FAILED: $name: expected $want, got $got"; sed 's/^/  /' "$tmp/out"; fails=1; fi
}

if [ -f /usr/share/keyrings/ubuntu-archive-keyring.gpg ]; then
  expect pass "every source is the archive, checked with its key only" '
    write_config "$d" noble amd64
    [ "$(wc -l < "$d/ubuntu.list")" = 3 ]
    if grep -vxE "deb \[arch=amd64 signed-by=/usr/share/keyrings/ubuntu-archive-keyring\.gpg\] mirror\+file:$d/mirrors\.txt noble(-updates|-security)? main universe" "$d/ubuntu.list"; then exit 1; fi
    if grep -vE "^http://(azure\.archive|archive|security)\.ubuntu\.com/ubuntu/[[:space:]]priority:[123]$" "$d/mirrors.txt"; then exit 1; fi'
  expect pass "apt reads that list only, and its own index folder" '
    write_config "$d" noble arm64
    grep -qxF "Dir::Etc::sourcelist \"$d/ubuntu.list\";" "$d/apt.conf"
    grep -qxF "Dir::Etc::sourceparts \"-\";" "$d/apt.conf"
    grep -qxF "Dir::State::lists \"$d/lists\";" "$d/apt.conf"'
  expect fail "another architecture" 'write_config "$d" noble riscv64'
  expect fail "no code name" 'write_config "$d" "" amd64'
  expect fail "a code name with other characters" 'write_config "$d" "noble main" amd64'
else
  echo "skipped: the source list (Ubuntu's archive key is not on this computer)"
fi
offered=' bubblewrap | 0.9.0-1ubuntu0.3 | mirror+file:/x noble-updates/main amd64 Packages
 bubblewrap | 0.9.0-1build1 | mirror+file:/x noble/main amd64 Packages'
expect pass "an installed version the archive offers" 'check_origin "$d" bubblewrap' \
  FAKE_INSTALLED=0.9.0-1ubuntu0.3 FAKE_OFFERED="$offered"
expect fail "an installed version it does not offer" 'check_origin "$d" bubblewrap' \
  FAKE_INSTALLED=9.9.9 FAKE_OFFERED="$offered"
expect fail "part of an offered version" 'check_origin "$d" bubblewrap' \
  FAKE_INSTALLED=0.9.0 FAKE_OFFERED="$offered"
expect fail "nothing offered" 'check_origin "$d" bubblewrap' FAKE_INSTALLED=0.9.0 FAKE_OFFERED=""
expect fail "nothing installed" 'check_origin "$d" bubblewrap' FAKE_INSTALLED="" FAKE_OFFERED="$offered"

if grep -rnE '^[^#]*\bapt(-get)? ' "$here/../.github/workflows"; then
  echo "FAILED: a workflow calls apt itself: use scripts/ubuntu-archive-install.sh"; fails=1
else
  echo "ok: no workflow calls apt itself"
fi
[ "$fails" = 0 ]
