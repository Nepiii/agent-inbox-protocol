#!/usr/bin/env bash
# Builds and tests the agent with the pinned, project-local toolchain: formatting, lints
# as errors, unit tests, and the relay tests against a local test relay on 127.0.0.1.
#
# It also shows what the tests ran on and what ran, so that a reviewer can judge the run
# from its log alone: the test process's user and group, the owner, group and mode of
# every directory above the stores the tests create, the SQLite linked into the agent,
# the test relay's version and checksum, and every test with its result, per suite. It
# fails if any test was ignored or filtered out, or if any test file under tests/ did
# not run at all (for example because its required feature was not enabled). It prints
# no key, passphrase, token or message content: only names, versions, modes and results.
set -euo pipefail
cd "$(git rev-parse --show-toplevel)"
scripts/dev-toolchain.sh
scripts/test-relay.sh

echo "== runner"
echo "test process: uid $(id -u), gid $(id -g); $(uname -sm)"
scripts/cargo.sh --version
echo "== directories above the test stores (owner:group mode path)"
scratch="target/tmp"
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
scripts/cargo.sh clippy --locked --all-targets -- -D warnings

echo "== tests"
log="$(mktemp)"
trap 'rm -f "$log"' EXIT
set +e
scripts/cargo.sh test --locked --no-fail-fast 2>&1 | tee "$log"
status="${PIPESTATUS[0]}"
set -e

echo "== linked SQLite"
scripts/cargo.sh test --locked --test sqlite_version -- --nocapture 2>/dev/null \
  | grep -E '^linked SQLite ' || { echo "the linked SQLite version was not reported" >&2; exit 1; }

echo "== summary"
python3 -I - "$log" <<'PY'
import pathlib, re, sys
text = pathlib.Path(sys.argv[1]).read_text(errors="replace")
suite, rows, bad = None, [], []
for line in text.splitlines():
    running = re.match(r"\s+Running (\S+)", line)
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
ran = {pathlib.Path(s).name for s, *_ in rows if s.startswith("tests/")}
expected = {p.name for p in pathlib.Path("tests").glob("*.rs")}
for missing in sorted(expected - ran):
    bad.append(f"tests/{missing}: did not run")
if not any(s.startswith("unittests") for s, *_ in rows):
    bad.append("the unit tests did not run")
for problem in bad:
    print(f"FAILED: {problem}", file=sys.stderr)
sys.exit(1 if bad else 0)
PY
exit "$status"
