# Evaluation 007: can a person connect their AI agent?

> **Correction, 2026-12-24.** The agent was started from inside a project session, which may also
> have given it project material. "No project context", as written below, is not established, and
> what this evaluation says about guessing is weaker evidence than it reads. The recorded steps and
> results are unchanged.

Status: done, 2026-12-08, one run. Result: **yes, end to end, after one step the person had to
invent**. A fresh agent acting as a non-expert followed only step 6 of
[Your inbox, step by step](../guide/start.md), "Connect your AI agent". Claude Code listed its
grant, asked the other person's inbox through it, and got the answer: "Seed order is due on
2030-03-01." That took about four minutes. One step blocked it: on a Linux account with umask
002, the program's own advice for a private copy of itself led to a folder it then refused,
until the person ran `chmod go-w ~/.local/bin` without being told to.

## What was tested

Decision 003 added `run --agent` and `connect claude` / `connect codex --user-wide`, so that a
person connects Claude Code or Codex without choosing a socket directory or writing a harness
configuration (#170). Step 6 of the guide describes it (#171). Both were tested before merging,
at #171's head `669fad1` on #170's `a08e768`.

- **The person:** a fresh Claude subagent with no project context. It was told to act as
  someone who uses a terminal when told what to type and uses Claude Code day to day, to
  follow only step 6, and to record every edit, guess, retry and unclear point.
- **The program:** built exactly as the guide's step 1 says, from a fresh clone at
  `~/aip-pilot`. That made the clone group-writable, since this account's umask is 002.
- **The other person:** a second inbox on the same machine, paired as `pairing-0001`. It
  answered `fact.lookup` questions about project `example-garden-app` automatically, from
  the quickstart's example rule and seed-order fact.
- **The terminals:** real terminals of the agent's own private terminal multiplexer server,
  typed into and read from the screen. Claude Code ran interactively in one of them, with a
  real model call.
- **Synthetic only:** made-up names, secrets and facts, and a throwaway local relay.

**Limits set by the environment:**
- The earlier steps were done in advance.
- Claude Code's connection was registered only in a throwaway project folder, and removed
  at the end.
- Codex was followed only up to its lookup (`codex mcp get`). Its add would change a
  configuration other sessions on the machine use, so it was not run, and no model call went
  through Codex.

## What happened

| Part | What the person saw |
|---|---|
| Templates | `ls templates.json`: no such file; the examples copied |
| `run --agent` | `no isolation: …` and `Agent endpoint: …/agent-inbox/agent/inbox.sock (2 template(s), …)` |
| `connect claude` | Refused the clone's folder (group-writable), printed a private copy's lines; those made `~/.local/bin` group-writable too, and it refused that; after the person's own `chmod go-w ~/.local/bin`: `connect: your inbox's agent endpoint answers.` and the `claude mcp add` line |
| `claude mcp add`, in the project folder | `✔ Added stdio MCP server agent-inbox … to local config` |
| `grant pairing-0001 60 3 delivery-date` | The purpose asked, the grant shown in full, made after `yes` |
| Claude Code | Folder-trust prompt (its first choice is to exit); no MCP-server prompt; the grant listed; `inbox_ask` with `item: seed`, then `inbox_answer`: `answered`, untrusted, "Seed order is due on 2030-03-01." with its provenance |
| The inbox's terminal | One line for the question, one for the answer handed to the agent; `grants` then showed 2 of 3 asks left |
| Codex | `connect codex --user-wide` printed the lookup and the add separately, the add marked as replacing; the lookup said `No MCP server named 'agent-inbox' found` |
| Undo | `claude mcp remove agent-inbox -s local`: removed; `ungrant`: "Grant ended. No question asked under it is waiting for delivery."; `quit` |

## Findings, and where each went

**The program** (to #170's owner):
1. **The private-copy advice loops under umask 002 (blocking).** The printed
   `mkdir -p ~/.local/bin` made a group-writable folder. `connect` then refused it, and its
   next advice installed the file onto itself.
2. `no inbox at .: create one with setup`, when run from the wrong folder, alarms someone who
   has an inbox.

**The page** (fixed in #171):
3. The Codex command had no `cd` line, and the person ran it from the project folder. It is
   now a block that starts with `cd ~/agent-inbox`.
4. After the private copy, the page did not say to keep using it. It now says to, and what
   to run if `~/.local/bin` itself is refused.
5. No success line for the template copy or for `claude mcp add`. Both are now given.
6. Claude Code's folder-trust prompt, whose first choice is to exit, was not mentioned. It is
   now.
7. The page expected a refusal; the person got an answer. It now says either shows the path
   works.
8. It was unclear whether `No MCP server named 'agent-inbox' found` was a failed lookup. The
   page now says that it means none, and that any other error means not known yet.
9. "Installed nothing outside the folders you made" ignored the private copy. The private
   copy is now named, with what to remove.
10. "The terminal of steps 3 and 4" may no longer be open. A new one with its `export PATH`
    line now works too.

## Still to show

- A real model call through Codex, and `codex mcp add` on an account where nothing else
  depends on the Codex configuration.
- Step 6 on a Mac. Under the default umask 022 a fresh clone passes the path check, so the
  loop above is a Linux-with-umask-002 case.
- Two people on two machines, with the code read on a call (the post-release pilot).
