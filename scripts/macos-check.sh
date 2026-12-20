#!/usr/bin/env bash
# The macOS build for the two-machine pilot (#47, #48): on an Apple silicon runner, the
# tests that apply on macOS, the release program, checks of that program, and a tar that
# holds it and THIRD-PARTY-NOTICES. Run by CI on GitHub's arm64 macOS runner (.github/workflows/macos.yml).
#
# On macOS the program runs the owner's side (`init`, `pair`, `run`) and the agent's
# side (`run --agent-endpoint`, `bridge`, #68); the relay stays on Linux. The tests here
# are the ones that do not need the Linux relay or its sandbox: the library's own, the
# owner runtime (with the agent endpoint over real sockets), the endpoint itself
# (disconnects, peer credentials, path bound, links, access-control lists), retrieval and
# release, the bundled SQLite's version and the secret prompt on a real terminal. Then
# the release program's own bridge, end to end with the real owner loop (the relay leg
# played in memory). The path between two machines is tested in #48, not here.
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

# The advertised deployment target: the oldest macOS the program is built for. The tests
# here run on the runner's own macOS (printed above), not on that oldest version.
export MACOSX_DEPLOYMENT_TARGET=14.0

echo "== toolchain"
scripts/dev-toolchain.sh

# Every suite listed runs, and runs tests: seven suites (the library and six test files),
# each with tests passed and none ignored or filtered out. The test-only seams they use
# are checked absent from the release program below.
echo "== the release installer, with synthetic releases, on macOS's own tools"
python3 -I scripts/install-release-test.py
echo "== tests that apply on macOS"
suites=target/macos-tests.txt
mkdir -p target
# self_install runs the real install under $HOME (its folders from / down are checked as
# the program checks them; the temporary folder is under /var, a link, which it refuses).
export AIP_SELF_INSTALL_PARENT="$HOME" AIP_SELF_INSTALL_REQUIRED=1
scripts/cargo.sh test --locked --features test-support --lib --test owner --test endpoint --test inbox --test release --test cli_prompt --test self_install 2>&1 \
  | tee "$suites"
results="$(grep -E '^test result: ' "$suites" || true)"
[ "$(printf '%s\n' "$results" | grep -c '^test result: ok\. [1-9][0-9]* passed; 0 failed; 0 ignored; 0 measured; 0 filtered out')" = 7 ] \
  && [ "$(printf '%s\n' "$results" | grep -c .)" = 7 ] \
  || fail "not all seven suites ran tests with none ignored or filtered out"
scripts/cargo.sh test --locked --features test-support --test sqlite_version -- --nocapture 2>/dev/null \
  | grep -E '^linked SQLite ' || fail "the linked SQLite version was not reported"

echo "== release build"
scripts/cargo.sh build --locked --release --bin agent-inbox
bin=target/release/agent-inbox
archs="$(lipo -archs "$bin")"
echo "architectures: $archs"
[ "$archs" = arm64 ] || fail "the program is not arm64 only"
minos="$(vtool -show-build "$bin" | awk '$1 == "minos" { print $2 }')"
echo "minimum macOS (advertised deployment target): $minos"
[ "$minos" = "$MACOSX_DEPLOYMENT_TARGET" ] || fail "minimum macOS is '$minos', expected $MACOSX_DEPLOYMENT_TARGET"
"$bin" --help >/dev/null || fail "the program does not run"
# The command line as data describes this build: on macOS, with the bridge and
# run's --agent-endpoint (#68).
"$bin" --help --json | python3 -I -c 'import json, sys
h = json.load(sys.stdin)
paths = [" ".join(c["path"]) for c in h["commands"]]
flags = [o["flag"] for c in h["commands"] for o in c["options"]]
assert h["platform"] == "macos", h["platform"]
assert "bridge" in paths and "--agent-endpoint" in flags, (paths, flags)
assert "run" in paths and "init" in paths, paths
print("help --json on macOS: " + ", ".join(paths))' || fail "--help --json does not describe the macOS build"

# The agent's side through this release program's own bridge.
echo "== the release program's bridge"
scripts/bridge-release-check.sh "$bin"

# As on Linux (scripts/rust-check.sh): the program as shipped has none of the test-only
# entry points, and the test build that uses one does (control).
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

# The tar: two regular files, THIRD-PARTY-NOTICES mode 644 (the committed file, which the
# Linux release check proves is generated from this Cargo.lock) and agent-inbox mode 755;
# no owner names and no macOS metadata (no ._ files, no extended attributes). It is
# checked after it is written, by listing it and extracting both files again.
echo "== artifact"
out=target/macos-artifact
rm -rf "$out"
mkdir -p "$out/files" "$out/check"
[ -f THIRD-PARTY-NOTICES ] || fail "THIRD-PARTY-NOTICES is missing"
cp "$bin" "$out/files/agent-inbox"
cp THIRD-PARTY-NOTICES "$out/files/THIRD-PARTY-NOTICES"
chmod 755 "$out/files/agent-inbox"
chmod 644 "$out/files/THIRD-PARTY-NOTICES"
sha="$(shasum -a 256 "$bin" | cut -d' ' -f1)"
COPYFILE_DISABLE=1 tar --format ustar --no-mac-metadata --no-xattrs --uid 0 --gid 0 --uname "" --gname "" \
  -cf "$out/agent-inbox-macos-arm64.tar" -C "$out/files" THIRD-PARTY-NOTICES agent-inbox
listing="$(tar -tvf "$out/agent-inbox-macos-arm64.tar")"
echo "$listing"
[ "$(printf '%s\n' "$listing" | wc -l | tr -d ' ')" = 2 ] || fail "the tar does not hold exactly two entries"
printf '%s\n' "$listing" | grep -qE '^-rw-r--r-- .* THIRD-PARTY-NOTICES$' \
  || fail "the tar has no THIRD-PARTY-NOTICES with mode 644"
printf '%s\n' "$listing" | grep -qE '^-rwxr-xr-x .* agent-inbox$' \
  || fail "the tar has no executable agent-inbox with mode 755"
tar -xf "$out/agent-inbox-macos-arm64.tar" -C "$out/check" agent-inbox THIRD-PARTY-NOTICES
[ "$(shasum -a 256 "$out/check/agent-inbox" | cut -d' ' -f1)" = "$sha" ] \
  || fail "the program in the tar is not the program checked"
cmp -s "$out/check/THIRD-PARTY-NOTICES" THIRD-PARTY-NOTICES \
  || fail "THIRD-PARTY-NOTICES in the tar is not the committed one"
echo "agent-inbox sha256: $sha"
echo "THIRD-PARTY-NOTICES sha256: $(shasum -a 256 THIRD-PARTY-NOTICES | cut -d' ' -f1)"
echo "commit: $head"
