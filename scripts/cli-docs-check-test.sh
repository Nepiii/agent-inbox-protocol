#!/usr/bin/env bash
# Self-test of scripts/cli-docs-check.py: the real docs pass against the real program's
# `--help --json`, and each kind of drift, in the docs or in the program, fails with its own
# message. Works on copies; the repository is not changed.
#
# Usage: cli-docs-check-test.sh HELP_JSON
set -euo pipefail
cd "$(git rev-parse --show-toplevel)"
help="$(realpath "$1")"
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
fail=0

# Copies the checked docs and the help JSON, applies one Python edit (with doc(name, old,
# new) for a docs file and prog(f) for the help JSON), runs the check and expects the given
# exit status and message.
run() {
  local want_exit="$1" want_msg="$2" edit="$3" got_exit=0
  rm -rf "$work/c" && mkdir -p "$work/c/docs/guide"
  cp docs/cli.md "$work/c/docs/"
  cp docs/guide/quickstart.md docs/guide/agent-quickstart.md "$work/c/docs/guide/"
  cp "$help" "$work/c/help.json"
  (cd "$work/c" && python3 -I -c "import json
def doc(name, old, new):
    text = open(name).read()
    assert text.count(old) >= 1, (name, old)
    open(name, 'w').write(text.replace(old, new, 1))
def prog(f):
    d = json.load(open('help.json')); f(d); json.dump(d, open('help.json', 'w'))
$edit")
  python3 -I scripts/cli-docs-check.py "$work/c/help.json" "$work/c" > "$work/out" 2>&1 || got_exit=$?
  if [ "$got_exit" != "$want_exit" ] || ! grep -qF -- "$want_msg" "$work/out"; then
    echo "cli docs self-test: expected exit $want_exit and '$want_msg', got exit $got_exit:" >&2
    cat "$work/out" >&2
    fail=1
  fi
}

C=docs/cli.md
Q=docs/guide/quickstart.md
run 0 "documented exactly" "pass"
# Documented things the program does not have.
run 1 "has no option --hours" "doc('$C', 'pair invite [--minutes <n>]', 'pair invite [--hours <n>]')"
run 1 "no command 'pair revoke'" "doc('$C', 'pair confirm   ', 'pair revoke    ')"
run 1 "takes no --dir" "doc('$C', 'agent-inbox bridge --socket', 'agent-inbox --dir <d> bridge --socket')"
run 1 "needs --dir" "doc('$Q', '--dir <dir-a> init', 'init')"
run 1 "'run' has no option --json" "doc('$C', 'run [--agent-endpoint <dir>]', 'run [--agent-endpoint <dir>] [--json]')"
run 1 "run has no command 'unpair'" "doc('$C', '| \`quit\` |', '| \`unpair <peer>\` | x |\n| \`quit\` |')"
run 1 "documented with ['<n>']" "doc('$C', '| \`approve <n> <revision>\` |', '| \`approve <n>\` |')"
run 1 "exit code 5 is documented but the program has none" "doc('$C', '4 the', '5 the')"
run 1 "fields documented" "doc('$C', '\`pair confirm\` gives \`pairing\`', '\`pair confirm\` gives \`peer\`')"
run 1 "is not an environment variable of the program" "doc('$C', 'AGENT_INBOX_STORE_PASSPHRASE', 'AGENT_INBOX_PASSPHRASE')"
# Real things the reference does not document.
run 1 "the option --force of 'init' is not documented" \
  "prog(lambda d: d['commands'][0]['options'].append({'flag': '--force', 'required': False}))"
run 1 "the command 'pair list' is not documented" \
  "prog(lambda d: d['commands'].append(dict(d['commands'][1], path=['pair', 'list'], options=[])))"
run 1 "the run command 'mute' is not in the table" \
  "prog(lambda d: d['runCommands'].append({'name': 'mute', 'args': [], 'stdin': None, 'about': 'x'}))"
run 1 "exit code 6 is not documented" "prog(lambda d: d['exitCodes'].append({'code': 6, 'about': 'x'}))"
run 1 "AGENT_INBOX_RELAY_TOKEN is not documented" "prog(lambda d: d['environment'].append('AGENT_INBOX_RELAY_TOKEN'))"
run 1 "--quiet is not documented" "prog(lambda d: d['modes'].append({'flag': '--quiet', 'about': 'x'}))"
run 1 "the program gives ['pairing', 'peer']" "prog(lambda d: d['commands'][3]['json']['ok'].append('peer'))"
run 2 "no usable --help --json" "prog(lambda d: d.pop('runCommands'))"
run 2 "the docs describe the Linux program" "prog(lambda d: d.update(platform='macos'))"

[ "$fail" = 0 ] && echo "cli docs self-test: all cases behave as expected"
exit "$fail"
