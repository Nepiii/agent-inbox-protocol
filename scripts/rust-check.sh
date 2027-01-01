#!/usr/bin/env bash
# Builds and tests the agent with the pinned, project-local toolchain: formatting, lints
# as errors, unit tests, and the relay tests against a local test relay on 127.0.0.1.
#
# It also shows what the tests ran on and what ran, so that a reviewer can judge the run
# from its log alone: the test process's user and group, the owner, group and mode of
# every directory above the stores the tests create, the SQLite linked into the agent,
# the test relay's version and checksum, and every test with its result, per suite. It
# fails if any test was ignored or filtered out, or if the library's unit tests or any
# test file under tests/ did not run or ran no test at all (for example because its
# required feature was not enabled, or its tests were compiled out). It prints no key,
# passphrase, token or message content: only names, versions, modes and results.
#
# What is shown is what ran: the build directory and the test relay are fixed here, not
# taken from the environment. With EXPECTED_HEAD set (the CI acceptance job sets it to
# the pull request's head), the checked-out commit must be exactly that one, with no
# tracked file modified.
#
# With RUST_CHECK_TARGET=x86_64-unknown-linux-musl (the static Linux build, #85; the
# release workflow's linux-musl job), the library, program and integration tests, the
# SQLite report and the release-program checks run on that target: its C parts compiled
# with musl-gcc (the musl-tools package), the final link the toolchain's own; built in the
# fresh private root the caller names in AIP_MUSL_TARGET_DIR (mktemp -d; the release
# workflow makes one per run). Formatting, lints and the doc tests (which check what
# compiles, whatever the target) stay on the host's own target.
#
# At the end, also after a failure, it fails if a program or helper that the tests started
# still runs (scripts/leftovers-check.py lists them).
#
# RUST_CHECK_PART splits the acceptance run in two, so that CI can run the halves as
# parallel jobs on the same exact commit: `tests` (formatting, lints, every test, the
# linked SQLite and the summary; not the release section) and `release` (with
# EXPECTED_HEAD only: the release build, its test-only scan, and the release binary
# through the pilot path and the bridge). Both check the commit, the sandbox and the
# relay as below. Unset, or `all`, runs everything, as before.
set -euo pipefail
part="${RUST_CHECK_PART:-all}"
case "$part" in
  all|tests) ;;
  release) [ -n "${EXPECTED_HEAD:-}" ] || { echo "RUST_CHECK_PART=release needs EXPECTED_HEAD (it is the acceptance run's release half)" >&2; exit 1; } ;;
  *) echo "RUST_CHECK_PART=$part is not a part of this check (all, tests or release)" >&2; exit 1 ;;
esac
cd "$(git rev-parse --show-toplevel)"
# No local build or test run on a nearly full shared disk (skipped in CI).
scripts/disk-guard.sh

echo "== part: $part"
echo "== checkout"
head="$(git rev-parse HEAD)"
modified="$(git status --porcelain --untracked-files=no | wc -l)"
echo "HEAD $head; tracked files modified: $modified"
if [ -n "${EXPECTED_HEAD:-}" ]; then
  [ "$head" = "$EXPECTED_HEAD" ] || { echo "HEAD is not the expected commit $EXPECTED_HEAD" >&2; exit 1; }
  [ "$modified" = 0 ] || { echo "tracked files are modified" >&2; exit 1; }
  echo "HEAD is the expected commit"
fi

# The test relay runs in a bubblewrap sandbox with no network (#47).
command -v bwrap >/dev/null \
  || { echo "bubblewrap (bwrap) is needed: the test relay runs in its sandbox (scripts/relay-sandbox.sh)" >&2; exit 1; }
echo "relay sandbox: $(bwrap --version)"

# The build directory and the relay the tests use, fixed.
case "${AGENT_INBOX_TEST_RELAY:-tuwunel}" in
  tuwunel) ;;
  *) echo "AGENT_INBOX_TEST_RELAY=${AGENT_INBOX_TEST_RELAY} is not the relay this check is for" >&2; exit 1 ;;
esac
export AGENT_INBOX_TEST_RELAY=tuwunel
unset CARGO_BUILD_TARGET_DIR
export CARGO_TARGET_DIR="$PWD/target"
echo "build directory: $CARGO_TARGET_DIR; test relay: $AGENT_INBOX_TEST_RELAY"

target_args=()
release_dir="$CARGO_TARGET_DIR/release"
case "${RUST_CHECK_TARGET:-}" in
  "") ;;
  x86_64-unknown-linux-musl)
    command -v musl-gcc >/dev/null || { echo "musl-gcc is needed for $RUST_CHECK_TARGET (the musl-tools package)" >&2; exit 1; }
    export CC_x86_64_unknown_linux_musl=musl-gcc  # the C parts; the final link is the toolchain's own
    target_args=(--target "$RUST_CHECK_TARGET")
    # A fresh, private, short build root for this target, given by the caller (the release
    # workflow makes one with mktemp -d for the whole musl test-and-package run and removes it
    # after): with --target, Cargo nests the tests' scratch directory one level deeper, and the
    # tests' Unix socket paths under a checkout's target/ would pass the 107-byte bound. The
    # same root for both scripts, so the program packaged is the one the tests ran.
    root="${AIP_MUSL_TARGET_DIR:-}"
    if [ -z "$root" ] || [ -L "$root" ] || [ ! -d "$root" ] || [ "${#root}" -gt 40 ] \
        || [ "$(stat -c %u "$root")" != "$(id -u)" ] || [ "$(stat -c %a "$root")" != 700 ]; then
      echo "AIP_MUSL_TARGET_DIR must name a fresh private build root: a real directory of this user's, mode 0700, at most 40 characters (mktemp -d)" >&2; exit 1
    fi
    export CARGO_TARGET_DIR="$root"
    echo "build directory for $RUST_CHECK_TARGET: $CARGO_TARGET_DIR"
    release_dir="$CARGO_TARGET_DIR/$RUST_CHECK_TARGET/release" ;;
  *) echo "RUST_CHECK_TARGET=$RUST_CHECK_TARGET is not a target this check supports" >&2; exit 1 ;;
esac

scripts/dev-toolchain.sh ${RUST_CHECK_TARGET:+"$RUST_CHECK_TARGET"}
scripts/test-relay.sh

echo "== runner"
echo "test process: uid $(id -u), gid $(id -g); $(uname -sm)"
echo "test target: ${RUST_CHECK_TARGET:-the host default}"
# Most of the relay tests' time is waiting, so twice as many run at once as this process has
# cores (its affinity; OMP_* would change what nproc says), but 16 at most: the test relay's
# forwarder takes 64 connections (scripts/relay-forward.py), and 16 tests have been seen to
# need 53 of them, 32 more than all. A value set by the caller stays.
cores="$(env -u OMP_NUM_THREADS -u OMP_THREAD_LIMIT nproc)"
if [ -n "${RUST_TEST_THREADS+set}" ]; then
  chosen="set by the caller"
else
  chosen="twice the cores, 16 at most"; RUST_TEST_THREADS=$((cores < 8 ? 2 * cores : 16))
fi
# Also an empty value is refused. The value itself is not printed.
[[ "$RUST_TEST_THREADS" =~ ^[1-9][0-9]{0,3}$ ]] \
  || { echo "RUST_TEST_THREADS is set, but not to a whole number from 1 to 9999" >&2; exit 1; }
export RUST_TEST_THREADS
echo "cores for this process: $cores; tests at once: $RUST_TEST_THREADS ($chosen)"
scripts/cargo.sh --version
echo "== directories above the test stores (owner:group mode path)"
scratch="$CARGO_TARGET_DIR${RUST_CHECK_TARGET:+/$RUST_CHECK_TARGET}/tmp"  # CARGO_TARGET_TMPDIR
mkdir -p "$scratch"
dir="$(cd "$scratch" && pwd -P)"
while :; do
  stat -c '%U(%u):%G(%g) %a %n' "$dir"
  [ "$dir" = "/" ] && break
  dir="$(dirname "$dir")"
done
echo "== test relay"
.relay/tuwunel/tuwunel --version
echo "binary sha256: $(sha256sum .relay/tuwunel/tuwunel | cut -d' ' -f1)"
echo "install record (version, pinned sha256 of the release asset): $(cat .relay/tuwunel/VERSION)"

status=0
log="$(mktemp)"
# However this ends, no program or helper of the tests may still run (it would go on asking its
# relay's port, which another program may have by then).
# shellcheck disable=SC2329  # run by the trap
finish() {
  local code=$?
  rm -f "$log" "$log.release"
  echo "== leftovers"
  python3 -I scripts/leftovers-check.py "$CARGO_TARGET_DIR" || code=1
  exit "$code"
}
trap finish EXIT
if [ "$part" != release ]; then
echo "== format and lints"
scripts/cargo.sh fmt --check
# The normal build: no test-only API. Its doc tests include two that must NOT compile
# (a reply sent outside the release gate; a reply permit made outside the gate).
scripts/cargo.sh clippy --locked -- -D warnings
# Everything else, with the transport tests' general send enabled.
scripts/cargo.sh clippy --locked --all-targets --features test-support -- -D warnings

echo "== tests"
set +e
scripts/cargo.sh test --locked --doc 2>&1 | tee "$log"
doc_status="${PIPESTATUS[0]}"
scripts/cargo.sh test --locked --no-fail-fast --features test-support "${target_args[@]}" --lib --bins --tests 2>&1 | tee -a "$log"
status="${PIPESTATUS[0]}"
set -e
[ "$doc_status" = 0 ] || status="$doc_status"

echo "== linked SQLite"
scripts/cargo.sh test --locked --features test-support "${target_args[@]}" --test sqlite_version -- --nocapture 2>/dev/null \
  | grep -E '^linked SQLite ' || { echo "the linked SQLite version was not reported" >&2; exit 1; }
fi

# In the acceptance run: the program as shipped (release build, default features) has
# none of the test-only entry points; the test build that uses one does (control).
if [ -n "${EXPECTED_HEAD:-}" ] && [ "$part" != tests ]; then
  echo "== release build"
  scripts/cargo.sh build --locked --release "${target_args[@]}" --bin agent-inbox
  control="$(scripts/cargo.sh test --locked --features test-support "${target_args[@]}" --test cli --no-run --message-format=json 2>/dev/null \
    | python3 -I -c 'import json, sys
for line in sys.stdin:
    try:
        m = json.loads(line)
    except ValueError:
        continue
    if m.get("reason") == "compiler-artifact" and m.get("executable") and m["target"]["name"] == "cli":
        print(m["executable"])')"
  scripts/test-only-scan.sh "$release_dir/agent-inbox" "$control"

  # The pilot path through that same release binary, as separate processes, with the
  # relay started by scripts/dev-relay.sh (tests/cli_binary.rs).
  echo "== the release binary through the pilot path"
  release="$release_dir/agent-inbox"
  echo "binary: $release, sha256 $(sha256sum "$release" | cut -d' ' -f1)"
  AGENT_INBOX_BIN="$release" scripts/cargo.sh test --locked --features test-support --test cli_binary 2>&1 \
    | tee "$log.release" | grep -E '^test |^test result' \
    || { cat "$log.release" >&2; echo "the release binary failed the pilot path" >&2; exit 1; }
  # Every test of the file ran and passed (the pilot path and the agent path), and
  # none was ignored or filtered out.
  expected="$(grep -c '^#\[test\]' tests/cli_binary.rs)"
  [ "$expected" -ge 2 ] || { echo "tests/cli_binary.rs lost a test" >&2; exit 1; }
  scripts/release-summary-check.sh "$log.release" "$expected" \
    || { cat "$log.release" >&2; echo "the release binary failed the pilot path" >&2; exit 1; }

  # The agent's side through that same release binary's bridge (#68): end to end with the
  # real owner loop, and refusing an endpoint of another account. Each test runs exactly.
  echo "== the release binary's bridge"
  scripts/bridge-release-check.sh "$release"
fi

if [ "$part" = release ]; then
  echo "== part release: done (its tests and summary are the tests part's)"
  exit 0
fi
echo "== summary"
python3 -I - "$log" <<'PY'
import pathlib, re, sys
text = pathlib.Path(sys.argv[1]).read_text(errors="replace")
suite, rows, bad = None, [], []
for line in text.splitlines():
    running = re.match(r"\s+Running (unittests \S+|\S+)", line)
    if running:
        suite = running.group(1)
        continue
    if line.strip().startswith("Doc-tests"):
        suite = "doc tests"
        continue
    result = re.match(r"test result: (\w+)\. (\d+) passed; (\d+) failed; (\d+) ignored; \d+ measured; (\d+) filtered out", line)
    if result and suite:
        state, passed, failed, ignored, filtered = result.groups()
        rows.append((suite, int(passed), int(failed), int(ignored), int(filtered)))
        if int(ignored) or int(filtered):
            bad.append(f"{suite}: {ignored} ignored, {filtered} filtered out")
        suite = None
for suite, passed, failed, ignored, filtered in rows:
    print(f"{suite}: {passed} passed, {failed} failed, {ignored} ignored, {filtered} filtered out")
# Every required suite must have run and run at least one test: the library's unit
# tests and each file under tests/. Doc tests and the unit tests of a binary may be
# empty.
counts = {}
for s, passed, failed, *_ in rows:
    counts[s] = counts.get(s, 0) + passed + failed
# tests/soak.rs is built only with the `soak` feature and runs for minutes: scripts/soak.sh
# runs it (CI: on pushes to main and daily), not this check.
optional = {"tests/soak.rs"}
required = ["unittests src/lib.rs"] + sorted(
    f"tests/{p.name}" for p in pathlib.Path("tests").glob("*.rs")
    if f"tests/{p.name}" not in optional
)
for name in required:
    if name not in counts:
        bad.append(f"{name}: did not run")
    elif counts[name] == 0:
        bad.append(f"{name}: ran no test")
for problem in bad:
    print(f"FAILED: {problem}", file=sys.stderr)
sys.exit(1 if bad else 0)
PY
exit "$status"
