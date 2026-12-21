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
# release, the bundled SQLite's version, the secret prompt on a real terminal, and the
# answerer's closed box (Decision 017, layer 2: Seatbelt; the test-support build runs it on
# the runner's major version only, so these tests fail on purpose elsewhere, and the
# release program built here runs it on no Mac until a version and build are cleared). Then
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

# The answerer's box runs only on the macOS major versions validated natively
# (VALIDATED_MAJORS in src/answerer/launch_macos.rs, Decision 017); its tests fail on purpose
# on any other. A runner image that moves to another major stops here, with the cause,
# rather than as a bare test failure further on.
echo "== macOS version for the answerer's box"
found="$(sw_vers -productVersion)"
list_file=src/answerer/launch_macos.rs
[ -f "$list_file" ] || fail "$list_file is missing, so the validated macOS versions cannot be read"
validated="$(sed -n 's/^pub const VALIDATED_MAJORS: \[u32; [0-9]*\] = \[\(.*\)\];$/\1/p' \
  "$list_file" | tr -d ' ' || true)"
printf '%s' "$validated" | grep -Eq '^[0-9]+(,[0-9]+)*$' \
  || fail "VALIDATED_MAJORS in $list_file could not be read as a list of major versions ('$validated')"
echo "macOS $found; validated majors: $validated"
case ",$validated," in
  *",${found%%.*},"*) ;;
  *) fail "answerer box: macOS $found is not validated (validated: $validated); validate it natively and add it, see Decision 017" ;;
esac

# The advertised deployment target: the oldest macOS the program is built for. The tests
# here run on the runner's own macOS (printed above), not on that oldest version.
export MACOSX_DEPLOYMENT_TARGET=14.0

echo "== toolchain"
scripts/dev-toolchain.sh

# Every suite listed runs, and runs tests: nine suites (the library and eight test files),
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
scripts/cargo.sh test --locked --features test-support --lib --test owner --test endpoint --test inbox --test release --test cli_prompt --test self_install --test answerer --test answerer_box 2>&1 \
  | tee "$suites"
results="$(grep -E '^test result: ' "$suites" || true)"
[ "$(printf '%s\n' "$results" | grep -c '^test result: ok\. [1-9][0-9]* passed; 0 failed; 0 ignored; 0 measured; 0 filtered out')" = 9 ] \
  && [ "$(printf '%s\n' "$results" | grep -c .)" = 9 ] \
  || fail "not all nine suites ran tests with none ignored or filtered out"
scripts/cargo.sh test --locked --features test-support --test sqlite_version -- --nocapture 2>/dev/null \
  | grep -E '^linked SQLite ' || fail "the linked SQLite version was not reported"
# The answerer box's socket boundary on this Mac (Decision 017, macOS): each socket probe's
# attempts and errors, the inbox's own delivery checks, the Unix bind in the scratch and the
# descriptor limit, as the tests print them (they passed above; printed here for the log).
echo "== the answerer box's socket boundary, as printed"
scripts/cargo.sh test --locked --features test-support --lib --test answerer_box -- --nocapture \
  --test-threads=1 the_profile_denies_every_socket_family each_socket_probe_fails \
  an_arrival_at_a_peer no_unix_socket_can_be_bound the_answerers_descriptors_are_bounded \
  no_network_and_no_socket 2>target/macos-socket-stderr.txt \
  | grep -E '^MACOS-' | tee target/macos-socket-lines.txt || true
# Each expected line, not merely some: a test that stops printing its line fails here.
socket_lines=target/macos-socket-lines.txt
need() {
  grep -qE "$1" "$socket_lines" && return
  tail -n 40 target/macos-socket-stderr.txt >&2 || true
  fail "the socket boundary's line was not printed: $1"
}
need '^MACOS-PROFILE-SOCKET confined SOCKETS-MADE '
need '^MACOS-PROFILE-SOCKET unconfined SOCKETS-MADE '
for probe in unix-stream inet-stream inet6-stream unix-datagram inet-datagram inet6-datagram; do
  need "^MACOS-PROFILE-SOCKET confined .*${probe}/"
  need "^MACOS-PROFILE-SOCKET unconfined .*${probe}/.* NOT-HELD\$"
  need "^MACOS-PROFILE-SOCKET arrival ${probe}=nothing\$"
  need "^MACOS-PROFILE-SOCKET control ${probe}=passed\$"
  need "^MACOS-SOCKET-PROBE ${probe}/"
  need "^MACOS-SOCKET-ARRIVAL ${probe}: BoxNotHolding"
done
need '^MACOS-UNIX-BIND-SCRATCH confined: '
need '^MACOS-UNIX-BIND-SCRATCH unconfined: '
need '^MACOS-FD-LIMIT limit 32: '
need '^MACOS-FD-LIMIT limit 16: '
need '^MACOS-SOCKET-CREATE under Seatbelt: '
! grep -E '^MACOS-PROFILE-SOCKET confined .* NOT-HELD$' "$socket_lines" \
  || fail "a socket probe got through under the profile (lines above)"
! grep -E '^MACOS-SOCKET-PROBE .* NOT-HELD$' "$socket_lines" \
  || fail "a socket probe got through in the box (lines above)"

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

# The one-command installer (Decision 016) on this Mac, with the program just checked: a
# synthetic release made from this very tar (the same bytes for the four names), composed by
# scripts/install-compose.py, and the composer's own Mac command run under zsh, as a person
# pastes it. Only /usr/bin and /bin are on PATH (no GitHub CLI, no developer tools beyond the
# system's), with a curl stand-in that serves the composed files from disk (no network). HOME is
# a fresh private folder under this account's real home, so the installer's trusted-chain check
# meets this machine's real /Users folder and its ACL. Checked: the success lines and the
# reopen path; a second paste refused [destination-exists]; a wrong program pin refused before
# the program runs [member-digest]; a home inside a folder anyone may write to refused before
# any download [staging].
echo "== installer"
inst="$(mktemp -d "$HOME/aip-installer-check.XXXXXX")"
trap 'rm -rf "$inst"' EXIT
chmod 700 "$inst"
mkdir -m 700 "$inst/archives" "$inst/site" "$inst/fake"
for p in macos-arm64 linux-x86_64 linux-aarch64 linux-x86_64-musl; do
  cp "$out/agent-inbox-macos-arm64.tar" "$inst/archives/agent-inbox-v9.9.9-$p.tar"
done
( cd "$inst/archives" && for f in agent-inbox-v9.9.9-*.tar; do shasum -a 256 "$f"; done ) > "$inst/receipts"
python3 -I scripts/install-compose.py v9.9.9 "$head" "$inst/receipts" "$inst/archives" \
  "$inst/site/install-v9.9.9" > "$inst/composed" || fail "the installer could not be composed"
cp "$inst/archives/"*.tar "$inst/site/"
mac_command="$(sed -n 's/^command Mac: //p' "$inst/composed")"
[ -n "$mac_command" ] || fail "the composer printed no Mac command"
cat > "$inst/fake/curl" <<FAKE
#!/bin/sh
out=''; url=''
while [ \$# -gt 0 ]; do case "\$1" in -o) out=\$2; shift 2;; --proto|--proto-redir) shift 2;; -*) shift;; *) url=\$1; shift;; esac; done
f="$inst/site/\${url##*/}"; [ -f "\$f" ] || exit 22
case "\$f" in *.tar) if [ -n "\${SLOW_CURL-}" ]; then : > "$inst/download-started"; sleep 60; fi ;; esac
if [ -n "\$out" ]; then cp "\$f" "\$out"; else cat "\$f"; fi
FAKE
chmod 755 "$inst/fake/curl"
paste_as() { # paste_as <home> <command> [SLOW_CURL=1]: the line a person pastes, in zsh, then PATH
  env -i HOME="$1" PATH="$inst/fake:/usr/bin:/bin" TERM=dumb LANG=en_US.UTF-8 ${3:+"$3"} \
    /bin/zsh -f -c "$2 && echo \"PATH-NOW=\$PATH\""
}
has() { grep -q -- "$2" <<<"$1"; }        # has <text> <pattern>
last_ends() { [[ "$(tail -n 1 <<<"$1")" == *"$2" ]]; }
home="$inst/sam"
mkdir -m 700 "$home"
result="$(paste_as "$home" "$mac_command")" || fail "the pasted command failed: $result"
echo "$result"
grep -qx 'Installed.' <<<"$result" || fail "no 'Installed.' line"
grep -qxF "  $home/aip/agent-inbox" <<<"$result" || fail "no reopen line"
grep -qF "PATH-NOW=$home/aip:" <<<"$result" || fail "PATH not set after success"
[ "$("$home/aip/agent-inbox" --help 2>&1 | head -1)" = "Usage: agent-inbox setup" ] \
  || fail "the installed program does not answer by its full path"
[ "$(ls -A "$home")" = aip ] || fail "the install left something else in the home folder"
again="$(paste_as "$home" "$mac_command" 2>&1)" && fail "a second paste succeeded"
last_ends "$again" '[destination-exists]' || fail "second paste: $again"
sed -E "s/^(SHA256_[A-Z0-9_]+_PROGRAM)='[0-9a-f]{64}'$/\1='$(printf 'ab%.0s' $(seq 32))'/" \
  "$inst/site/install-v9.9.9" > "$inst/edited"
grep -q "^SHA256_MACOS_ARM64_PROGRAM='abab" "$inst/edited" || fail "the program pin was not edited"
home2="$inst/sam2"
mkdir -m 700 "$home2"
bad="$(env -i HOME="$home2" PATH="$inst/fake:/usr/bin:/bin" LANG=en_US.UTF-8 /bin/sh "$inst/edited" 2>&1)" \
  && fail "a wrong program pin installed"
last_ends "$bad" '[member-digest]' || fail "wrong pin: $bad"
[ ! -e "$home2/aip" ] || fail "a wrong program pin left ~/aip"
mkdir -m 777 "$inst/open"
chmod 777 "$inst/open"
mkdir -m 700 "$inst/open/sam"
unsafe="$(paste_as "$inst/open/sam" "$mac_command" 2>&1)" && fail "a home under a 777 folder installed"
last_ends "$unsafe" '[staging]' || fail "unsafe home: $unsafe"
# An interrupt, as Control-C sends it to the whole foreground job: the pasted command in a
# process group of its own (perl's setpgrp; macOS has no setsid), with SIGINT's default
# restored first (a background command of a script starts with SIGINT ignored, and an ignored
# signal stays ignored across exec), SIGINT to that group once the archive's download has
# started. Nothing may be left: no ~/aip, no staging folder.
home3="$inst/sam3"
mkdir -m 700 "$home3"
perl -e '$SIG{INT} = "DEFAULT"; setpgrp(0, 0); exec @ARGV' env -i HOME="$home3" PATH="$inst/fake:/usr/bin:/bin" \
  LANG=en_US.UTF-8 SLOW_CURL=1 /bin/zsh -f -c "$mac_command" > "$inst/interrupted.out" 2>&1 &
pid=$!
for _ in $(seq 100); do [ -e "$inst/download-started" ] && break; sleep 0.2; done
[ -e "$inst/download-started" ] || fail "the interrupted install never reached its download"
kill -INT -- "-$pid"
wait "$pid" && fail "an interrupted install exited 0"
sleep 1
[ -z "$(ls -A "$home3")" ] || fail "an interrupted install left: $(ls -A "$home3")"
echo "installer: installs, reopens, refuses a second paste, a wrong pin and an unsafe home;"
echo "installer: an interrupt during the download leaves nothing"
