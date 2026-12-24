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
  mkdir -p "$work/c/docs/spec/v0.1"
  cp docs/spec/v0.1/usage-codes.json "$work/c/docs/spec/v0.1/"
  cp "$help" "$work/c/help.json"
  (cd "$work/c" && python3 -I -c "import json
def doc(name, old, new):
    text = open(name).read()
    assert text.count(old) >= 1, (name, old)
    open(name, 'w').write(text.replace(old, new, 1))
def prog(f):
    d = json.load(open('help.json')); f(d); json.dump(d, open('help.json', 'w'))
B = chr(96)
def code(s):
    return B + s + B
def add(text):
    doc('docs/cli.md', '## Secrets', text + '\n\n## Secrets')
def run_json():
    # A synthetic run --json, replacing whatever the real program has; the real docs' own
    # declarations for run (once the program has them) are taken out, so the case holds
    # before and after the program gains them.
    import re
    text = open('docs/cli.md').read()
    text = re.sub(B + r'(?:run --json|held|rules|peers|grants)' + B + r' gives (?:' + B + r'\w+' + B
                  + r'(?:,\s+|\s+and\s+)?)+', '', text)
    text = re.sub(B + r'\{[^' + B + r']*\}' + B,
                  lambda m: '' if '\"id\"' in m.group() or '\"warning\"' in m.group() else m.group(), text)
    open('docs/cli.md', 'w').write(text)
    prog(lambda d: [c.update(json={'ok': ['type', 'items', 'id'], 'error': ['error', 'exit', 'code'],
        'requestError': ['type', 'error', 'id'],
        'listings': {'held': ['pairing', 'requestId'], 'peers': ['pairing', 'state']}}, modes=True)
        for c in d['commands'] if c['path'] == ['run']])
def run_json_doc(peers=('pairing', 'state')):
    doc('docs/cli.md', '## Secrets', code('run --json') + ' gives ' + code('type') + ', ' + code('items')
        + ' and ' + code('id') + '; ' + code('held') + ' gives ' + code('pairing') + ' and '
        + code('requestId') + '; ' + code('peers') + ' gives ' + ' and '.join(map(code, peers))
        + '. A refused request: ' + code('{\"type\": ..., \"error\": ..., \"id\": ...}') + '.\n\n## Secrets')
$edit")
  python3 -I scripts/cli-docs-check.py "$work/c/help.json" "$work/c" > "$work/out" 2>&1 || got_exit=$?
  if [ "$got_exit" != "$want_exit" ] || ! grep -qF -- "$want_msg" "$work/out"; then
    echo "cli docs self-test: expected exit $want_exit and '$want_msg', got exit $got_exit:" >&2
    cat "$work/out" >&2
    fail=1
  fi
}

C=docs/cli.md
run 0 "documented exactly" "pass"
# Documented things the program does not have.
run 1 "has no option --hours" "doc('$C', 'pair invite [--minutes <n>]', 'pair invite [--hours <n>]')"
run 1 "no command 'pair revoke'" "doc('$C', 'pair confirm [<file>]  ', 'pair revoke            ')"
run 1 "'bridge' must be the first word after the program" "doc('$C', 'agent-inbox bridge --socket', 'agent-inbox --dir <d> bridge --socket')"
run 1 "needs --dir" "doc('$C', '--dir <directory> init --relay <relay>', 'init --relay <relay>')"
run 1 "'run' has no option --json" "prog(lambda d: [c.update(modes=False) for c in d['commands'] if c['path'] == ['run']]); doc('$C', 'run [--agent-endpoint <dir>]', 'run [--agent-endpoint <dir>] [--json]')"
run 1 "run has no command 'unpair'" "doc('$C', '| \`quit\` |', '| \`unpair <peer>\` | x |\n| \`quit\` |')"
# Invocations the program's parser refuses.
run 1 "no command 'made-up'" "add(code('agent-inbox --dir <d> made-up'))"
run 1 "'pair' is not a command on its own" "add(code('agent-inbox --dir <d> pair'))"
run 1 "'pair invite' takes no argument 'unexpected'" "add(code('agent-inbox --dir <d> pair invite unexpected'))"
run 1 "'init' needs --user" "add(code('agent-inbox --dir <d> init --relay <relay>'))"
run 1 "--agent-endpoint has no value" "add(code('agent-inbox --dir <d> run --agent-endpoint'))"
run 1 "'bridge' takes no --dir" "add(code('agent-inbox bridge --socket <sock> --owner-uid 1 --dir <d>'))"
run 1 "'run' needs --dir" "add(code('target/release/agent-inbox run'))"
# The program dispatches bridge only when it is the first argument.
run 0 "documented exactly" "add(code('agent-inbox bridge --owner-uid 1 --socket <sock>'))"
run 1 "'bridge' must be the first word after the program" \
  "add(code('agent-inbox --socket <sock> bridge --owner-uid 1'))"
run 1 "after 'bridge' first, the words are bridge's own; 'bridge run' is not bridge" \
  "add(code('agent-inbox bridge run --socket <sock> --owner-uid 1'))"
run 1 "--help takes no command" "add(code('agent-inbox --help init'))"
# Declarations that are not the program's, or are declared twice.
run 1 "'made up' is documented with --json fields, but the program has no such command or listing" \
  "add(code('made up') + ' gives ' + code('imaginary'))"
run 1 "the --json fields of 'init' are declared twice" "add(code('init') + ' gives ' + code('userId'))"
run 1 "'Exit codes:' is declared 2 times" "add('- **Exit codes:** 99 made up.')"
run 1 "a --json error object with ['error', 'nope'] is documented" "add(code('{\"error\": 1, \"nope\": 1}'))"
run 1 "a --json warning object with ['nope', 'warning'] is documented" "add(code('{\"warning\": 1, \"nope\": 1}'))"
run 0 "documented exactly" "add(code('{\"command\": 1, \"id\": 2}'))"
run 1 "run's 'quit' is in the table twice" "doc('$C', '| \`quit\` |', '| \`quit\` | x |\n| \`quit\` |')"
run 1 "documented with ['<n>']" "doc('$C', '| \`approve <n> [<revision>]\` |', '| \`approve <n>\` |')"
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
run 1 "the --json warning object with ['level', 'warning'] is not documented" \
  "prog(lambda d: [c['json'].update(warning=['warning', 'level']) for c in d['commands'] if c['path'] == ['run']])"
run 1 "the program gives ['basis', 'pairing', 'peer']" "prog(lambda d: d['commands'][3]['json']['ok'].append('peer'))"
run 1 "'pair invite' takes no argument 'x.aip'" "doc('$C', 'pair invite [--minutes', 'pair invite x.aip [--minutes')"
# run with --json (the shape of #71 2b): its fields, each listing's fields and the
# request-error object must all be documented; documented in that form, it passes.
run 1 "the --json fields of 'run' are not documented" "run_json()"
run 1 "the --json fields of 'run''s 'held' listing are not documented" "run_json()"
run 1 "the --json error object with ['error', 'id', 'type'] is not documented" "run_json()"
run 0 "documented exactly" "run_json(); run_json_doc()"
run 1 "'run''s 'peers' listing documented ['pairing'], the program gives ['pairing', 'state']" \
  "run_json(); run_json_doc(peers=('pairing',))"
run 1 "usage-codes.json is not the program's --help --json usage" "prog(lambda d: d['usage']['errors'].insert(0, {'code': 'made-up', 'meaning': 'x'}))"
run 1 "the error code store-in-use is not documented" "doc('$C', '| store-in-use |', '| store-busy |')"
run 1 "the error code store-busy is documented but the program has none" "doc('$C', '| store-in-use |', '| store-in-use | x |\n| store-busy |')"
run 1 "no '## Error codes' section" "doc('$C', '## Error codes', '## Codes of errors')"
run 2 "no usable --help --json" "prog(lambda d: d.pop('runCommands'))"
run 2 "the docs describe the Linux program" "prog(lambda d: d.update(platform='macos'))"

[ "$fail" = 0 ] && echo "cli docs self-test: all cases behave as expected"
exit "$fail"
