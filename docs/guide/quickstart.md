# Quickstart

For developers: the program built from source, two inboxes on one Linux machine, and a local
relay on the loopback address (`127.0.0.1`). Synthetic accounts and content only; read the
[limits page](limits.md) first. The same path for a person, with the released program, is
[your inbox, step by step](start.md); this page only adds how to build the program and run
the relay yourself.

You need the project folder, and three windows in it: one for the relay, and one for each
inbox.

## 1. Build (once)

```
scripts/dev-toolchain.sh
scripts/cargo.sh build --locked --release --bin agent-inbox
```

The first command installs the pinned Rust toolchain inside the project folder
(`.toolchain/`), downloading it from `static.rust-lang.org`; nothing is written to your home
directory. It may print `info: skipping toolchain installation`, which is expected. The
second builds `target/release/agent-inbox`, fetching its pinned crates from crates.io.

## 2. Start the local relay (relay terminal)

```
scripts/dev-relay.sh
```

On first use it installs the pinned relay (Tuwunel), downloaded from its GitHub
releases (`github.com/matrix-construct/tuwunel`) and checked against its pinned SHA-256.
It needs bubblewrap (the relay runs in its sandbox, with no route out), python3 and `ss`
(iproute2); each missing one stops it with a message naming it
([docs/cli.md, the local relay](../cli.md#the-local-relay)).
It prints a warning that open registration is enabled, which is expected for this local
relay, then `local relay ready: http://127.0.0.1:8008 ...`. Ctrl-C stops it.
`scripts/dev-relay.sh reset`, while it is stopped, deletes its accounts and data. If port
8008 is taken, it says so: choose another with `--port <n>`, and give that address at
`setup`'s relay question below.

If it refuses to start because of its install, it changes nothing and prints a read-only
`stat` check of the paths involved and your choices: if those files are yours and
unchanged, remove group and other write from every path it lists; otherwise set the
install aside and run `scripts/test-relay.sh` for a fresh, checksum-verified install. A
binary whose checksum differs is not a permissions problem: reinstall, and never run it.

## 3. The path

Follow [your inbox, step by step](start.md), from "Trying it alone first", with these
differences:

- **The program** is `target/release/agent-inbox` in the project folder: where the page says
  `agent-inbox`, type `target/release/agent-inbox` (or its full path). The line it prints to
  open your inbox again is that program's full path.
- **The relay address**: at `setup`'s `Relay address:` question, type the address
  `dev-relay.sh` printed (`http://127.0.0.1:8008` unless you chose another port). This local
  relay has open registration: at the relay invitation question, press Return, in both
  setups. (Where the guide, trying it alone, says to give the second invitation, press Return
  here too.)
- **Step 1 (install)** does not apply.

An AI agent or a script can do the setup and pairing without a terminal and list held
replies; `ask`, `grant` and every decision are typed in the open inbox's window. See
[driving agent-inbox from an agent or a script](../cli.md#driving-agent-inbox-from-an-agent-or-a-script).

An AI agent can ask through an inbox, within grants its owner makes:
[quickstart for an AI agent](agent-quickstart.md).

## What this does not show

Only the local pilot: one machine, the loopback relay, synthetic data. Nothing here has been
verified with real data or another relay. See the [limits page](limits.md).
