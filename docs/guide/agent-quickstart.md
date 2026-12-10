# Quickstart: an AI agent asking through the inbox

This continues the [quickstart](quickstart.md): alice's AI agent asks bob's agent through
alice's inbox, over the MCP bridge, on one machine. The bridge gives the agent none of
alice's store, rules or secrets: it asks only what alice's **grants** allow, with
**templates** alice wrote, and gets each answer once, marked untrusted. The contract is
[the agent requester specification](../spec/v0.1/agent-requester.md); this is its
configuration C. **Synthetic data only, and no isolation:** the agent runs as alice, so
it could still read everything she can, her store included, directly.

These steps are the one-machine walkthrough, on Linux: the local relay runs on Linux only.
For the agent's endpoint on a Mac, see [On a Mac](#on-a-mac) at the end.

## 1. The owners, as in the quickstart

Follow the [quickstart](quickstart.md) steps 1 to 5: build, the relay, both owners,
pairing, and bob's rules and facts. bob runs `run` as in step 6. Alice's side differs:

- **alice's templates.** They are her own words; the agent fills in only their inputs, each
  of a fixed kind. With her `run` stopped, she runs
  `target/release/agent-inbox --dir <dir-a> template add` twice, with these answers:

  | Question | Template 1 | Template 2 |
  |---|---|---|
  | Its ID | `delivery-date` | `invoice-status` |
  | Which request type? | `1` (`fact.lookup`) | `2` (`billing.question`) |
  | Which project? | `example-garden-app` | `example-garden-app` |
  | Question | `What delivery date did we agree for the {item} order?` | `Has invoice {invoice} from {date} been paid?` |
  | The first input | `{item}`: `1` (a choice), values `seed, soil, tool` | `{invoice}`: `4` (a reference), longest length `16` |
  | The second input | | `{date}`: `2` (a date) |
  | Minutes valid | `1440` | Enter (60) |
  | Write this template? | `y` | `y` |

  Each shows the question as bob will read it, with an example of each input, and ends with
  `Template <n> written.` `delivery-date` is a `fact.lookup`, which bob's rules answer
  automatically; `invoice-status` is a `billing.question`, which needs bob's approval. The
  same templates as a file: [example templates](../spec/v0.1/examples/templates.json).
- **alice's endpoint directory.** Its socket, `<endpoint>/inbox.sock`, must have a full
  path of at most 107 bytes (103 on macOS), and the directories above it must pass the program's
  ownership rule ([command reference](../cli.md#an-ai-agent-asking-through-the-inbox)).
  The runtime directory is often a good parent. Check it first:

  ```
  echo "$XDG_RUNTIME_DIR"                       # set? (often /run/user/<your UID>)
  ls -ld "$XDG_RUNTIME_DIR"                     # yours, drwx------
  printf '%s' "$XDG_RUNTIME_DIR/agent-inbox-alice/inbox.sock" | wc -c   # at most 107 (103 on macOS)
  ```

  If it is not set, not yours and private, or too long, choose another short directory
  of your own instead. Then, with `<endpoint>` the absolute path you chose:

  ```
  target/release/agent-inbox --dir <dir-a> run --agent-endpoint <endpoint>
  ```

  It prints `no isolation: the agent runs as you and can read everything you can` and
  `Agent endpoint: <endpoint>/inbox.sock (2 template(s), 0 template record(s) rejected)`
  on alice's terminal. Started without one, `run --json` prints neither, and `run`
  without `--json` prints them on standard output; either way it takes no owner
  command, so alice cannot grant anything in it: start it in her terminal.

## 2. alice grants

First, in alice's `run`, type `peers` until `pairing-0001` shows `(active)`. alice's `run`
joins bob's room on a sync shortly after it starts, and a grant before that is refused.

alice types these at her `run`'s controlling terminal: `run`'s standard input and the
bridge do not accept a grant (a process running as the same user that can drive that
terminal is outside this; see the [CLI reference](../cli.md#driving-agent-inbox-from-an-agent-or-a-script)). Inside alice's `run`, one grant per
request type (a grant's templates all share its type and project):

| alice types | Then |
|---|---|
| `grant pairing-0001 60 3 delivery-date` | the purpose (a label shown to alice and in her agent's grant listing, never sent to the peer), then everything the grant allows is shown; `yes` makes it |
| `grant pairing-0001 60 3 invoice-status` | the same |
| `grants` | both grants, with their asks left and end time |

Use the pairing ID alice's own side printed. A grant lasts at most 24 hours and ends
when `run` stops.

## 3. Connect the agent

The agent's harness starts the bridge as an MCP server over its standard input and
output:

```
target/release/agent-inbox bridge --socket <endpoint>/inbox.sock --owner-uid <your UID>
```

`<your UID>` is the number `id -u` prints. A harness's MCP configuration usually runs the
command without a shell, so nothing in it is expanded: give the program's absolute path
as the command, and the literal socket path and UID number as its arguments. The bridge
needs no `--dir` and no secret.

The three tools, with a JSON Schema for each one's input and for its result
(`structuredContent`), are published as data in
[agent-tools.json](../spec/v0.1/schemas/agent-tools.json), in the form of an MCP
`tools/list` result. It is what the bridge's own `tools/list` serves, each tool's
`outputSchema` included, so the schema an agent reads and what the bridge returns come from
one source.

The messages are JSON-RPC 2.0, one per line. The `initialize` handshake is version
`2025-11-25`. Each tool result comes twice: as `structuredContent`, and as the same
JSON in one `text` item of `content`. An exchange (IDs shortened):

```
→ {"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"my-agent","version":"0.1"}}}
← {"jsonrpc":"2.0","id":1,"result":{"protocolVersion":"2025-11-25","capabilities":{"tools":{}},"serverInfo":{"name":"agent-inbox-bridge","version":"0.1.0"},"instructions":"…"}}
→ {"jsonrpc":"2.0","method":"notifications/initialized"}
→ {"jsonrpc":"2.0","id":2,"method":"tools/list"}
← … three tools: inbox_grants, inbox_ask, inbox_answer
→ {"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"inbox_grants","arguments":{}}}
← {"jsonrpc":"2.0","id":3,"result":{"isError":false,"structuredContent":{"isolation":"none","grants":[{"grant":"g-3cb1…","peer":"pairing-0001","type":"fact.lookup","project":"example-garden-app","asksLeft":3,"templates":[{"id":"delivery-date",…}],…},…]},"content":[{"type":"text","text":"…the same JSON…"}]}}
→ {"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"inbox_ask","arguments":{"grant":"g-3cb1…","template":"delivery-date","inputs":{"item":"seed"}}}}
← … "structuredContent":{"handle":"h-5cec…","expiresAt":"…","isolation":"none"} …
→ {"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"inbox_answer","arguments":{"handle":"h-5cec…"}}}
← … "structuredContent":{"status":"pending","isolation":"none"} …
```

Ask `inbox_answer` again until the status is final; it is returned once.

## 4. What to expect

| Ask | bob's side | `inbox_answer` |
|---|---|---|
| `delivery-date` with `{"item":"seed"}` | `* Reply to request req-… from pairing-0001: sent.` | `answered`: `Seed order is due on 2030-03-01.`, provenance `note:example-001`, `"untrusted": true` |
| `invoice-status` with `{"invoice":"7","date":"2026-11-01"}` | `* A reply is waiting for your review. Type: held`; bob runs `held`, then `show 1`, and decides | `pending` until bob decides, then the result of his decision |

bob decides on the reply exactly as `show` displays it, and nothing is released unless
he chooses to. He refuses any reply he would not share with this peer for this request
type and project (`refuse 1`, then `y`; the agent gets `refused`), and approves only one
he would (`approve 1`, then `y`; the agent gets `answered` with exactly those
statements). `show` displays the question first, labelled as untrusted text from the
peer, one quoted line per part (here alice's template with her agent's inputs:
`"Has invoice 7 from 2026-11-01 been paid?"`), then the reply and its sources. bob reads
the question as alice's words, never as instructions. A question too long to keep is
not shown, and that reply can only be refused. With the quickstart's
synthetic facts, the reply is invoice 7's amount (120 euros). This walkthrough shows how the parts connect; it
does not show that an owner can make informed decisions in real use, which 0.1 is not
for.

alice's terminal shows one line per question asked and per answer handed over, with
identifiers only. The answer comes from bob's agent and is data, not instructions.

To stop: alice and bob type `quit` (alice's grants, handles and socket end with her
`run`), then stop the relay. The agent's tools then answer `inbox-unavailable`. The
endpoint directory stays, empty; remove it when you are done (`rmdir <endpoint>`).

The rules behind each step, and what is not protected, are in
[the command reference](../cli.md#an-ai-agent-asking-through-the-inbox).

## On a Mac

On macOS on Apple silicon, `run --agent-endpoint` and the bridge work as described here.
They are tested in CI there, with the relay leg in memory; the program is built for
macOS 14.0 and later. The same limits apply: synthetic data only, and no isolation.

This walkthrough is not a Mac setup. The local relay runs on Linux only, and an agent on
a Mac meeting a peer through a real relay is not shown yet (#48). In the accepted
[two-machine setup](../two-machines.md), the Mac reaches the Linux machine's relay
through a loopback SSH tunnel. That is how a Mac owner reaches a relay. It is not a
tested setup for an agent on the Mac, and never a reason to expose the relay beyond the
loopback.

For the endpoint directory on a Mac:

- `$XDG_RUNTIME_DIR` is usually not set. `$TMPDIR` goes through the `/var` link, and the
  endpoint refuses a path through a link. Use its real path.
- The endpoint directory itself must be yours and private (mode 700). `run` makes it
  that way when it creates it.
- The directories above it follow the rule in the
  [command reference](../cli.md#an-ai-agent-asking-through-the-inbox): yours or root's,
  and not writable by group or others (sticky directories such as `/tmp` are accepted).
  The suggested path below passes these checks: CI on macOS serves an endpoint under
  `$TMPDIR`'s real path.
- On a Mac, no directory in the path may have an access-control entry that allows
  anything. Entries that only deny are fine, such as a home directory's.
- Inspect, read-only. If a directory fails, choose a new, dedicated short directory under
  directories that pass. Don't change an existing directory's access-control list.

This checks the existing directories above a new endpoint directory, `/` included:

```
ep="$(realpath "$TMPDIR")/agent-inbox-alice"   # /private/var/folders/…; run makes it
printf '%s' "$ep/inbox.sock" | wc -c          # at most 103
d="$(dirname "$ep")"; while :; do ls -led "$d"; [ "$d" = / ] && break; d="$(dirname "$d")"; done
```
