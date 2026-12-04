#!/usr/bin/env bash
# shellcheck disable=SC2016  # the checks are code for the inner shell, expanded after it sources the script
# Tests the checks of scripts/linux-release-check.sh with a fake readelf and objdump
# (synthetic output, no real program): only the allowed libraries pass, a glibc newer than
# the floor fails, and a failed or empty read is a failure, never a pass.
set -euo pipefail
here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT
mkdir "$tmp/bin"
: > "$tmp/program"
fails=0

cat > "$tmp/bin/readelf" <<'EOF'
#!/usr/bin/env bash
printf '%s' "$FAKE_READELF"; exit "${FAKE_READELF_EXIT:-0}"
EOF
cat > "$tmp/bin/objdump" <<'EOF'
#!/usr/bin/env bash
printf '%s' "$FAKE_OBJDUMP"; exit "${FAKE_OBJDUMP_EXIT:-0}"
EOF
chmod +x "$tmp/bin/readelf" "$tmp/bin/objdump"

needed() {
  local lib out=""
  for lib in "$@"; do
    out+=" 0x0000000000000001 (NEEDED)             Shared library: [$lib]"$'\n'
  done
  printf '%s' "$out"
}
symbols() {
  local v out=""
  for v in "$@"; do
    out+="0000000000000000      DF *UND*	0000000000000000 (GLIBC_$v) sym"$'\n'
  done
  printf '%s' "$out"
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

ok_libs="$(needed libgcc_s.so.1 libm.so.6 libc.so.6 ld-linux-x86-64.so.2)"
expect pass "the allowed libraries" \
  'check_libraries "$(needed_libraries "'"$tmp/program"'")"' FAKE_READELF="$ok_libs"
expect fail "a library that is not allowed (libssl)" \
  'check_libraries "$(needed_libraries "'"$tmp/program"'")"' \
  FAKE_READELF="$(needed libc.so.6 libssl.so.3)"
expect fail "no library read at all" \
  'check_libraries "$(needed_libraries "'"$tmp/program"'")"' FAKE_READELF=""
expect fail "readelf fails" \
  'libs="$(needed_libraries "'"$tmp/program"'")"; check_libraries "$libs"' \
  FAKE_READELF="$ok_libs" FAKE_READELF_EXIT=1

expect pass "glibc at the floor" \
  'check_glibc_floor "$(newest_glibc "'"$tmp/program"'")"' FAKE_OBJDUMP="$(symbols 2.17 2.34 2.39)"
expect pass "glibc 2.4 is older than 2.39 (version order, not text)" \
  'check_glibc_floor "$(newest_glibc "'"$tmp/program"'")"' FAKE_OBJDUMP="$(symbols 2.4 2.17)"
expect fail "glibc newer than the floor" \
  'check_glibc_floor "$(newest_glibc "'"$tmp/program"'")"' FAKE_OBJDUMP="$(symbols 2.17 2.40)"
expect fail "no glibc version read at all" \
  'n="$(newest_glibc "'"$tmp/program"'")"; check_glibc_floor "$n"' FAKE_OBJDUMP="nothing here"
expect fail "objdump fails" \
  'n="$(newest_glibc "'"$tmp/program"'")"; check_glibc_floor "$n"' \
  FAKE_OBJDUMP="$(symbols 2.17)" FAKE_OBJDUMP_EXIT=1

exit "$fails"
