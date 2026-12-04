#!/usr/bin/env bash
# The Linux release program (#49): on an x86_64 Linux host, from the exact commit, the
# release build of agent-inbox, checks of that program, and a tar that holds only it.
# The release workflow calls this after scripts/rust-check.sh has run the tests on the
# same commit; this script does not run the tests. The macOS counterpart is
# scripts/macos-check.sh.
#
# Checks, in order (the first failure stops it, with a non-zero exit):
#   1. HEAD is EXPECTED_HEAD and the checkout is clean;
#   2. the release build (pinned toolchain, --locked);
#   3. the program is an x86_64 ELF;
#   4. no test-only code (scripts/test-only-scan.sh, fail-closed, with control);
#   5. its dynamic libraries are only libc, libm, libgcc_s and the loader;
#   6. the newest glibc symbol version it needs is not above GLIBC_FLOOR below;
#   7. the tar holds exactly one regular executable, agent-inbox, checked after writing.
# Stable log lines (the release workflow and its docs read them): "architecture:",
# "newest glibc symbol:", "dynamic libraries:", "test-only symbols in the release
# binary:", "agent-inbox sha256:", "commit:".
#
# The SHA-256 printed here is of the program this run built. It is not a signature or an
# attestation; the release workflow adds those.
#
# Usage: EXPECTED_HEAD=<commit> scripts/linux-release-check.sh
set -euo pipefail

# The newest glibc symbol version the released program may need (a build on Ubuntu 24.04).
# A program built on a newer system may need a newer glibc; that fails here, and the floor
# is changed only deliberately, with the install docs.
GLIBC_FLOOR=2.39
# The only shared libraries the released program may load.
ALLOWED_LIBRARIES="libc.so.6 libm.so.6 libgcc_s.so.1 ld-linux-x86-64.so.2"

fail() { echo "linux-release-check: $*" >&2; exit 1; }

# The NEEDED shared libraries of an ELF file, sorted, one line.
needed_libraries() {
  local out
  out="$(readelf -d "$1")" || fail "readelf could not read $1"
  sed -n 's/.*(NEEDED).*Shared library: \[\(.*\)\]/\1/p' <<<"$out" | sort | tr '\n' ' ' | sed 's/ $//'
}

# Fails unless every needed library is on the allowlist (and there is at least one).
check_libraries() {
  local found="$1" lib
  [ -n "$found" ] || fail "no dynamic libraries were read; refusing to guess"
  for lib in $found; do
    case " $ALLOWED_LIBRARIES " in
      *" $lib "*) ;;
      *) fail "a dynamic library is not allowed: $lib" ;;
    esac
  done
}

# The newest GLIBC_x.y version an ELF file needs.
newest_glibc() {
  local out newest
  out="$(objdump -T "$1")" || fail "objdump could not read $1"
  newest="$(grep -oE 'GLIBC_[0-9]+(\.[0-9]+)+' <<<"$out" | sed 's/GLIBC_//' | sort -V | tail -1 || true)"
  [ -n "$newest" ] || fail "no glibc symbol versions were read; refusing to guess"
  echo "$newest"
}

# Fails if version $1 is newer than the floor.
check_glibc_floor() {
  local newest="$1"
  [ "$(printf '%s\n%s\n' "$newest" "$GLIBC_FLOOR" | sort -V | tail -1)" = "$GLIBC_FLOOR" ] \
    || fail "the program needs glibc $newest, newer than the floor $GLIBC_FLOOR"
}

# Sourced by the tests (scripts/linux-release-check-test.sh): the functions only.
if [ "${BASH_SOURCE[0]}" != "$0" ]; then
  return 0
fi

cd "$(git rev-parse --show-toplevel)"
[ "$(uname -s) $(uname -m)" = "Linux x86_64" ] || fail "needs Linux on x86_64"
[ -n "${EXPECTED_HEAD:-}" ] || fail "EXPECTED_HEAD is not set"

echo "== checkout"
head="$(git rev-parse HEAD)"
[ "$head" = "$EXPECTED_HEAD" ] || fail "HEAD is $head, expected $EXPECTED_HEAD"
[ -z "$(git status --porcelain --untracked-files=all)" ] || fail "the checkout is not clean"
echo "HEAD $head, clean"

echo "== toolchain"
scripts/dev-toolchain.sh

echo "== release build"
scripts/cargo.sh build --locked --release --bin agent-inbox
bin=target/release/agent-inbox
machine="$(readelf -h "$bin" | sed -n 's/^ *Machine: *//p')"
case "$machine" in
  "Advanced Micro Devices X86-64") echo "architecture: x86_64" ;;
  *) fail "the program is not x86_64 (readelf says: $machine)" ;;
esac
"$bin" --help >/dev/null || fail "the program does not run"

control="$(scripts/cargo.sh test --locked --features test-support --test cli --no-run --message-format=json 2>/dev/null \
  | python3 -I -c 'import json, sys
for line in sys.stdin:
    try:
        m = json.loads(line)
    except ValueError:
        continue
    if m.get("reason") == "compiler-artifact" and m.get("executable") and m["target"]["name"] == "cli":
        print(m["executable"])')"
scripts/test-only-scan.sh "$bin" "$control"

libraries="$(needed_libraries "$bin")"
echo "dynamic libraries: $libraries"
check_libraries "$libraries"
newest="$(newest_glibc "$bin")"
echo "newest glibc symbol: GLIBC_$newest (floor $GLIBC_FLOOR)"
check_glibc_floor "$newest"

echo "== artifact"
out=target/linux-artifact
rm -rf "$out"
mkdir -p "$out/files"
cp "$bin" "$out/files/agent-inbox"
chmod 755 "$out/files/agent-inbox"
tar --format=ustar --owner=0 --group=0 --numeric-owner --mode=755 \
  -cf "$out/agent-inbox-linux-x86_64.tar" -C "$out/files" agent-inbox
listing="$(tar -tvf "$out/agent-inbox-linux-x86_64.tar")"
echo "$listing"
[ "$(printf '%s\n' "$listing" | wc -l | tr -d ' ')" = 1 ] || fail "the tar holds more than one entry"
case "$listing" in
  -rwxr-xr-x*" agent-inbox") ;;
  *) fail "the tar's entry is not the executable agent-inbox" ;;
esac
echo "agent-inbox sha256: $(sha256sum "$out/files/agent-inbox" | cut -d' ' -f1)"
echo "commit: $head"
