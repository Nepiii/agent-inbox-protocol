#!/usr/bin/env bash
# The Linux release program (#49): on an x86_64 or aarch64 Linux host, for that host's
# architecture (no cross build), from the exact commit, the
# release build of agent-inbox, checks of that program, and a tar that holds only it.
# The release workflow calls this after scripts/rust-check.sh has run the tests on the
# same commit; this script does not run the tests. The macOS counterpart is
# scripts/macos-check.sh.
#
# Checks, in order (the first failure stops it, with a non-zero exit):
#   1. HEAD is EXPECTED_HEAD and the checkout is clean;
#   2. the release build (pinned toolchain, --locked); the program checked and packed is
#      the executable Cargo reports building in that run, not a path guessed in advance;
#   3. static checks of the ELF file, before it is ever run: the host's architecture; the
#      interpreter is exactly that architecture's glibc loader (/lib64/ld-linux-x86-64.so.2 or
#      /lib/ld-linux-aarch64.so.1); no RPATH, RUNPATH, AUDIT, DEPAUDIT, FILTER or
#      AUXILIARY tag; the NEEDED libraries are only libc, libm, libgcc_s and the loader;
#      every version it needs from them is GLIBC_x.y or GCC_x.y (anything else, such as
#      GLIBC_PRIVATE, is refused) and no GLIBC version is above GLIBC_FLOOR below;
#   4. no test-only code (scripts/test-only-scan.sh, fail-closed, with control);
#   5. the program runs (--help);
#   6. THIRD-PARTY-NOTICES is exactly what scripts/third-party-notices.py makes from this
#      checkout's Cargo.lock;
#   7. the tar holds exactly two entries: THIRD-PARTY-NOTICES (mode 644), byte for byte
#      the committed file, and the executable agent-inbox (mode 755), whose bytes hash to
#      the SHA-256 printed (both checked by extracting them again).
#    With RELEASE_TARGET=<arch>-unknown-linux-musl (the static build, #85), step 3 is instead
#      the pinned toolchain's static output for that target:
#      - x86_64: a static PIE: ELF type DYN with DT_FLAGS_1 PIE, no program interpreter (no
#        PT_INTERP), and a dynamic table for self-relocation only (no NEEDED library, none of
#        the loader tags above); the kernel runs it with no loader, at a random address;
#      - aarch64 (whose Rust target does not build static PIEs): a static executable: ELF type
#        EXEC, no program interpreter, and no dynamic table, or one with no NEEDED library and
#        none of the loader tags; the kernel runs it with no loader, at a fixed address;
#      and the tar is agent-inbox-linux-<arch>-musl.tar. Every other step is the same code.
# These are checks of the file's declared dependencies and loader; they do not observe
# every library a process could load at run time.
#
# Stable log lines (the release workflow and its docs read them): "target:", "linkage:", "architecture:",
# "interpreter:", "newest glibc symbol:", "dynamic libraries:", "test-only symbols in the
# release binary:", "agent-inbox sha256:", "THIRD-PARTY-NOTICES sha256:", "commit:".
#
# The SHA-256 printed here is of the program this run built. It is not a signature or an
# attestation; the release workflow adds those.
#
# Usage: EXPECTED_HEAD=<commit> [RELEASE_TARGET=<x86_64|aarch64>-unknown-linux-musl] scripts/linux-release-check.sh
set -euo pipefail

# The newest glibc version the released program may need: the 0.1 release is built on
# Ubuntu 22.04 (glibc 2.35), as .github/workflows/linux-release.yml checks. A build on a
# newer system may need more; that fails here, and the floor is changed only
# deliberately, with the release notes.
GLIBC_FLOOR=2.35
# The only shared libraries the released program may declare, and its only interpreter (these
# are x86_64's; arch_profile sets each architecture's).
ALLOWED_LIBRARIES="libc.so.6 libm.so.6 libgcc_s.so.1 ld-linux-x86-64.so.2"
INTERPRETER=/lib64/ld-linux-x86-64.so.2
# Dynamic tags that would change where or how libraries are found or loaded.
FORBIDDEN_TAGS="RPATH RUNPATH AUDIT DEPAUDIT FILTER AUXILIARY"

fail() { echo "linux-release-check: $*" >&2; exit 1; }

# What each supported architecture's release program must be (from `uname -m`): ARCH (in the
# tar names), GNU_TARGET and MUSL_TARGET, MACHINE (readelf -h's Machine), INTERPRETER and
# ALLOWED_LIBRARIES for the glibc build, and MUSL_LINKAGE for the static build (static-pie
# or static). Fails for any other architecture.
arch_profile() {
  case "$1" in
    x86_64)
      ARCH=x86_64 MACHINE="Advanced Micro Devices X86-64" MUSL_LINKAGE=static-pie
      INTERPRETER=/lib64/ld-linux-x86-64.so.2
      ALLOWED_LIBRARIES="libc.so.6 libm.so.6 libgcc_s.so.1 ld-linux-x86-64.so.2" ;;
    aarch64)
      ARCH=aarch64 MACHINE=AArch64 MUSL_LINKAGE=static
      INTERPRETER=/lib/ld-linux-aarch64.so.1
      ALLOWED_LIBRARIES="libc.so.6 libm.so.6 libgcc_s.so.1 ld-linux-aarch64.so.1" ;;
    *) fail "needs Linux on x86_64 or aarch64, not $1" ;;
  esac
  GNU_TARGET="$ARCH-unknown-linux-gnu" MUSL_TARGET="$ARCH-unknown-linux-musl"
}

# The one executable named agent-inbox that Cargo's JSON messages (on stdin) report as
# built; fails if there is none or more than one.
executable_from_cargo() {
  python3 -I -c 'import json, sys
found = []
for line in sys.stdin:
    try:
        m = json.loads(line)
    except ValueError:
        continue
    t = m.get("target") or {}
    if (m.get("reason") == "compiler-artifact" and t.get("name") == "agent-inbox"
            and "bin" in (t.get("kind") or []) and m.get("executable")):
        found.append(m["executable"])
if len(found) != 1:
    sys.exit("expected exactly one agent-inbox executable from cargo, got %d" % len(found))
print(found[0])' || fail "the release build did not report exactly one agent-inbox executable"
}

# The program interpreter of an ELF file (empty if it has none).
interpreter_of() {
  local out
  out="$(readelf -l "$1")" || fail "readelf could not read $1's program headers"
  sed -n 's/.*Requesting program interpreter: \(.*\)\]/\1/p' <<<"$out"
}

check_interpreter() {
  [ "$1" = "$INTERPRETER" ] || fail "the program interpreter is '$1', not $INTERPRETER"
}

# Fails if the dynamic section has any tag that changes how libraries are found or loaded.
check_no_loader_tags() {
  local out tag
  out="$(readelf -d "$1")" || fail "readelf could not read $1's dynamic section"
  grep -q '(NEEDED)' <<<"$out" || fail "no dynamic section was read; refusing to guess"
  for tag in $FORBIDDEN_TAGS; do
    if grep -q "($tag)" <<<"$out"; then
      fail "the program has a $tag tag, which changes where libraries are loaded from"
    fi
  done
}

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

# The newest GLIBC version an ELF file needs, from its version-needs section. Every
# version needed must be GLIBC_x.y or GCC_x.y; anything else is refused, not skipped.
newest_glibc() {
  local out names name newest=""
  out="$(readelf -V "$1")" || fail "readelf could not read $1's version sections"
  names="$(sed -n '/Version needs section/,$ s/.*Name: \([^ ]*\) .*/\1/p' <<<"$out")"
  [ -n "$names" ] || fail "no needed versions were read; refusing to guess"
  for name in $names; do
    case "$name" in
      GLIBC_[0-9]*) [[ "$name" =~ ^GLIBC_[0-9]+(\.[0-9]+)+$ ]] || fail "unsupported version requirement: $name" ;;
      GCC_[0-9]*) [[ "$name" =~ ^GCC_[0-9]+(\.[0-9]+)+$ ]] || fail "unsupported version requirement: $name" ;;
      *) fail "unsupported version requirement: $name" ;;
    esac
  done
  newest="$(tr ' ' '\n' <<<"$names" | sed -n 's/^GLIBC_//p' | sort -V | tail -1)"
  [ -n "$newest" ] || fail "no glibc version requirement was read; refusing to guess"
  echo "$newest"
}

# Fails if version $1 is newer than the floor.
check_glibc_floor() {
  local newest="$1"
  # An empty or malformed version (for example from a failed read) never passes.
  [[ "$newest" =~ ^[0-9]+(\.[0-9]+)+$ ]] || fail "not a glibc version: '$newest'"
  [ "$(printf '%s\n%s\n' "$newest" "$GLIBC_FLOOR" | sort -V | tail -1)" = "$GLIBC_FLOOR" ] \
    || fail "the program needs glibc $newest, newer than the floor $GLIBC_FLOOR"
}

# A static PIE (the pinned toolchain's x86_64 musl output): a position-independent
# executable (ELF type DYN, DT_FLAGS_1 with PIE) that the kernel loads at a random address
# with no program interpreter and that relocates itself. Its dynamic table may hold only
# self-relocation entries: no NEEDED library, and none of the tags that change where or how
# libraries are found (FORBIDDEN_TAGS). A failed, empty or ambiguous read never passes.
check_static_pie() {
  local header segments dynamic tag
  header="$(readelf -h "$1")" || fail "readelf -h cannot read $1"
  printf '%s\n' "$header" | grep -qE '^ *Type: +DYN ' \
    || fail "the program is not position-independent (ELF type is not DYN)"
  segments="$(readelf -l -W "$1")" || fail "readelf -l cannot read $1"
  printf '%s\n' "$segments" | grep -q 'Program Headers:' || fail "no program headers read from $1"
  if printf '%s\n' "$segments" | grep -qE '^ *INTERP '; then
    fail "the program has a program interpreter: it is not static"
  fi
  dynamic="$(readelf -d "$1")" || fail "readelf -d cannot read $1"
  printf '%s\n' "$dynamic" | grep -qE '^ *0x[0-9a-f]+ \(FLAGS_1\) .*\bPIE\b' \
    || fail "the program's dynamic table has no FLAGS_1 PIE entry: not a static PIE, or not read"
  if printf '%s\n' "$dynamic" | grep -q '(NEEDED)'; then
    fail "the program needs a shared library: it is not static"
  fi
  for tag in $FORBIDDEN_TAGS; do
    if printf '%s\n' "$dynamic" | grep -q "($tag)"; then
      fail "the program has a $tag tag, which changes where libraries are loaded from"
    fi
  done
}

# A static executable that is not position-independent (the pinned toolchain's aarch64 musl
# output): ELF type EXEC, no program interpreter, and either no dynamic table or one with no
# NEEDED library and none of FORBIDDEN_TAGS. A failed, empty or ambiguous read never passes.
check_static_exec() {
  local header segments dynamic tag
  header="$(readelf -h "$1")" || fail "readelf -h cannot read $1"
  printf '%s\n' "$header" | grep -qE '^ *Type: +EXEC ' \
    || fail "the program is not a static executable (ELF type is not EXEC)"
  segments="$(readelf -l -W "$1")" || fail "readelf -l cannot read $1"
  printf '%s\n' "$segments" | grep -q 'Program Headers:' || fail "no program headers read from $1"
  if printf '%s\n' "$segments" | grep -qE '^ *INTERP '; then
    fail "the program has a program interpreter: it is not static"
  fi
  dynamic="$(readelf -d "$1")" || fail "readelf -d cannot read $1"
  if printf '%s\n' "$dynamic" | grep -q 'There is no dynamic section in this file'; then
    return 0
  fi
  printf '%s\n' "$dynamic" | grep -q '^Dynamic section at offset' \
    || fail "the program's dynamic section could not be read; refusing to guess"
  if printf '%s\n' "$dynamic" | grep -q '(NEEDED)'; then
    fail "the program needs a shared library: it is not static"
  fi
  for tag in $FORBIDDEN_TAGS; do
    if printf '%s\n' "$dynamic" | grep -q "($tag)"; then
      fail "the program has a $tag tag, which changes where libraries are loaded from"
    fi
  done
}

# The musl build root the caller gives (AIP_MUSL_TARGET_DIR): a real directory, not a link,
# owned by this user, mode 0700, at most 40 characters (scripts/rust-check.sh applies the
# same rule).
check_build_root() {
  local root="$1"
  if [ -z "$root" ] || [ -L "$root" ] || [ ! -d "$root" ] || [ "${#root}" -gt 40 ] \
      || [ "$(stat -c %u "$root")" != "$(id -u)" ] || [ "$(stat -c %a "$root")" != 700 ]; then
    fail "AIP_MUSL_TARGET_DIR must name a fresh private build root: a real directory of this user's, mode 0700, at most 40 characters (mktemp -d)"
  fi
}

# The release tar, from the program and THIRD-PARTY-NOTICES: agent-inbox mode 755 and
# THIRD-PARTY-NOTICES mode 644, owner 0, name order, the given time.
# Usage: make_tar <program> <notices> <tar> <epoch>
make_tar() {
  local files
  files="$(mktemp -d)"
  cp "$1" "$files/agent-inbox"
  cp "$2" "$files/THIRD-PARTY-NOTICES"
  chmod 755 "$files/agent-inbox"
  chmod 644 "$files/THIRD-PARTY-NOTICES"
  tar --format=ustar --owner=0 --group=0 --numeric-owner --sort=name --mtime="@$4" \
    -cf "$3" -C "$files" THIRD-PARTY-NOTICES agent-inbox
  rm -rf "$files"
}

# Checks a release tar: exactly two entries, THIRD-PARTY-NOTICES mode 644 and agent-inbox
# mode 755; extracted into a fresh directory, agent-inbox has the given SHA-256 and
# THIRD-PARTY-NOTICES is byte for byte the given file.
# Usage: check_tar <tar> <program sha256> <notices>
check_tar() {
  local listing check ok=1
  listing="$(tar -tvf "$1")" || fail "the tar cannot be listed"
  echo "$listing"
  [ "$(printf '%s\n' "$listing" | wc -l | tr -d ' ')" = 2 ] || fail "the tar does not hold exactly two entries"
  printf '%s\n' "$listing" | grep -qE '^-rw-r--r-- .* THIRD-PARTY-NOTICES$' \
    || fail "the tar has no THIRD-PARTY-NOTICES with mode 644"
  printf '%s\n' "$listing" | grep -qE '^-rwxr-xr-x .* agent-inbox$' \
    || fail "the tar has no executable agent-inbox with mode 755"
  check="$(mktemp -d)"
  if ! tar -xf "$1" -C "$check" agent-inbox THIRD-PARTY-NOTICES; then
    ok=0; echo "linux-release-check: the tar cannot be extracted" >&2
  elif [ "$(sha256sum "$check/agent-inbox" | cut -d' ' -f1)" != "$2" ]; then
    ok=0; echo "linux-release-check: the program in the tar is not the program checked" >&2
  elif ! cmp -s "$check/THIRD-PARTY-NOTICES" "$3"; then
    ok=0; echo "linux-release-check: THIRD-PARTY-NOTICES in the tar is not the committed one" >&2
  fi
  rm -rf "$check"
  [ "$ok" = 1 ] || exit 1
}

# Sourced by the tests (scripts/linux-release-check-test.sh): the functions only.
if [ "${BASH_SOURCE[0]}" != "$0" ]; then
  return 0
fi

cd "$(git rev-parse --show-toplevel)"
[ "$(uname -s)" = Linux ] || fail "needs Linux"
arch_profile "$(uname -m)"
[ -n "${EXPECTED_HEAD:-}" ] || fail "EXPECTED_HEAD is not set"
target_args=()
case "${RELEASE_TARGET:-}" in
  "") tar_name="agent-inbox-linux-$ARCH.tar"; out=target/linux-artifact ;;
  "$MUSL_TARGET")
    command -v musl-gcc >/dev/null || fail "musl-gcc is needed for $RELEASE_TARGET (the musl-tools package)"
    export "CC_${MUSL_TARGET//-/_}=musl-gcc"  # the C parts; the final link is the toolchain's own
    target_args=(--target "$RELEASE_TARGET")
    # A fresh, private, short build root for this target, given by the caller (the release
    # workflow makes one with mktemp -d for the whole musl test-and-package run and removes it
    # after): with --target, Cargo nests the tests' scratch directory one level deeper, and the
    # tests' Unix socket paths under a checkout's target/ would pass the 107-byte bound. The
    # same root for both scripts, so the program packaged is the one the tests ran.
    check_build_root "${AIP_MUSL_TARGET_DIR:-}"
    export CARGO_TARGET_DIR="$AIP_MUSL_TARGET_DIR"
    tar_name="agent-inbox-linux-$ARCH-musl.tar"; out=target/linux-musl-artifact ;;
  *) fail "RELEASE_TARGET=$RELEASE_TARGET is not a release target on $ARCH" ;;
esac
echo "target: ${RELEASE_TARGET:-$GNU_TARGET}"

echo "== checkout"
head="$(git rev-parse HEAD)"
[ "$head" = "$EXPECTED_HEAD" ] || fail "HEAD is $head, expected $EXPECTED_HEAD"
[ -z "$(git status --porcelain --untracked-files=all)" ] || fail "the checkout is not clean"
echo "HEAD $head, clean"

echo "== toolchain"
scripts/dev-toolchain.sh ${RELEASE_TARGET:+"$RELEASE_TARGET"}

echo "== release build"
bin="$(scripts/cargo.sh build --locked --release "${target_args[@]}" --bin agent-inbox \
  --message-format=json-render-diagnostics | executable_from_cargo)"
echo "built: $bin"
[ -f "$bin" ] && [ ! -L "$bin" ] || fail "cargo's reported executable is not a regular file: $bin"

echo "== static checks"
machine="$(readelf -h "$bin" | sed -n 's/^ *Machine: *//p')"
[ "$machine" = "$MACHINE" ] || fail "the program is not $ARCH (readelf says: $machine)"
echo "architecture: $ARCH"
if [ -n "${RELEASE_TARGET:-}" ] && [ "$MUSL_LINKAGE" = static-pie ]; then
  check_static_pie "$bin"
  echo "linkage: static PIE (no interpreter, no shared library, no load-path tags)"
elif [ -n "${RELEASE_TARGET:-}" ]; then
  check_static_exec "$bin"
  echo "linkage: static, not position-independent (no interpreter, no shared library, no load-path tags)"
else
  echo "linkage: dynamic"
  interpreter="$(interpreter_of "$bin")"
  echo "interpreter: $interpreter"
  check_interpreter "$interpreter"
  check_no_loader_tags "$bin"
  libraries="$(needed_libraries "$bin")"
  echo "dynamic libraries: $libraries"
  check_libraries "$libraries"
  newest="$(newest_glibc "$bin")"
  echo "newest glibc symbol: GLIBC_$newest (floor $GLIBC_FLOOR)"
  check_glibc_floor "$newest"
fi

control="$(scripts/cargo.sh test --locked --features test-support "${target_args[@]}" --test cli --no-run --message-format=json 2>/dev/null \
  | python3 -I -c 'import json, sys
for line in sys.stdin:
    try:
        m = json.loads(line)
    except ValueError:
        continue
    if m.get("reason") == "compiler-artifact" and m.get("executable") and m["target"]["name"] == "cli":
        print(m["executable"])')"
scripts/test-only-scan.sh "$bin" "$control"

echo "== runs"
"$bin" --help >/dev/null || fail "the program does not run"

echo "== third-party notices"
python3 -I scripts/third-party-notices.py --check || fail "THIRD-PARTY-NOTICES is not current"

echo "== artifact"
rm -rf "$out"
mkdir -p "$out"
sha="$(sha256sum "$bin" | cut -d' ' -f1)"
# Owner, modes, order and time fixed (the time is the commit's), so the tar's metadata
# depends only on the commit and the bytes of the two files.
make_tar "$bin" THIRD-PARTY-NOTICES "$out/$tar_name" "$(git log -1 --format=%ct "$head")"
check_tar "$out/$tar_name" "$sha" THIRD-PARTY-NOTICES
echo "agent-inbox sha256: $sha"
echo "THIRD-PARTY-NOTICES sha256: $(sha256sum THIRD-PARTY-NOTICES | cut -d' ' -f1)"
echo "commit: $head"
