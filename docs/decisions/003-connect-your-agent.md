# Decision 003: connecting a person's coding agent

Status: **agreed, and built in #170.** The design was reviewed before any code by
review-security (what the bridge exposes, how secrets reach it, what an agent can trigger),
which gave it a GO at 86b4e6ba, and by the Product Lead. Sections 1 to 7 are the design as
agreed; section 8 lists where the code differs, each change made in #170's review.
Synthetic data only.

## 1. The problem

After step 5 of the guide (`docs/guide/start.md`), a person has a running inbox and no agent
attached. To attach one today they must:

1. choose a short, private directory for the endpoint and check its path length (107 bytes,
   103 on macOS) and every directory's owner and mode;
2. restart `run` with `--agent-endpoint <that directory>`;
3. find their numeric UID;
4. build the line `agent-inbox bridge --socket <dir>/inbox.sock --owner-uid <UID>` with the
   absolute path of the program;
5. find how their harness adds an MCP server, and write it there;
6. write `templates.json` by hand, the only things their agent will be able to ask;
7. at `run`'s terminal, `grant` a pairing and a template.

The peer, for an answer to come back, needs `rules.json` (which names a pairing ID) and
`facts.json`, also written by hand.

**The goal** (the row): a person who finished the guide connects Claude Code or Codex in
under 5 commands, sees a success line, and the agent can make one approved request to the
paired inbox. There is no hand-edited JSON or TOML, and no secret goes into arguments or
configuration files.

**What must not change:**
- The bridge's contract (`docs/spec/v0.1/agent-requester.md`, configuration C): three tools,
  `inbox_grants`, `inbox_ask` and `inbox_answer`. There is no free text: only the owner's
  templates with fixed-kind inputs.
- Grants are typed only at `run`'s controlling terminal. Nothing from the bridge or the
  harness can grant, approve or refuse.
- No isolation is claimed: the agent runs as the owner and can read what they can.
- No new dependency handles keys, identity or transport, and the inbox sends nothing new.
  The harness, though, may send what the agent asks and receives to its model provider: see
  section 4.

## 2. What was checked on this VM

These are the real CLIs, each against a throwaway configuration directory
(`CLAUDE_CONFIG_DIR`, `CODEX_HOME`), with the bridge of main at 2be3471a:

| | Claude Code 2.1.332 | Codex CLI 0.167.0 |
|---|---|---|
| Add a stdio server | `claude mcp add [--scope local\|user\|project] <name> -- <command> [args...]` | `codex mcp add <name> -- <command> [args...]` |
| Where it is written | local (default): `~/.claude.json`, under a project path that Claude chooses (here `/tmp` for a folder below it); user: every project | the tested `codex mcp add` wrote the user configuration, `~/.codex/config.toml`, `[mcp_servers.<name>]`, which every Codex session of the user loads. (Codex's documentation also describes a project `.codex/config.toml` in trusted projects; `connect` does not write one.) |
| An entry of that name exists | `add` refuses it (exit 1, "already exists") | `add` **silently replaces** it |
| `get <name>` | exit 0 if present, 1 if absent; starts the server and reports `✔ Connected` | exit 0 if present, 1 if absent; shows the configuration only |
| Signed in here | yes (this seat) | **no** (`codex login status`: Not logged in) |

The bridge answers the MCP `initialize` and `tools/list` without a running inbox. Its tools
then answer `inbox-unavailable`. So Claude's `✔ Connected` shows that the bridge starts, not
that the inbox is reachable. The check that matters has to make a call through the socket.

## 3. Proposal

### 3a. `run --agent`: the endpoint inside the inbox folder

`agent-inbox --dir . run --agent` serves the endpoint at `<inbox>/agent/inbox.sock`, with
the same checks as `--agent-endpoint` (owner, modes, path length, the lock). `setup`
creates the inbox folder 0700, so the topmost private directory is the inbox itself. If the
socket path does not fit, `run --agent` is refused before the store is opened, and says to
use `--agent-endpoint <a short directory>` (as today). `--agent-endpoint <dir>` stays as
it is.

### 3b. `agent-inbox connect claude|codex`: check, explain, print the line

```
$ cd ~/agent-inbox
$ agent-inbox --dir . connect claude
connect: your inbox's agent endpoint answers (run --agent is serving it).
Before you add it, know what this gives:
  - Claude Code loads it only in the project where you add it. That chooses where it is
    loaded, not who may use it: any program running as you that reaches this inbox's
    socket can use the grants you give, and see each grant's peer, project, purpose
    and templates.
  - What your agent asks and the answers it gets go through Claude Code, and may be
    sent to its model provider. Use synthetic data until you have decided that is fine.
  - To undo: `claude mcp remove agent-inbox -s local`. To end what it may ask: `ungrant`
    in run's terminal, or quit run.
In the folder of the project your agent works in, run this one line:
  claude mcp add --scope local agent-inbox -- /home/alice/.local/bin/agent-inbox bridge --socket /home/alice/agent-inbox/agent/inbox.sock --owner-uid 1000
```

**It prints; it writes no harness configuration and runs no harness.** The person runs the
harness's own command, which writes the harness's own file.

**Claude: always an explicit `--scope local`.** Claude's `add` refuses an existing name, so
a second `connect` never replaces an entry. The output says to run `claude mcp get
agent-inbox` first if in doubt, and how to remove one.

**Codex: only with an explicit opt-in, `connect codex --user-wide`, and two separate
steps.** The tested `codex mcp add` writes the user configuration, which every Codex
session of the person loads, and silently replaces an entry of the same name. Neither CLI
offers an atomic add-if-absent, and a combined line would add whenever the lookup fails for
any reason. So:
- Without `--user-wide`, `connect codex` prints why and stops; it prints no line.
- With it, `connect` prints two steps, never joined:
  1. `codex mcp get agent-inbox`: look first. If it shows an entry, that entry is not ours to
     decide on: keep it, or remove it yourself (`codex mcp remove agent-inbox`).
  2. Only then, as a separate command: `codex mcp add agent-inbox -- <program> bridge
     --socket <socket> --owner-uid <UID>`, printed with the warning that this **replaces** an
     entry named `agent-inbox` if one exists.
- `connect` makes no promise that the add replaces nothing.
- Registering user-wide is not a grant boundary either: it changes which Codex sessions load
  the bridge, not who may use the grants (section 4).
- `connect` writes no project `.codex/config.toml`.
- The same points as for Claude are printed first, with "every Codex session of yours" in
  place of "only in the project".

**The program's path: checked before any line is printed, and nothing printed on doubt.**
The harness configuration keeps this path, and whoever can replace that file later changes
what the harness runs, including any process running as the person. So `connect`:
- resolves `current_exe` to an absolute path, and requires a regular, executable file owned
  by the caller or root;
- requires **the file itself** to have no write permission for group or others, and no
  access-control entry that lets anyone else write it: safe directories and the right owner
  do not stop an in-place write to a group-writable file;
- requires every directory from `/` to it to be owned by root or the caller, with no write
  permission for group or others (sticky directories included: `/tmp` and other shared
  roots are refused), and no access-control entry that allows anyone else;
- for every symbolic link on the way, checks where it points (the target must pass the same
  checks), who owns it, and who may replace it, which is decided by its parent directory
  (that directory must pass the checks above). A link's own mode bits are not taken as
  protection of anything;
- reads access-control entries for the file, the directories and the links' parents: on
  macOS as `run --agent-endpoint` already does; on Linux, POSIX ACLs where the file system
  has them (new code);
- refuses a path whose text cannot be printed as one safe shell word: not text, a control
  character, or a newline. It refuses without printing a substitute line to copy.

On any failure it fails closed: it says which part of the path failed, and how to install
the program at a stable private place, for example `install -m 755
target/release/agent-inbox ~/.local/bin/` with `~/.local/bin` the person's own, before
`connect` again. The guide's build in `~/aip-pilot` passes only if that checkout is private
and not shared. This is a check at that moment, not a lock: the output says that whoever can
replace the file later can change what the harness runs.

**The check: one grants lookup, bounded, nothing kept.** `connect` speaks to the endpoint as
the bridge does, with its restrictions:
- the socket path and owner checks;
- the peer's credentials: `SO_PEERCRED` on Linux, `getpeereid` on macOS, which must be the
  caller's UID;
- a 5-second budget for connect, write and read, and a size bound on the answer;
- one request, the grants listing, which has no side effect: no grant, ask or answer.

It is a success only if the answer has the matching ID and the grants-list shape (an empty
list is a success). End of input, a wrong UID, a malformed answer, an error answer or the
time running out are not. The result is discarded, and only a fixed line is printed, never
grant details or peer text. The same UID is not proof of which process serves the socket,
or that a harness will connect.

With no endpoint, or one that does not answer as above, `connect` says so in a different
first line (`connect: your inbox's agent endpoint did not answer: <fixed reason>`), says to
start `run --agent`, and only then prints the line, marked as instructions not yet
verified. It never shows the success line then.

**Tests (synthetic):**
- the success, an empty grants list, a wrong UID, the time running out, a malformed answer,
  an error answer and end of input, against a fake endpoint;
- path checks: a temporary directory, a directory writable by group or others, an
  executable writable by group or others, an executable with an access-control entry that
  lets another user write it (where the platform and file system support ACLs), a link in a
  directory writable by others, a link to a file that fails, a file of another owner, a path
  with a control character;
- the printed lines, their quoting, and that nothing is printed after a refusal;
- `connect codex` without `--user-wide` prints no line; with it, the lookup and the add are
  two separate lines, and the add carries the replacement warning.

### 3c. Five commands, from the end of the guide

1. In `run`'s terminal, `quit`. Then `agent-inbox --dir . run --agent`.
2. `agent-inbox --dir . connect claude` (or `connect codex --user-wide`).
3. The printed line, in the project folder.
4. In `run`'s terminal, `grant pairing-0001 60 3 <template>`.
5. Start the agent and ask.

If the program's path fails the check in 3b, the person installs it once at a private place
first (one more command, printed by `connect`). The evaluation copies the example templates,
rules and facts (section 5).

## 4. Trust: what changes and what does not

- **Secrets:** no inbox credential reaches the harness. The bridge takes no secret. `run`
  asks for the passphrase and password on its terminal as today, and the printed line holds
  paths and a UID only. Nothing of ours is put into the harness's environment. This does not
  constrain the harness's own environment or its handling of data.
- **What leaves the machine:** the inbox sends nothing new. But the agent's tool calls and
  their results (grant listings with peer, project, purpose and templates; the questions'
  inputs; the peer's answers) pass through the harness, which may send them to its model
  provider. `connect` says so before printing a line, and the evaluation uses synthetic data.
- **What an agent can trigger without the owner:** what any process running as the owner
  could already do through the endpoint. That is: list the live grants, and ask within a
  grant (its pairing, template, count and end) with inputs of the template's fixed kinds.
  Each ask is sent to the peer, encrypted, with no further approval on the asking side: the
  grant is the owner's consent. The agent receives only its own answer, marked untrusted. The
  three tools and the rule that grants are typed only at `run`'s terminal do not change.
- **Who can use a grant:** registration in a harness chooses where the bridge is loaded; it
  does not authorize anyone. Any process running as the configured UID that reaches the
  socket can use the live grants, directly or through the bridge. That is why grants are
  short and counted, the owner sees one line per question, and `connect` says it before
  printing anything. Claude's registration is always local scope; Codex's only with
  `--user-wide`, since it is user-wide.
- **The program's path in the harness configuration:** checked as in 3b, failing closed. It
  is a check at that moment: whoever can later replace the file, including processes
  running as the owner, changes what the harness runs.

## 5. Decided by the Product Lead (2026-12-08)

1. **This row is the connection only** (3a to 3c). The evaluation copies the example
   templates, rules and facts, as the agent quickstart does. Writing templates and rules
   without hand-edited JSON is the following wall, and the next row.
2. **Codex is verified up to `codex mcp get`:** the configuration that `codex mcp add`
   writes, and the bridge it names. A real model call through Codex is not verified here:
   Codex is not signed in on this VM, and no seat's sign-in is borrowed. It is checked in
   the pilot after the release. Claude Code is to be verified end to end, with a real
   model call, in the evaluation. The PRs and the evaluation say plainly what was verified
   and what was not.

## 6. Review-security's view (2026-12-08), and what changed

1. **Registration scope is not authorization.** Claude defaults to an explicit local scope;
   the output says, before any line, that any process running as the owner can use the
   grants and see their metadata, that the harness may send tool calls and results to its
   provider, and how to remove the entry and end grants. Codex's tested `add` is user-wide,
   so it needs an explicit `--user-wide`; `connect` writes no project configuration. The
   Codex claim in section 2 is narrowed to what the tested command wrote. Now 3b and 4.
   Second round: Codex's lookup and add are two separate steps, with no promise that the
   add replaces nothing (there is no atomic add-if-absent, and a failed lookup is not proof
   of absence).
2. **The program's path is validated, failing closed,** with nothing printed on doubt.
   Claude's `add` refuses an existing name. Second round: the executable file itself must
   have no write for group or others and no allowing ACL, and links are judged by where they
   point and by who can replace them through their parent, not by their mode bits. Now 3b.
3. **GO on one bounded grants lookup** with no side effect, the endpoint's own restrictions
   and peer-credential checks, a positive check of the answer's ID and shape, and only a
   fixed line printed. An unverified endpoint is reported as such. Now 3b.

## 7. Order of work, after the v0.1.0 tag

1. This note, reviewed and agreed.
2. PR 1: `run --agent` and `connect claude|codex`, with tests (the printed lines, the
   quoting, the check against a live and a missing endpoint) and `docs/cli.md`.
3. PR 2: the guide's section "6. Connect your agent" (build-web owns the guide; I supply
   the exact lines), then an evaluation by a fresh agent, like evaluation 006.

## 8. As built (#170)

- **Links.** `connect` resolves the program's path and prints that resolved path, so the
  harness's configuration holds no link at all. The check refuses a link anywhere in the
  path, instead of judging each link by its target and its parent.
- **The path check is one walk.** From `/` down, each directory is opened through the one
  above it (`openat`, `O_NOFOLLOW`, non-blocking) and checked through its own descriptor;
  the file is checked through its parent's. A special file (a pipe) is refused before it
  is opened.
- **The probe** connects without blocking and waits with `poll` for what is left of the
  one 5-second budget, before every write and read; no socket option is set per step.
  The size bound applies to the framed line before it is parsed. The success line says
  only `connect: your inbox's agent endpoint answers.`: it shows that a process running
  as the caller answered a grants listing, not which program it is.
- **The advice after a refused path** (from evaluation 007, under umask 002):
  - to install a private copy, given as one line that stops at the first failing step
    and makes missing folders private from the start;
  - given only when the home directory's whole path passes the same walk, and
    `~/.local`, `~/.local/bin` and the copy are each missing or private;
  - otherwise in words, with nothing to copy.
- Evaluation 007 (build-web) ran Claude Code end to end: grants listed, one ask
  answered. Codex was checked up to `codex mcp get`.
