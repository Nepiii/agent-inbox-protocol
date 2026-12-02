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
set -euo pipefail
cd "$(git rev-parse --show-toplevel)"
# No local build or test run on a nearly full shared disk (skipped in CI).
scripts/disk-guard.sh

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

scripts/dev-toolchain.sh
scripts/test-relay.sh

echo "== runner"
echo "test process: uid $(id -u), gid $(id -g); $(uname -sm)"
scripts/cargo.sh --version
echo "== directories above the test stores (owner:group mode path)"
scratch="$CARGO_TARGET_DIR/tmp"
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

echo "== format and lints"
scripts/cargo.sh fmt --check
# The normal build: no test-only API. Its doc tests include two that must NOT compile
# (a reply sent outside the release gate; a reply permit made outside the gate).
scripts/cargo.sh clippy --locked -- -D warnings
# Everything else, with the transport tests' general send enabled.
scripts/cargo.sh clippy --locked --all-targets --features test-support -- -D warnings

echo "== tests"
log="$(mktemp)"
trap 'rm -f "$log" "$log.release"' EXIT
set +e
scripts/cargo.sh test --locked --doc 2>&1 | tee "$log"
doc_status="${PIPESTATUS[0]}"
scripts/cargo.sh test --locked --no-fail-fast --features test-support --lib --bins --tests 2>&1 | tee -a "$log"
status="${PIPESTATUS[0]}"
set -e
[ "$doc_status" = 0 ] || status="$doc_status"

echo "== linked SQLite"
scripts/cargo.sh test --locked --features test-support --test sqlite_version -- --nocapture 2>/dev/null \
  | grep -E '^linked SQLite ' || { echo "the linked SQLite version was not reported" >&2; exit 1; }

# In the acceptance run: the program as shipped (release build, default features) has
# none of the test-only entry points; the test build that uses one does (control).
if [ -n "${EXPECTED_HEAD:-}" ]; then
  echo "== release build"
  scripts/cargo.sh build --locked --release --bin agent-inbox
  test_only='run_observed|send_unguarded|stage_unsupported|plant_stored_ciphertext|stored_ciphertext_in|serve_with_write_barrier'
  found="$(nm -C "$CARGO_TARGET_DIR/release/agent-inbox" | grep -cE "$test_only" || true)"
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
  [ "$found" = 0 ] || { echo "the release binary contains test-only code" >&2; exit 1; }
  [ "$in_test" -gt 0 ] || { echo "the control found no test-only symbol: the check cannot see them" >&2; exit 1; }

  # The pilot path through that same release binary, as separate processes, with the
  # relay started by scripts/dev-relay.sh (tests/cli_binary.rs).
  echo "== the release binary through the pilot path"
  release="$CARGO_TARGET_DIR/release/agent-inbox"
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
required = ["unittests src/lib.rs"] + sorted(
    f"tests/{p.name}" for p in pathlib.Path("tests").glob("*.rs")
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
