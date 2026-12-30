#!/usr/bin/env python3
"""Checks that the documented command line matches the real program, both ways.

The real surface is what `agent-inbox --help --json` prints (src/cli.rs `help_json`). Where
each part comes from, and so how closely it follows the code:
- commands, options, required options, valued flags and modes: the tables the owner's
  parser validates against; bridge's entry is pinned to its own parser by a test;
- run's commands: the table run's loop dispatches on;
- exit codes: a table a test pins to the program's exit values;
- --json fields and stdin: descriptions, the --json fields checked by a test that runs
  the program;
- environment: the two secret variables the program reads.

The documented surface is read from the docs agents follow:

- docs/cli.md, the reference: it must document all of the real surface, and nothing else;
- docs/guide/quickstart.md and docs/guide/agent-quickstart.md: everything they show must
  exist. (llms-full.txt is these same files, so it is covered by them.)

What is compared:
- the shape of every invocation: a code line or span whose first word is the program
  (`agent-inbox`, `target/release/agent-inbox`). As the program dispatches it, bridge
  only when `bridge` is the very first argument, else the owner's path; read the way the
  parser reads it (options anywhere, a value after each option that takes one, the other
  words the command). The command must be a whole command (not a group such as `pair`, no
  extra words), each flag one it takes (its options, the modes if it has modes, --help),
  each required option given, each value present, --dir given where the command needs a
  directory and nowhere in a command that has none (bridge). Values are not validated
  (`--owner-uid nope` passes: the program would refuse it), and nothing is run;
- every short form: a code span whose first word is a command (`run --agent-endpoint
  <dir>`, `pair accept`). It is a mention, so only its command and flags are checked, and
  a group named on its own (`pair`) is allowed;
- the reference's table of the commands typed inside `run`: the same names and arguments;
- the reference's one "Exit codes:" list: the same code numbers (not their wording);
- its --json result fields ("`init` gives `userId`, ...", "`run --json` gives ...", for
  run's listings "`held` gives ..."): the same field names for each command and listing,
  each declared once, none for a command or listing the program does not have;
- its --json error and warning objects, written as code spans (`{"error": …, "exit": …}`,
  `{"warning": …, "text": …}`): the same key sets;
- the program's environment variables, and any AGENT_INBOX_ variable the docs name.

A documented command, flag, run command, exit code, field, error object or variable that
the program does not have fails the check; so does one the program has that the reference
does not document.

Outside what is checked: the program named anywhere but at the start of a code fragment
(as a launcher's argument, `owner.py /abs/path/agent-inbox ...`, or inside a path), shell
syntax around an invocation (pipes, redirections, variables), and code spans broken across
lines.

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
USAGE_CODES = "docs/spec/v0.1/usage-codes.json"
GUIDES = ("docs/guide/quickstart.md", "docs/guide/agent-quickstart.md")
# Variables the docs may name that the program itself does not read.
NOT_THE_PROGRAMS = {"AGENT_INBOX_TEST_RELAY": "the test suite's choice of relay (tests/common/mod.rs)"}
# Code fragments that start with the program's name but are its output, not an invocation.
NOT_INVOCATIONS = {"agent-inbox is running.": "run's first line, quoted in the quickstart"}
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
    text = re.sub(r"<[^<>]*>", lambda m: m.group().replace(" ", "_"), text)  # `<your UID>` is one value
    return [t.strip("[]'\"") for t in text.split() if t.strip("[]'\"")]


def is_program(word):
    return word == "agent-inbox" or word.endswith("/agent-inbox")


def parse_invocation(words, help_):
    """The words after the program, read as its parser reads them (src/cli.rs `parse`):
    options anywhere, a value that does not start with -- after each option that takes
    one, the remaining words in order the command. Returns (dir given, command words,
    {flag: value or None} without --dir, problems)."""
    takes_value = {help_["dir"]["flag"]}
    for c in help_["commands"]:
        takes_value |= {o["flag"] for o in c["options"] if "value" in o}  # not a switch
    command, given, problems = [], {}, []
    i = 0
    while i < len(words):
        w = words[i]
        if not w.startswith("-"):
            command.append(w)
        elif w in takes_value:
            if i + 1 >= len(words) or words[i + 1].startswith("--"):
                problems.append(f"{w} has no value")
                given[w] = None
            else:
                given[w] = words[i + 1]
                i += 1
        else:
            given[w] = None  # not an option of the program: reported by its command
            if i + 1 < len(words) and words[i + 1].startswith("<"):
                i += 1  # with its placeholder value, so that is not read as a command word
        i += 1
    dir_flag = help_["dir"]["flag"]
    has_dir = dir_flag in given
    given.pop(dir_flag, None)
    return has_dir, tuple(command), given, problems


def invocations(texts, help_):
    """(text, explicit, dir given, command words, flags, problems) for each documented use:
    explicit for an invocation of the program, not for a short form (see the module text)."""
    roots = {c["path"][0] for c in help_["commands"]}
    found = []
    for text in texts:
        words = tokens(text)
        if words[:1] == ["$"]:
            words = words[1:]
        if not words or any(text.strip().startswith(line) for line in NOT_INVOCATIONS):
            continue
        if is_program(words[0]):
            if len(words) > 1:  # the program's name on its own is not an invocation
                found.append((text, words[1], *parse_invocation(words[1:], help_)))
        elif words[0] in roots:
            found.append((text, None, *parse_invocation(words, help_)))
    return found


def check_use(where, first, has_dir, words, flags, parse_problems, help_, commands):
    """The problems of one documented use (first: the first word after the program, None
    for a short form); the command path if it is a real one."""
    problems = []
    explicit = first is not None
    mode_flags = {m["flag"] for m in help_["modes"]}
    dir_flag = help_["dir"]["flag"]
    # The program's dispatch (src/bin/agent-inbox.rs): bridge only when it is the very
    # first argument; anything else, `bridge` included further on, is the owner's path.
    if explicit and (first == "bridge") != (words == ("bridge",)):
        if first == "bridge":
            problems.append(f"{where}: after 'bridge' first, the words are bridge's own; "
                            f"'{' '.join(words)}' is not bridge")
        else:
            problems.append(f"{where}: 'bridge' must be the first word after the program; "
                            "anywhere else it is the owner's path, which refuses it")
        return problems, None
    if "--help" in flags and first != "bridge":
        for flag in flags:
            if flag not in ("--help", "--json"):
                problems.append(f"{where}: --help takes no {flag}")
        if words:
            problems.append(f"{where}: --help takes no command ('{' '.join(words)}')")
        return problems, None
    if explicit:
        problems += [f"{where}: {p}" for p in parse_problems]
    command = commands.get(words)
    # A command that takes an operand (`pair accept [<file>]`) may be followed by one
    # more word, as the program's parser reads it.
    if command is None and len(words) > 1:
        parent = commands.get(words[:-1])
        if parent is not None and parent.get("operand"):
            command, words = parent, words[:-1]
    if command is None:
        longest = max((p for p in commands if words[:len(p)] == p), key=len, default=None)
        groups = sorted(" ".join(p) for p in commands if len(p) > len(words) and p[:len(words)] == words)
        if not words:
            problems.append(f"{where}: no command")
        elif longest:
            problems.append(f"{where}: '{' '.join(longest)}' takes no argument "
                            f"'{' '.join(words[len(longest):])}'")
        elif groups and words:
            if explicit:
                problems.append(f"{where}: '{' '.join(words)}' is not a command on its own "
                                f"(its commands: {', '.join(groups)})")
        else:
            problems.append(f"{where}: no command '{' '.join(words)}' in the program")
        return problems, None
    name = " ".join(words)
    allowed = {o["flag"] for o in command["options"]}
    if command["modes"]:
        allowed |= mode_flags
    for flag in flags:
        if flag not in allowed:
            problems.append(f"{where}: '{name}' has no option {flag}")
    if has_dir and not command["dir"]:
        problems.append(f"{where}: '{name}' takes no {dir_flag}")
    if explicit:
        if command["dir"] and not has_dir:
            problems.append(f"{where}: '{name}' needs {dir_flag}")
        for option in command["options"]:
            if option["required"] and option["flag"] not in flags:
                problems.append(f"{where}: '{name}' needs {option['flag']}")
    return problems, words


def check(help_, repo):
    problems = []
    commands = {tuple(c["path"]): c for c in help_["commands"]}
    mode_flags = {m["flag"] for m in help_["modes"]}
    reference = (repo / REFERENCE).read_text()
    documented = {}  # path -> set of flags documented with it in the reference
    for name in (REFERENCE, *GUIDES):
        text = (repo / name).read_text()
        for code, first, has_dir, words, flags, parse_problems in invocations(code_texts(text), help_):
            where = f"{name}: `{code.strip()}`"
            found, path = check_use(where, first, has_dir, words, flags, parse_problems, help_, commands)
            problems += found
            if path and name == REFERENCE:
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
    real_run = {c["name"]: c["args"] for c in help_["runCommands"]}
    table = {}
    for row in re.findall(r"^\| (`[^|]+`) \|", reference, re.M):
        for cell in SPAN.findall(row):
            parts = cell.split()
            # A command named with two words (`fact add`) is matched as such.
            width = 2 if " ".join(parts[:2]) in real_run else 1
            name = " ".join(parts[:width])
            if name in table:
                problems.append(f"{REFERENCE}: run's '{name}' is in the table twice")
            table[name] = parts[width:]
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

    # Exit codes: one list, the same numbers.
    lists = re.findall(r"\*\*Exit codes:\*\*(.*?)(?:\n\n|\n- |\n\S)", reference, re.S)
    if reference.count("Exit codes:") > 1:
        problems.append(f"{REFERENCE}: 'Exit codes:' is declared {reference.count('Exit codes:')} times; "
                        "keep one list")
    if not lists:
        problems.append(f"{REFERENCE}: no 'Exit codes:' list")
    else:
        documented_codes = {int(c) for c in re.findall(r"(?:^|;)\s*(\d+)\s", lists[0])}
        real_codes = {e["code"] for e in help_["exitCodes"]}
        for c in sorted(real_codes - documented_codes):
            problems.append(f"{REFERENCE}: exit code {c} is not documented")
        for c in sorted(documented_codes - real_codes):
            problems.append(f"{REFERENCE}: exit code {c} is documented but the program has none")

    # Error codes (Decision 005): docs/spec/v0.1/usage-codes.json is exactly the program's
    # `usage`, which the usage reports' collector builds its allowlist from; and the
    # reference documents every error code, once, in its error-codes table, and no other.
    usage = help_.get("usage")
    try:
        committed = json.loads((repo / USAGE_CODES).read_text())
    except (OSError, ValueError) as exc:
        problems.append(f"{USAGE_CODES} cannot be read ({exc.__class__.__name__})")
    else:
        if committed != usage:
            problems.append(f"{USAGE_CODES} is not the program's --help --json usage: regenerate it")
    section = re.search(r"^## Error codes\n(.*?)(?=^## |\Z)", reference, re.S | re.M)
    if not section:
        problems.append(f"{REFERENCE}: no '## Error codes' section")
    else:
        rows = re.findall(r"^\| ([a-z][a-z-]*) \|", section.group(1), re.M)
        real_errors = [e["code"] for e in (usage or {}).get("errors", [])]
        for code in sorted({r for r in rows if rows.count(r) > 1}):
            problems.append(f"{REFERENCE}: the error code {code} is documented twice")
        for code in real_errors:
            if code not in rows:
                problems.append(f"{REFERENCE}: the error code {code} is not documented")
        for code in rows:
            if code not in real_errors:
                problems.append(f"{REFERENCE}: the error code {code} is documented but the program has none")

    # --json result fields ("`init` gives `userId`, ...", "`run --json` gives ...", and for
    # run's listings "`held` gives ..."): each declared once, each for a real command or listing.
    gives = {}
    with_json = {path for path, c in commands.items() if c["json"]}
    listings = {(listing,) for c in commands.values() if c["json"] for listing in (c["json"].get("listings") or {})}
    for cmd, fields in re.findall(r"`([a-z][a-z -]*)` gives ((?:`\w+`(?:,\s+|\s+and\s+)?)+)", reference):
        key = tuple(w for w in cmd.split() if not w.startswith("--"))
        if key in gives:
            problems.append(f"{REFERENCE}: the --json fields of '{' '.join(key)}' are declared twice")
        elif key not in with_json | listings:
            if key in commands:
                problems.append(f"{REFERENCE}: '{' '.join(key)}' is documented with --json fields; it has no --json")
            else:
                problems.append(f"{REFERENCE}: '{' '.join(key)}' is documented with --json fields, "
                                "but the program has no such command or listing")
        gives[key] = set(re.findall(r"`(\w+)`", fields))
    for path in sorted(with_json):
        command = commands[path]
        what = f"'{' '.join(path)}'"
        real = set(command["json"]["ok"])
        if path not in gives:
            problems.append(f"{REFERENCE}: the --json fields of {what} are not documented")
        elif gives[path] != real:
            problems.append(f"{REFERENCE}: {what} --json fields documented {sorted(gives[path])}, "
                            f"the program gives {sorted(real)}")
        for listing, fields in (command["json"].get("listings") or {}).items():
            if (listing,) not in gives:
                problems.append(f"{REFERENCE}: the --json fields of {what}'s '{listing}' listing are not documented")
            elif gives[(listing,)] != set(fields):
                problems.append(f"{REFERENCE}: {what}'s '{listing}' listing documented {sorted(gives[(listing,)])}, "
                                f"the program gives {sorted(fields)}")

    # The --json error and warning objects, both ways.
    documented_objects = {frozenset(re.findall(r'"(\w+)"', body)) for body in re.findall(r"`\{([^`]*)\}`", reference)}
    real_objects = set()
    for command in commands.values():
        if command["json"]:
            for key in ("error", "requestError", "warning"):
                if command["json"].get(key):
                    real_objects.add(frozenset(command["json"][key]))

    def kind(keys):
        return "warning object" if "warning" in keys else "error object"

    for keys in sorted(real_objects - documented_objects, key=sorted):
        example = "warning" if "warning" in keys else "error"
        problems.append(f"{REFERENCE}: the --json {kind(keys)} with {sorted(keys)} is not documented "
                        f"(as a code span such as `{{\"{example}\": ...}}`)")
    # A documented object with an "error" or a "warning" key declares such an object;
    # other JSON spans (a request written as JSON) are examples, not declarations.
    declared = {k for k in documented_objects if "error" in k or "warning" in k}
    for keys in sorted(declared - real_objects, key=sorted):
        problems.append(f"{REFERENCE}: a --json {kind(keys)} with {sorted(keys)} is documented; "
                        "the program writes none")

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
          f"{len(help_['exitCodes'])} exit codes, {len((help_.get('usage') or {}).get('errors', []))} error codes "
          f"and {len(help_['environment'])} environment variables "
          f"documented exactly; every invocation and mention in {', '.join((REFERENCE, *GUIDES))} "
          "has a command and flags of the program's shape (values not checked)")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
