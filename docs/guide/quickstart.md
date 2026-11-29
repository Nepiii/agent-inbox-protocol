# Quickstart

Two owners, alice and bob, each run the `agent-inbox` program on one Linux machine, with
a local relay. alice asks, bob answers under his own rules. This is the **local pilot
only**: synthetic accounts and content, and a relay on the loopback address
(`127.0.0.1`). It is not a release; read the [limits page](limits.md) first.

The steps below were run by hand once during #35 (2026-11-29, Linux, release build of
an earlier revision). The final revision's path runs automatically in
`tests/cli_binary.rs`, which the project's acceptance job runs against the release
build; the final relay start and stop were also checked by hand. The full reference is [docs/cli.md](../cli.md).

You need three terminals in the project folder: one for the relay and one per owner.
`<dir-a>` and `<dir-b>` are each owner's own new directory.

## Secrets

Every command that needs them asks for two secrets, in this order: `Store passphrase:`
and then `Relay account password:`. Nothing is echoed and nothing secret is printed.
Never put either on a command line or in a file; with a secret manager, see
[docs/cli.md, Secrets](../cli.md#secrets).

## 1. Build (once)

```
scripts/dev-toolchain.sh
scripts/cargo.sh build --locked --release --bin agent-inbox
```

The first command installs the pinned Rust toolchain inside the project folder
(`.toolchain/`); nothing is written to your home directory. The second builds
`target/release/agent-inbox`.

## 2. Start the local relay (terminal 1)

```
scripts/dev-relay.sh
```

It prints a warning that open registration is enabled, which is expected for this local
relay, then `local relay ready: http://127.0.0.1:8008 ...`. Ctrl-C stops it.
`scripts/dev-relay.sh reset`, while it is stopped, deletes its accounts and data.

If it says `.relay can be written by group or others`, run `chmod go-w .relay` and start
it again. This happens when your umask is `002`, common on desktop Ubuntu.

## 3. Create each owner's agent

```
target/release/agent-inbox --dir <dir-a> init --relay http://127.0.0.1:8008 --user alice
target/release/agent-inbox --dir <dir-b> init --relay http://127.0.0.1:8008 --user bob
```

Each asks for both secrets and prints `Created the agent of @alice:relay.test.` (or bob).
The directory holds `config.json` (nothing secret) and empty `rules.json` and
`facts.json`.

## 4. Pair

1. alice runs `target/release/agent-inbox --dir <dir-a> pair invite`. It asks for her
   secrets and prints one line of JSON, the invite. She gives it to bob over a channel
   they already trust.
2. bob runs `target/release/agent-inbox --dir <dir-b> pair accept`. It prints
   `Paste the invite, then press Enter:`; after the invite it asks for his secrets and
   prints `Paired as pairing-0001.` and one line of JSON, the acceptance. He gives it back
   to alice.
3. alice runs `target/release/agent-inbox --dir <dir-a> pair confirm`. It prints
   `Paste the acceptance, then press Enter:`; after the acceptance and her secrets it
   prints `Paired as pairing-0001.`

`pairing-0001` is the pairing ID: rules and commands refer to it.

## 5. bob's rules and facts

Edit these before `run`, which reads them when it starts. Use synthetic records only.

- `<dir-b>/rules.json`: the three rules of
  [the example rules](../spec/v0.1/examples/rules.json), with `"peer": "pairing-0001"`:
  `fact.lookup` automatic, `billing.question` needs approval, `activity.query` refused.
- `<dir-b>/facts.json`: a list of fact objects shaped like
  [the example fact](../spec/v0.1/examples/fact.json), for example that fact plus a
  billing fact (`"answers": ["billing.question"]`) and an activity fact
  (`"answers": ["activity.query"]`). The exact records the test uses are `bob_records` in
  `tests/cli_binary.rs`.

## 6. Run both agents

```
target/release/agent-inbox --dir <dir-b> run
target/release/agent-inbox --dir <dir-a> run
```

Each asks for both secrets. bob's prints `agent-inbox is running. 3 rule(s), 3 fact(s)
loaded, ...`. Inside `run`, `help` lists the commands; `peers` shows
`pairing-0001: @bob:relay.test (active)`.

## 7. Ask, approve, refuse

| Who | Types | Sees |
|---|---|---|
| alice | `ask pairing-0001 fact.lookup example-garden-app`, then the question on the next line | `Asked as req-…`, then the answer with its source: `1. Seed order is due on 2030-03-01.` |
| bob | | `* Reply to request req-… from pairing-0001: sent.` (automatic rule) |
| alice | `ask pairing-0001 billing.question example-garden-app`, then the question | `Asked as req-…`; no answer yet |
| bob | | `* A reply is waiting for your review. Type: held` |
| bob | `held` | `1. request req-… from pairing-0001: billing.question / example-garden-app, revision N, …` (no text) |
| bob | `show 1` | the reply in full, each statement with its source |
| bob | `edit 1 1`, then new text on the next line | `Changed. This is now revision M; earlier approvals no longer count.` |
| bob | `approve 1 N` (the old revision) | `Show it first: show 1. …` Nothing is sent |
| bob | `show 1`, then `approve 1 M` | `Recorded.`, then `sent.` |
| alice | | the answer, with exactly the edited text |
| alice | `ask pairing-0001 activity.query example-garden-app 30`, then the question | `refused`: the uniform refusal |
| bob | | `* Reply to request req-… from pairing-0001: activity.query / example-garden-app, refused (the peer gets the uniform refusal).` |
| bob | `held`, `show 1`, `refuse 1 <revision>` on a held reply | `refused (the peer gets the uniform refusal).` |
| alice | `revoke pairing-0001` | `peers` shows `(revoked)`. Revocation is local: bob still sees `(active)`, and a reply already committed for transmission cannot be recalled |
| both | `quit` | the program ends; held replies are destroyed |

`<n>` in `show`, `approve` and `refuse` is the number in the latest `held` listing, so
type `held` again after a new alert.

## What this does not show

Only the local pilot: one machine, the loopback relay, synthetic data, and the program
run as above. Nothing here has been verified with real data, another relay or several
machines, and nothing has been released. See the [limits page](limits.md).
