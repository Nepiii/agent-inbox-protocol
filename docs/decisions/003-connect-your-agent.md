# Decision 003: connecting a person's coding agent

Status: **proposed**. Design before code, for review by review-security (what the bridge
exposes, how secrets reach it, what an agent can trigger) and the Product Lead. It lands
after the v0.1.0 tag. Synthetic data only.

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
- No new dependency handles keys, identity or transport. Nothing new leaves the machine.

## 2. What was checked on this VM

These are the real CLIs, each against a throwaway configuration directory
(`CLAUDE_CONFIG_DIR`, `CODEX_HOME`), with the bridge of main at 2be3471a:

| | Claude Code 2.1.332 | Codex CLI 0.167.0 |
|---|---|---|
| Add a stdio server | `claude mcp add [--scope local\|user\|project] <name> -- <command> [args...]` | `codex mcp add <name> -- <command> [args...]` |
| Where it is written | local (default): `~/.claude.json`, under a project path that Claude chooses (here `/tmp` for a folder below it); user: every project | `~/.codex/config.toml`, `[mcp_servers.<name>]`: every session of this user (no project scope in this version) |
| Health check | `claude mcp list` / `get` start the server and report `✔ Connected` | `codex mcp list` / `get` show the configuration only |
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

### 3b. `agent-inbox connect claude|codex`: print the line, check the endpoint

```
$ cd ~/agent-inbox
$ agent-inbox --dir . connect claude
connect: your inbox's agent endpoint answers (run --agent is serving it)
In the folder of the project your agent works in, run this one line:
  claude mcp add --scope local agent-inbox -- /home/alice/aip-pilot/target/release/agent-inbox bridge --socket /home/alice/agent-inbox/agent/inbox.sock --owner-uid 1000
Then start Claude Code there and ask it to list its inbox grants.
```

- **It prints and checks; it writes no harness configuration and runs no harness.** The
  person runs the printed line, so the harness's own command writes its own file. Nothing of
  ours edits `~/.claude.json` or `~/.codex/config.toml`.
- **Values:**
  - the program's own absolute path (`current_exe`, refused if it is under a temporary
    directory or does not resolve);
  - the socket's absolute path;
  - the caller's UID.
  Every value is shell-quoted when needed, and control characters are shown inert, as in
  Decision 002. The line is longer than 002's 70-character guide: a harness starts the
  server from anywhere, so the paths must be absolute. It is still one command on one line.
- **The check:** before printing, `connect` connects to the socket as the bridge does,
  checks the process behind it runs as the caller, and makes one read-only call (the grants
  listing). Then it prints the stable success line
  `connect: your inbox's agent endpoint answers`. If `run --agent` is not serving, it says
  so, prints the command to start it, and still prints the line to add.
- **Codex:** the same with `codex mcp add agent-inbox -- ...`. The output says plainly that
  this adds it for every Codex session of this user.

### 3c. Five commands, from the end of the guide

1. In `run`'s terminal, `quit`. Then `agent-inbox --dir . run --agent`.
2. `agent-inbox --dir . connect claude` (or `codex`).
3. The printed `claude mcp add ...` line, in the project folder.
4. In `run`'s terminal, `grant pairing-0001 60 3 <template>`.
5. Start the agent and ask.

Step 4 needs a template, which today means hand-written JSON: see the open question in 5.

## 4. Trust: what changes and what does not

- **Secrets:** none reach the harness. The bridge takes no secret. `run` asks for the
  passphrase and password on its terminal as today, and the printed line holds paths and a
  UID only. Nothing is put into the harness's environment.
- **What an agent can trigger without the owner:** exactly what it can today through the
  bridge. It can list its grants, and ask within a grant (its pairing, template, count and
  end) with inputs of the template's fixed kinds. Each such ask is sent to the peer,
  encrypted, with no further approval on the asking side: the grant is the owner's consent.
  The agent receives only its own answer, marked untrusted. Nothing new is exposed.
- **Who can use a grant: this changes in practice.** A grant is not bound to one agent
  session; any process of the owner's account that starts the bridge can use it. With
  Claude's local scope, that is the sessions in one project; with Claude's user scope or
  Codex's global configuration, it is every session of that user. **Question for
  review-security:** is that acceptable as documented (grants are short and counted, and
  the owner sees one line per question on the terminal), or should `connect` default to
  Claude's local scope and say plainly that Codex's is global? I propose the latter.
- **A path to the program in harness configuration:** a later change at that path changes
  what the harness runs. The path is the person's own install (the guide builds into
  `~/aip-pilot`, theirs); `connect` refuses a temporary directory. **Question:** anything
  more, for example refusing a path writable by group or others?

## 5. Open questions for the Product Lead

1. **Templates and rules without hand-edited JSON.** The goal needs a template on the
   asking side and, for an answer, a rule and a fact on the peer's side. Today all three
   are hand-written JSON, which the guide already sends people to the quickstart for. Two
   options:
   - **(a)** In this row: a guided `agent-inbox template add`, one question at a time as
     `setup` asks, checked like `templates.json` is today. Rules and facts stay hand-written,
     and the evaluation copies the example files.
   - **(b)** This row stays the connection only (3a to 3c), and the evaluation copies the
     example templates, rules and facts, as the agent quickstart does. Guided templates and
     rules become their own row.
   I propose (b): it keeps this row to the wall the row names, and authoring templates and
   rules is a design of its own (their words are the owner's consent).
2. **Codex sign-in.** An end-to-end check with Codex making a real call needs Codex signed in
   on this VM, which is a credential. I can verify everything except the model's call
   without it (the configuration it writes, the bridge it starts). Should the evaluation
   cover Claude Code end to end and Codex to `codex mcp get`, or will you arrange a Codex
   sign-in?

## 6. Order of work, after the v0.1.0 tag

1. This note, reviewed and agreed.
2. PR 1: `run --agent` and `connect claude|codex`, with tests (the printed lines, the
   quoting, the check against a live and a missing endpoint) and `docs/cli.md`.
3. PR 2: the guide's section "6. Connect your agent" (build-web owns the guide; I supply
   the exact lines), then an evaluation by a fresh agent, like evaluation 006.
