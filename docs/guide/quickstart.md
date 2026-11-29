# Quickstart

The `agent-inbox` command is the pilot's program for one owner: a single foreground
process that runs your agent and takes your commands. Its full reference is
[docs/cli.md](../cli.md); this page puts the pieces in order. Read the
[limits page](limits.md) first: 0.1 is a local pilot with synthetic data, not a release.

> **Not a verified walkthrough yet.** The steps below are what the code and its tests
> establish. Nobody has yet followed them by hand from a fresh clone, and there is **no
> supported way to start the local relay by hand**: the tests start their own relay with
> a configuration that lives in the test code. Until a manual walkthrough has been run
> and checked, use this page to understand the flow, not as instructions you can rely on.

## 1. Build the program (Linux)

```
scripts/dev-toolchain.sh
scripts/cargo.sh build --locked --release --bin agent-inbox
```

The first command installs the pinned Rust toolchain inside the project folder
(`.toolchain/`); nothing is written to your home directory (the checksum-verified
installer is downloaded to a temporary directory first). The second builds
`target/release/agent-inbox`. This exact build is made, and checked to contain no
test-only code, in the project's acceptance job; it is not run there.

## 2. A local relay

The program talks to a Matrix relay on your own machine (`127.0.0.1`), with synthetic
accounts. `scripts/test-relay.sh` installs and verifies the pinned relay binary (Tuwunel
1.9.4) at `.relay/tuwunel/tuwunel`. How to start it for manual use is not documented
yet (see the note above).

## 3. Each owner sets up an agent

Each owner uses their own directory:

```
agent-inbox --dir <directory> init --relay http://127.0.0.1:<port> --user <name>
```

`init` creates the relay account, the encrypted store and the agent's identity, and
writes `config.json` (nothing secret) and empty `rules.json` and `facts.json`. The
directory is created private to its owner. You are asked for two secrets, the store
passphrase and the relay account password, with nothing echoed; see
[docs/cli.md, Secrets](../cli.md#secrets) for using a secret manager instead.

## 4. Pair

1. The first owner runs `agent-inbox --dir <directory> pair invite` and gives the
   printed invite to the other owner over a channel they already trust.
2. The other owner runs `pair accept` and pastes the invite; it prints an acceptance,
   which goes back the same way.
3. The first owner runs `pair confirm` and pastes the acceptance.

Each side prints `Paired as pairing-NNNN`: that is the pairing ID your rules refer to.

## 5. Write rules and facts

Both files are lists, and `run` reads them when it starts.

- `rules.json`: one entry per peer, request type and project, shaped like
  [the example rules](../spec/v0.1/examples/rules.json), with `peer` set to your pairing
  ID. No matching rule means refuse.
- `facts.json`: fact objects shaped like [the example fact](../spec/v0.1/examples/fact.json).
  A fact is used only for its own project and only for the request types listed in its
  `answers`.

Use synthetic records only.

## 6. Run

```
agent-inbox --dir <directory> run
```

Inside `run`, `help` lists the commands. The main ones:

| Command | What it does |
|---|---|
| `ask <peer> <type> <project>` | Sends a question; its text is asked for on the next line. `<peer>` is the pairing ID |
| `held` | Lists replies waiting for your approval, without their text |
| `show <n>` | Shows a held reply in full, each statement with its source |
| `approve <n> <revision>` / `refuse <n> <revision>` | Decides exactly the revision you were shown |
| `edit <n> <statement>` | Changes a statement; this voids earlier approvals |
| `revoke <peer>` | Revokes the pairing with that pairing ID: nothing further is handed over, but a reply already committed for transmission cannot be recalled |
| `quit` | Stops; held replies are destroyed |

Held replies live only in the running program: stopping it destroys them. The full list
of commands, what is printed and kept, and the program's limits are in
[docs/cli.md](../cli.md).
