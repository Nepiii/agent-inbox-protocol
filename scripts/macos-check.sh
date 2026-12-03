#!/usr/bin/env bash
# The macOS build for the two-machine pilot (#47, #48): on an Apple silicon runner, the
# tests that apply on macOS, the release program, checks of that program, and a tar that
# holds only it. Run by CI on GitHub's arm64 macOS runner (.github/workflows/ci.yml).
#
# On macOS the program runs the owner's side only (`init`, `pair`, `run`): the agent
# endpoint and the MCP bridge are Linux-only (#68), and the relay stays on Linux. The tests
# here are the ones that do not need the Linux relay or its sandbox: the library's own,
# the owner runtime, retrieval and release, the bundled SQLite's version and the secret
# prompt on a real terminal. The path between two machines is tested in #48, not here.
#
# The SHA-256 printed here is of the program this job built. It lets whoever downloads
# the artifact check that what they have is what this job made; it is not a signature,
# a notarization or an attestation. The program is unsigned and not notarized.
#
# Usage: EXPECTED_HEAD=<commit> scripts/macos-check.sh
set -euo pipefail
cd "$(git rev-parse --show-toplevel)"
fail() { echo "macos-check: $*" >&2; exit 1; }

[ "$(uname -s)" = Darwin ] && [ "$(uname -m)" = arm64 ] || fail "needs macOS on Apple silicon (arm64)"
[ -n "${EXPECTED_HEAD:-}" ] || fail "EXPECTED_HEAD is not set"

# The checkout: exactly the expected commit, with nothing changed or added.
echo "== checkout"
head="$(git rev-parse HEAD)"
[ "$head" = "$EXPECTED_HEAD" ] || fail "HEAD is $head, expected $EXPECTED_HEAD"
[ -z "$(git status --porcelain --untracked-files=all)" ] || fail "the checkout is not clean"
echo "HEAD $head, clean; macOS $(sw_vers -productVersion) $(uname -m)"

# The oldest macOS the program runs on (Jean's Mac runs 27; see docs/two-machines.md).
export MACOSX_DEPLOYMENT_TARGET=14.0

echo "== toolchain"
scripts/dev-toolchain.sh

echo "== tests that apply on macOS"
scripts/cargo.sh test --locked --lib --test owner --test inbox --test release --test cli_prompt
scripts/cargo.sh test --locked --features test-support --test sqlite_version -- --nocapture 2>/dev/null \
  | grep -E '^linked SQLite ' || fail "the linked SQLite version was not reported"

echo "== release build"
scripts/cargo.sh build --locked --release --bin agent-inbox
bin=target/release/agent-inbox
archs="$(lipo -archs "$bin")"
echo "architectures: $archs"
[ "$archs" = arm64 ] || fail "the program is not arm64 only"
minos="$(vtool -show-build "$bin" | awk '$1 == "minos" { print $2 }')"
echo "minimum macOS: $minos"
[ "$minos" = "$MACOSX_DEPLOYMENT_TARGET" ] || fail "minimum macOS is '$minos', expected $MACOSX_DEPLOYMENT_TARGET"
"$bin" --help >/dev/null || fail "the program does not run"

# As on Linux (scripts/rust-check.sh): the program as shipped has none of the test-only
# entry points, and the test build that uses one does (control).
test_only='run_observed|send_unguarded|stage_unsupported|plant_stored_ciphertext|stored_ciphertext_in|serve_with_write_barrier'
found="$(nm -C "$bin" | grep -cE "$test_only" || true)"
echo "test-only symbols in the release binary: $found"
control="$(scripts/cargo.sh test --locked --features test-support --test cli --no-run --message-format=json 2>/dev/null \
  | python3 -I -c 'import json, sys
for line in sys.stdin:
    try:
        m = json.loads(line)
    except ValueError:
        continue
    if m.get("reason") == "compiler-artifact" and m.get("executable") and m["target"]["name"] == "cli":
        print(m["executable"])')"
in_test="$(nm -C "$control" | grep -cE "$test_only" || true)"
echo "test-only symbols in the test build of tests/cli.rs (control): $in_test"
[ "$found" = 0 ] || fail "the release binary contains test-only code"
[ "$in_test" -gt 0 ] || fail "the control found no test-only symbol: the check cannot see them"

# The tar: one regular file, agent-inbox, mode 755, no owner names and no macOS metadata
# (no ._ files, no extended attributes). It is checked after it is written.
echo "== artifact"
out=target/macos-artifact
rm -rf "$out"
mkdir -p "$out/files"
cp "$bin" "$out/files/agent-inbox"
chmod 755 "$out/files/agent-inbox"
COPYFILE_DISABLE=1 tar --format ustar --no-mac-metadata --no-xattrs --uid 0 --gid 0 --uname "" --gname "" \
  -cf "$out/agent-inbox-macos-arm64.tar" -C "$out/files" agent-inbox
listing="$(tar -tvf "$out/agent-inbox-macos-arm64.tar")"
echo "$listing"
[ "$(printf '%s\n' "$listing" | wc -l | tr -d ' ')" = 1 ] || fail "the tar holds more than one entry"
case "$listing" in
  -rwxr-xr-x*" agent-inbox") ;;
  *) fail "the tar's entry is not the executable agent-inbox" ;;
esac
echo "agent-inbox sha256: $(shasum -a 256 "$out/files/agent-inbox" | cut -d' ' -f1)"
echo "commit: $head"
