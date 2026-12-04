#!/usr/bin/env python3
"""Checks that the documented command line matches the real program, both ways.

The real surface is what `agent-inbox --help --json` prints: built from the same tables as
the program's parser and its run loop, so it cannot drift from the code. The documented
surface is read from the docs agents follow:

- docs/cli.md, the reference: it must document all of the real surface, and nothing else;
- docs/guide/quickstart.md and docs/guide/agent-quickstart.md: everything they show must
  exist. (llms-full.txt is these same files, so it is covered by them.)

What is compared:
- every `agent-inbox` invocation in code (blocks and spans), and every code span that
  starts with a command (`run --agent-endpoint <dir>`, `pair accept`): the command exists,
  each flag belongs to it (its options, its modes if it has modes, or --help), --dir is
  given where the command needs a directory and never to one that has none;
- the reference's table of the commands typed inside `run`: the same names and arguments;
- the reference's "Exit codes:" list, its --json result fields ("`init` gives `userId`,
  ...") and its error object, and the secret environment variables.

A documented command, flag, run command, exit code, field or variable that the program does
not have fails the check; so does one the program has that the reference does not document.

The docs describe the Linux program (off Linux, bridge and --agent-endpoint do not exist),
so a description whose "platform" is not "linux" stops the check (exit 2).

Usage: cli-docs-check.py HELP_JSON [REPO]   (HELP_JSON is the output of
`agent-inbox --help --json`; REPO defaults to the repository this script is in)
Exit 0 consistent, 1 findings, 2 the check could not run.
"""
import json
import re
import sys
from pathlib import Path

REFERENCE = "docs/cli.md"
GUIDES = ("docs/guide/quickstart.md", "docs/guide/agent-quickstart.md")
# Variables the docs may name that the program itself does not read.
NOT_THE_PROGRAMS = {"AGENT_INBOX_TEST_RELAY": "the test suite's choice of relay (tests/common/mod.rs)"}
FENCE = re.compile(r"^```[^\n]*\n(.*?)^```", re.M | re.S)
SPAN = re.compile(r"`([^`\n]+)`")


def code_texts(markdown):
    """Every code fragment of a Markdown text: the lines of fenced blocks and inline spans."""
    texts = []
    for block in FENCE.findall(markdown):
        texts += block.splitlines()
    outside = FENCE.sub("", markdown)
    texts += SPAN.findall(outside)
    return texts


def tokens(text):
    """Whitespace tokens of a code fragment, without a trailing comment or table bar,
    without the brackets of optional parts, without shell quotes."""
    text = re.split(r"\s#\s|\s\|", " " + text)[0]
    return [t.strip("[]'\"") for t in text.split() if t.strip("[]'\"")]


def parse_invocation(words, help_):
    """(dir given, command path, flags) for the words after `agent-inbox`, or None if they do
    not look like an invocation of it (a path to it, a launcher's arguments)."""
    paths = sorted((tuple(c["path"]) for c in help_["commands"]), key=len, reverse=True)
    roots = {p[0] for p in paths}
    i, has_dir = 0, False
    if words[:1] == [help_["dir"]["flag"]]:
        has_dir, i = True, 2
    if words[i:i + 1] == ["--help"]:
        return has_dir, (), [w for w in words[i:] if w.startswith("--")]
    if i >= len(words) or words[i] not in roots:
        return None
    for path in paths:
        if tuple(words[i:i + len(path)]) == path:
            rest = words[i + len(path):]
            return has_dir, path, [w for w in rest if w.startswith("--")]
    if len(words) == i + 1:
        return None  # a group named on its own (`pair`): its commands are checked where used
    # Not a real command: name it by its leading plain words (`pair revoke`).
    name = [words[i]]
    for w in words[i + 1:]:
        if not re.fullmatch(r"[a-z][a-z-]*", w):
            break
        name.append(w)
    return has_dir, tuple(name), [w for w in words[i + len(name):] if w.startswith("--")]


def invocations(texts, help_):
    """(text, dir given or None for a short form, path, flags) for each documented use."""
    roots = {c["path"][0] for c in help_["commands"]}
    found = []
    for text in texts:
        words = tokens(text)
        for k, w in enumerate(words):
            if w == "agent-inbox" or w.endswith("/agent-inbox"):
                parsed = parse_invocation(words[k + 1:], help_)
                if parsed:
                    found.append((text, *parsed))
        if words and words[0] in roots and not any(w == "agent-inbox" or w.endswith("/agent-inbox") for w in words):
            parsed = parse_invocation(words, help_)
            if parsed:
                found.append((text, None, *parsed[1:]))
    return found


def check(help_, repo):
    problems = []
    commands = {tuple(c["path"]): c for c in help_["commands"]}
    mode_flags = {m["flag"] for m in help_["modes"]}
    reference = (repo / REFERENCE).read_text()
    documented = {}  # path -> set of flags documented with it in the reference
    for name in (REFERENCE, *GUIDES):
        text = (repo / name).read_text()
        for code, has_dir, path, flags in invocations(code_texts(text), help_):
            where = f"{name}: `{code.strip()}`"
            if path == ():
                continue  # agent-inbox --help [--json]
            command = commands.get(path)
            if command is None:
                problems.append(f"{where}: no command '{' '.join(path)}' in the program")
                continue
            allowed = {o["flag"] for o in command["options"]} | {"--help"}
            if command["modes"]:
                allowed |= mode_flags
            for flag in flags:
                if flag == help_["dir"]["flag"]:
                    continue
                if flag not in allowed:
                    problems.append(f"{where}: '{' '.join(path)}' has no option {flag}")
            if has_dir is True and not command["dir"]:
                problems.append(f"{where}: '{' '.join(path)}' takes no {help_['dir']['flag']}")
            if has_dir is False and command["dir"]:
                problems.append(f"{where}: '{' '.join(path)}' needs {help_['dir']['flag']}")
            if name == REFERENCE:
                documented.setdefault(path, set()).update(flags)

    # Everything real is in the reference.
    for path, command in commands.items():
        if path not in documented:
            problems.append(f"{REFERENCE}: the command '{' '.join(path)}' is not documented")
            continue
        for option in command["options"]:
            if option["flag"] not in documented[path]:
                problems.append(f"{REFERENCE}: the option {option['flag']} of '{' '.join(path)}' is not documented")
    ref_code = " ".join(code_texts(reference))
    for flag in mode_flags | {help_["dir"]["flag"]}:
        if flag not in ref_code:
            problems.append(f"{REFERENCE}: {flag} is not documented")

    # The commands typed inside run: the reference's table, names and arguments.
    table = {}
    for row in re.findall(r"^\| (`[^|]+`) \|", reference, re.M):
        for cell in SPAN.findall(row):
            parts = cell.split()
            table[parts[0]] = parts[1:]
    real_run = {c["name"]: c["args"] for c in help_["runCommands"]}
    for name, args in real_run.items():
        if name == "help":
            if not re.search(r"type `help`", reference):
                problems.append(f"{REFERENCE}: the run command 'help' is not documented")
            continue
        if name not in table:
            problems.append(f"{REFERENCE}: the run command '{name}' is not in the table of run's commands")
        elif table[name] != args:
            problems.append(f"{REFERENCE}: run's '{name}' is documented with {table[name]}, the program takes {args}")
    for name in table:
        if name not in real_run:
            problems.append(f"{REFERENCE}: run has no command '{name}'")

    # Exit codes.
    m = re.search(r"\*\*Exit codes:\*\*(.*?)(?:\n\n|\n- |\n\S)", reference, re.S)
    if not m:
        problems.append(f"{REFERENCE}: no 'Exit codes:' list")
    else:
        documented_codes = {int(c) for c in re.findall(r"(?:^|;)\s*(\d+)\s", m.group(1))}
        real_codes = {e["code"] for e in help_["exitCodes"]}
        for c in sorted(real_codes - documented_codes):
            problems.append(f"{REFERENCE}: exit code {c} is not documented")
        for c in sorted(documented_codes - real_codes):
            problems.append(f"{REFERENCE}: exit code {c} is documented but the program has none")

    # --json result fields and the error object.
    gives = {}
    for cmd, fields in re.findall(r"`([a-z ]+)` gives ((?:`\w+`(?:, | and )?)+)", reference):
        gives[tuple(cmd.split())] = set(re.findall(r"`(\w+)`", fields))
    for path, command in commands.items():
        if command["json"] is None:
            if path in gives:
                problems.append(f"{REFERENCE}: '{' '.join(path)}' is documented with --json fields; it has no --json")
            continue
        real = set(command["json"]["ok"])
        if path not in gives:
            problems.append(f"{REFERENCE}: the --json fields of '{' '.join(path)}' are not documented")
        elif gives[path] != real:
            problems.append(f"{REFERENCE}: '{' '.join(path)}' --json fields documented {sorted(gives[path])}, "
                            f"the program gives {sorted(real)}")
    errors = {tuple(c["json"]["error"]) for c in commands.values() if c["json"]}
    m = re.search(r"`\{([^`]*)\}`", reference)
    keys = tuple(re.findall(r'"(\w+)"', m.group(1))) if m else ()
    for real in errors:
        if set(keys) != set(real):
            problems.append(f"{REFERENCE}: the --json error object is documented with {list(keys)}, "
                            f"the program gives {list(real)}")

    # Environment variables.
    names = set(help_["environment"])
    for name in (REFERENCE, *GUIDES):
        for var in set(re.findall(r"\bAGENT_INBOX_[A-Z_]+\b", (repo / name).read_text())):
            if var not in names and var not in NOT_THE_PROGRAMS:
                problems.append(f"{name}: {var} is not an environment variable of the program")
    for var in sorted(names):
        if var not in reference:
            problems.append(f"{REFERENCE}: {var} is not documented")
    return problems


def main(argv):
    if len(argv) not in (2, 3):
        print(__doc__.split("\n\n")[-2], file=sys.stderr)
        return 2
    repo = Path(argv[2]) if len(argv) == 3 else Path(__file__).resolve().parent.parent
    try:
        help_ = json.loads(Path(argv[1]).read_text())
        for key in ("dir", "modes", "commands", "runCommands", "exitCodes", "environment"):
            help_[key]
    except (OSError, ValueError, KeyError, TypeError) as exc:
        print(f"cli docs check: no usable --help --json ({exc.__class__.__name__}: {exc})", file=sys.stderr)
        return 2
    if help_.get("platform") != "linux":
        # Off Linux the program leaves out bridge and --agent-endpoint, which the docs
        # describe; the docs are for the Linux program, so the check runs on Linux.
        print(f"cli docs check: the description is for platform {help_.get('platform')!r}; "
              "the docs describe the Linux program, so run this check on Linux", file=sys.stderr)
        return 2
    problems = check(help_, repo)
    for p in problems:
        print(f"cli docs check: {p}", file=sys.stderr)
    if problems:
        return 1
    print(f"cli docs check: {len(help_['commands'])} commands, {len(help_['runCommands'])} run commands, "
          f"{len(help_['exitCodes'])} exit codes and {len(help_['environment'])} environment variables "
          f"documented exactly; every use in {', '.join((REFERENCE, *GUIDES))} exists")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
