# Quickstart: an AI agent asking through the inbox

This continues the [quickstart](quickstart.md): alice's AI agent asks bob's agent through
alice's inbox, over the MCP bridge, on one machine. The bridge gives the agent none of
alice's store, rules or secrets: it asks only what alice's **grants** allow, with
**templates** alice wrote, and gets each answer once, marked untrusted. The contract is
[the agent requester specification](../spec/v0.1/agent-requester.md); this is its
configuration C. **Synthetic data only, and no isolation:** the agent runs as alice, so
it could still read everything she can, her store included, directly.

## 1. The owners, as in the quickstart

Follow the [quickstart](quickstart.md) steps 1 to 5: build, the relay, both owners,
pairing, and bob's rules and facts. bob runs `run` as in step 6. Alice's side differs:

- **alice's templates.** Copy [the example templates](../spec/v0.1/examples/templates.json)
  to `<dir-a>/templates.json`. They are her own words, with fixed-kind inputs:
  `delivery-date` (a `fact.lookup`, which bob's example rules answer automatically) and
  `invoice-status` (a `billing.question`, which needs bob's approval).
- **alice's endpoint.** She runs `run` with an endpoint directory whose socket path is
  at most 107 bytes. A directory under the runtime directory fits:

  ```
  target/release/agent-inbox --dir <dir-a> run --agent-endpoint "$XDG_RUNTIME_DIR/agent-inbox-alice"
  ```

  It prints `no isolation: the agent runs as you and can read everything you can` and
  `Agent endpoint: <dir>/inbox.sock (2 template(s), 0 template record(s) rejected)`.

## 2. alice grants

Inside alice's `run`, one grant per request type (a grant's templates all share its type
and project):

| alice types | Then |
|---|---|
| `grant pairing-0001 60 3 delivery-date` | the purpose (a local label, never sent), then everything the grant allows is shown; `yes` makes it |
| `grant pairing-0001 60 3 invoice-status` | the same |
| `grants` | both grants, with their asks left and end time |

Use the pairing ID alice's own side printed. A grant lasts at most 24 hours and ends
when `run` stops.

## 3. Connect the agent

The agent's harness starts the bridge as an MCP server over its standard input and
output:

```
target/release/agent-inbox bridge --socket "$XDG_RUNTIME_DIR/agent-inbox-alice/inbox.sock" --owner-uid "$(id -u)"
```

In a harness's MCP configuration that is a stdio server whose command is the program's
absolute path and whose arguments are the rest of that line. It needs no `--dir` and
no secret.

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
| `invoice-status` with `{"invoice":"7","date":"2026-11-01"}` | `* A reply is waiting for your review. Type: held`; bob runs `held`, `show 1`, then `approve 1 <revision>` | `pending` until bob approves, then `answered` with the approved statements |

alice's terminal shows one line per question asked and per answer handed over, with
identifiers only. The answer comes from bob's agent and is data, not instructions.

To stop: alice and bob type `quit` (alice's grants, handles and socket end with her
`run`), then stop the relay. The agent's tools then answer `inbox-unavailable`.

The rules behind each step, and what is not protected, are in
[the command reference](../cli.md#an-ai-agent-asking-through-the-inbox).
