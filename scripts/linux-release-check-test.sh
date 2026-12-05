#!/usr/bin/env bash
# shellcheck disable=SC2016  # the checks are code for the inner shell, expanded after it sources the script
# Tests the checks of scripts/linux-release-check.sh with a fake readelf (synthetic output,
# no real program) and synthetic Cargo messages: the program checked is the one Cargo
# reports building (not a stale file where one might guess), only the approved
# interpreter, no loader tags, only allowed libraries and supported versions pass, a glibc
# newer than the floor fails, and a failed or empty read is a failure, never a pass.
set -euo pipefail
here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT
mkdir "$tmp/bin"
: > "$tmp/program"
fails=0

# A fake readelf: its output for -d, -l and -V comes from the environment.
cat > "$tmp/bin/readelf" <<'EOF'
#!/usr/bin/env bash
case "$1" in
  -h) printf '%s' "${FAKE_HEADER-}"; exit "${FAKE_EXIT:-0}" ;;
  -d) printf '%s' "${FAKE_DYNAMIC-}"; exit "${FAKE_EXIT:-0}" ;;
  -l) printf '%s' "${FAKE_PROGRAM-}"; exit "${FAKE_EXIT:-0}" ;;
  -V) printf '%s' "${FAKE_VERSIONS-}"; exit "${FAKE_EXIT:-0}" ;;
esac
exit 2
EOF
chmod +x "$tmp/bin/readelf"

dynamic() {
  local entry out=""
  for entry in "$@"; do
    case "$entry" in
      *.so*) out+=" 0x0000000000000001 (NEEDED)             Shared library: [$entry]"$'\n' ;;
      *) out+=" 0x000000000000001d ($entry)            Library runpath: [/tmp/synthetic]"$'\n' ;;
    esac
  done
  printf '%s' "$out"
}
interp() { printf '      [Requesting program interpreter: %s]\n' "$1"; }
versions() {
  local name out="Version needs section '.gnu.version_r' contains 2 entries:"$'\n'
  out+="  000000: Version: 1  File: libc.so.6  Cnt: $#"$'\n'
  for name in "$@"; do out+="  0x0010:   Name: $name  Flags: none  Version: 2"$'\n'; done
  printf '%s' "$out"
}
artifact() {
  printf '{"reason":"compiler-artifact","target":{"name":"%s","kind":["bin"]},"executable":"%s"}\n' "$1" "$2"
}

# expect <pass|fail> <name> <shell code run after sourcing the script> [env...]
expect() {
  local want="$1" name="$2" code="$3"
  shift 3
  if env PATH="$tmp/bin:$PATH" "$@" bash -c "source '$here/linux-release-check.sh'; $code" \
      >"$tmp/out" 2>&1; then got=pass; else got=fail; fi
  if [ "$got" = "$want" ]; then
    echo "ok: $name"
  else
    echo "FAILED: $name: expected $want, got $got"; sed 's/^/  /' "$tmp/out"; fails=1
  fi
}
p="$tmp/program"
ok_libs="$(dynamic libgcc_s.so.1 libm.so.6 libc.so.6 ld-linux-x86-64.so.2)"

# Which program: the executable Cargo reports, never a stale file in the default place.
mkdir -p "$tmp/target/release" "$tmp/alternate/release"
printf 'stale' > "$tmp/target/release/agent-inbox"
printf 'fresh' > "$tmp/alternate/release/agent-inbox"
finished='{"reason":"build-finished","success":true}'
printf '%s\n' "$finished" > "$tmp/none.json"
{ artifact agent-inbox "$tmp/alternate/release/agent-inbox"; printf '%s\n' "$finished"; } > "$tmp/one.json"
{ artifact agent-inbox "$tmp/alternate/release/agent-inbox"; artifact agent-inbox "$tmp/target/release/agent-inbox"; } > "$tmp/two.json"
artifact other-bin "$tmp/target/release/agent-inbox" > "$tmp/other.json"
expect pass "the executable Cargo reports is the one used, not a stale one in target/" \
  'bin="$(executable_from_cargo < "'"$tmp/one.json"'")"; [ "$(cat "$bin")" = fresh ]'
expect fail "no executable reported" 'executable_from_cargo < "'"$tmp/none.json"'"'
expect fail "two executables reported" 'executable_from_cargo < "'"$tmp/two.json"'"'
expect fail "only another binary reported" 'executable_from_cargo < "'"$tmp/other.json"'"'

# The interpreter.
expect pass "the approved interpreter" 'check_interpreter "$(interpreter_of "'"$p"'")"' \
  FAKE_PROGRAM="$(interp /lib64/ld-linux-x86-64.so.2)"
expect fail "another interpreter" 'check_interpreter "$(interpreter_of "'"$p"'")"' \
  FAKE_PROGRAM="$(interp /tmp/synthetic/ld.so)"
expect fail "no interpreter" 'check_interpreter "$(interpreter_of "'"$p"'")"' FAKE_PROGRAM=""

# Loader tags.
expect pass "no loader tags" 'check_no_loader_tags "'"$p"'"' FAKE_DYNAMIC="$ok_libs"
for tag in RUNPATH RPATH AUDIT; do
  expect fail "a $tag tag" 'check_no_loader_tags "'"$p"'"' FAKE_DYNAMIC="$ok_libs$(dynamic "$tag")"
done
expect fail "no dynamic section read" 'check_no_loader_tags "'"$p"'"' FAKE_DYNAMIC=""

# Libraries.
expect pass "the allowed libraries" 'check_libraries "$(needed_libraries "'"$p"'")"' FAKE_DYNAMIC="$ok_libs"
expect fail "a library that is not allowed (libssl)" 'check_libraries "$(needed_libraries "'"$p"'")"' \
  FAKE_DYNAMIC="$(dynamic libc.so.6 libssl.so.3)"
expect fail "no library read at all" 'check_libraries "$(needed_libraries "'"$p"'")"' FAKE_DYNAMIC=""
expect fail "readelf fails" 'libs="$(needed_libraries "'"$p"'")"; check_libraries "$libs"' \
  FAKE_DYNAMIC="$ok_libs" FAKE_EXIT=1

# Version requirements and the glibc floor.
expect pass "glibc at the floor, with GCC versions" 'check_glibc_floor "$(newest_glibc "'"$p"'")"' \
  FAKE_VERSIONS="$(versions GLIBC_2.17 GCC_3.0 GCC_4.2.0 GLIBC_2.35)"
expect pass "glibc 2.4 is older than 2.35 (version order, not text)" \
  'check_glibc_floor "$(newest_glibc "'"$p"'")"' FAKE_VERSIONS="$(versions GLIBC_2.4 GLIBC_2.17)"
expect fail "glibc newer than the floor" 'check_glibc_floor "$(newest_glibc "'"$p"'")"' \
  FAKE_VERSIONS="$(versions GLIBC_2.17 GLIBC_2.36)"
for bad in GLIBC_PRIVATE SYNTHETIC_1.0 GLIBC_2.x; do
  expect fail "an unsupported version requirement ($bad)" 'n="$(newest_glibc "'"$p"'")"' \
    FAKE_VERSIONS="$(versions GLIBC_2.17 "$bad")"
done
expect fail "no version requirement read" 'n="$(newest_glibc "'"$p"'")"' FAKE_VERSIONS="nothing here"
expect fail "readelf -V fails" 'n="$(newest_glibc "'"$p"'")"' \
  FAKE_VERSIONS="$(versions GLIBC_2.17)" FAKE_EXIT=1
expect fail "an empty version never passes the floor" 'check_glibc_floor ""'

# The static build (RELEASE_TARGET=x86_64-unknown-linux-musl): a static PIE. ELF type DYN
# with FLAGS_1 PIE, no interpreter, a dynamic table for self-relocation only (no NEEDED, no
# loader tags); a failed, empty or ambiguous read never passes.
pie_header="  Type:                              DYN (Position-Independent Executable file)"
exec_header="  Type:                              EXEC (Executable file)"
pie_segments="Program Headers:
  Type           Offset   VirtAddr           PhysAddr           FileSiz  MemSiz   Flg Align
  LOAD           0x000000 0x0000000000000000 0x0000000000000000 0x001000 0x001000 R   0x1000
  DYNAMIC        0x002d98 0x0000000000003d98 0x0000000000003d98 0x0001b0 0x0001b0 RW  0x8
  GNU_STACK      0x000000 0x0000000000000000 0x0000000000000000 0x000000 0x000000 RW  0x10"
pie_dynamic="
Dynamic section at offset 0x2d98 contains 8 entries:
  Tag        Type                         Name/Value
 0x0000000000000007 (RELA)               0x5a8
 0x0000000000000008 (RELASZ)             1416 (bytes)
 0x0000000000000009 (RELAENT)            24 (bytes)
 0x000000006ffffffb (FLAGS_1)            Flags: NOW PIE
 0x000000006ffffff9 (RELACOUNT)          58
 0x0000000000000000 (NULL)               0x0"
pie() {  # pie <pass|fail> <name> [env overrides...]
  local want="$1" name="$2"
  shift 2
  expect "$want" "$name" 'check_static_pie "'"$p"'"' \
    FAKE_HEADER="$pie_header" FAKE_PROGRAM="$pie_segments" FAKE_DYNAMIC="$pie_dynamic" "$@"
}
pie pass "a static PIE"
pie fail "an interpreter" FAKE_PROGRAM="$pie_segments
  INTERP         0x000318 0x0000000000000318 0x0000000000000318 0x00001c 0x00001c R   0x1"
pie fail "a NEEDED library" FAKE_DYNAMIC="$pie_dynamic
 0x0000000000000001 (NEEDED)             Shared library: [libc.so]"
for tag in RUNPATH RPATH AUDIT; do
  pie fail "a $tag tag" FAKE_DYNAMIC="$pie_dynamic$(dynamic "$tag")"
done
pie fail "no PIE flag" FAKE_DYNAMIC="${pie_dynamic/NOW PIE/NOW}"
pie fail "not position-independent (EXEC)" FAKE_HEADER="$exec_header"
pie fail "no header read" FAKE_HEADER=""
pie fail "no program headers read" FAKE_PROGRAM=""
pie fail "no dynamic table read" FAKE_DYNAMIC="There is no dynamic section in this file."
pie fail "readelf fails on the static PIE" FAKE_EXIT=1

# The aarch64 static build (RELEASE_TARGET=aarch64-unknown-linux-musl, whose Rust target does
# not build static PIEs): ELF type EXEC, no interpreter, no dynamic table or one with no
# NEEDED and no loader tags; a failed, empty or ambiguous read never passes.
exec_segments="Program Headers:
  Type           Offset   VirtAddr           PhysAddr           FileSiz  MemSiz   Flg Align
  LOAD           0x000000 0x0000000000400000 0x0000000000400000 0x001000 0x001000 R E 0x10000
  GNU_STACK      0x000000 0x0000000000000000 0x0000000000000000 0x000000 0x000000 RW  0x10"
no_dynamic="
There is no dynamic section in this file."
static_exec() {  # static_exec <pass|fail> <name> [env overrides...]
  local want="$1" name="$2"
  shift 2
  expect "$want" "$name" 'check_static_exec "'"$p"'"' \
    FAKE_HEADER="$exec_header" FAKE_PROGRAM="$exec_segments" FAKE_DYNAMIC="$no_dynamic" "$@"
}
static_exec pass "a static executable with no dynamic table"
static_exec pass "a static executable with a self-relocation table" FAKE_DYNAMIC="$pie_dynamic"
static_exec fail "a static executable with an interpreter" FAKE_PROGRAM="$exec_segments
  INTERP         0x000318 0x0000000000400318 0x0000000000400318 0x00001b 0x00001b R   0x1"
static_exec fail "a static executable needing a library" FAKE_DYNAMIC="$pie_dynamic
 0x0000000000000001 (NEEDED)             Shared library: [libc.so]"
static_exec fail "a static executable with a RUNPATH tag" FAKE_DYNAMIC="$pie_dynamic$(dynamic RUNPATH)"
static_exec fail "position-independent (DYN) where EXEC is expected" FAKE_HEADER="$pie_header"
static_exec fail "no header read (static executable)" FAKE_HEADER=""
static_exec fail "no program headers read (static executable)" FAKE_PROGRAM=""
static_exec fail "an unreadable dynamic section (static executable)" FAKE_DYNAMIC="garbage"
static_exec fail "readelf fails on the static executable" FAKE_EXIT=1

# Each architecture's profile; any other architecture fails.
expect pass "the x86_64 profile" 'arch_profile x86_64; [ "$MUSL_TARGET $MUSL_LINKAGE $INTERPRETER" = "x86_64-unknown-linux-musl static-pie /lib64/ld-linux-x86-64.so.2" ]'
expect pass "the aarch64 profile" 'arch_profile aarch64; [ "$MUSL_TARGET $MUSL_LINKAGE $INTERPRETER $MACHINE" = "aarch64-unknown-linux-musl static /lib/ld-linux-aarch64.so.1 AArch64" ] && check_libraries "libc.so.6 ld-linux-aarch64.so.1"'
expect fail "the aarch64 loader is not allowed on x86_64" 'arch_profile x86_64; check_libraries "libc.so.6 ld-linux-aarch64.so.1"'
expect fail "another architecture" 'arch_profile riscv64'

# The musl build root: a fresh private directory, nothing else.
root_ok="$(mktemp -d "$tmp/r.XXXX")"
root_file="$tmp/rfile"; : > "$root_file"; chmod 700 "$root_file"
root_link="$tmp/rlink"; ln -s "$root_ok" "$root_link"
root_open="$(mktemp -d "$tmp/o.XXXX")"; chmod 755 "$root_open"
root_long="$tmp/$(printf 'x%.0s' $(seq 1 40))"; mkdir -m 700 "$root_long"
expect pass "a fresh private build root" 'check_build_root "'"$root_ok"'"'
expect fail "no build root given" 'check_build_root ""'
expect fail "a regular file as build root" 'check_build_root "'"$root_file"'"'
expect fail "a link as build root" 'check_build_root "'"$root_link"'"'
expect fail "a build root others can read (0755)" 'check_build_root "'"$root_open"'"'
expect fail "a build root path over 40 characters" 'check_build_root "'"$root_long"'"'
expect fail "a missing build root" 'check_build_root "'"$tmp/missing"'"'

# The tar: exactly THIRD-PARTY-NOTICES (644) and agent-inbox (755), with the right bytes.
printf 'synthetic program' > "$tmp/prog"
printf 'synthetic notices\n' > "$tmp/notices"
printf 'other notices\n' > "$tmp/other-notices"
psha="$(sha256sum "$tmp/prog" | cut -d' ' -f1)"
# A tar made by hand, from files with the given modes: handmade <tar> <name:mode>...
handmade() {
  local tar="$1" dir entry names=()
  shift
  dir="$(mktemp -d "$tmp/hand.XXXXXX")"
  for entry in "$@"; do
    case "${entry%%:*}" in
      agent-inbox) cp "$tmp/prog" "$dir/agent-inbox" ;;
      THIRD-PARTY-NOTICES) cp "$tmp/notices" "$dir/THIRD-PARTY-NOTICES" ;;
      *) printf 'extra' > "$dir/${entry%%:*}" ;;
    esac
    chmod "${entry##*:}" "$dir/${entry%%:*}"
    names+=("${entry%%:*}")
  done
  tar --format=ustar --owner=0 --group=0 --numeric-owner -cf "$tar" -C "$dir" "${names[@]}"
}
expect pass "the tar as made: notices and program, modes and bytes" \
  'make_tar "'"$tmp/prog"'" "'"$tmp/notices"'" "'"$tmp/made.tar"'" 0; check_tar "'"$tmp/made.tar"'" '"$psha"' "'"$tmp/notices"'"'
handmade "$tmp/missing.tar" agent-inbox:755
expect fail "THIRD-PARTY-NOTICES missing" 'check_tar "'"$tmp/missing.tar"'" '"$psha"' "'"$tmp/notices"'"'
handmade "$tmp/extra.tar" THIRD-PARTY-NOTICES:644 agent-inbox:755 README:644
expect fail "an extra entry" 'check_tar "'"$tmp/extra.tar"'" '"$psha"' "'"$tmp/notices"'"'
expect fail "THIRD-PARTY-NOTICES altered (not the committed file)" \
  'make_tar "'"$tmp/prog"'" "'"$tmp/notices"'" "'"$tmp/alt.tar"'" 0; check_tar "'"$tmp/alt.tar"'" '"$psha"' "'"$tmp/other-notices"'"'
expect fail "a different program" \
  'make_tar "'"$tmp/prog"'" "'"$tmp/notices"'" "'"$tmp/prog.tar"'" 0; check_tar "'"$tmp/prog.tar"'" 0000 "'"$tmp/notices"'"'
handmade "$tmp/modes.tar" THIRD-PARTY-NOTICES:755 agent-inbox:755
expect fail "THIRD-PARTY-NOTICES with mode 755" 'check_tar "'"$tmp/modes.tar"'" '"$psha"' "'"$tmp/notices"'"'
handmade "$tmp/noexec.tar" THIRD-PARTY-NOTICES:644 agent-inbox:644
expect fail "agent-inbox not executable" 'check_tar "'"$tmp/noexec.tar"'" '"$psha"' "'"$tmp/notices"'"'
# Only regular files at the top level: an entry under a directory, or a symlink, fails.
mkdir -p "$tmp/sub/doc"
cp "$tmp/prog" "$tmp/sub/agent-inbox" && chmod 755 "$tmp/sub/agent-inbox"
cp "$tmp/notices" "$tmp/sub/doc/THIRD-PARTY-NOTICES" && chmod 644 "$tmp/sub/doc/THIRD-PARTY-NOTICES"
tar --format=ustar --owner=0 --group=0 --numeric-owner -cf "$tmp/subdir.tar" -C "$tmp/sub" doc/THIRD-PARTY-NOTICES agent-inbox
expect fail "THIRD-PARTY-NOTICES under a directory" 'check_tar "'"$tmp/subdir.tar"'" '"$psha"' "'"$tmp/notices"'"'
mkdir -p "$tmp/link"
cp "$tmp/prog" "$tmp/link/agent-inbox" && chmod 755 "$tmp/link/agent-inbox"
cp "$tmp/notices" "$tmp/link/real" && ln -s real "$tmp/link/THIRD-PARTY-NOTICES"
tar --format=ustar --owner=0 --group=0 --numeric-owner -cf "$tmp/link.tar" -C "$tmp/link" THIRD-PARTY-NOTICES agent-inbox
expect fail "THIRD-PARTY-NOTICES a symlink" 'check_tar "'"$tmp/link.tar"'" '"$psha"' "'"$tmp/notices"'"'

exit "$fails"
