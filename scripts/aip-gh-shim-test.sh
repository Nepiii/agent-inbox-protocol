#!/usr/bin/env bash
# Self-test of scripts/aip-gh-shim.sh with synthetic credentials only: a copy of the shim whose
# seat map and adapter point into a throwaway directory, a fake adapter that records what it was
# asked, and a planted comms-inject (the owner-token injector) on PATH that records any call. Each
# case checks the exit status, which App the adapter got (or that it was never called), and that
# the owner-token path was never touched.
set -euo pipefail
here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd -P)"
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
fail=0
mkdir "$work/bin"

# The fake adapter: records "<AIP_GH_APP> <args>", exits with FAKE_ADAPTER_EXIT (0 by default).
cat > "$work/adapter" <<'EOF'
#!/bin/sh
echo "${AIP_GH_APP:-none} $*" >> "$AIP_TEST_DIR/adapter.log"
exit "${FAKE_ADAPTER_EXIT:-0}"
EOF
# The owner-token injector, planted where the old shim found it: any call is a failure.
cat > "$work/bin/comms-inject" <<'EOF'
#!/bin/sh
echo "called $*" >> "$AIP_TEST_DIR/inject.log"
exit 0
EOF
chmod 755 "$work/adapter" "$work/bin/comms-inject"
sed -e "s#^MAP=.*#MAP=$work/seats#" -e "s#^ADAPTER=.*#ADAPTER=$work/adapter#" "$here/aip-gh-shim.sh" > "$work/shim"
chmod 755 "$work/shim"
if ! grep -q "^MAP=$work/seats$" "$work/shim" || ! grep -q "^ADAPTER=$work/adapter$" "$work/shim"; then
  echo "aip-gh-shim self-test: could not point the copy at the test files" >&2
  exit 2
fi

GOOD='# every seat, explicitly
product-lead@comms agents
build-web@comms agents
build-protocol@comms agents
review-security@comms review'

# case NAME WANT_EXIT WANT_ADAPTER_LINE SEAT MAP_TEXT|- ARGS...
#   WANT_ADAPTER_LINE: the exact line the adapter must have logged, or "none" (never called).
#   MAP_TEXT "-": no map file at all. With WANT_MSG set, the output must also contain it (which
#   check refused, not only that something did).
case_() {
  local name="$1" want_exit="$2" want_line="$3" seat="$4" map="$5" got_exit=0 got_line
  shift 5
  rm -f "$work/seats" "$work/adapter.log" "$work/inject.log"
  [ "$map" = - ] || printf '%s\n' "$map" > "$work/seats"
  if [ "$seat" = "<unset>" ]; then
    env -u OPENRIG_SESSION_NAME AIP_TEST_DIR="$work" PATH="$work/bin:/usr/bin:/bin" "$work/shim" "$@" \
      > "$work/out" 2>&1 || got_exit=$?
  else
    env OPENRIG_SESSION_NAME="$seat" AIP_TEST_DIR="$work" PATH="$work/bin:/usr/bin:/bin" "$work/shim" "$@" \
      > "$work/out" 2>&1 || got_exit=$?
  fi
  got_line="$(cat "$work/adapter.log" 2>/dev/null || echo none)"
  if [ "$got_exit" != "$want_exit" ] || [ "$got_line" != "$want_line" ] || [ -e "$work/inject.log" ] \
      || { [ -n "${WANT_MSG:-}" ] && ! grep -qF -- "$WANT_MSG" "$work/out"; }; then
    echo "FAILED: $name: exit $got_exit (want $want_exit), adapter '$got_line' (want '$want_line')$( \
      [ -e "$work/inject.log" ] && echo ', and the owner-token injector was called')" >&2
    sed 's/^/  /' "$work/out" >&2
    fail=1
  else
    echo "ok: $name"
  fi
}

# Routed: each listed seat to its App, gh and git's credential helper alike.
case_ "agents seat, gh" 0 "agents gh pr list" build-web@comms "$GOOD" pr list
case_ "review seat, gh" 0 "review gh pr view 1" review-security@comms "$GOOD" pr view 1
case_ "git credential, routed to the adapter" 0 "agents credential get" build-protocol@comms "$GOOD" auth git-credential get
# Fail closed: no seat, no map, an unreadable map, an unlisted seat, a bad or duplicate entry.
WANT_MSG="no seat" case_ "no seat (unset)" 1 none "<unset>" "$GOOD" pr list
WANT_MSG="no seat" case_ "no seat (empty)" 1 none "" "$GOOD" pr list
WANT_MSG="no readable seat map" case_ "no seat map" 1 none build-web@comms - pr list
WANT_MSG="is not in" case_ "seat not listed (no default App)" 1 none someone-else@comms "$GOOD" pr list
case_ "unknown App" 1 none build-web@comms "build-web@comms admin" pr list
case_ "duplicate entry" 1 none build-web@comms "build-web@comms agents
build-web@comms agents" pr list
case_ "conflicting entries" 1 none build-web@comms "build-web@comms agents
build-web@comms review" pr list
case_ "malformed entry (three fields)" 1 none build-web@comms "build-web@comms agents extra" pr list
case_ "malformed entry (seat only)" 1 none build-web@comms "build-web@comms" pr list
# A map that cannot be read (skipped as root, who reads it anyway).
if [ "$(id -u)" != 0 ]; then
  printf '%s\n' "$GOOD" > "$work/seats.locked"
  chmod 000 "$work/seats.locked"
  rm -f "$work/adapter.log"
  sed -i "s#^MAP=.*#MAP=$work/seats.locked#" "$work/shim"
  got_exit=0
  env OPENRIG_SESSION_NAME=build-web@comms AIP_TEST_DIR="$work" PATH="$work/bin:/usr/bin:/bin" "$work/shim" pr list \
    > "$work/out" 2>&1 || got_exit=$?
  if [ "$got_exit" = 1 ] && [ ! -e "$work/adapter.log" ] && [ ! -e "$work/inject.log" ]; then
    echo "ok: unreadable seat map"
  else
    echo "FAILED: unreadable seat map: exit $got_exit" >&2; fail=1
  fi
  sed -i "s#^MAP=.*#MAP=$work/seats#" "$work/shim"
fi
# The adapter's refusal is the shim's: its exit status comes through, nothing else is tried.
rm -f "$work/adapter.log"
printf '%s\n' "$GOOD" > "$work/seats"
got_exit=0
env OPENRIG_SESSION_NAME=build-web@comms AIP_TEST_DIR="$work" FAKE_ADAPTER_EXIT=3 PATH="$work/bin:/usr/bin:/bin" \
  "$work/shim" pr list > "$work/out" 2>&1 || got_exit=$?
if [ "$got_exit" = 3 ] && [ "$(cat "$work/adapter.log")" = "agents gh pr list" ] && [ ! -e "$work/inject.log" ]; then
  echo "ok: adapter failure comes through"
else
  echo "FAILED: adapter failure: exit $got_exit" >&2; fail=1
fi
# The shim itself names no owner-token path.
if grep -n "comms-inject\|GITHUB_TOKEN\|GH_TOKEN" "$here/aip-gh-shim.sh"; then
  echo "FAILED: the shim refers to an owner-token path" >&2; fail=1
fi

[ "$fail" = 0 ] && echo "aip-gh-shim self-test: all cases behave as expected"
exit "$fail"
