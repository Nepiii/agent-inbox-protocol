#!/usr/bin/env bash
# Self-test of the installer's token placement (install_token in
# scripts/github-app-broker-install.sh): a fresh file is installed private and exact, and every
# other state is refused with the target left as it was and the token never printed. Runs as
# any user, in a throwaway directory, with that user as the owner; it installs nothing.
set -euo pipefail
here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd -P)"
# shellcheck source=scripts/github-app-broker-install.sh
. "$here/github-app-broker-install.sh"
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
me="$(id -un)"
token="synthetic.Token-for_the_self-test.$RANDOM$RANDOM"
fail=0

bad() { echo "broker install self-test: $*" >&2; fail=1; }

# A fresh state directory: $work/s/state (mode 0700) inside $work/s.
fresh() { rm -rf "$work/s"; mkdir -p "$work/s/state"; chmod 0700 "$work/s/state"; }

# run WANT_EXIT DIR APP TOKEN: calls install_token and checks its status, that it printed no
# token, and that it left no staging directory behind.
run() {
  local want="$1" got=0
  ( install_token "$2" "$3" "$4" "$me" ) > "$work/out" 2>&1 || got=$?
  [ "$got" = "$want" ] || { bad "install_token $3 gave $got, wanted $want:"; cat "$work/out" >&2; }
  if [ -n "$4" ] && grep -qF -- "$4" "$work/out"; then bad "the token was printed"; fi
  if compgen -G "$work/s/.aip-token.*" > /dev/null; then bad "a staging directory was left behind"; fi
}

# A fresh install: one private regular file, exactly the token and a newline.
fresh
run 0 "$work/s/state" agents "$token"
t="$work/s/state/infisical-token-agents"
[ "$(stat -c '%F|%h|%U|%a' "$t")" = "regular file|1|$me|600" ] || bad "fresh install: $(stat -c '%F|%h|%U|%a' "$t")"
[ "$(cat "$t")" = "$token" ] && [ "$(wc -c < "$t")" = "$(( ${#token} + 1 ))" ] || bad "fresh install: wrong content"
[ "$(ls -A "$work/s/state")" = infisical-token-agents ] || bad "fresh install: other files in the directory"

# An existing file is left exactly as it was.
fresh
printf 'old-value\n' > "$work/s/state/infisical-token-review"
before="$(stat -c '%i|%a|%s' "$work/s/state/infisical-token-review")"
run 1 "$work/s/state" review "$token"
[ "$(cat "$work/s/state/infisical-token-review")" = old-value ] \
  && [ "$(stat -c '%i|%a|%s' "$work/s/state/infisical-token-review")" = "$before" ] || bad "existing file was changed"

# A link at the target, to an existing file or to nothing, is not followed.
fresh
printf 'outside\n' > "$work/outside"
ln -s "$work/outside" "$work/s/state/infisical-token-agents"
run 1 "$work/s/state" agents "$token"
[ "$(cat "$work/outside")" = outside ] && [ -L "$work/s/state/infisical-token-agents" ] || bad "link target was followed"
fresh
ln -s "$work/nothing-here" "$work/s/state/infisical-token-agents"
run 1 "$work/s/state" agents "$token"
[ ! -e "$work/nothing-here" ] && [ -L "$work/s/state/infisical-token-agents" ] || bad "dangling link was followed"
rm -f "$work/outside"

# A malformed token or App name writes nothing.
for t in "short.token" "has a space in it, twenty+ chars" "line1-twenty-characters
line2" ""; do
  fresh
  run 2 "$work/s/state" agents "$t"
  [ -z "$(ls -A "$work/s/state")" ] || bad "malformed token wrote something"
done
fresh
run 2 "$work/s/state" other "$token"
[ -z "$(ls -A "$work/s/state")" ] || bad "unknown App wrote something"

# The directory: not 0700, a link to a good directory, or missing.
fresh
chmod 0750 "$work/s/state"
run 1 "$work/s/state" agents "$token"
[ -z "$(ls -A "$work/s/state")" ] || bad "group-readable directory got a file"
fresh
ln -s "$work/s/state" "$work/s/link"
run 1 "$work/s/link" agents "$token"
[ -z "$(ls -A "$work/s/state")" ] || bad "directory link was followed"
fresh
run 1 "$work/s/missing" agents "$token"

# Something appears at the target after the early check, just before publishing: a file or a
# link. The exclusive link refuses it; what appeared is left exactly as it was.
# (install_token calls before_publish; these redefinitions replace the script's empty one.)
fresh
# shellcheck disable=SC2329
before_publish() { printf 'raced\n' > "$1"; }
run 1 "$work/s/state" agents "$token"
grep -qF "refused: something appeared" "$work/out" || bad "late file: not reported as a refusal"
[ "$(cat "$work/s/state/infisical-token-agents")" = raced ] || bad "late file was changed"
fresh
printf 'outside\n' > "$work/outside"
# shellcheck disable=SC2329
before_publish() { ln -s "$work/outside" "$1"; }
run 1 "$work/s/state" agents "$token"
[ "$(cat "$work/outside")" = outside ] && [ -L "$work/s/state/infisical-token-agents" ] || bad "late link was followed or replaced"
rm -f "$work/outside"
# shellcheck disable=SC2329
before_publish() { :; }

# The --token path itself (token_mode), on a pseudo-terminal with shell tracing switched on
# beforehand: the prompt appears, the token is not echoed or traced anywhere in what the
# terminal shows, and the file holds it. Not covered here: main's root and program checks and
# the real /var/lib/aip-github, which need root.
fresh
python3 -I - "$here/github-app-broker-install.sh" "$work/s/state" "$me" "$token" > "$work/pty" 2>&1 <<'PY' || bad "terminal path: $(cat "$work/pty")"
import os, pty, sys, termios, time
script, state, owner, token = sys.argv[1:]
pid, fd = pty.fork()
if pid == 0:
    os.execv("/bin/bash", ["bash", "-c", '. "$1"; set -x; token_mode "$2" agents "$3"', "bash", script, state, owner])
seen, deadline = b"", time.monotonic() + 60
def more():
    global seen
    try:
        chunk = os.read(fd, 4096)
    except OSError:
        return False
    seen += chunk
    return bool(chunk)
# Wait for the prompt, then for the terminal's echo to be off, before typing.
while b"(not shown): " not in seen:
    assert time.monotonic() < deadline and more(), "no prompt: %r" % seen
while termios.tcgetattr(fd)[3] & termios.ECHO:
    assert time.monotonic() < deadline, "echo never went off"
    time.sleep(0.01)
os.write(fd, token.encode() + b"\n")
while more():
    pass
status = os.waitstatus_to_exitcode(os.waitpid(pid, 0)[1])
assert status == 0, "exit %d: %r" % (status, seen)
assert token.encode() not in seen, "the token appeared on the terminal"
assert b"installed: " in seen, seen
PY
[ "$(cat "$work/s/state/infisical-token-agents" 2>/dev/null)" = "$token" ] || bad "terminal path: wrong or missing file"

# Both Apps, one after the other, in the same directory.
fresh
run 0 "$work/s/state" agents "$token"
run 0 "$work/s/state" review "$token-2"
[ "$(cat "$work/s/state/infisical-token-review")" = "$token-2" ] || bad "second App's token wrong"

[ "$fail" = 0 ] && echo "broker install self-test: all cases behave as expected"
exit "$fail"
